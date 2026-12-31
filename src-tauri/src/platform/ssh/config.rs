//! The names in `~/.ssh/config`, for the list of servers.
//!
//! Only the names are read here; what they stand for is up to ssh.exe when it
//! connects. `ssh -G` would know more, but it can run the command of a
//! `Match exec`, and a list must not run anything.
use crate::domain::remote::ServerName;
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

/// As deep as ssh.exe itself follows `Include`.
const MAX_DEPTH: usize = 16;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// More files or names than this are a mistake or a trap.
const MAX_FILES: usize = 256;
const MAX_NAMES: usize = 1024;

/// The hosts that can be connected to by name, in the order of the files.
/// Patterns are left out. An unreadable file is as good as an empty one.
pub fn config_hosts(home: &Path) -> Vec<ServerName> {
    let mut reader = Reader {
        home: home.to_owned(),
        ssh: home.join(".ssh"),
        open: Vec::new(),
        files: 0,
        names: Vec::new(),
    };
    let first = reader.ssh.join("config");
    reader.file(&first);
    reader.names
}

struct Reader {
    home: PathBuf,
    ssh: PathBuf,
    /// The files being read right now, each included by the one before it.
    open: Vec<PathBuf>,
    files: usize,
    names: Vec<ServerName>,
}

impl Reader {
    fn file(&mut self, path: &Path) {
        let Ok(path) = fs::canonicalize(path) else {
            return;
        };
        if self.open.len() > MAX_DEPTH || self.files >= MAX_FILES || self.open.contains(&path) {
            return;
        }
        self.files += 1;
        let Some(text) = read(&path) else { return };
        self.open.push(path);
        for line in text.lines() {
            self.line(line);
        }
        self.open.pop();
    }

    fn line(&mut self, line: &str) {
        let line = line.trim();
        let end = line
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(line.len());
        let (keyword, rest) = line.split_at(end);
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest);
        if keyword.eq_ignore_ascii_case("host") {
            for pattern in words(rest) {
                // Also leaves out `*`, `?` and `!`.
                let Ok(name) = ServerName::parse(&pattern) else {
                    continue;
                };
                if self.names.len() < MAX_NAMES && !self.names.contains(&name) {
                    self.names.push(name);
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") {
            for pattern in words(rest) {
                for path in self.matching(&pattern) {
                    self.file(&path);
                }
            }
        }
    }

    /// The files an `Include` means, in the order of their names.
    fn matching(&self, pattern: &str) -> Vec<PathBuf> {
        let pattern = pattern.replace('/', "\\");
        let (start, rest) = if let Some(rest) = pattern.strip_prefix("~\\") {
            (self.home.clone(), rest)
        } else if Path::new(&pattern).is_absolute() {
            let split = pattern.find('\\').map_or(pattern.len(), |slash| slash + 1);
            (PathBuf::from(&pattern[..split]), &pattern[split..])
        } else {
            (self.ssh.clone(), pattern.as_str())
        };
        let mut found = vec![start];
        for part in rest.split('\\').filter(|part| !part.is_empty()) {
            found = if part.contains(['*', '?']) {
                found
                    .iter()
                    .flat_map(|folder| names_like(folder, part))
                    .collect()
            } else {
                found.into_iter().map(|folder| folder.join(part)).collect()
            };
            found.truncate(MAX_FILES);
        }
        found
    }
}

fn read(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

/// Splits like ssh.exe: at spaces, with `"` or `'` around a word that has
/// some. `#` begins a comment only at the start of a word.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if first == '#' {
            break;
        }
        let (word, after) = if first == '"' || first == '\'' {
            let inside = &rest[1..];
            match inside.find(first) {
                Some(end) => (&inside[..end], &inside[end + 1..]),
                // ssh.exe refuses such a line.
                None => break,
            }
        } else {
            rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len()))
        };
        words.push(word.to_owned());
        rest = after.trim_start();
    }
    words
}

fn names_like(folder: &Path, pattern: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        // As in a shell, a leading dot has to be written out.
        .filter(|name| !name.starts_with('.') || pattern.starts_with('.'))
        .filter(|name| like(name, pattern))
        .collect();
    names.sort();
    names.into_iter().map(|name| folder.join(name)).collect()
}

/// `*` for any letters and `?` for one.
fn like(name: &str, pattern: &str) -> bool {
    let (name, pattern): (Vec<char>, Vec<char>) = (
        name.to_lowercase().chars().collect(),
        pattern.to_lowercase().chars().collect(),
    );
    let (mut n, mut p) = (0, 0);
    // Where to go on when the letters after the last `*` do not fit.
    let mut again: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && pattern[p] == '*' {
            again = Some((n, p));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            n += 1;
            p += 1;
        } else if let Some((from, star)) = again {
            again = Some((from + 1, star));
            n = from + 1;
            p = star + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home folder with these files under `.ssh`.
    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = home.path().join(".ssh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        home
    }

    fn hosts(files: &[(&str, &str)]) -> Vec<String> {
        let home = home(files);
        config_hosts(home.path())
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn only_names_that_can_be_connected_to_are_listed() {
        let config = "\u{feff}Host web db *.internal !bad\r\n  HostName example.com\r\n\
            Match host db\r\n  User x\r\nInclude conf.d/*.conf\r\nHost -bad\r\n";
        let found = hosts(&[
            ("config", config),
            ("conf.d/one.conf", "Host extra\r\n"),
            ("conf.d/notes.txt", "Host wrong\r\n"),
        ]);
        assert_eq!(found, ["web", "db", "extra"]);
    }

    #[test]
    fn no_config_means_no_names() {
        let empty = tempfile::tempdir().unwrap();
        assert!(config_hosts(empty.path()).is_empty());
        assert!(hosts(&[("config", "")]).is_empty());
        assert!(hosts(&[("config/not a file", "Host a")]).is_empty());
    }

    #[test]
    fn lines_are_read_the_way_ssh_reads_them() {
        let config = "# Host no\n  hOsT=one\nHOST = two\t\"three\" # Host four\nHostName five\n\
            Host one six\nHost \"unclosed\n#\nHost 'seven'";
        assert_eq!(
            hosts(&[("config", config)]),
            ["one", "two", "three", "six", "seven"]
        );
    }

    #[test]
    fn an_include_in_a_circle_ends() {
        let found = hosts(&[
            ("config", "Host a\nInclude config\nInclude other\nHost d"),
            ("other", "Host b\nInclude config\nInclude other\nHost c"),
        ]);
        assert_eq!(found, ["a", "b", "c", "d"]);
    }

    #[test]
    fn includes_are_followed_sixteen_deep() {
        let files: Vec<(String, String)> = (0..20)
            .map(|n| {
                let name = if n == 0 {
                    "config".into()
                } else {
                    format!("f{n}")
                };
                (name, format!("Host h{n}\nInclude f{}", n + 1))
            })
            .collect();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        let found = hosts(&files);
        assert_eq!(found.first().map(String::as_str), Some("h0"));
        assert_eq!(found.last().map(String::as_str), Some("h16"));
    }

    #[test]
    fn includes_can_name_other_folders_and_several_files() {
        let home = home(&[
            ("work/b", "Host b"),
            ("work/a", "Host a"),
            ("work/.c", "Host hidden"),
        ]);
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("my hosts"), "Host far").unwrap();
        fs::write(home.path().join("top"), "Host top").unwrap();
        let config = format!(
            "Include ~/top \"{}\\my hosts\"\nInclude w?rk/* missing",
            outside.path().display()
        );
        fs::write(home.path().join(".ssh").join("config"), config).unwrap();
        let found: Vec<String> = config_hosts(home.path())
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found, ["top", "far", "a", "b"]);
    }

    #[test]
    fn stars_and_question_marks_match_like_in_a_shell() {
        for (name, pattern, fits) in [
            ("a.conf", "*.conf", true),
            ("a.conf.bak", "*.conf", false),
            ("a.conf.conf", "*.conf", true),
            ("abc", "a?c", true),
            ("ac", "a?c", false),
            ("A.CONF", "*.conf", true),
            ("anything", "*", true),
            ("abab", "*ab", true),
            ("", "*", true),
        ] {
            assert_eq!(like(name, pattern), fits, "{name} {pattern}");
        }
    }
}
