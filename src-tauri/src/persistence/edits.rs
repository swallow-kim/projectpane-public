//! `remote-edits/index.json`: the files on servers that are edited in copies on
//! this PC, and how each was on its server when the app knew it last.
//!
//! What is in them is not in here, and no password. Versions before 2.4 do not
//! look into this folder.
use super::projects::atomic;
use crate::domain::{Fault, FaultCode, operations::validate_leaf_name, remote::RemotePath};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt, fs, io,
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, PoisonError},
};

const SCHEMA_VERSION: u32 = 1;
/// How many can be opened at once.
pub const MAX_EDITS: usize = 100;
/// How many are remembered of which the copy is gone. An editor that still has
/// one open can make it anew.
pub const MAX_ENDED: usize = 50;
static WRITER: Mutex<()> = Mutex::new(());

/// The SHA-256 of some content.
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct Digest(pub [u8; 32]);

impl Digest {
    /// Of something that nobody has read. No content has this.
    pub const NOTHING: Self = Self([0; 32]);
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl From<Digest> for String {
    fn from(digest: Digest) -> Self {
        digest.to_string()
    }
}

impl TryFrom<String> for Digest {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let bad = "invalid_digest";
        let digits = text.as_bytes();
        let mut digest = [0; 32];
        if digits.len() != 64 || digits.iter().any(u8::is_ascii_uppercase) {
            return Err(bad);
        }
        for (byte, digits) in digest.iter_mut().zip(digits.as_chunks::<2>().0) {
            let digits = str::from_utf8(digits).map_err(|_| bad)?;
            *byte = u8::from_str_radix(digits, 16).map_err(|_| bad)?;
        }
        Ok(Self(digest))
    }
}

/// The copy of a file. `modified` counts from 1601 in steps of 100 ns, as
/// Windows does.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CopyStamp {
    pub size: u64,
    pub modified: u64,
}

/// An upload of which nobody knows how it has ended.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pending {
    pub digest: Digest,
    /// It went into the file that was there, this much at once. So there can be
    /// some of these pieces now.
    pub piece: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditRecord {
    /// The folder of the copy has this name.
    pub id: String,
    pub path: RemotePath,
    /// Who logs in where, as the name of the server can come to stand for
    /// another one.
    pub address: String,
    /// What the copy is called. It keeps that when it is uploaded to another
    /// path.
    pub name: String,
    /// Where somebody wants to have it instead. It goes there only if nothing
    /// else is there, and not to `path` any more.
    pub to: Option<RemotePath>,
    /// Of the folder on the server and of where the file leads, without links.
    pub place: Digest,
    pub size: Option<u64>,
    pub mtime: Option<u32>,
    /// Of what was on the server then.
    pub digest: Digest,
    /// That was only some of a copy, as an upload has broken in the middle.
    pub is_broken: bool,
    /// The copy when it was last the same as what was on the server.
    pub copy: CopyStamp,
    /// What somebody has thrown away when a program did not let go of it.
    pub unwanted: Option<Digest>,
    pub uploaded_at_ms: Option<i64>,
    pub pending: Option<Pending>,
    /// For a copy that was removed.
    pub ended_at_ms: Option<i64>,
}

impl EditRecord {
    /// Whether something whole is on the server, and it is known what.
    pub fn is_settled(&self) -> bool {
        self.pending.is_none() && !self.is_broken
    }

    pub fn settle(&mut self) {
        (self.pending, self.is_broken) = (None, false);
    }

    /// Nobody asks any more what has become of an upload. So nobody knows what is
    /// on the server.
    pub fn give_up(&mut self) {
        if !self.is_settled() {
            self.digest = Digest::NOTHING;
            self.settle();
        }
    }

    /// Whether this content is not needed here: it is on the server, and whole,
    /// or somebody has thrown it away.
    pub fn may_lose(&self, content: &Digest) -> bool {
        let is_there = self.is_settled() && self.digest == *content;
        is_there || self.unwanted.as_ref() == Some(content)
    }
}

/// What earlier runs have written down.
#[derive(Debug)]
pub struct Loaded {
    pub edits: Vec<EditRecord>,
    /// The newest list is damaged or gone, and this is the one before it. Nobody
    /// knows what has happened since then.
    pub is_old: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    schema_version: u32,
    edits: Vec<EditRecord>,
}

pub struct EditStore {
    folder: PathBuf,
}

impl EditStore {
    /// `root` is the app's data folder. Nothing is made there before the first
    /// `save`.
    pub fn open(root: &Path) -> Self {
        Self {
            folder: root.join("remote-edits"),
        }
    }

    /// Whether a file was ever edited here. Then there can be something to load.
    pub fn is_used(&self) -> bool {
        self.folder.exists()
    }

    /// Where the copies are.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// A file that is damaged goes out of the way, and the one before it counts.
    /// The copies stay in any case.
    pub fn load(&self) -> Result<Loaded, Fault> {
        let [list, before] = self.paths();
        for (path, is_old) in [(list, false), (before, true)] {
            if let Some(edits) = self.read_or_set_aside(&path)? {
                return Ok(Loaded { edits, is_old });
            }
        }
        let (edits, is_old) = (Vec::new(), false);
        Ok(Loaded { edits, is_old })
    }

    fn read_or_set_aside(&self, path: &Path) -> Result<Option<Vec<EditRecord>>, Fault> {
        match read(path) {
            Err(fault) if fault.code == FaultCode::InvalidState => {
                self.set_aside(path)?;
                Ok(None)
            }
            read => read,
        }
    }

    fn set_aside(&self, path: &Path) -> Result<(), Fault> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut names = (1..).map(|number| self.folder.join(format!("{name}.damaged-{number}")));
        let free = names.find(|path| matches!(path.try_exists(), Ok(false)));
        fs::rename(path, free.ok_or_else(|| Fault::new(FaultCode::IoError))?)?;
        Ok(())
    }

    /// Writes all of them. The oldest that have ended are left out when they are
    /// too many, but none of which the copy is still there.
    pub fn save(&self, edits: &[EditRecord]) -> Result<(), Fault> {
        let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
        let has_ended = |edit: &&EditRecord| edit.ended_at_ms.is_some();
        let mut ended: Vec<_> = edits.iter().filter(has_ended).collect();
        let mut left_out = ended.len().saturating_sub(MAX_ENDED);
        ended.sort_by_key(|edit| edit.ended_at_ms);
        ended.retain(|edit| !self.has_copy(edit));
        left_out = left_out.min(ended.len());
        let bytes = loop {
            let stays =
                |edit: &&EditRecord| !ended[..left_out].iter().any(|out| ptr::eq(*out, *edit));
            let document = Document {
                schema_version: SCHEMA_VERSION,
                edits: edits.iter().filter(stays).cloned().collect(),
            };
            check(&document)?;
            let bytes = serde_json::to_vec(&document);
            let bytes = bytes.map_err(|_| Fault::new(FaultCode::InvalidRequest))?;
            if bytes.len() <= atomic::MAX_BYTES {
                break bytes;
            }
            if left_out == ended.len() {
                return Err(Fault::new(FaultCode::PayloadLimit));
            }
            left_out += 1;
        };
        atomic::check(&self.folder)?;
        fs::create_dir_all(&self.folder)?;
        let write = || {
            atomic::write_json(&self.path(), &bytes, |bytes| {
                let damaged = |_| io::Error::new(io::ErrorKind::InvalidData, "invalid_document");
                parse(bytes).map(drop).map_err(damaged)
            })
        };
        match write() {
            // One of the two that are there is damaged. Without this nothing
            // would be written any more.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                for path in self.paths() {
                    self.read_or_set_aside(&path)?;
                }
                Ok(write()?)
            }
            written => Ok(written?),
        }
    }

    /// Also when nobody can tell.
    fn has_copy(&self, edit: &EditRecord) -> bool {
        let copy = self.folder.join(&edit.id).join(&edit.name);
        !matches!(copy.try_exists(), Ok(false))
    }

    fn path(&self) -> PathBuf {
        self.folder.join("index.json")
    }

    /// The list, and the one before it.
    fn paths(&self) -> [PathBuf; 2] {
        let path = self.path();
        let before = path.with_extension("json.bak");
        [path, before]
    }
}

fn read(path: &Path) -> Result<Option<Vec<EditRecord>>, Fault> {
    let bytes = atomic::read(path).map_err(|error| match error.kind() {
        io::ErrorKind::InvalidData => Fault::new(FaultCode::InvalidState),
        _ => error.into(),
    })?;
    bytes.map(|bytes| parse(&bytes)).transpose()
}

fn parse(bytes: &[u8]) -> Result<Vec<EditRecord>, Fault> {
    /// As much as a newer version is sure to have as well.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Version {
        schema_version: u32,
    }
    let damaged = || Fault::new(FaultCode::InvalidState);
    let version: Version = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if version.schema_version > SCHEMA_VERSION {
        return Err(Fault::new(FaultCode::NewerData));
    }
    let document: Document = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if document.schema_version != SCHEMA_VERSION {
        return Err(damaged());
    }
    check(&document).map_err(|_| damaged())?;
    Ok(document.edits)
}

/// The id and the name lead to files that are read and removed.
fn check(document: &Document) -> Result<(), Fault> {
    let mut ids = HashSet::new();
    for edit in &document.edits {
        let paths = [Some(&edit.path), edit.to.as_ref()];
        let has_name = |path: &RemotePath| path.name().is_some();
        if !is_id(&edit.id) || !ids.insert(&edit.id) || !paths.into_iter().flatten().all(has_name) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        validate_leaf_name(&edit.name)?;
    }
    Ok(())
}

/// Whether a folder with this name can be the one of a copy.
pub fn is_id(name: &str) -> bool {
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-');
    name.len() == 36 && name.bytes().all(is_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: u8) -> Digest {
        Digest([byte; 32])
    }

    fn edit(number: usize) -> EditRecord {
        EditRecord {
            id: format!("00000000-0000-4000-8000-{number:012x}"),
            path: RemotePath::parse("sftp://test-server/srv/한글.conf")
                .unwrap()
                .unwrap(),
            address: "tester@127.0.0.1:22".into(),
            name: "한글.conf".into(),
            to: None,
            place: digest(1),
            size: Some(3),
            mtime: Some(1_600_000_000),
            digest: digest(0xab),
            is_broken: false,
            copy: CopyStamp {
                size: 3,
                modified: 132_444_736_000_000_000,
            },
            unwanted: None,
            uploaded_at_ms: None,
            pending: None,
            ended_at_ms: None,
        }
    }

    fn ended(number: usize, at: i64) -> EditRecord {
        EditRecord {
            ended_at_ms: Some(at),
            ..edit(number)
        }
    }

    fn code<T: std::fmt::Debug>(result: Result<T, Fault>) -> FaultCode {
        result.unwrap_err().code
    }

    /// The newest list.
    fn load(store: &EditStore) -> Vec<EditRecord> {
        let Loaded { edits, is_old } = store.load().unwrap();
        assert!(!is_old);
        edits
    }

    /// Also the version before an upload can be gone there as long as nobody knows
    /// how that has ended.
    #[test]
    fn a_copy_is_needed_until_it_is_known_to_be_whole_on_the_server() {
        let (before, sent, unwanted) = (digest(0xab), digest(7), digest(8));
        let mut edit = edit(1);
        let lost = |edit: &EditRecord| [before, sent, unwanted].map(|it| edit.may_lose(&it));
        assert_eq!(lost(&edit), [true, false, false]);
        for piece in [None, Some(32 << 10)] {
            edit.pending = Some(Pending {
                digest: sent,
                piece,
            });
            assert_eq!(lost(&edit), [false; 3]);
        }
        // What is there is some of a copy.
        (edit.pending, edit.is_broken) = (None, true);
        assert_eq!(lost(&edit), [false; 3]);
        edit.unwanted = Some(unwanted);
        assert_eq!(lost(&edit), [false, false, true]);

        let mut whole = edit.clone();
        whole.settle();
        assert_eq!(lost(&whole), [true, false, true]);
        edit.give_up();
        assert_eq!(lost(&edit), [false, false, true]);
    }

    #[test]
    fn looking_for_edits_makes_no_folder() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(load(&EditStore::open(root.path())), []);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn edits_are_there_after_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let mut edits = vec![edit(1), edit(2), ended(3, 5)];
        edits[1].pending = Some(Pending {
            digest: digest(7),
            piece: Some(32 << 10),
        });
        edits[1].uploaded_at_ms = Some(9);
        edits[1].to = Some(edits[0].path.clone());
        (edits[2].size, edits[2].mtime) = (None, None);
        edits[2].is_broken = true;
        edits[2].unwanted = Some(digest(8));
        store.save(&edits).unwrap();
        assert_eq!(load(&EditStore::open(root.path())), edits);
        store.save(&edits[1..]).unwrap();
        assert_eq!(load(&store), edits[1..]);
    }

    #[test]
    fn what_has_ended_long_ago_is_forgotten() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let number = MAX_ENDED + 10;
        let mut edits = vec![edit(0)];
        edits.extend((1..=number).map(|number| ended(number, number as i64)));
        store.save(&edits).unwrap();
        let kept = load(&store);
        assert_eq!(kept.len(), 1 + MAX_ENDED);
        assert_eq!(kept[..2], [edit(0), ended(11, 11)]);

        // Also when the paths are so long that not all of them fit.
        for edit in &mut edits {
            let long = format!("sftp://test-server/{}", "x/".repeat(1_500) + "y");
            edit.path = RemotePath::parse(&long).unwrap().unwrap();
            edit.address = "a".repeat(4_000);
        }
        store.save(&edits).unwrap();
        let kept = load(&store);
        assert!((10..50).contains(&kept.len()), "{}", kept.len());
        assert_eq!(kept.first(), edits.first());
        assert_eq!(kept.last(), edits.last());
    }

    /// Nobody could say any more whose it is.
    #[test]
    fn what_has_ended_is_remembered_as_long_as_its_copy_is_there() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let edits: Vec<_> = (0..MAX_ENDED + 10)
            .map(|number| ended(number, number as i64))
            .collect();
        for EditRecord { id, name, .. } in &edits[..3] {
            fs::create_dir_all(store.folder().join(id)).unwrap();
            fs::write(store.folder().join(id).join(name), "x").unwrap();
        }
        store.save(&edits).unwrap();
        let kept = load(&store);
        assert_eq!(kept[..3], edits[..3]);
        assert_eq!(kept[3..], edits[edits.len() - (MAX_ENDED - 3)..]);
    }

    /// As after a crash, when the next start ends all that were uploaded.
    #[test]
    fn many_that_have_ended_at_the_same_moment_do_not_stop_a_save() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let edits: Vec<_> = (0..MAX_EDITS).map(|number| ended(number, 7)).collect();
        store.save(&edits).unwrap();
        assert_eq!(load(&store), edits[MAX_EDITS - MAX_ENDED..]);
    }

    #[test]
    fn the_last_one_that_has_ended_makes_room_for_those_that_are_edited() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let long = |number| EditRecord {
            address: "a".repeat(4_000),
            ..edit(number)
        };
        let mut edits = vec![long(0)];
        while store.save(&edits).is_ok() {
            edits.push(long(edits.len()));
        }
        assert_eq!(code(store.save(&edits)), FaultCode::PayloadLimit);

        edits.last_mut().unwrap().ended_at_ms = Some(7);
        store.save(&edits).unwrap();
        assert_eq!(load(&store), edits[..edits.len() - 1]);
    }

    #[test]
    fn nobody_who_has_never_edited_anything_has_a_list() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        assert!(!store.is_used());
        store.save(&[]).unwrap();
        assert!(store.is_used());
        // The one before it counts.
        fs::remove_file(store.path()).unwrap();
        assert!(store.is_used());
    }

    /// Those that have ended can come back. Without a list none of all these
    /// could be uploaded any more.
    #[test]
    fn more_than_can_be_opened_are_saved() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        let edits: Vec<_> = (0..MAX_EDITS + MAX_ENDED).map(edit).collect();
        store.save(&edits).unwrap();
        assert_eq!(load(&store), edits);
    }

    #[test]
    fn a_damaged_file_goes_out_of_the_way() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        store.save(&[edit(1)]).unwrap();
        let good = fs::read_to_string(store.path()).unwrap();
        for (number, damaged) in [
            "{".to_owned(),
            good.replace(&edit(1).id, &"../".repeat(12)),
            good.replace(r#""name":"한글.conf""#, r#""name":"../a.txt""#),
            good.replace(r#""name":"한글.conf""#, r#""name":"a:b""#),
            good.replace(&digest(1).to_string(), "01"),
            good.replace("\"copy\"", "\"kopie\""),
        ]
        .into_iter()
        .enumerate()
        {
            store.save(&[edit(1)]).unwrap();
            store.save(&[edit(1), edit(2)]).unwrap();
            assert_ne!(damaged, good);
            fs::write(store.path(), &damaged).unwrap();
            // Those of the save before. It has to be known that they are, as they
            // can have been uploaded or saved since then.
            let loaded = store.load().unwrap();
            assert_eq!(loaded.edits, [edit(1)], "{damaged}");
            assert!(loaded.is_old);
            let aside = store
                .folder()
                .join(format!("index.json.damaged-{}", number + 1));
            assert_eq!(fs::read_to_string(aside).unwrap(), damaged);
        }

        store.save(&[edit(3)]).unwrap();
        for name in ["index.json", "index.json.bak"] {
            fs::write(store.folder().join(name), "x").unwrap();
        }
        assert_eq!(store.load().unwrap().edits, []);
        store.save(&[edit(4)]).unwrap();
        assert_eq!(load(&store), [edit(4)]);
    }

    /// Something can have removed only that.
    #[test]
    fn a_list_that_is_gone_is_told_from_the_one_before_it() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        store.save(&[edit(1)]).unwrap();
        store.save(&[edit(2)]).unwrap();
        fs::remove_file(store.path()).unwrap();
        for _ in 0..2 {
            // Also at another start, when the app has crashed in between.
            let loaded = store.load().unwrap();
            assert_eq!((loaded.edits, loaded.is_old), (vec![edit(1)], true));
        }
        store.save(&[edit(1)]).unwrap();
        assert_eq!(load(&store), [edit(1)]);
    }

    /// Nothing could be uploaded any more otherwise.
    #[test]
    fn a_damaged_file_does_not_stop_a_save() {
        for name in ["index.json", "index.json.bak"] {
            let root = tempfile::tempdir().unwrap();
            let store = EditStore::open(root.path());
            store.save(&[edit(1)]).unwrap();
            store.save(&[edit(2)]).unwrap();
            fs::write(store.folder().join(name), "x").unwrap();
            store.save(&[edit(3)]).unwrap();
            assert_eq!(load(&store), [edit(3)], "{name}");
            let aside = store.folder().join(format!("{name}.damaged-1"));
            assert_eq!(fs::read(aside).unwrap(), b"x");
        }
    }

    #[test]
    fn the_file_of_a_newer_version_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let store = EditStore::open(root.path());
        store.save(&[edit(1)]).unwrap();
        let newer = r#"{"schemaVersion":2,"edits":{}}"#;
        fs::write(store.path(), newer).unwrap();
        assert_eq!(code(store.load()), FaultCode::NewerData);
        store.save(&[edit(2)]).unwrap_err();
        assert_eq!(fs::read_to_string(store.path()).unwrap(), newer);
    }
}
