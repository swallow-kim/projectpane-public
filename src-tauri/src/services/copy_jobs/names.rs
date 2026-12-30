//! New names for copies whose own name is taken in the destination.
use crate::{
    domain::{EntryKind, Fault, FaultCode, operations::OperationSource},
    platform::file_operations::capture_source,
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
/// The longest file name Windows allows, in UTF-16 units.
const NAME_LIMIT: usize = 255;
/// Numbers tried for one new name before the copy is refused as a conflict.
const TRIES: u32 = 10_000;
/// Extensions of two parts that a new name keeps whole, as the rename field does
/// (`src/features/operations/rename-name.ts`).
const COMPOUND: [&str; 7] = [
    "tar.gz", "tar.bz2", "tar.xz", "tar.zst", "tar.lz", "tar.lzma", "tar.Z",
];
/// Which copies get a new name when their own is taken.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NewNameScope {
    /// Only an item copied into the folder it is in, where the item with the
    /// name is itself. Any other taken name is a conflict.
    OwnFolder,
    All,
}
/// The language of the words a new name adds.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NameLanguage {
    Ko,
    En,
}
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewNames {
    pub scope: NewNameScope,
    pub language: NameLanguage,
}
/// The new names of a job's roots, by root index. They are not in the job's
/// records: every intent and outcome already holds the path it is about.
pub(super) type CopyNames = HashMap<u64, String>;
/// `name` without its extension, and the extension with its dot.
fn split(name: &str, folder: bool) -> (&str, &str) {
    if folder {
        return (name, "");
    }
    let compound = COMPOUND.iter().find_map(|suffix| {
        let dot = name.len().checked_sub(suffix.len() + 1)?;
        let tail = name.get(dot..)?.strip_prefix('.')?;
        (dot > 0 && tail.eq_ignore_ascii_case(suffix)).then_some(dot)
    });
    match compound.or_else(|| name.rfind('.')) {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}
/// The start of `text` that fits in `limit` UTF-16 units, cut between characters.
fn cut(text: &str, limit: usize) -> &str {
    let mut units = 0;
    let end = text.char_indices().find_map(|(at, char)| {
        units += char.len_utf16();
        (units > limit).then_some(at)
    });
    &text[..end.unwrap_or(text.len())]
}
/// The `number`th name, from 1, for a copy of `name`, as Explorer names one:
/// `report - Copy.txt`, then `report - Copy (2).txt`. A name that would be too
/// long loses the end of its first part.
fn copy_name(name: &str, folder: bool, language: NameLanguage, number: u32) -> String {
    let word = match language {
        NameLanguage::Ko => "복사본",
        NameLanguage::En => "Copy",
    };
    let suffix = match number {
        0 | 1 => format!(" - {word}"),
        _ => format!(" - {word} ({number})"),
    };
    let room = NAME_LIMIT - suffix.encode_utf16().count();
    let (stem, extension) = match split(name, folder) {
        (_, extension) if extension.encode_utf16().count() >= room => (name, ""),
        parts => parts,
    };
    let stem = cut(stem, room - extension.encode_utf16().count());
    format!("{stem}{suffix}{extension}")
}
/// Whether `folder` has an item named `leaf`.
pub(super) fn occupied(folder: &OperationSource, leaf: &str) -> Result<bool, Fault> {
    match fs::symlink_metadata(Path::new(&folder.path).join(leaf)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}
/// Decides the names of one copy's roots, before it starts.
pub(super) struct Naming<'a> {
    request: NewNames,
    destination: &'a OperationSource,
    /// The last source folder seen, and whether it is the destination.
    folder: Option<(PathBuf, bool)>,
    roots: Vec<Root>,
    /// The names in use by this copy, in lower case.
    used: HashSet<String>,
}
struct Root {
    leaf: String,
    folder: bool,
    /// It needs a new name.
    taken: bool,
}
impl<'a> Naming<'a> {
    pub(super) fn new(request: NewNames, destination: &'a OperationSource) -> Self {
        Self {
            request,
            destination,
            folder: None,
            roots: Vec::new(),
            used: HashSet::new(),
        }
    }
    /// Adds the next root, whose own name is `leaf`. `occupied` tells whether
    /// the destination has an item with that name. Fails when it has one and
    /// the root is not in the request's scope.
    pub(super) fn add(
        &mut self,
        source: &OperationSource,
        leaf: &str,
        occupied: bool,
    ) -> Result<(), Fault> {
        let all = self.request.scope == NewNameScope::All;
        let key = leaf.to_lowercase();
        let taken = occupied || (all && self.used.contains(&key));
        if taken && !all && !self.in_destination(source) {
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        if !taken {
            self.used.insert(key);
        }
        self.roots.push(Root {
            leaf: leaf.to_owned(),
            folder: source.kind == EntryKind::Folder,
            taken,
        });
        Ok(())
    }
    /// Whether `source` is directly inside the destination. Compares the
    /// folders' identities, as one folder can have several paths.
    fn in_destination(&mut self, source: &OperationSource) -> bool {
        let Some(parent) = Path::new(&source.path).parent() else {
            return false;
        };
        if let Some((folder, same)) = &self.folder
            && folder == parent
        {
            return *same;
        }
        let same = parent
            .to_str()
            .and_then(|path| capture_source(path).ok())
            .is_some_and(|folder| {
                folder.volume == self.destination.volume
                    && folder.file_index == self.destination.file_index
            });
        self.folder = Some((parent.to_owned(), same));
        same
    }
    /// The new names, and the name of every root's copy in the order they were
    /// added. Runs once every root is added, so that no copy is given a name
    /// that a later one keeps.
    pub(super) fn choose(mut self) -> Result<(CopyNames, Vec<String>), Fault> {
        let mut chosen = CopyNames::new();
        let mut names = Vec::with_capacity(self.roots.len());
        for (index, root) in (0..).zip(&self.roots) {
            if !root.taken {
                names.push(root.leaf.clone());
                continue;
            }
            let mut free = None;
            for number in 1..=TRIES {
                let name = copy_name(&root.leaf, root.folder, self.request.language, number);
                if !self.used.contains(&name.to_lowercase()) && !occupied(self.destination, &name)?
                {
                    free = Some(name);
                    break;
                }
            }
            let name = free.ok_or_else(|| Fault::new(FaultCode::DestinationExists))?;
            self.used.insert(name.to_lowercase());
            chosen.insert(index, name.clone());
            names.push(name);
        }
        Ok((chosen, names))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use NameLanguage::{En, Ko};
    fn file(name: &str, number: u32) -> String {
        copy_name(name, false, Ko, number)
    }
    #[test]
    fn a_copy_is_named_like_explorer_names_it() {
        assert_eq!(file("보고서.txt", 1), "보고서 - 복사본.txt");
        assert_eq!(file("보고서.txt", 2), "보고서 - 복사본 (2).txt");
        assert_eq!(file("README", 1), "README - 복사본");
        assert_eq!(file("a.b.c.docx", 1), "a.b.c - 복사본.docx");
        assert_eq!(
            file("보고서 - 복사본.txt", 1),
            "보고서 - 복사본 - 복사본.txt"
        );
        assert_eq!(copy_name("report.txt", false, En, 1), "report - Copy.txt");
        assert_eq!(
            copy_name("report.txt", false, En, 3),
            "report - Copy (3).txt"
        );
    }
    #[test]
    fn the_extension_is_what_the_rename_field_keeps() {
        assert_eq!(file("archive.tar.gz", 1), "archive - 복사본.tar.gz");
        assert_eq!(file("archive.TAR.GZ", 1), "archive - 복사본.TAR.GZ");
        assert_eq!(file(".tar.gz", 1), ".tar - 복사본.gz");
        assert_eq!(file("한.tar.xz", 1), "한 - 복사본.tar.xz");
        assert_eq!(file(".env", 1), ".env - 복사본");
        assert_eq!(file(".env.local", 1), ".env - 복사본.local");
    }
    #[test]
    fn a_folder_name_has_no_extension() {
        assert_eq!(copy_name("folder.v1", true, Ko, 1), "folder.v1 - 복사본");
        assert_eq!(
            copy_name("folder.v1", true, Ko, 2),
            "folder.v1 - 복사본 (2)"
        );
    }
    #[test]
    fn a_long_name_is_cut_to_what_windows_allows() {
        let long = format!("{}.txt", "가".repeat(251));
        let name = file(&long, 12);
        assert_eq!(name.encode_utf16().count(), 255);
        assert!(name.ends_with("가 - 복사본 (12).txt"), "{name}");
        // A surrogate pair is never split: the name is one unit shorter instead.
        let name = file(&format!("{}.txt", "😀".repeat(125)), 1);
        assert_eq!(name.encode_utf16().count(), 254);
        assert!(name.ends_with("😀 - 복사본.txt"), "{name}");
        // An extension with no room beside the suffix is cut like the rest of the name.
        let name = file(&format!("a.{}", "x".repeat(253)), 1);
        assert_eq!(name.encode_utf16().count(), 255);
        assert!(name.starts_with("a.xx") && name.ends_with("x - 복사본"));
    }
    #[test]
    fn the_request_names_a_scope_and_a_language() {
        let request: NewNames =
            serde_json::from_str(r#"{"scope":"own_folder","language":"ko"}"#).unwrap();
        assert_eq!(request.scope, NewNameScope::OwnFolder);
        assert_eq!(request.language, Ko);
        let request: NewNames = serde_json::from_str(r#"{"scope":"all","language":"en"}"#).unwrap();
        assert_eq!(request.scope, NewNameScope::All);
        assert_eq!(request.language, En);
        assert!(serde_json::from_str::<NewNames>(r#"{"scope":"all"}"#).is_err());
    }
}
