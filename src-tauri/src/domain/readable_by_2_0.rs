//! What 2.1 and later store must stay readable by 2.0.x, so going back loses nothing.
//! 2.0.x refuses a whole document over one field or kind it does not know. These lists
//! are what 2.0.2 knows: do not add to them. Keep new state out of these documents
//! (see `tree-storage.ts` and `OperationPlan::journaled`), or raise the schema version
//! and say in the upgrade notes that there is no way back.
use super::{EntryKind, ListingView, SortColumn, SortDirection, operations::*, projects::*};
use serde_json::Value;
use std::collections::BTreeSet;

/// Every field of a document, with `[]` for the items of a list.
fn fields(value: &Value, at: &str, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                let path = format!("{at}/{key}");
                fields(value, &path, found);
                found.insert(path);
            }
        }
        Value::Array(items) => {
            for item in items {
                fields(item, &format!("{at}[]"), found);
            }
        }
        _ => {}
    }
}
fn unknown(bytes: &[u8], prefixes: &[(&str, &[&str])]) -> Vec<String> {
    let known: BTreeSet<String> = prefixes
        .iter()
        .flat_map(|(at, names)| names.iter().map(move |name| format!("{at}/{name}")))
        .collect();
    let mut found = BTreeSet::new();
    fields(&serde_json::from_slice(bytes).unwrap(), "", &mut found);
    found.difference(&known).cloned().collect()
}

const WORKSPACE: &[&str] = &[
    "layout",
    "columns",
    "rows",
    "activePane",
    "tallSide",
    "panes",
];
const PANE: &[&str] = &["id", "activeTabId", "tabs"];
const TAB: &[&str] = &["id", "path", "view", "scroll"];
const PATH: &[&str] = &["kind", "value"];
const VIEW: &[&str] = &["sort", "direction", "foldersFirst", "filter"];
const SCROLL: &[&str] = &["entryId", "index", "intraRowOffset", "focusId"];

/// A workspace with everything in it. Written out in full, so a new field has to be
/// put in here too and is then checked below.
fn workspace() -> Workspace {
    let pane = |index: usize| Pane {
        id: format!("pane-{index}"),
        active_tab_id: format!("tab-{index}"),
        tabs: vec![Tab {
            id: format!("tab-{index}"),
            path: PathRef::Relative {
                value: "src".into(),
            },
            view: ListingView {
                sort: SortColumn::Name,
                direction: SortDirection::Desc,
                folders_first: false,
                filter: "a".into(),
            },
            scroll: Scroll {
                entry_id: Some("a".into()),
                index: 3,
                intra_row_offset: 1.0,
                focus_id: Some("b".into()),
            },
        }],
    };
    Workspace {
        layout: 3,
        columns: 40.0,
        rows: 60.0,
        active_pane: 1,
        tall_side: TallSide::Right,
        panes: [pane(0), pane(1), pane(2), pane(3)],
        trees: vec![TreePanel {
            id: "tree-window".into(),
            placement: TreePlacement::Window {},
            visible: true,
            width: 240,
        }],
    }
}

#[test]
fn stored_projects_and_sessions_hold_only_fields_2_0_2_knows() {
    let project = Project {
        schema_version: 2,
        id: "project-1".into(),
        revision: 4,
        name: "Example".into(),
        root_path: r"C:\work".into(),
        preset: Some(workspace()),
        color: Some("teal".into()),
    };
    let top: &[&str] = &[
        "schemaVersion",
        "id",
        "revision",
        "name",
        "rootPath",
        "preset",
        "color",
    ];
    assert_eq!(
        unknown(
            &serialize_project(&project).unwrap(),
            &[
                ("", top),
                ("/preset", WORKSPACE),
                ("/preset/panes[]", PANE),
                ("/preset/panes[]/tabs[]", TAB),
                ("/preset/panes[]/tabs[]/path", PATH),
                ("/preset/panes[]/tabs[]/view", VIEW),
                ("/preset/panes[]/tabs[]/scroll", SCROLL),
            ]
        ),
        Vec::<String>::new()
    );
    let session = Session {
        schema_version: 2,
        project_id: "project-1".into(),
        project_revision: 4,
        revision: 9,
        workspace: workspace(),
    };
    let top: &[&str] = &[
        "schemaVersion",
        "projectId",
        "projectRevision",
        "revision",
        "workspace",
    ];
    assert_eq!(
        unknown(
            &serialize_session(&session).unwrap(),
            &[
                ("", top),
                ("/workspace", WORKSPACE),
                ("/workspace/panes[]", PANE),
                ("/workspace/panes[]/tabs[]", TAB),
                ("/workspace/panes[]/tabs[]/path", PATH),
                ("/workspace/panes[]/tabs[]/view", VIEW),
                ("/workspace/panes[]/tabs[]/scroll", SCROLL),
            ]
        ),
        Vec::<String>::new()
    );
}

/// The fields 2.0.2 reads for an action; `None` for an action it does not know.
/// No catch-all, so a new action has to be decided here.
fn known_action(action: &PreparedAction) -> Option<&'static [&'static str]> {
    Some(match action {
        PreparedAction::Archive { .. } => &[
            "kind",
            "roots",
            "descendants",
            "destination",
            "name",
            "extract",
        ],
        PreparedAction::NewFolder { .. } => &["kind", "parent", "name"],
        PreparedAction::Rename { .. } => &["kind", "source", "name"],
        PreparedAction::Copy { .. } | PreparedAction::Move { .. } => {
            &["kind", "sources", "destination"]
        }
        PreparedAction::CopySkipExisting { .. } => &["kind", "sources", "destination", "skipped"],
        PreparedAction::CopyAs { .. } => &["kind", "source", "destination", "name"],
        PreparedAction::CopyTree { .. } | PreparedAction::MoveTree { .. } => {
            &["kind", "roots", "descendants", "destination"]
        }
        PreparedAction::Recycle { .. } => &["kind", "sources"],
        PreparedAction::RecycleBatch { .. } => &["kind", "roots", "descendants"],
        PreparedAction::RecycleTree { .. } => &["kind", "root", "descendants"],
        PreparedAction::NewFile { .. } => return None,
    })
}

#[test]
fn the_operation_log_holds_only_actions_2_0_2_knows() {
    let one = || OperationSource {
        path: r"C:\work\a".into(),
        kind: EntryKind::Folder,
        volume: 1,
        file_index: 1,
    };
    let name = || "a".to_owned();
    for action in [
        PreparedAction::Archive {
            roots: vec![one()],
            descendants: vec![one()],
            destination: one(),
            name: name(),
            extract: false,
        },
        PreparedAction::NewFolder {
            parent: one(),
            name: name(),
        },
        PreparedAction::NewFile {
            parent: one(),
            name: name(),
        },
        PreparedAction::Rename {
            source: one(),
            name: name(),
        },
        PreparedAction::Copy {
            sources: vec![one()],
            destination: one(),
        },
        PreparedAction::CopySkipExisting {
            sources: vec![one()],
            destination: one(),
            skipped: vec![SkipExistingTarget {
                source: name(),
                target: one(),
            }],
        },
        PreparedAction::CopyAs {
            source: one(),
            destination: one(),
            name: name(),
        },
        PreparedAction::CopyTree {
            roots: vec![one()],
            descendants: vec![one()],
            destination: one(),
        },
        PreparedAction::Move {
            sources: vec![one()],
            destination: one(),
        },
        PreparedAction::MoveTree {
            roots: vec![one()],
            descendants: vec![one()],
            destination: one(),
        },
        PreparedAction::Recycle {
            sources: vec![one()],
        },
        PreparedAction::RecycleBatch {
            roots: vec![one()],
            descendants: vec![one()],
        },
        PreparedAction::RecycleTree {
            root: one(),
            descendants: vec![one()],
        },
    ] {
        let known = known_action(&action);
        let intent = OperationIntent {
            schema_version: 1,
            id: "run-1".into(),
            plan: OperationPlan {
                project_id: Some("project-1".into()),
                action,
            },
        };
        assert_eq!(intent.plan.journaled(), known.is_some(), "{intent:?}");
        let Some(known) = known else { continue };
        let source: &[&str] = &["path", "kind", "volume", "fileIndex"];
        let mut allowed = vec![
            ("", ["schemaVersion", "id", "plan"].as_slice()),
            ("/plan", &["projectId", "action"]),
            ("/plan/action", known),
            ("/plan/action/skipped[]", &["source", "target"]),
            ("/plan/action/skipped[]/target", source),
        ];
        for at in ["parent", "source", "destination", "root"] {
            allowed.push((format!("/plan/action/{at}").leak(), source));
        }
        for at in ["sources", "roots", "descendants"] {
            allowed.push((format!("/plan/action/{at}[]").leak(), source));
        }
        assert_eq!(
            unknown(&serde_json::to_vec(&intent).unwrap(), &allowed),
            Vec::<String>::new()
        );
    }
}
