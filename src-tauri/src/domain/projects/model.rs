use crate::domain::ListingView;
use serde::{Deserialize, Serialize};

// Wire models are intentionally constructible; use bounded parse/serialize APIs at storage boundaries.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    #[serde(deserialize_with = "integer")]
    pub schema_version: u32,
    pub id: String,
    #[serde(deserialize_with = "integer")]
    pub revision: u64,
    pub name: String,
    pub root_path: String,
    /// `None` until the person saves one: a project without a saved preset has nothing to restore.
    #[serde(deserialize_with = "Option::deserialize")]
    pub preset: Option<Workspace>,
    /// One of `PROJECT_COLORS`; `None` follows the Windows accent color.
    #[serde(default)]
    pub color: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Session {
    #[serde(deserialize_with = "integer")]
    pub schema_version: u32,
    pub project_id: String,
    #[serde(deserialize_with = "integer")]
    pub project_revision: u64,
    #[serde(deserialize_with = "integer")]
    pub revision: u64,
    pub workspace: Workspace,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    #[serde(deserialize_with = "integer")]
    pub schema_version: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_project_id: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Workspace {
    #[serde(deserialize_with = "integer")]
    pub layout: u8,
    pub columns: f64,
    pub rows: f64,
    #[serde(deserialize_with = "integer")]
    pub active_pane: usize,
    /// Which column holds the tall pane of the three-pane layout. Kept for the other layouts too.
    #[serde(default)]
    pub tall_side: TallSide,
    pub panes: [Pane; 4],
    /// Folder trees, as 2.1.0 saved them. They are read, so the app can take them
    /// over into its view settings, and never written again (see `serialize_project`):
    /// 2.0.x refuses a workspace that holds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trees: Vec<TreePanel>,
}
/// One folder tree of the window: where it is and how it is drawn.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreePanel {
    pub id: String,
    pub placement: TreePlacement,
    pub visible: bool,
    /// Pixels at 100 % scale.
    #[serde(deserialize_with = "integer")]
    pub width: u32,
}
/// Where a tree sits, which is also what it follows: `Window` is the one beside
/// the panes and follows the active pane; `Pane` sits inside a pane and follows
/// that pane. The app draws only `Window` so far and keeps the others as they are.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TreePlacement {
    Window {},
    Pane {
        #[serde(deserialize_with = "integer")]
        pane: usize,
    },
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TallSide {
    #[default]
    Left,
    Right,
}
impl Workspace {
    /// What a project without a session or preset opens with: two panes at the project root.
    pub fn initial() -> Self {
        let pane = |index: usize| Pane {
            id: format!("pane-{index}"),
            active_tab_id: format!("tab-{index}"),
            tabs: vec![Tab {
                id: format!("tab-{index}"),
                path: PathRef::Relative {
                    value: String::new(),
                },
                view: ListingView::default(),
                scroll: Scroll {
                    entry_id: None,
                    index: 0,
                    intra_row_offset: 0.0,
                    focus_id: None,
                },
            }],
        };
        Self {
            layout: 2,
            columns: 50.0,
            rows: 50.0,
            active_pane: 0,
            tall_side: TallSide::Left,
            panes: [pane(0), pane(1), pane(2), pane(3)],
            trees: Vec::new(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pane {
    pub id: String,
    pub active_tab_id: String,
    pub tabs: Vec<Tab>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub path: PathRef,
    pub view: ListingView,
    pub scroll: Scroll,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum PathRef {
    Relative { value: String },
    Absolute { value: String },
    Empty { value: String },
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scroll {
    #[serde(deserialize_with = "Option::deserialize")]
    pub entry_id: Option<String>,
    #[serde(deserialize_with = "integer")]
    pub index: u32,
    pub intra_row_offset: f64,
    /// The focused entry of the tab's list, absent when none is focused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_id: Option<String>,
}

fn integer<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: TryFrom<u64>,
{
    let number = serde_json::Number::deserialize(deserializer)?;
    let integer = number
        .as_u64()
        .or_else(|| {
            number
                .as_f64()
                .filter(|value| value.is_finite() && value.fract() == 0.0)
                .and_then(|value| {
                    if value == 0.0 {
                        Some(0)
                    } else {
                        value.to_string().parse::<u64>().ok()
                    }
                })
        })
        .filter(|value| *value <= super::MAX_SAFE_REVISION);
    integer
        .and_then(|value| T::try_from(value).ok())
        .ok_or_else(|| serde::de::Error::custom("invalid_document"))
}
