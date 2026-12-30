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
/// Why a sync could not apply the changes and the listing must be read again.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FullReason {
    NotTracked,
    Overflow,
    PendingLimit,
    TooMany,
    Capped,
    RootChanged,
    ShortName,
    TrackerFailed,
}

/// The worker's answer to a sync request.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncOutcome {
    pub revision: u64,
    pub total: usize,
    pub applied: usize,
    #[serde(deserialize_with = "Option::deserialize")]
    pub full_reason: Option<FullReason>,
}

/// What the webview learns from a sync.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReply {
    pub identity: Identity,
    pub revision: u64,
    pub total: usize,
    pub applied: usize,
    pub full_reason: Option<FullReason>,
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

/// The longest name prefix, in characters, a find-by-name request may carry.
pub const MAX_FIND_PREFIX: usize = 64;

/// A find-by-name prefix holds 1 to 64 characters.
pub fn validate_find_prefix(prefix: &str) -> Result<(), Fault> {
    if !(1..=MAX_FIND_PREFIX).contains(&prefix.chars().count()) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(())
}

/// The worker's answer to a find-by-name request: the position and id of the
/// entry found in the current view, both null when none matches.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrefixMatch {
    pub revision: u64,
    // Both fields are always written, null included: without `entryId` the
    // untagged worker reply would read as a located entry.
    #[serde(deserialize_with = "Option::deserialize")]
    pub index: Option<usize>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub entry_id: Option<String>,
}
/// The entry a find-by-name request found for the listing of `identity`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundEntry {
    pub identity: Identity,
    pub revision: u64,
    pub index: Option<usize>,
    pub entry_id: Option<String>,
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
    /// The `MenuProgram` whose setting shows or hides the command.
    pub program: String,
}

/// A program the right-click menu can offer: one the app knows by itself, or
/// one that registered a command in Windows.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MenuProgram {
    pub id: String,
    pub name: String,
    /// Offered for files and folders.
    pub items: bool,
    /// Offered for a folder's empty space.
    pub space: bool,
}

/// The programs the right-click menu can offer, and the commands registered for
/// every file, for folders and for the empty space. Those for one file type only
/// are not among them.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPrograms {
    pub programs: Vec<MenuProgram>,
    pub commands: Vec<StaticVerb>,
}

/// One item of a Shell extension's menu, as read in the helper process.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionItem {
    pub label: String,
    /// The number the extension gave the command; none for a submenu.
    pub command: Option<u32>,
    pub disabled: bool,
    /// The items of a submenu.
    pub children: Vec<ExtensionItem>,
}

/// The items one extension of a program offers.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ProgramItems {
    /// The `MenuProgram` whose setting shows or hides them.
    pub program: String,
    /// The extension, as `{CLSID}`.
    pub class: String,
    pub items: Vec<ExtensionItem>,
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
                label: "Code".into(),
                program: "verb:code".into()
            })
            .unwrap(),
            r#"{"id":"file|code","label":"Code","program":"verb:code"}"#
        );
    }
}
