use super::{Fault, FaultCode, Identity};
use serde::{Deserialize, Serialize};

pub const MAX_ENTRY_ID: usize = 2048;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListingView {
    pub sort: SortColumn,
    pub direction: SortDirection,
    pub folders_first: bool,
    pub filter: String,
}

impl Default for ListingView {
    fn default() -> Self {
        Self {
            sort: SortColumn::Name,
            direction: SortDirection::Asc,
            folders_first: true,
            filter: String::new(),
        }
    }
}
impl ListingView {
    pub fn validate(&self) -> Result<(), Fault> {
        if self.filter.len() > 1024
            || self.filter.encode_utf16().count() > 256
            || self.filter.contains('\0')
        {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SortColumn {
    Name,
    Type,
    Size,
    Modified,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocatedEntry {
    pub revision: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub index: Option<usize>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocateReply {
    pub identity: Identity,
    pub revision: u64,
    pub index: Option<usize>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ActivationKind {
    Folder,
    File,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivationTarget {
    pub kind: ActivationKind,
    pub path: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationReply {
    pub identity: Identity,
    pub kind: ActivationKind,
    pub path: Option<String>,
}

/// How Windows is asked to open a file: its default program, the "Open with"
/// dialog, or the default program elevated.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaunchVerb {
    #[default]
    Default,
    OpenWith,
    RunAs,
}

impl LaunchVerb {
    /// The Shell verb passed to `ShellExecuteExW`; `None` uses the default verb.
    pub const fn shell_verb(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::OpenWith => Some("openas"),
            Self::RunAs => Some("runas"),
        }
    }
}

/// A command registered in the Windows registry for a file type, folders or the
/// folder background. `id` is `<scope>|<verb name>`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StaticVerb {
    pub id: String,
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_verb_strings() {
        assert_eq!(LaunchVerb::OpenWith.shell_verb(), Some("openas"));
        assert_eq!(LaunchVerb::RunAs.shell_verb(), Some("runas"));
        assert_eq!(LaunchVerb::Default.shell_verb(), None);
        assert_eq!(LaunchVerb::default(), LaunchVerb::Default);
        assert_eq!(
            serde_json::from_str::<LaunchVerb>(r#""open_with""#).unwrap(),
            LaunchVerb::OpenWith
        );
        assert_eq!(
            serde_json::from_str::<LaunchVerb>(r#""run_as""#).unwrap(),
            LaunchVerb::RunAs
        );
        assert!(serde_json::from_str::<LaunchVerb>(r#""print""#).is_err());
        assert_eq!(
            serde_json::to_string(&StaticVerb {
                id: "file|code".into(),
                label: "Code".into()
            })
            .unwrap(),
            r#"{"id":"file|code","label":"Code"}"#
        );
    }
}
