//! Test-only fixtures for the copy measurements (P0): deterministic source
//! sets, SHA-256 verification of a copied tree, and path redaction for the
//! evidence files. Nothing here runs in the ordinary test suite.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const CHUNK: usize = 1024 * 1024;

/// How a source set lays out its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    /// Every file directly in the root.
    Flat,
    /// Files spread round-robin over the root, 8 child folders and 64
    /// grandchild folders (73 folders in all).
    Tree,
}

impl Shape {
    pub(crate) fn from_env(value: Option<&str>) -> Self {
        match value {
            Some(value) if value.eq_ignore_ascii_case("tree") => Self::Tree,
            _ => Self::Flat,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Tree => "tree",
        }
    }

    /// Folders below the root, parents before children.
    fn folders(self) -> Vec<PathBuf> {
        match self {
            Self::Flat => Vec::new(),
            Self::Tree => {
                let mut folders = Vec::new();
                for top in 0..8 {
                    folders.push(PathBuf::from(format!("dir-{top}")));
                }
                for top in 0..8 {
                    for sub in 0..8 {
                        folders
                            .push(PathBuf::from(format!("dir-{top}")).join(format!("sub-{sub}")));
                    }
                }
                folders
            }
        }
    }
}

/// One source set: `root` holds `files` (relative path and source SHA-256)
/// and `folders` (relative paths, excluding the root itself).
pub(crate) struct SourceSet {
    pub root: PathBuf,
    pub files: Vec<(PathBuf, [u8; 32])>,
    pub folders: Vec<PathBuf>,
    pub bytes: u64,
}

/// Fills `buffer` with the deterministic bytes at `offset` of file `index`.
fn fill(seed: u64, index: usize, offset: u64, buffer: &mut [u8]) {
    // SplitMix64 per 8-byte word: every word depends only on its position.
    let base = seed ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for (word, chunk) in buffer.chunks_mut(8).enumerate() {
        let mut value =
            base.wrapping_add((offset / 8 + word as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^= value >> 31;
        chunk.copy_from_slice(&value.to_le_bytes()[..chunk.len()]);
    }
}

/// SHA-256 of a file's unnamed stream.
pub(crate) fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..count]);
    }
}

/// Creates `root/source` with `count` files of `size` bytes in `shape`, and
/// hashes every file back from disk.
pub(crate) fn create_source(
    root: &Path,
    shape: Shape,
    count: usize,
    size: u64,
    seed: u64,
) -> std::io::Result<SourceSet> {
    let source = root.join("source");
    fs::create_dir(&source)?;
    let folders = shape.folders();
    for folder in &folders {
        fs::create_dir(source.join(folder))?;
    }
    let mut places = vec![PathBuf::new()];
    places.extend(folders.iter().cloned());
    let mut buffer = vec![0; CHUNK];
    let mut files = Vec::with_capacity(count);
    for index in 0..count {
        let relative = places[index % places.len()].join(format!("item-{index:06}.bin"));
        let mut file = File::create_new(source.join(&relative))?;
        let mut offset = 0u64;
        while offset < size {
            let length = (size - offset).min(CHUNK as u64) as usize;
            fill(seed, index, offset, &mut buffer[..length]);
            file.write_all(&buffer[..length])?;
            offset += length as u64;
        }
        drop(file);
        files.push((relative, [0; 32]));
    }
    for (relative, digest) in &mut files {
        *digest = sha256_file(&source.join(&*relative))?;
    }
    Ok(SourceSet {
        root: source,
        files,
        folders,
        bytes: size * count as u64,
    })
}

/// Checks that `target` holds exactly the set's folders and files, each file
/// with its source SHA-256. Returns the number of files verified.
pub(crate) fn verify_tree(set: &SourceSet, target: &Path) -> Result<usize, String> {
    for (relative, digest) in &set.files {
        let actual = sha256_file(&target.join(relative))
            .map_err(|error| format!("read {}: {error}", relative.display()))?;
        if &actual != digest {
            return Err(format!("sha256 mismatch: {}", relative.display()));
        }
    }
    let (mut files, mut folders) = (0usize, 0usize);
    let mut pending = vec![target.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
            {
                folders += 1;
                pending.push(entry.path());
            } else {
                files += 1;
            }
        }
    }
    if files != set.files.len() || folders != set.folders.len() {
        return Err(format!(
            "target holds {files} files and {folders} folders; expected {} and {}",
            set.files.len(),
            set.folders.len()
        ));
    }
    Ok(files)
}

/// The median of `values` (mean of the middle two for an even count).
pub(crate) fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    match sorted.len() {
        0 => f64::NAN,
        n if n % 2 == 1 => sorted[n / 2],
        n => (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0,
    }
}

/// A path with the user-identifying parts replaced, for evidence files.
pub(crate) fn redact(path: &Path) -> String {
    let mut text = path.display().to_string();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = profile.trim_end_matches('\\');
        if text.len() >= profile.len()
            && text.is_char_boundary(profile.len())
            && text[..profile.len()].eq_ignore_ascii_case(profile)
        {
            text = format!("%USERPROFILE%{}", &text[profile.len()..]);
        }
    }
    let lower = text.to_ascii_lowercase();
    if let Some(at) = lower.find(r"\home\") {
        let start = at + r"\home\".len();
        let end = text[start..].find('\\').map_or(text.len(), |n| start + n);
        text.replace_range(start..end, "<wsl-user>");
    }
    text
}

/// A whole-number environment variable, or `default`.
pub(crate) fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |value| {
        value
            .parse()
            .unwrap_or_else(|_| panic!("{name} must be an integer"))
    })
}

/// Waits `PROJECTPANE_COPY_BENCH_SETTLE_MS` (default 0) before a timed run,
/// so the cache manager can write back what the previous run left dirty.
pub(crate) fn settle() {
    let ms = env_number("PROJECTPANE_COPY_BENCH_SETTLE_MS", 0);
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// An existing absolute folder named by an environment variable.
pub(crate) fn env_base(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name)?);
    assert!(
        path.is_absolute() && path.is_dir(),
        "{name} must name an existing absolute folder"
    );
    Some(path)
}
