//! A read-only size scan of a copy's roots, for its byte progress. A file's
//! size comes from its folder's listing (a file root's from its attributes),
//! a folder is opened only to list it, no reparse point is followed, and
//! nothing changes. Only `found` tells what it saw.
use super::{
    child_listing::Listing,
    guarded_io,
    stream_copy::{MAX_DEPTH, cancelled, path_text},
};
use crate::domain::{Fault, FaultCode, operations::OperationSource};
use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, SYNCHRONIZE,
};

/// The access a folder is opened with: enough to list it, nothing more.
const LIST: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

/// Adds the size (`EndOfFile`) of every file under `roots` to `found`, in
/// capture order:
/// - a file root adds its own size, and a reparse root or child is skipped
///   without being followed;
/// - folders are listed depth first, at most `MAX_DEPTH` deep, with one open
///   handle per level; a child folder is opened relative to its parent;
/// - `stop` is checked before each root and each listed child, and ends the
///   scan with `Cancelled`.
///
/// The first open or listing error ends the scan with that error; `found`
/// then holds a lower bound.
pub fn scan_sizes(
    roots: &mut dyn Iterator<Item = Result<OperationSource, Fault>>,
    stop: &AtomicBool,
    found: &AtomicU64,
) -> Result<(), Fault> {
    loop {
        cancelled(stop)?;
        let Some(root) = roots.next() else {
            return Ok(());
        };
        scan_root(&root?, stop, found)?;
    }
}

fn scan_root(root: &OperationSource, stop: &AtomicBool, found: &AtomicU64) -> Result<(), Fault> {
    // Opens the root itself, never a reparse target, without data access.
    let metadata = fs::symlink_metadata(&root.path)?;
    let attributes = metadata.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(());
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        found.fetch_add(metadata.file_size(), Ordering::Relaxed);
        return Ok(());
    }
    let folder = OpenOptions::new()
        .access_mode(LIST)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root.path)?;
    walk(folder, &root.path, stop, found)
}

/// One listed folder: its handle, its listing and its path.
struct Level {
    folder: File,
    listing: Listing,
    path: String,
}

/// Lists `folder`, the folder at `path`, and every folder below it.
fn walk(folder: File, path: &str, stop: &AtomicBool, found: &AtomicU64) -> Result<(), Fault> {
    let mut levels = vec![Level {
        folder,
        listing: Listing::new(path),
        path: path.to_owned(),
    }];
    loop {
        let depth = levels.len();
        let Some(level) = levels.last_mut() else {
            return Ok(());
        };
        cancelled(stop)?;
        let Some(child) = level.listing.next(&level.folder) else {
            levels.pop();
            continue;
        };
        let child = child?;
        if child.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        if child.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            found.fetch_add(child.size, Ordering::Relaxed);
            continue;
        }
        if depth >= MAX_DEPTH {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        let name: Vec<u16> = child.name.encode_utf16().collect();
        let folder = guarded_io::open_named(&level.folder, &name, LIST, 7)?;
        let path = path_text(&Path::new(&level.path).join(&child.name))?.to_owned();
        levels.push(Level {
            folder,
            listing: Listing::new(&path),
            path,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{domain::EntryKind, platform::file_operations::capture_source};
    use std::{
        fs,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    };

    /// A junction `link` to `target`.
    fn junction(link: &Path, target: &Path) {
        let created = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(created.success());
    }

    fn write(path: &Path, length: usize) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7; length]).unwrap();
        path.to_owned()
    }

    fn scan(roots: Vec<Result<OperationSource, Fault>>, stop: bool) -> (Result<(), Fault>, u64) {
        let found = AtomicU64::new(0);
        let result = scan_sizes(&mut roots.into_iter(), &AtomicBool::new(stop), &found);
        (result, found.into_inner())
    }

    #[test]
    fn sums_file_sizes_without_following_reparse_points() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        write(&root.join("1.bin"), 1);
        write(&root.join("a").join("10.bin"), 10);
        write(&root.join("a").join("b").join("100.bin"), 100);
        write(&root.join("a").join("b").join("c").join("1000.bin"), 1000);
        let outside = temp.path().join("outside");
        write(&outside.join("big.bin"), 1024 * 1024);
        junction(&root.join("a").join("link"), &outside);
        let root = capture_source(root.to_str().unwrap()).unwrap();

        let (result, found) = scan(vec![Ok(root)], false);

        result.unwrap();
        assert_eq!(found, 1111);
    }

    /// A file root counts its own size; a reparse root is not followed.
    #[test]
    fn counts_file_roots_and_skips_reparse_roots() {
        let temp = tempfile::tempdir().unwrap();
        let file = write(&temp.path().join("loose.bin"), 4321);
        let outside = temp.path().join("outside");
        write(&outside.join("big.bin"), 1024 * 1024);
        let link = temp.path().join("link");
        junction(&link, &outside);
        let roots = vec![
            Ok(capture_source(file.to_str().unwrap()).unwrap()),
            Ok(OperationSource {
                path: link.to_str().unwrap().to_owned(),
                kind: EntryKind::Folder,
                volume: 0,
                file_index: 0,
            }),
        ];

        let (result, found) = scan(roots, false);

        result.unwrap();
        assert_eq!(found, 4321);
    }

    /// The first open error ends the scan; what was found so far stays.
    #[test]
    fn ends_at_the_first_error() {
        let temp = tempfile::tempdir().unwrap();
        let first = write(&temp.path().join("first.bin"), 5);
        let gone = write(&temp.path().join("gone.bin"), 6);
        let last = write(&temp.path().join("last.bin"), 7);
        let roots: Vec<_> = [&first, &gone, &last]
            .map(|path| capture_source(path.to_str().unwrap()))
            .into_iter()
            .collect();
        fs::remove_file(&gone).unwrap();

        let (result, found) = scan(roots, false);

        assert_eq!(result.unwrap_err().code, FaultCode::NotFound);
        assert_eq!(found, 5);
    }

    #[test]
    fn stops_when_asked() {
        let temp = tempfile::tempdir().unwrap();
        let file = write(&temp.path().join("file.bin"), 10);
        let root = capture_source(file.to_str().unwrap()).unwrap();

        let (result, found) = scan(vec![Ok(root)], true);

        assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
        assert_eq!(found, 0);
    }
}
