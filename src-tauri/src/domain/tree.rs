//! Folder trees: one request reads the names of the folders directly inside
//! one folder. A tree is named by its own id, never by a pane, so several can
//! exist at once.
use super::{AbsolutePath, Fault, FaultCode};
use serde::{Deserialize, Serialize};

/// Trees that can hold a worker at the same time.
pub const MAX_TREES: usize = 8;
/// Folder names one read keeps before it ends as capped.
pub const MAX_TREE_FOLDERS: usize = 10_000;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Names one read of one tree. A later read carries a higher `generation`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeIdentity {
    pub tree_id: String,
    pub generation: u64,
}

impl TreeIdentity {
    pub fn validate(&self) -> Result<(), Fault> {
        let id = &self.tree_id;
        if self.generation == 0
            || self.generation > MAX_SAFE_INTEGER
            || id.is_empty()
            || id.len() > 80
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadTreeFolder {
    pub identity: TreeIdentity,
    /// The absolute folder whose folders are wanted.
    pub path: String,
}

impl ReadTreeFolder {
    /// Checks everything but the folder's existence. No file system access.
    pub fn validate(&self) -> Result<(), Fault> {
        self.identity.validate()?;
        AbsolutePath::new(self.path.clone()).map(|_| ())
    }
}

/// One step of a worker's read of a folder, in the order Windows gives.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderBatch {
    pub folders: Vec<String>,
    /// Entries of any kind this step looked at.
    pub visited: usize,
    pub complete: bool,
}

/// Entries one step looks at, so each step answers well within its deadline.
pub const TREE_STEP_ENTRIES: usize = 1_024;

impl FolderBatch {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if self.visited > TREE_STEP_ENTRIES
            || self.folders.len() > self.visited
            || self
                .folders
                .iter()
                .any(|name| name.is_empty() || name.contains(['\\', '/', '\0']))
        {
            return Err(Fault::new(FaultCode::ProtocolError));
        }
        Ok(())
    }
}

/// What the webview gets for a read.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeFolderReply {
    pub identity: TreeIdentity,
    /// Sorted as a file list sorts names.
    pub folders: Vec<String>,
    /// A limit ended the read; the folder may hold more folders.
    pub capped: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(tree_id: &str, generation: u64) -> TreeIdentity {
        TreeIdentity {
            tree_id: tree_id.into(),
            generation,
        }
    }

    #[test]
    fn a_tree_is_named_by_a_token_and_a_generation() {
        assert!(identity("tree-window", 1).validate().is_ok());
        for bad in [
            identity("", 1),
            identity("tree window", 1),
            identity(&"a".repeat(81), 1),
            identity("tree", 0),
            identity("tree", MAX_SAFE_INTEGER + 1),
        ] {
            assert_eq!(bad.validate().unwrap_err().code, FaultCode::InvalidRequest);
        }
    }

    #[test]
    fn a_read_takes_an_absolute_folder_and_no_unknown_field() {
        let read = |path: &str| ReadTreeFolder {
            identity: identity("tree", 1),
            path: path.into(),
        };
        assert!(read(r"\\server\share\x").validate().is_ok());
        assert_eq!(
            read("relative").validate().unwrap_err().code,
            FaultCode::InvalidPath
        );
        assert!(
            serde_json::from_value::<ReadTreeFolder>(serde_json::json!({
                "identity": { "treeId": "tree", "generation": 1 }, "path": "C:\\x", "pane": 0
            }))
            .is_err()
        );
    }

    #[test]
    fn a_batch_holds_plain_names_within_one_step() {
        let batch = |folders: &[&str], visited| FolderBatch {
            folders: folders.iter().map(|name| (*name).to_owned()).collect(),
            visited,
            complete: true,
        };
        assert!(batch(&["src", "문서"], 2).validate().is_ok());
        assert!(batch(&["src", "docs"], 1).validate().is_err());
        assert!(batch(&["a\\b"], 1).validate().is_err());
        assert!(batch(&[""], 1).validate().is_err());
        assert!(batch(&[], TREE_STEP_ENTRIES + 1).validate().is_err());
    }
}
