//! Servers, paths on them and their permissions. Nothing here connects.
//!
//! A path on a server is written `sftp://<server>/<absolute path>`. `<server>`
//! is the name in the list of servers, and the path is taken as it is, without
//! % codes. `src/shared/remote-path.ts` follows the same rules and test table.
use super::{AbsolutePath, Fault, FaultCode};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Write};

const PREFIX: &str = "sftp://";
/// Many write the whole address behind `Host` in the ssh config.
const MAX_NAME_BYTES: usize = 255;
/// As for a path on this PC, and with the name of the server: no request takes
/// more.
const MAX_ADDRESS_BYTES: usize = 32_768;
const MAX_HOST_BYTES: usize = 255;

fn invalid_path() -> Fault {
    Fault::new(FaultCode::InvalidPath)
}

/// A `Host` of the ssh config or the name of a server added in the app. It
/// never starts with `-`, so ssh.exe cannot take it for an option.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(try_from = "String", into = "String")]
pub struct ServerName(String);

impl ServerName {
    pub fn parse(text: &str) -> Result<Self, Fault> {
        let good = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
        if text.is_empty()
            || text.len() > MAX_NAME_BYTES
            || text.starts_with('-')
            || !text.bytes().all(good)
        {
            return Err(invalid_path());
        }
        Ok(Self(text.to_owned()))
    }

    /// Whether the address of a path with so many bytes is too long.
    fn is_too_long(&self, path: usize) -> bool {
        PREFIX.len() + self.0.len() + path > MAX_ADDRESS_BYTES
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ServerName {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).map_err(|fault| fault.code.as_str())
    }
}

impl From<ServerName> for String {
    fn from(name: ServerName) -> Self {
        name.0
    }
}

impl fmt::Display for ServerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An absolute path on a server without `.`, `..` or empty parts.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub struct RemotePath {
    server: ServerName,
    path: String,
}

impl RemotePath {
    /// `None` when the text does not name a place on a server at all.
    pub fn parse(text: &str) -> Option<Result<Self, Fault>> {
        let rest = text.strip_prefix(PREFIX)?;
        let (server, path) = rest
            .find('/')
            .map_or((rest, "/"), |slash| rest.split_at(slash));
        Some(ServerName::parse(server).and_then(|server| Self::new(server, path)))
    }

    /// `..` goes up in the text, without asking the server about links. A
    /// backslash is a letter like any other: Linux has names with it.
    pub fn new(server: ServerName, path: &str) -> Result<Self, Fault> {
        Self::between(server, path, &['/'])
    }

    /// The same for what a person has typed. After a drive a backslash stands
    /// between two folders too, as Windows writes it.
    pub fn typed(server: ServerName, path: &str) -> Result<Self, Fault> {
        let is_windows = match path.as_bytes() {
            [b'/', letter, b':', b'\\', ..] => letter.is_ascii_alphabetic(),
            path => drive(path).is_some(),
        };
        let is_between: &[char] = if is_windows { &['/', '\\'] } else { &['/'] };
        Self::between(server, path, is_between)
    }

    fn between(server: ServerName, path: &str, is_between: &[char]) -> Result<Self, Fault> {
        if !path.starts_with('/') || server.is_too_long(path.len()) || path.contains('\0') {
            return Err(invalid_path());
        }
        let mut parts = Vec::new();
        for part in path.split(is_between) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                name => parts.push(name),
            }
        }
        let path = format!("/{}", parts.join("/"));
        Ok(Self { server, path })
    }

    pub fn server(&self) -> &ServerName {
        &self.server
    }

    /// The path for the server itself, `/` at the top.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether it is on a server with Windows.
    pub fn has_drive(&self) -> bool {
        drive(self.path.as_bytes()).is_some()
    }

    /// The last part, or `None` at the top.
    pub fn name(&self) -> Option<&str> {
        self.path.rsplit('/').next().filter(|name| !name.is_empty())
    }

    /// The place of `name` directly inside this folder.
    pub fn join(&self, name: &str) -> Result<Self, Fault> {
        let top = if self.path == "/" { "" } else { &self.path };
        if matches!(name, "" | "." | "..")
            || name.contains(['/', '\0'])
            || self.server.is_too_long(top.len() + 1 + name.len())
        {
            return Err(invalid_path());
        }
        Ok(Self {
            server: self.server.clone(),
            path: format!("{top}/{name}"),
        })
    }

    /// The folder above, or `None` at the top.
    pub fn parent(&self) -> Option<Self> {
        self.name()?;
        let above = &self.path[..self.path.rfind('/')?];
        Some(Self {
            server: self.server.clone(),
            path: if above.is_empty() { "/" } else { above }.to_owned(),
        })
    }
}

/// The first part of a path on a server when it is a drive, as OpenSSH for
/// Windows writes it: `/C:` of `/C:/Users`.
pub fn drive(path: &[u8]) -> Option<&[u8]> {
    match path {
        [b'/', letter, b':'] | [b'/', letter, b':', b'/', ..] if letter.is_ascii_alphabetic() => {
            Some(&path[..3])
        }
        _ => None,
    }
}

impl TryFrom<String> for RemotePath {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
            .unwrap_or_else(|| Err(invalid_path()))
            .map_err(|fault| fault.code.as_str())
    }
}

impl From<RemotePath> for String {
    fn from(path: RemotePath) -> Self {
        path.to_string()
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PREFIX}{}{}", self.server, self.path)
    }
}

/// The nine permission letters of `ls -l`, without the letter for the type.
pub fn mode_text(mode: u32) -> String {
    let mut text = String::with_capacity(9);
    // Who, the bit that changes their `x`, and the letter it is shown with.
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = mode >> shift;
        text.push(if bits & 4 != 0 { 'r' } else { '-' });
        text.push(if bits & 2 != 0 { 'w' } else { '-' });
        text.push(match (bits & 1 != 0, mode & special != 0) {
            (true, false) => 'x',
            (false, false) => '-',
            (true, true) => letter,
            (false, true) => letter.to_ascii_uppercase(),
        });
    }
    text
}

/// A server added in the app. Servers of the ssh config are never copied here.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedServer {
    pub name: ServerName,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Empty for the folder the server starts in.
    pub start_path: String,
    pub auth: ServerAuth,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerAuth {
    /// Whatever ssh.exe tries by itself.
    Auto,
    Password,
    KeyFile {
        path: String,
    },
}

impl SavedServer {
    /// ssh.exe gets these as arguments, so they are held to its own rules.
    pub fn validate(&self) -> Result<(), Fault> {
        let good_start = self.start_path.is_empty()
            || RemotePath::typed(self.name.clone(), &self.start_path).is_ok();
        let good_key = match &self.auth {
            ServerAuth::Auto | ServerAuth::Password => true,
            ServerAuth::KeyFile { path } => {
                // ssh.exe puts something else in the place of `%h` and `${x}`.
                !path.contains(|c: char| c.is_control() || c == '%')
                    && !path.contains("${")
                    && AbsolutePath::new(path.clone()).is_ok()
            }
        };
        if !good_start || !good_key {
            return Err(invalid_path());
        }
        if self.port == 0 || !good_host(&self.host) || !good_user(&self.user) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        Ok(())
    }
}

/// A name or an address, also IPv6 with a zone, without brackets.
fn good_host(host: &str) -> bool {
    (1..=MAX_HOST_BYTES).contains(&host.len())
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:%".contains(&b))
        // An IPv6 address has more than one, and `web:2222` is no address.
        && host.matches(':').count() != 1
}

/// `valid_ruser` of OpenSSH, which refuses the login otherwise.
fn good_user(user: &str) -> bool {
    (1..=MAX_HOST_BYTES).contains(&user.len())
        && !user.starts_with('-')
        && !user.ends_with('\\')
        && !user.contains(|c: char| c.is_control() || "'`\";&<>|(){}".contains(c))
        && !user
            .split(char::is_whitespace)
            .skip(1)
            .any(|part| part.starts_with('-'))
}

/// A folder on a server in the list of favorites.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteFavorite {
    pub name: String,
    pub path: RemotePath,
}

/// What is known about logging in to a server. Never the password itself.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedLogin {
    pub server: ServerName,
    /// The stored passwords that open it: its own, or those of key files.
    pub credentials: Vec<CredentialKey>,
    /// The person had to answer something that is not stored, such as a code.
    /// There is no use in another login without them.
    pub needs_person: bool,
    /// The server did not take its stored password. It is not given again until
    /// the person has typed one that works.
    pub refused: bool,
}

/// What a stored password is for. Its text is the name of the entry in Windows
/// Credential Manager, so an entry of another program can never be meant.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub enum CredentialKey {
    /// The password of one server in the list. Two of them at the same address
    /// have one each: behind another jump host it can be another computer.
    Server(ServerName),
    /// The passphrase of a key file, for every server that it opens.
    KeyFile { path: String },
}

const SERVER_ENTRY: &str = "ProjectPane/ssh/";
const KEY_ENTRY: &str = "ProjectPane/key/";
/// Stands before every capital letter of a server name, where it cannot occur
/// otherwise: `Web` and `web` are two servers, but one name to Windows.
const CAPITAL: char = '^';
/// ssh.exe cuts a longer path off when it asks for the passphrase, and then
/// two keys can look alike.
const MAX_KEY_PATH_BYTES: usize = 99;

impl CredentialKey {
    /// `path` as ssh.exe writes it in its question. However that is, one file
    /// has one entry.
    pub fn key_file(path: &str) -> Option<Self> {
        let good = (1..=MAX_KEY_PATH_BYTES).contains(&path.len())
            && !path.contains(|c: char| c.is_control() || c == '\u{fffd}');
        good.then(|| Self::KeyFile {
            path: path.replace('/', "\\").to_ascii_lowercase(),
        })
    }
}

impl TryFrom<String> for CredentialKey {
    type Error = &'static str;

    fn try_from(entry: String) -> Result<Self, Self::Error> {
        let key = if let Some(name) = entry.strip_prefix(SERVER_ENTRY) {
            let name = ServerName::parse(&name.replace(CAPITAL, ""));
            name.ok().map(Self::Server)
        } else {
            entry.strip_prefix(KEY_ENTRY).and_then(Self::key_file)
        };
        // One entry has one name.
        key.filter(|key| key.to_string() == entry)
            .ok_or(FaultCode::InvalidRequest.as_str())
    }
}

impl From<CredentialKey> for String {
    fn from(key: CredentialKey) -> Self {
        key.to_string()
    }
}

impl fmt::Display for CredentialKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(name) => {
                f.write_str(SERVER_ENTRY)?;
                for letter in name.as_str().chars() {
                    if letter.is_ascii_uppercase() {
                        f.write_char(CAPITAL)?;
                    }
                    f.write_char(letter)?;
                }
                Ok(())
            }
            Self::KeyFile { path } => write!(f, "{KEY_ENTRY}{path}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> RemotePath {
        RemotePath::parse(text).unwrap().unwrap()
    }

    fn code<T: fmt::Debug>(result: Result<T, Fault>) -> FaultCode {
        result.unwrap_err().code
    }

    #[test]
    fn paths_follow_the_table_shared_with_the_page() {
        #[derive(Deserialize)]
        struct Row {
            r#in: String,
            out: Option<String>,
            /// Where it is when a person has typed the text.
            typed: Option<String>,
        }
        let table = include_str!("../../tests/fixtures/remote-paths.json");
        let rows: Vec<Row> = serde_json::from_str(table).unwrap();
        assert!(rows.len() > 10);
        for Row {
            r#in: text,
            out,
            typed,
        } in rows
        {
            if let Some(wanted) = typed.as_ref().or(out.as_ref())
                && let Some(path) = text.strip_prefix("sftp://web/")
            {
                let server = ServerName::parse("web").unwrap();
                let path = RemotePath::typed(server, &format!("/{path}")).unwrap();
                assert_eq!(&path.to_string(), wanted, "{text:?}");
            }
            match (RemotePath::parse(&text), out.as_deref()) {
                (None, Some("local")) => {}
                (Some(Err(fault)), None) => assert_eq!(fault.code, FaultCode::InvalidPath),
                (Some(Ok(path)), Some(wanted)) => {
                    assert_eq!(path.to_string(), wanted, "{text:?}");
                    // What is shown reads as the same place again.
                    assert_eq!(at(wanted), path);
                }
                (got, wanted) => panic!("{text:?}: {got:?} instead of {wanted:?}"),
            }
        }
    }

    #[test]
    fn a_server_name_has_up_to_255_plain_letters() {
        assert!(ServerName::parse(&"a".repeat(255)).is_ok());
        for bad in [
            "",
            "-F",
            "a b",
            "a/b",
            "a@b",
            "a:b",
            "서버",
            "a\n",
            "%h",
            &"a".repeat(256),
        ] {
            assert_eq!(
                code(ServerName::parse(bad)),
                FaultCode::InvalidPath,
                "{bad:?}"
            );
        }
        assert!(serde_json::from_str::<ServerName>("\"web\"").is_ok());
        assert!(serde_json::from_str::<ServerName>("\"-F\"").is_err());
    }

    /// With the name of the server, as the window can send no more.
    #[test]
    fn a_path_has_up_to_32768_bytes() {
        let folder = format!("sftp://web/{}", "한".repeat(10_918));
        let long = format!("{folder}/ab");
        assert_eq!(long.len(), 32_768);
        assert_eq!(at(&long).to_string(), long);
        assert_eq!(at(&folder).join("ab").unwrap(), at(&long));
        for longer in [format!("{long}c"), long.replace("web", "web2")] {
            let longer = RemotePath::parse(&longer).unwrap();
            assert_eq!(code(longer), FaultCode::InvalidPath);
        }
        assert_eq!(code(at(&folder).join("abc")), FaultCode::InvalidPath);
    }

    #[test]
    fn join_takes_one_name_and_never_leaves_the_folder() {
        assert_eq!(at("sftp://web").join("a").unwrap(), at("sftp://web/a"));
        let odd = "-n 한글;$(x)\\..\\";
        assert_eq!(
            at("sftp://web/var").join(odd).unwrap().path(),
            format!("/var/{odd}")
        );
        assert_eq!(at("sftp://web/var").join("...").unwrap().path(), "/var/...");
        for bad in ["", ".", "..", "a/b", "/", "../x", "a\0b"] {
            assert_eq!(
                code(at("sftp://web/var").join(bad)),
                FaultCode::InvalidPath,
                "{bad:?}"
            );
        }
    }

    /// Names on Linux can look like paths of Windows.
    #[test]
    fn a_path_that_was_told_is_read_as_the_same_one() {
        for name in [r"C:\..\report", r"C:\", "C:", r"a\..\b"] {
            let path = at("sftp://web/").join(name).unwrap();
            assert_eq!(at(&path.to_string()), path);
            assert_eq!(path.name(), Some(name));
        }
    }

    #[test]
    fn the_folder_above_ends_at_the_top() {
        let path = at("sftp://web/var/www");
        assert_eq!(path.name(), Some("www"));
        assert_eq!(path.parent(), Some(at("sftp://web/var")));
        assert_eq!(at("sftp://web/var").parent(), Some(at("sftp://web/")));
        assert_eq!(at("sftp://web/").parent(), None);
        assert_eq!(at("sftp://web/").name(), None);
    }

    #[test]
    fn permissions_are_written_like_ls_writes_them() {
        for (mode, text) in [
            (0o100_644, "rw-r--r--"),
            (0o040_755, "rwxr-xr-x"),
            (0, "---------"),
            (0o777, "rwxrwxrwx"),
            (0o104_755, "rwsr-xr-x"),
            (0o102_644, "rw-r-Sr--"),
            (0o041_777, "rwxrwxrwt"),
            (0o041_776, "rwxrwxrwT"),
        ] {
            assert_eq!(mode_text(mode), text, "{mode:o}");
        }
    }

    fn saved() -> SavedServer {
        SavedServer {
            name: ServerName::parse("test-server").unwrap(),
            host: "127.0.0.1".into(),
            port: 22,
            user: "deploy".into(),
            start_path: "/var/www".into(),
            auth: ServerAuth::Auto,
        }
    }

    #[test]
    fn a_saved_server_cannot_carry_an_option_or_a_command() {
        assert_eq!(saved().validate(), Ok(()));
        for host in ["db.example.com", "my_host", "::1", "fe80::1%12"] {
            assert_eq!(
                SavedServer {
                    host: host.into(),
                    ..saved()
                }
                .validate(),
                Ok(()),
                "{host}"
            );
        }
        for host in [
            "",
            "-oProxyCommand=x",
            "a b",
            "a;b",
            "me@web",
            "a\n",
            // The port has a field of its own.
            "db.example.com:2222",
            &"a".repeat(256),
        ] {
            let server = SavedServer {
                host: host.into(),
                ..saved()
            };
            assert_eq!(
                code(server.validate()),
                FaultCode::InvalidRequest,
                "{host:?}"
            );
        }
        for user in ["me", "OFFICE\\me", "first last", "한글"] {
            assert_eq!(
                SavedServer {
                    user: user.into(),
                    ..saved()
                }
                .validate(),
                Ok(()),
                "{user}"
            );
        }
        for user in ["", "-v", "a -v", "a\\", "a`b", "$(x)", "a;b", "a\nb"] {
            let server = SavedServer {
                user: user.into(),
                ..saved()
            };
            assert_eq!(
                code(server.validate()),
                FaultCode::InvalidRequest,
                "{user:?}"
            );
        }
        assert_eq!(
            code(SavedServer { port: 0, ..saved() }.validate()),
            FaultCode::InvalidRequest
        );
    }

    #[test]
    fn a_saved_server_names_real_places() {
        for start in ["", "/", "/srv/a b"] {
            assert_eq!(
                SavedServer {
                    start_path: start.into(),
                    ..saved()
                }
                .validate(),
                Ok(())
            );
        }
        for start in ["www", "~", "C:\\www", "/a\0b"] {
            let server = SavedServer {
                start_path: start.into(),
                ..saved()
            };
            assert_eq!(code(server.validate()), FaultCode::InvalidPath, "{start:?}");
        }
        let key = |path: &str| SavedServer {
            auth: ServerAuth::KeyFile { path: path.into() },
            ..saved()
        };
        assert_eq!(key("C:\\keys\\내 키").validate(), Ok(()));
        for path in [
            "",
            "id_ed25519",
            "C:\\keys\\a\nb",
            "C:\\50%\\id",
            "C:\\${x}\\id",
        ] {
            assert_eq!(
                code(key(path).validate()),
                FaultCode::InvalidPath,
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_stored_password_is_named_after_what_it_opens() {
        let server = |name| CredentialKey::Server(ServerName::parse(name).unwrap());
        for (key, entry) in [
            (server("test-server"), "ProjectPane/ssh/test-server"),
            (server("Prod-DB.2"), "ProjectPane/ssh/^Prod-^D^B.2"),
            (
                CredentialKey::key_file("C:\\Keys\\내 키").unwrap(),
                "ProjectPane/key/c:\\keys\\내 키",
            ),
        ] {
            assert_eq!(key.to_string(), entry);
            assert_eq!(serde_json::to_value(&key).unwrap(), entry);
            assert_eq!(
                serde_json::from_value::<CredentialKey>(entry.into()).unwrap(),
                key
            );
        }
        // Entries of other programs, and other spellings of the same entry.
        for entry in [
            "git:https://example.com",
            "ProjectPane/ssh/",
            "ProjectPane/ssh/-v",
            "ProjectPane/ssh/deploy@db",
            "ProjectPane/ssh/Web",
            "ProjectPane/ssh/^web",
            "ProjectPane/ssh/web^",
            "ProjectPane/ssh/^^Web",
            "ProjectPane/key/",
            "ProjectPane/key/a\nb",
            "ProjectPane/key/C:\\keys\\id",
            "ProjectPane/key/c:/keys/id",
        ] {
            assert!(
                CredentialKey::try_from(entry.to_owned()).is_err(),
                "{entry:?}"
            );
        }
        assert!(CredentialKey::key_file(&"k".repeat(99)).is_some());
        assert_eq!(CredentialKey::key_file(&"k".repeat(100)), None);
    }

    /// Windows takes `A` and `a` for the same letter in the name of an entry.
    #[test]
    fn servers_never_share_an_entry_and_one_key_file_has_one() {
        let entry = |name| {
            let key = CredentialKey::Server(ServerName::parse(name).unwrap());
            key.to_string().to_lowercase()
        };
        let names = ["web", "Web", "wEb", "WEB", "web1", "web-1"];
        let entries: std::collections::HashSet<_> = names.into_iter().map(entry).collect();
        assert_eq!(entries.len(), names.len());
        // ssh.exe writes `~/.ssh/id` like this.
        let key = |path| CredentialKey::key_file(path).unwrap();
        assert_eq!(key("C:\\Keys/.ssh/ID"), key("c:\\keys\\.ssh\\id"));
    }

    #[test]
    fn the_stored_form_has_no_room_for_a_password() {
        let text = serde_json::to_value(SavedServer {
            auth: ServerAuth::KeyFile {
                path: "C:\\keys\\id".into(),
            },
            ..saved()
        })
        .unwrap();
        assert_eq!(
            text,
            serde_json::json!({
                "name": "test-server", "host": "127.0.0.1", "port": 22, "user": "deploy",
                "startPath": "/var/www", "auth": { "kind": "key_file", "path": "C:\\keys\\id" }
            })
        );
        let mut more = serde_json::to_value(saved()).unwrap();
        more["password"] = "x".into();
        assert!(serde_json::from_value::<SavedServer>(more).is_err());
        let login = serde_json::json!({
            "server": "web", "credentials": [], "needsPerson": true, "refused": false, "password": "x"
        });
        assert!(serde_json::from_value::<SavedLogin>(login).is_err());
    }
}
