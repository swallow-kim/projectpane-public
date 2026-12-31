//! Paths on a server that something is done with. A server can tell any name for
//! what is in a folder, also one such as `../a`. So a path only grows by names
//! that were looked at, and whatever is in a folder never leads out of it.
use crate::{
    domain::{Fault, FaultCode, remote::RemotePath},
    platform::worker::show_name,
};
use russh_sftp::protocol::{Name, SftpString};
use std::ops::Deref;

/// Longer paths lead nowhere.
const LONGEST: usize = 32_768;

/// The absolute path of something on a server.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ServerPath(SftpString);

impl ServerPath {
    pub(super) fn top() -> Self {
        Self("/".into())
    }

    /// The only path in an answer about where something really is.
    pub(super) fn told(answer: Name) -> Result<Self, Fault> {
        match answer.files.into_iter().next() {
            Some(real) if real.filename.starts_with(b"/") => Ok(Self(real.filename)),
            _ => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// The path of what is called `name` directly in this folder.
    pub(super) fn inside(&self, name: impl AsRef<[u8]>) -> Result<Self, Fault> {
        let name = name.as_ref();
        if !is_leaf(name) || self.0.len() + 1 + name.len() > LONGEST {
            return Err(Fault::new(FaultCode::NameNotAllowed));
        }
        Ok(Self(self.0.join(name)))
    }

    /// The same for the folder that this is in.
    pub(super) fn beside(&self, name: impl AsRef<[u8]>) -> Result<Self, Fault> {
        self.above().inside(name)
    }

    /// Where a link in this folder leads that says `says`. It need not be a path
    /// without `..`, so it is only good for a question.
    pub(super) fn leads_to(&self, says: &[u8]) -> SftpString {
        match says.starts_with(b"/") {
            true => says.to_vec().into(),
            false => self.0.join(says),
        }
    }

    /// What it is called in its folder. The top has no name.
    pub(super) fn name(&self) -> &[u8] {
        let names = self.trimmed().rsplit(|byte| *byte == b'/');
        names.into_iter().next().unwrap_or_default()
    }

    /// The folder that this is in. The top is in itself.
    pub(super) fn above(&self) -> Self {
        let path = self.trimmed();
        let slash = path.iter().rposition(|byte| *byte == b'/');
        match slash {
            Some(slash) if slash > 0 => Self(path[..slash].to_vec().into()),
            _ => Self::top(),
        }
    }

    /// This and all folders above it except the top.
    pub(super) fn way(&self) -> Vec<Self> {
        let path = self.trimmed();
        let ends = (1..=path.len()).filter(|end| matches!(path.get(*end), None | Some(b'/')));
        ends.map(|end| Self(path[..end].to_vec().into())).collect()
    }

    /// Without the slash that some paths end with, such as `/C:/`. Nothing is
    /// left of the top.
    pub(super) fn trimmed(&self) -> &[u8] {
        self.0.strip_suffix(b"/").unwrap_or(&self.0)
    }

    /// For people.
    pub(super) fn show(&self) -> String {
        show_all(&self.0)
    }
}

/// Whether something in a folder can be reached by this name.
pub(super) fn is_leaf(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.contains(&b'/') && !name.contains(&0)
}

/// How to show a path or the end of one.
pub(super) fn show_all(path: &[u8]) -> String {
    let names = path.split(|byte| *byte == b'/');
    let names: Vec<_> = names.map(|name| show_name(name).0).collect();
    names.join("/")
}

impl From<&RemotePath> for ServerPath {
    fn from(path: &RemotePath) -> Self {
        Self(path.path().into())
    }
}

impl Deref for ServerPath {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for ServerPath {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::File;

    fn at(path: &str) -> ServerPath {
        let files = vec![File::dummy(path)];
        ServerPath::told(Name { id: 0, files }).unwrap()
    }

    #[test]
    fn no_name_leads_out_of_its_folder() {
        for name in ["", ".", "..", "../a", "a/b", "/a", "a/", "a\0"] {
            let refused = at("/srv").inside(name).unwrap_err();
            assert_eq!(refused.code, FaultCode::NameNotAllowed, "{name}");
            assert!(at("/srv/x").beside(name).is_err(), "{name}");
        }
        for name in ["a", "...", r"C:\..\a", r"..\a", " ", "-rf"] {
            let path = format!("/srv/{name}");
            assert_eq!(at("/srv").inside(name).unwrap(), at(&path));
            assert_eq!(at("/srv/x").beside(name).unwrap(), at(&path));
        }
        assert!(at("/srv").inside(b"\xFF\n").is_ok());
    }

    #[test]
    fn a_path_has_an_end() {
        let long = "x".repeat(LONGEST - 5);
        assert!(at("/srv").inside(&long).is_ok());
        assert!(at("/srv/").above().inside(long + "x").is_ok());
        assert!(at("/srv").inside("x".repeat(LONGEST - 4)).is_err());
    }

    #[test]
    fn folders_above_end_at_the_top() {
        assert_eq!(at("/a/b").above(), at("/a"));
        for top in ["/a", "/a/", "/"] {
            assert_eq!(at(top).above(), ServerPath::top(), "{top}");
        }
        for (path, name) in [("/a/b", "b"), ("/C:/", "C:"), ("/", "")] {
            assert_eq!(at(path).name(), name.as_bytes(), "{path}");
        }
        assert_eq!(at("/").inside("a").unwrap(), at("/a"));
        assert_eq!(at("/C:/").inside("a").unwrap(), at("/C:/a"));
        assert_eq!(at("/C:/a/b").way(), [at("/C:"), at("/C:/a"), at("/C:/a/b")]);
        assert_eq!(at("/C:/").way(), [at("/C:")]);
        assert_eq!(at("/").way(), []);
    }

    #[test]
    fn an_answer_without_a_whole_path_is_none() {
        for path in ["", "srv", "./srv"] {
            let files = vec![File::dummy(path)];
            assert!(ServerPath::told(Name { id: 0, files }).is_err(), "{path}");
        }
        let files = Vec::new();
        assert!(ServerPath::told(Name { id: 0, files }).is_err());
    }

    #[test]
    fn names_are_shown_one_by_one() {
        assert_eq!(at(r"/srv/a\b/c").show(), r"/srv/a\b/c");
        assert_eq!(show_all(b"a\\b/\xFF"), r"a\b/\xFF");
    }
}
