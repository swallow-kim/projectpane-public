//! `servers.json`: the servers added in the app, favorite folders on servers
//! and which stored password belongs to which server.
//!
//! No password is ever in here. Those are in Windows Credential Manager, and
//! this file only holds the name of the entry. Versions before 2.4 do not look
//! into this folder, so going back to one of them changes nothing in it.
use super::projects::atomic;
use crate::domain::{
    Fault, FaultCode,
    remote::{RemoteFavorite, SavedLogin, SavedServer},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

const SCHEMA_VERSION: u32 = 1;
const MAX_SERVERS: usize = 128;
const MAX_FAVORITES: usize = 128;
/// Servers of the ssh config count here too.
const MAX_LOGINS: usize = 1024;
/// One server can need the passphrases of several keys, but not of many.
const MAX_CREDENTIALS: usize = 16;
const MAX_LABEL_CHARS: usize = 128;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServersDocument {
    pub schema_version: u32,
    pub revision: u64,
    pub servers: Vec<SavedServer>,
    pub favorites: Vec<RemoteFavorite>,
    pub logins: Vec<SavedLogin>,
}

/// The whole new content; what is not in it is gone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServersChange {
    pub servers: Vec<SavedServer>,
    pub favorites: Vec<RemoteFavorite>,
    pub logins: Vec<SavedLogin>,
}

pub struct ServerStore {
    directory: PathBuf,
}

impl ServerStore {
    /// `root` is the app's data folder. Nothing is made there before the first
    /// `save`, so somebody without servers gets no new folder.
    pub fn open(root: &Path) -> Self {
        Self {
            directory: root.join("servers-v1"),
        }
    }

    pub fn load(&self) -> Result<ServersDocument, Fault> {
        let path = self.path();
        if let Some(bytes) = read(&path)? {
            return parse(&bytes);
        }
        // A lost file with a copy beside it is damage, not an empty list.
        if read(&path.with_extension("json.bak"))?.is_some() {
            return Err(Fault::new(FaultCode::InvalidState));
        }
        Ok(ServersDocument {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            servers: Vec::new(),
            favorites: Vec::new(),
            logins: Vec::new(),
        })
    }

    /// Writes only over the content that `expected_revision` stands for, and
    /// never over a file that cannot be read.
    pub fn save(
        &self,
        expected_revision: u64,
        change: ServersChange,
    ) -> Result<ServersDocument, Fault> {
        let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
        atomic::check(&self.directory)?;
        fs::create_dir_all(&self.directory)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("servers.lock"))?;
        lock.try_lock().map_err(|_| Fault::new(FaultCode::Busy))?;

        let current = self.load()?;
        if current.revision != expected_revision || current.revision >= MAX_REVISION {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        let document = ServersDocument {
            schema_version: SCHEMA_VERSION,
            revision: current.revision + 1,
            servers: change.servers,
            favorites: change.favorites,
            logins: change.logins,
        };
        check(&document)?;
        let bytes =
            serde_json::to_vec(&document).map_err(|_| Fault::new(FaultCode::InvalidRequest))?;
        if bytes.len() > atomic::MAX_BYTES {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        atomic::write_json(&self.path(), &bytes, |bytes| {
            parse(bytes)
                .map(drop)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid_document"))
        })?;
        Ok(document)
    }

    fn path(&self) -> PathBuf {
        self.directory.join("servers.json")
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, Fault> {
    atomic::read(path).map_err(|error| match error.kind() {
        io::ErrorKind::InvalidData => Fault::new(FaultCode::InvalidState),
        _ => error.into(),
    })
}

fn parse(bytes: &[u8]) -> Result<ServersDocument, Fault> {
    /// As much as a newer version is sure to have as well.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Version {
        schema_version: u32,
    }
    let damaged = || Fault::new(FaultCode::InvalidState);
    let version: Version = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if version.schema_version > SCHEMA_VERSION {
        // Nobody should repair it by hand.
        return Err(Fault::new(FaultCode::NewerData));
    }
    let document: ServersDocument = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if document.schema_version != SCHEMA_VERSION || document.revision > MAX_REVISION {
        return Err(damaged());
    }
    check(&document).map_err(|_| damaged())?;
    Ok(document)
}

fn check(document: &ServersDocument) -> Result<(), Fault> {
    let bad = || Fault::new(FaultCode::InvalidRequest);
    if document.servers.len() > MAX_SERVERS
        || document.favorites.len() > MAX_FAVORITES
        || document.logins.len() > MAX_LOGINS
    {
        return Err(Fault::new(FaultCode::PayloadLimit));
    }
    let mut names = HashSet::new();
    for server in &document.servers {
        server.validate()?;
        // `Web` and `web` would look like one server.
        if !names.insert(server.name.as_str().to_ascii_lowercase()) {
            return Err(bad());
        }
    }
    let mut paths = HashSet::new();
    for favorite in &document.favorites {
        let label = favorite.name.trim();
        if label.is_empty()
            || favorite.name.chars().count() > MAX_LABEL_CHARS
            || favorite.name.contains(char::is_control)
            || !paths.insert(&favorite.path)
        {
            return Err(bad());
        }
    }
    let mut logins = HashSet::new();
    for login in &document.logins {
        if login.credentials.len() > MAX_CREDENTIALS || !logins.insert(&login.server) {
            return Err(bad());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::{CredentialKey, RemotePath, ServerAuth, ServerName};

    fn name(text: &str) -> ServerName {
        ServerName::parse(text).unwrap()
    }

    fn server(text: &str) -> SavedServer {
        SavedServer {
            name: name(text),
            host: "127.0.0.1".into(),
            port: 22,
            user: "deploy".into(),
            start_path: String::new(),
            auth: ServerAuth::Password,
        }
    }

    fn with(servers: &[&str]) -> ServersChange {
        ServersChange {
            servers: servers.iter().map(|name| server(name)).collect(),
            ..ServersChange::default()
        }
    }

    fn favorite(label: &str, path: &str) -> RemoteFavorite {
        RemoteFavorite {
            name: label.into(),
            path: RemotePath::parse(path).unwrap().unwrap(),
        }
    }

    fn code<T: std::fmt::Debug>(result: Result<T, Fault>) -> FaultCode {
        result.unwrap_err().code
    }

    #[test]
    fn looking_at_an_empty_list_makes_no_folder() {
        let root = tempfile::tempdir().unwrap();
        let document = ServerStore::open(root.path()).load().unwrap();
        assert_eq!((document.revision, document.servers.len()), (0, 0));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn what_was_saved_is_there_after_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let change = ServersChange {
            servers: vec![server("test-server"), server("db")],
            favorites: vec![favorite("웹 폴더", "sftp://test-server/var/www")],
            logins: vec![SavedLogin {
                server: name("db"),
                credentials: vec![CredentialKey::Server(name("db"))],
                needs_person: true,
                refused: true,
            }],
        };
        let store = ServerStore::open(root.path());
        let saved = store.save(0, change.clone()).unwrap();
        assert_eq!(saved.revision, 1);
        let again = ServerStore::open(root.path()).load().unwrap();
        assert_eq!(again, saved);
        assert_eq!(again.servers, change.servers);
        assert_eq!(again.favorites, change.favorites);
        assert_eq!(again.logins, change.logins);
        // The next save replaces everything.
        assert_eq!(store.save(1, with(&["db"])).unwrap().revision, 2);
        let last = store.load().unwrap();
        assert_eq!(
            (last.servers.len(), last.favorites.len(), last.logins.len()),
            (1, 0, 0)
        );
    }

    #[test]
    fn a_change_made_from_an_old_list_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        store.save(0, with(&["a"])).unwrap();
        for old in [0, 2] {
            assert_eq!(code(store.save(old, with(&["b"]))), FaultCode::StaleRequest);
        }
        assert_eq!(store.load().unwrap().servers, [server("a")]);
    }

    #[test]
    fn two_servers_cannot_share_a_name() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        for names in [["web", "web"], ["web", "WEB"]] {
            assert_eq!(code(store.save(0, with(&names))), FaultCode::InvalidRequest);
        }
        assert_eq!(store.load().unwrap().revision, 0);
    }

    #[test]
    fn a_damaged_file_is_reported_and_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        store.save(0, with(&["a"])).unwrap();
        let good = fs::read_to_string(store.path()).unwrap();
        for damaged in [
            "{".to_owned(),
            String::new(),
            good.replace("\"schemaVersion\":1", "\"schemaVersion\":0"),
            good.replace("\"port\":22", "\"port\":22,\"password\":\"x\""),
            good.replace("127.0.0.1", "-oProxyCommand=x"),
            good.replace(
                "\"logins\":[]",
                r#""logins":[{"server":"a","credentials":["git:x"],"needsPerson":false,"refused":false}]"#,
            ),
            "x".repeat(atomic::MAX_BYTES + 1),
        ] {
            assert_ne!(damaged, good);
            fs::write(store.path(), &damaged).unwrap();
            assert_eq!(code(store.load()), FaultCode::InvalidState);
            assert_eq!(code(store.save(1, with(&["b"]))), FaultCode::InvalidState);
            assert_eq!(fs::read_to_string(store.path()).unwrap(), damaged);
        }
    }

    #[test]
    fn a_list_of_a_newer_version_is_not_called_damaged() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        store.save(0, with(&["a"])).unwrap();
        let newer = r#"{"schemaVersion":2,"revision":"r-1","groups":[],"servers":[{"id":1}]}"#;
        fs::write(store.path(), newer).unwrap();
        assert_eq!(code(store.load()), FaultCode::NewerData);
        assert_eq!(code(store.save(1, with(&["b"]))), FaultCode::NewerData);
        assert_eq!(fs::read_to_string(store.path()).unwrap(), newer);
    }

    #[test]
    fn a_lost_file_with_a_copy_is_not_an_empty_list() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        store.save(0, with(&["a"])).unwrap();
        store.save(1, with(&["a", "b"])).unwrap();
        fs::remove_file(store.path()).unwrap();
        assert_eq!(code(store.load()), FaultCode::InvalidState);
        assert_eq!(code(store.save(0, with(&["c"]))), FaultCode::InvalidState);
        assert!(!store.path().exists());
    }

    #[test]
    fn unsafe_or_endless_content_is_refused_before_it_is_written() {
        let root = tempfile::tempdir().unwrap();
        let store = ServerStore::open(root.path());
        let many: Vec<String> = (0..=MAX_SERVERS).map(|n| format!("s{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(code(store.save(0, with(&many))), FaultCode::PayloadLimit);
        assert!(store.save(0, with(&many[1..])).is_ok());

        let mut option = with(&["a"]);
        option.servers[0].host = "-oProxyCommand=x".into();
        assert_eq!(code(store.save(1, option)), FaultCode::InvalidRequest);

        let mut long = with(&["a", "b"]);
        for server in &mut long.servers {
            server.auth = ServerAuth::KeyFile {
                path: format!("C:\\{}", "한".repeat(10_000)),
            };
        }
        assert!(store.save(1, long.clone()).is_ok());
        long.servers = (0..9)
            .map(|n| SavedServer {
                name: name(&format!("s{n}")),
                ..long.servers[0].clone()
            })
            .collect();
        assert_eq!(code(store.save(2, long)), FaultCode::PayloadLimit);

        for favorites in [
            vec![favorite(" ", "sftp://a/")],
            vec![favorite("a\nb", "sftp://a/")],
            vec![favorite(&"a".repeat(129), "sftp://a/")],
            vec![favorite("a", "sftp://a/x"), favorite("b", "sftp://a/x/")],
        ] {
            let change = ServersChange {
                favorites,
                ..ServersChange::default()
            };
            assert_eq!(code(store.save(2, change)), FaultCode::InvalidRequest);
        }
        let login = SavedLogin {
            server: name("a"),
            credentials: Vec::new(),
            needs_person: false,
            refused: false,
        };
        let twice = ServersChange {
            logins: vec![login.clone(), login],
            ..ServersChange::default()
        };
        assert_eq!(code(store.save(2, twice)), FaultCode::InvalidRequest);
        assert_eq!(store.load().unwrap().revision, 2);
    }
}
