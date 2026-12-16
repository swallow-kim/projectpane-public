//! The folders directly inside one folder, for a folder tree. Nothing below
//! them is looked at, and nothing is kept once the folder has been read.
use super::Listing;
use crate::domain::*;
use std::fs::{self, DirEntry, ReadDir};

/// JSON bytes of names after which a step ends early, so its reply fits a frame.
const MAX_STEP_NAME_BYTES: usize = MAX_FRAME / 2;

/// Whether a tree shows this entry: a folder, or a link Windows marks as one
/// to a folder. Both come with the enumeration and cost no further access.
fn is_folder(item: &DirEntry) -> bool {
    let Ok(kind) = item.file_type() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        kind.is_dir() || kind.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        kind.is_dir()
    }
}

impl Listing {
    pub(super) fn folders_open(&mut self, path: String) -> Result<FolderBatch, Fault> {
        // The folder before this one is let go of before the new one opens.
        self.folders = None;
        let path = AbsolutePath::new(path)?;
        self.folders = Some(fs::read_dir(path.as_path())?);
        self.folders_next()
    }

    pub(super) fn folders_next(&mut self) -> Result<FolderBatch, Fault> {
        let mut iterator = self
            .folders
            .take()
            .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let batch = step(&mut iterator)?;
        // A folder read to its end is let go of at once.
        if !batch.complete {
            self.folders = Some(iterator);
        }
        Ok(batch)
    }
}

fn step(iterator: &mut ReadDir) -> Result<FolderBatch, Fault> {
    let mut batch = FolderBatch {
        folders: Vec::new(),
        visited: 0,
        complete: false,
    };
    let mut bytes = 0;
    while batch.visited < TREE_STEP_ENTRIES && bytes < MAX_STEP_NAME_BYTES {
        let Some(item) = iterator.next() else {
            batch.complete = true;
            break;
        };
        let item = item?;
        batch.visited += 1;
        if !is_folder(&item) {
            continue;
        }
        // A name that is not valid Unicode cannot be written as a path here.
        if let Ok(name) = item.file_name().into_string() {
            bytes += serde_json::to_string(&name)
                .map_err(|_| Fault::new(FaultCode::ProtocolError))?
                .len()
                + 1;
            batch.folders.push(name);
        }
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(listing: &mut Listing, request: Request) -> FolderBatch {
        match listing.respond(request).unwrap() {
            WorkerResponse::Folders(batch) => batch,
            other => panic!("not a folder batch: {other:?}"),
        }
    }

    #[test]
    fn only_the_folders_directly_inside_are_named() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("src").join("deep")).unwrap();
        fs::create_dir(root.path().join("문서")).unwrap();
        fs::write(root.path().join("file.txt"), b"x").unwrap();
        let mut listing = Listing::default();
        let mut batch = folders(
            &mut listing,
            Request::FoldersOpen {
                path: root.path().to_string_lossy().into_owned(),
            },
        );
        batch.folders.sort();
        assert_eq!(batch.folders, ["src", "문서"]);
        assert_eq!((batch.visited, batch.complete), (3, true));
        assert!(listing.folders.is_none(), "the folder is let go of");
        assert_eq!(
            listing.respond(Request::FoldersNext).unwrap_err().code,
            FaultCode::InvalidRequest
        );
    }

    #[test]
    fn a_folder_of_many_files_is_read_in_steps() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..TREE_STEP_ENTRIES + 5 {
            fs::write(root.path().join(format!("a{index:05}")), b"").unwrap();
        }
        fs::create_dir(root.path().join("z-last")).unwrap();
        let mut listing = Listing::default();
        let open = Request::FoldersOpen {
            path: root.path().to_string_lossy().into_owned(),
        };
        let first = folders(&mut listing, open);
        assert_eq!((first.visited, first.complete), (TREE_STEP_ENTRIES, false));
        let last = folders(&mut listing, Request::FoldersNext);
        assert_eq!((last.visited, last.complete), (6, true));
        let mut names = first.folders;
        names.extend(last.folders);
        assert_eq!(names, ["z-last"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_to_a_folder_is_named_like_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(root.path().join("joined"))
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success());
        let mut batch = folders(
            &mut Listing::default(),
            Request::FoldersOpen {
                path: root.path().to_string_lossy().into_owned(),
            },
        );
        batch.folders.sort();
        assert_eq!(batch.folders, ["joined", "target"]);
    }

    #[test]
    fn a_missing_folder_is_the_request_s_fault() {
        let root = tempfile::tempdir().unwrap();
        let fault = Listing::default()
            .respond(Request::FoldersOpen {
                path: root.path().join("gone").to_string_lossy().into_owned(),
            })
            .unwrap_err();
        assert_eq!(fault.code, FaultCode::NotFound);
    }
}
