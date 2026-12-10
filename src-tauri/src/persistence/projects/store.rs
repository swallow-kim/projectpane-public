use super::atomic;
use crate::persistence::resolve_data_root;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::Mutex,
};

static WRITER: Mutex<()> = Mutex::new(());

pub struct ProjectStore {
    directory: PathBuf,
}

pub struct Transaction<'a> {
    directory: &'a Path,
    _lock: File,
}

impl ProjectStore {
    pub fn new(default: &Path, override_path: Option<&OsStr>) -> io::Result<Self> {
        let foundation = resolve_data_root(default, override_path)
            .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "unsafe_data_root"))?;
        let directory = foundation.join("projects-v1");
        atomic::check(&directory)?;
        fs::create_dir_all(&directory)?;
        atomic::check(&directory)?;
        Ok(Self { directory })
    }

    /// A nonblocking process lock plus an OS file lock bounds the request queue.
    pub fn transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let _writer = WRITER
            .try_lock()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "writer_busy"))?;
        let path = self.directory.join("catalog.lock");
        atomic::check(&path)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock.try_lock()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "writer_busy"))?;
        operation(&Transaction {
            directory: &self.directory,
            _lock: lock,
        })
    }
}

impl Transaction<'_> {
    pub fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        atomic::read(&self.path(name)?)
    }

    pub fn read_backup(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        atomic::read(&self.path(name)?.with_extension("json.bak"))
    }

    /// Writes a document. The first write over a project or session document
    /// that is still version 1 first keeps the original bytes next to it as
    /// `<id>.project.v1.json` or `<id>.session.v1.json`; that copy is never
    /// overwritten, and the write does not happen unless the copy is durable.
    pub fn write(
        &self,
        name: &str,
        bytes: &[u8],
        validate: impl Fn(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let path = self.path(name)?;
        if let Some(copy) = version_one_copy_name(name)
            && let Some(original) = atomic::read(&path)?
            && schema_version(&original) == Some(1)
        {
            atomic::write_once(&self.directory.join(copy), &original)?;
        }
        atomic::write_json(&path, bytes, validate)
    }

    fn path(&self, name: &str) -> io::Result<PathBuf> {
        let valid = matches!(
            name,
            "manifest.json" | "settings.json" | "favorites.json" | "root-edit.json"
        ) || [".project.json", ".session.json"].iter().any(|suffix| {
            name.strip_suffix(suffix).is_some_and(|id| {
                id.len() == 36
                    && id.bytes().enumerate().all(|(i, byte)| {
                        if [8, 13, 18, 23].contains(&i) {
                            byte == b'-'
                        } else {
                            byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
                        }
                    })
            })
        });
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid_document_name",
            ));
        }
        Ok(self.directory.join(name))
    }
}

/// The one-time copy kept before a version 1 project or session document is
/// first rewritten: `x.project.json` keeps `x.project.v1.json`. Settings,
/// favorites, the manifest and the root-edit journal stay version 1 and keep none.
/// Nothing reads these copies: documents are only ever opened by their exact names.
fn version_one_copy_name(name: &str) -> Option<String> {
    [".project.json", ".session.json"]
        .iter()
        .find_map(|suffix| {
            name.strip_suffix(suffix)
                .map(|id| format!("{id}.{}.v1.json", &suffix[1..suffix.len() - 5]))
        })
}

fn schema_version(bytes: &[u8]) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Version {
        #[serde(rename = "schemaVersion")]
        schema_version: u64,
    }
    serde_json::from_slice::<Version>(bytes)
        .ok()
        .map(|value| value.schema_version)
}

#[cfg(test)]
mod version_one_copy_tests {
    use super::*;

    #[test]
    fn only_project_and_session_documents_keep_a_copy() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(
            version_one_copy_name(&format!("{id}.project.json")),
            Some(format!("{id}.project.v1.json"))
        );
        assert_eq!(
            version_one_copy_name(&format!("{id}.session.json")),
            Some(format!("{id}.session.v1.json"))
        );
        for name in [
            "manifest.json",
            "settings.json",
            "favorites.json",
            "root-edit.json",
        ] {
            assert_eq!(version_one_copy_name(name), None);
        }
        assert_eq!(schema_version(br#"{"schemaVersion":1,"x":2}"#), Some(1));
        assert_eq!(schema_version(br#"{"schemaVersion":2}"#), Some(2));
        assert_eq!(schema_version(b"{ damaged"), None);
    }
}
