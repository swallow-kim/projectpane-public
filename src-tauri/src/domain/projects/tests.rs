use super::*;
const FIXTURE: &str = include_str!("../../../../tests/fixtures/projects/project-v2.json");
const LEGACY: &str = include_str!("../../../../tests/fixtures/projects/project-v1.json");

fn fixture() -> serde_json::Value {
    serde_json::from_str(FIXTURE).unwrap()
}
fn parsed(input: &serde_json::Value) -> Result<Project, ProjectContractError> {
    parse_project(&serde_json::to_vec(input).unwrap())
}
fn session(version: u32) -> serde_json::Value {
    serde_json::json!({
        "schemaVersion": version,
        "projectId": "project-1",
        "projectRevision": 0,
        "revision": 1,
        "workspace": fixture()["preset"],
    })
}

#[test]
fn project_round_trip_when_valid() {
    let input: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let parsed = parse_project(FIXTURE.as_bytes()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), input);
}
#[test]
fn project_rejects_corruption_when_bounded_fields_invalid() {
    for (pointer, value) in [
        ("/revision", serde_json::json!(9007199254740992u64)),
        ("/preset/columns", serde_json::json!(0)),
        ("/preset/panes/0/activeTabId", serde_json::json!("missing")),
        ("/preset/panes/1/id", serde_json::json!("pane-0")),
        ("/preset/panes/1/tabs/0/id", serde_json::json!("tab-0")),
        (
            "/preset/panes/0/tabs/0/path/value",
            serde_json::json!("..\\escape"),
        ),
        ("/rootPath", serde_json::json!("C:relative")),
    ] {
        let mut input: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        *input.pointer_mut(pointer).unwrap() = value;
        assert!(
            parse_project(&serde_json::to_vec(&input).unwrap()).is_err(),
            "{pointer}"
        );
    }
}
#[test]
fn future_schema_is_rejected_when_unknown() {
    assert_eq!(
        parse_project(br#"{"schemaVersion":3}"#).unwrap_err(),
        ProjectContractError::UnsupportedSchema
    );
}
#[test]
fn schema_version_three_is_unsupported_for_project_and_session() {
    let mut project = fixture();
    project["schemaVersion"] = 3.into();
    assert_eq!(
        parsed(&project).unwrap_err(),
        ProjectContractError::UnsupportedSchema
    );
    assert_eq!(
        parse_session(&serde_json::to_vec(&session(3)).unwrap()).unwrap_err(),
        ProjectContractError::UnsupportedSchema
    );
    // The typed values cannot be written with a future version either.
    let mut value = parsed(&fixture()).unwrap();
    value.schema_version = 3;
    assert_eq!(
        serialize_project(&value).unwrap_err(),
        ProjectContractError::UnsupportedSchema
    );
    let mut value = parse_session(&serde_json::to_vec(&session(2)).unwrap()).unwrap();
    value.schema_version = 3;
    assert_eq!(
        serialize_session(&value).unwrap_err(),
        ProjectContractError::UnsupportedSchema
    );
}
#[test]
fn version_one_project_at_revision_zero_upgrades_without_a_preset() {
    let input: serde_json::Value = serde_json::from_str(LEGACY).unwrap();
    assert_eq!(input["schemaVersion"], 1);
    assert_eq!(input["revision"], 0);
    assert!(input["preset"].is_object());
    let project = parse_project(LEGACY.as_bytes()).unwrap();
    assert_eq!(project.schema_version, SCHEMA_VERSION);
    assert_eq!(project.revision, 0);
    assert_eq!(project.preset, None);
    assert_eq!(project.color, None);
    // It is written back as a version 2 document with an explicit null preset.
    let written: serde_json::Value =
        serde_json::from_slice(&serialize_project(&project).unwrap()).unwrap();
    assert_eq!(written["schemaVersion"], 2);
    assert!(written["preset"].is_null());
    assert_eq!(
        parse_project(&serialize_project(&project).unwrap()).unwrap(),
        project
    );
    // The discarded copy is still validated: a corrupt version 1 document stays corrupt.
    let mut corrupt = input;
    corrupt["preset"]["columns"] = 0.into();
    assert_eq!(
        parsed(&corrupt).unwrap_err(),
        ProjectContractError::InvalidDocument
    );
}
#[test]
fn version_one_project_with_a_later_revision_keeps_its_preset() {
    let mut input: serde_json::Value = serde_json::from_str(LEGACY).unwrap();
    input["revision"] = 1.into();
    input["preset"]["columns"] = 65.into();
    let project = parsed(&input).unwrap();
    assert_eq!(project.schema_version, SCHEMA_VERSION);
    assert_eq!(project.revision, 1);
    let preset = project.preset.clone().unwrap();
    assert_eq!(preset.columns, 65.0);
    assert_eq!(preset.layout, 4);
    // Version 1 had no tall side; it reads as left.
    assert_eq!(preset.tall_side, TallSide::Left);
    let mut expected = parsed(&fixture()).unwrap();
    expected.revision = 1;
    expected.preset.as_mut().unwrap().columns = 65.0;
    assert_eq!(project, expected);
    let written: serde_json::Value =
        serde_json::from_slice(&serialize_project(&project).unwrap()).unwrap();
    assert_eq!(written["schemaVersion"], 2);
    assert_eq!(written["preset"]["columns"], 65.0);
    assert_eq!(written["preset"]["tallSide"], "left");
}
#[test]
fn version_two_project_at_revision_zero_keeps_its_preset() {
    let project = parsed(&fixture()).unwrap();
    assert_eq!(project.revision, 0);
    assert!(project.preset.is_some());
}
#[test]
fn version_one_session_upgrades_the_version_only() {
    let current = parse_session(&serde_json::to_vec(&session(2)).unwrap()).unwrap();
    let mut legacy = session(1);
    legacy["workspace"]
        .as_object_mut()
        .unwrap()
        .remove("tallSide");
    let upgraded = parse_session(&serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert_eq!(upgraded.schema_version, SCHEMA_VERSION);
    assert_eq!(upgraded, current);
    let written: serde_json::Value =
        serde_json::from_slice(&serialize_session(&upgraded).unwrap()).unwrap();
    assert_eq!(written, session(2));
}
#[test]
fn preset_key_is_required_but_may_be_null() {
    let mut input = fixture();
    input["preset"] = serde_json::Value::Null;
    let project = parsed(&input).unwrap();
    assert_eq!(project.preset, None);
    assert_eq!(
        serde_json::to_value(&project).unwrap(),
        input,
        "a null preset round-trips"
    );
    input.as_object_mut().unwrap().remove("preset");
    assert_eq!(
        parsed(&input).unwrap_err(),
        ProjectContractError::InvalidDocument
    );
}
#[test]
fn three_pane_layout_round_trips_with_either_tall_side() {
    for (side, expected) in [("left", TallSide::Left), ("right", TallSide::Right)] {
        let mut input = fixture();
        input["preset"]["layout"] = 3.into();
        input["preset"]["activePane"] = 2.into();
        input["preset"]["tallSide"] = side.into();
        let project = parsed(&input).unwrap();
        let preset = project.preset.as_ref().unwrap();
        assert_eq!(preset.layout, 3);
        assert_eq!(preset.active_pane, 2);
        assert_eq!(preset.tall_side, expected);
        assert_eq!(serde_json::to_value(&project).unwrap(), input, "{side}");
        assert_eq!(
            parse_project(&serialize_project(&project).unwrap()).unwrap(),
            project
        );
    }
}
#[test]
fn active_pane_must_be_inside_the_layout() {
    for (layout, active, valid) in [
        (1, 0, true),
        (1, 1, false),
        (2, 1, true),
        (2, 2, false),
        (3, 2, true),
        (3, 3, false),
        (4, 3, true),
        (4, 4, false),
    ] {
        let mut input = fixture();
        input["preset"]["layout"] = layout.into();
        input["preset"]["activePane"] = active.into();
        let result = parsed(&input);
        if valid {
            assert!(result.is_ok(), "layout {layout} active {active}");
        } else {
            assert_eq!(
                result.unwrap_err(),
                ProjectContractError::InvalidDocument,
                "layout {layout} active {active}"
            );
        }
    }
    for layout in [0, 5] {
        let mut input = fixture();
        input["preset"]["layout"] = layout.into();
        assert_eq!(
            parsed(&input).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "layout {layout}"
        );
    }
}
#[test]
fn tall_side_defaults_to_left_and_rejects_unknown_values() {
    let mut input = fixture();
    input["preset"].as_object_mut().unwrap().remove("tallSide");
    assert_eq!(
        parsed(&input).unwrap().preset.unwrap().tall_side,
        TallSide::Left
    );
    for value in [
        serde_json::json!("middle"),
        serde_json::json!("Left"),
        serde_json::json!(""),
        serde_json::json!(null),
        serde_json::json!(0),
    ] {
        let mut input = fixture();
        input["preset"]["tallSide"] = value.clone();
        assert_eq!(
            parsed(&input).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "{value}"
        );
        let mut workspace = fixture()["preset"].clone();
        workspace["tallSide"] = value.clone();
        assert_eq!(
            recover_workspace(&workspace).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "{value}"
        );
        let mut input = session(2);
        input["workspace"]["tallSide"] = value.clone();
        assert_eq!(
            parse_session(&serde_json::to_vec(&input).unwrap()).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "{value}"
        );
    }
}
#[test]
fn project_color_round_trips_and_rejects_unknown_values() {
    for color in PROJECT_COLORS {
        let mut input = fixture();
        input["color"] = color.into();
        let project = parsed(&input).unwrap();
        assert_eq!(project.color.as_deref(), Some(color));
        assert_eq!(serde_json::to_value(&project).unwrap(), input, "{color}");
        assert_eq!(
            parse_project(&serialize_project(&project).unwrap()).unwrap(),
            project
        );
    }
    // The key is optional and reads as no color.
    let mut input = fixture();
    input.as_object_mut().unwrap().remove("color");
    assert_eq!(parsed(&input).unwrap().color, None);
    for value in [
        serde_json::json!("magenta"),
        serde_json::json!("Teal"),
        serde_json::json!(""),
        serde_json::json!("#008080"),
        serde_json::json!(0),
    ] {
        let mut input = fixture();
        input["color"] = value.clone();
        assert_eq!(
            parsed(&input).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "{value}"
        );
    }
    let mut project = parsed(&fixture()).unwrap();
    project.color = Some("magenta".into());
    assert_eq!(
        serialize_project(&project).unwrap_err(),
        ProjectContractError::InvalidDocument
    );
}
#[test]
fn initial_workspace_is_two_valid_panes_at_the_root() {
    let workspace = Workspace::initial();
    workspace.validate().unwrap();
    assert_eq!(workspace.layout, 2);
    assert_eq!(workspace.active_pane, 0);
    assert_eq!(workspace.tall_side, TallSide::Left);
    for pane in &workspace.panes {
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(
            pane.tabs[0].path,
            PathRef::Relative {
                value: String::new()
            }
        );
    }
}

#[test]
fn serialized_payload_is_bounded_even_when_individual_fields_are_valid() {
    let mut project = parse_project(FIXTURE.as_bytes()).unwrap();
    for (i, pane) in project
        .preset
        .as_mut()
        .unwrap()
        .panes
        .iter_mut()
        .enumerate()
    {
        let tab = pane.tabs[0].clone();
        pane.active_tab_id = format!("large-{i}-0");
        pane.tabs = (0..32)
            .map(|j| {
                let mut tab = tab.clone();
                tab.id = format!("large-{i}-{j}");
                tab.scroll.entry_id = Some("x".repeat(2048));
                tab
            })
            .collect();
    }
    assert_eq!(
        serialize_project(&project).unwrap_err(),
        ProjectContractError::PayloadLimit
    );
}

fn tree(id: &str, placement: serde_json::Value, width: u32) -> serde_json::Value {
    serde_json::json!({ "id": id, "placement": placement, "visible": true, "width": width })
}
#[test]
fn folder_trees_of_2_1_0_are_read_but_never_written() {
    // A workspace without trees reads and is written as 2.0.x does.
    let project = parsed(&fixture()).unwrap();
    assert!(project.preset.as_ref().unwrap().trees.is_empty());
    assert_eq!(serde_json::to_value(&project).unwrap(), fixture());

    // 2.1.0 saved its trees here: they are handed to the app, and left out of what is stored.
    let mut input = fixture();
    input["preset"]["trees"] = serde_json::json!([
        tree("tree-window", serde_json::json!({ "kind": "window" }), 240),
        tree(
            "tree-pane-1",
            serde_json::json!({ "kind": "pane", "pane": 1 }),
            160
        ),
    ]);
    let project = parsed(&input).unwrap();
    assert_eq!(serde_json::to_value(&project).unwrap(), input);
    let stored: serde_json::Value =
        serde_json::from_slice(&serialize_project(&project).unwrap()).unwrap();
    assert_eq!(stored, fixture());
    let mut opened = session(2);
    opened["workspace"] = input["preset"].clone();
    let read = parse_session(&serde_json::to_vec(&opened).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), opened);
    let stored: serde_json::Value =
        serde_json::from_slice(&serialize_session(&read).unwrap()).unwrap();
    assert_eq!(stored, session(2));
}
#[test]
fn folder_trees_reject_shared_ids_shared_places_and_bad_values() {
    let window = || serde_json::json!({ "kind": "window" });
    let pane = |pane: u32| serde_json::json!({ "kind": "pane", "pane": pane });
    for trees in [
        serde_json::json!([tree("a", window(), 240), tree("a", pane(0), 240)]),
        serde_json::json!([tree("a", window(), 240), tree("b", window(), 240)]),
        serde_json::json!([tree("a", pane(2), 240), tree("b", pane(2), 240)]),
        serde_json::json!([tree("a", pane(4), 240)]),
        serde_json::json!([tree("", window(), 240)]),
        serde_json::json!([tree("a", window(), 159)]),
        serde_json::json!([tree("a", window(), 601)]),
        serde_json::json!([tree("a", serde_json::json!({ "kind": "floating" }), 240)]),
        serde_json::json!([tree(
            "a",
            serde_json::json!({ "kind": "window", "pane": 0 }),
            240
        )]),
        serde_json::json!([{ "id": "a", "placement": window(), "width": 240 }]),
        serde_json::json!(null),
    ] {
        let mut input = fixture();
        input["preset"]["trees"] = trees.clone();
        assert_eq!(
            parsed(&input).unwrap_err(),
            ProjectContractError::InvalidDocument,
            "{trees}"
        );
    }
}
