use super::*;

fn with_columns(preset: &Workspace, columns: f64) -> Workspace {
    let mut workspace = preset.clone();
    workspace.columns = columns;
    workspace
}
fn save_preset(
    service: &ProjectService,
    id: &str,
    revision: u64,
    workspace: &Workspace,
) -> Metadata {
    service
        .save_preset(PresetRequest {
            project_id: id.into(),
            expected_revision: revision,
            workspace: workspace.clone(),
        })
        .unwrap()
}
fn save_session(
    service: &ProjectService,
    id: &str,
    project_revision: u64,
    session_revision: u64,
    workspace: &Workspace,
) -> Result<SessionSaved, ProjectError> {
    service.save_session(SessionRequest {
        project_id: id.into(),
        expected_project_revision: project_revision,
        expected_session_revision: session_revision,
        workspace: workspace.clone(),
    })
}
fn listed(service: &ProjectService, id: &str) -> Metadata {
    service
        .list()
        .unwrap()
        .projects
        .into_iter()
        .find(|project| project.id == id)
        .unwrap()
}

#[test]
fn create_without_workspace_has_no_preset_and_opens_the_initial_workspace() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, _preset) = fixture();
    let created = create(&service);
    let id = created.project.id.clone();
    assert!(!created.project.has_preset);
    assert_eq!(created.project.color, None);
    assert_eq!(created.project.revision, 0);
    assert_eq!(created.workspace, Workspace::initial());
    assert_eq!(created.source, Source::Preset);
    assert_eq!(created.session_revision, 0);
    assert!(!created.read_only);
    assert!(created.warnings.is_empty());
    // On disk: a version 2 document with an explicit null preset, and no session.
    let written = read_json(&document(&directory, &id, "project"));
    assert_eq!(written["schemaVersion"], 2);
    assert!(written["preset"].is_null());
    assert!(written["color"].is_null());
    assert!(!document(&directory, &id, "session").exists());
    assert_eq!(listed(&service, &id), created.project);

    let failure = load(&service, &id, Source::Preset).unwrap_err();
    assert_eq!(failure.code, "no_preset");
    let opened = load(&service, &id, Source::Session).unwrap();
    assert_eq!(opened.project, created.project);
    assert_eq!(opened.workspace, Workspace::initial());
    assert_eq!(opened.source, Source::Preset);
    assert_eq!(opened.session_revision, 0);
    assert!(!opened.read_only);
    // Nothing was written by opening it.
    assert!(!document(&directory, &id, "session").exists());
    assert!(read_json(&document(&directory, &id, "project"))["preset"].is_null());
}

#[test]
fn create_with_workspace_writes_the_first_session_and_no_preset() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 62.0);
    let created = service
        .create(CreateRequest {
            name: "working".into(),
            root_path: "C:\\source".into(),
            color: None,
            workspace: Some(working.clone()),
        })
        .unwrap();
    let id = created.project.id.clone();
    assert!(!created.project.has_preset);
    assert_eq!(created.project.revision, 0);
    assert_eq!(created.workspace, working);
    assert_eq!(created.source, Source::Session);
    assert_eq!(created.session_revision, 1);
    assert!(!created.read_only);
    assert!(read_json(&document(&directory, &id, "project"))["preset"].is_null());
    let session =
        parse_session(&std::fs::read(document(&directory, &id, "session")).unwrap()).unwrap();
    assert_eq!(
        session,
        Session {
            schema_version: SCHEMA_VERSION,
            project_id: id.clone(),
            project_revision: 0,
            revision: 1,
            workspace: working.clone(),
        }
    );
    assert_eq!(
        read_json(&document(&directory, &id, "session"))["schemaVersion"],
        2
    );

    let opened = load(&service, &id, Source::Session).unwrap();
    assert_eq!(opened.workspace, working);
    assert_eq!(opened.source, Source::Session);
    assert_eq!(opened.session_revision, 1);
    assert!(!opened.read_only);
    assert!(opened.warnings.is_empty());
    assert!(!opened.project.has_preset);
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap_err().code,
        "no_preset"
    );
    // The first session takes part in compare-and-swap like any other.
    assert_eq!(
        save_session(&service, &id, 0, 0, &preset).unwrap_err().code,
        "revision_conflict"
    );
    let saved = save_session(&service, &id, 0, 1, &preset).unwrap();
    assert_eq!(saved.session_revision, 2);
    assert!(!listed(&service, &id).has_preset);
}

#[test]
fn save_preset_then_delete_preset_round_trip() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let id = create(&service).project.id;
    let working = with_columns(&preset, 33.0);
    save_session(&service, &id, 0, 0, &working).unwrap();

    let saved = save_preset(&service, &id, 0, &preset);
    assert!(saved.has_preset);
    assert_eq!(saved.revision, 1);
    assert_eq!(listed(&service, &id), saved);
    let restored = load(&service, &id, Source::Preset).unwrap();
    assert_eq!(restored.workspace, preset);
    assert_eq!(restored.source, Source::Preset);
    assert_eq!(restored.project, saved);
    assert!(!restored.read_only);
    assert_eq!(
        parse_project(&std::fs::read(document(&directory, &id, "project")).unwrap())
            .unwrap()
            .preset,
        Some(preset.clone())
    );

    // A stale delete changes nothing.
    let stale = service
        .delete_preset(RemoveRequest {
            project_id: id.clone(),
            expected_revision: 0,
        })
        .unwrap_err();
    assert_eq!(stale.code, "revision_conflict");
    assert_eq!(listed(&service, &id), saved);

    let deleted = service
        .delete_preset(RemoveRequest {
            project_id: id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(!deleted.has_preset);
    assert_eq!(deleted.revision, 2);
    assert_eq!(deleted.name, saved.name);
    assert_eq!(listed(&service, &id), deleted);
    assert!(read_json(&document(&directory, &id, "project"))["preset"].is_null());
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap_err().code,
        "no_preset"
    );

    // A second delete fails and leaves the revision alone.
    let before = std::fs::read(document(&directory, &id, "project")).unwrap();
    let again = service
        .delete_preset(RemoveRequest {
            project_id: id.clone(),
            expected_revision: 2,
        })
        .unwrap_err();
    assert_eq!(again.code, "no_preset");
    assert_eq!(
        std::fs::read(document(&directory, &id, "project")).unwrap(),
        before
    );
    assert_eq!(listed(&service, &id).revision, 2);

    // The working state was never touched, and can still be saved.
    let opened = load(&service, &id, Source::Session).unwrap();
    assert_eq!(opened.workspace, working);
    assert_eq!(opened.source, Source::Session);
    assert_eq!(opened.session_revision, 1);
    assert!(!opened.read_only);
    save_session(&service, &id, 2, 1, &working).unwrap();
    // A preset can be saved again afterwards.
    let resaved = save_preset(&service, &id, 2, &working);
    assert!(resaved.has_preset);
    assert_eq!(resaved.revision, 3);
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap().workspace,
        working
    );
}

#[test]
fn delete_preset_rejects_unknown_projects() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (_directory, service, _preset) = fixture();
    create(&service);
    for id in ["00000000-0000-4000-8000-000000000000", "../../outside"] {
        assert!(
            service
                .delete_preset(RemoveRequest {
                    project_id: id.into(),
                    expected_revision: 0,
                })
                .is_err()
        );
        assert!(
            service
                .set_color(ColorRequest {
                    project_id: id.into(),
                    expected_revision: 0,
                    color: None,
                })
                .is_err()
        );
    }
}

#[test]
fn create_stores_a_chosen_color_and_rejects_unknown_colors_like_set_color() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, _preset) = fixture();
    let request = |color: &str| CreateRequest {
        name: "colored".into(),
        root_path: "C:\\colored".into(),
        color: Some(color.into()),
        workspace: None,
    };
    for color in PROJECT_COLORS {
        let created = service.create(request(color)).unwrap();
        let id = created.project.id.clone();
        // One write: the new project has the color at revision 0, without a preset or session.
        assert_eq!(created.project.color.as_deref(), Some(color));
        assert_eq!(created.project.revision, 0);
        assert!(!created.project.has_preset);
        assert_eq!(created.workspace, Workspace::initial());
        assert_eq!(
            read_json(&document(&directory, &id, "project"))["color"],
            color
        );
        assert!(!document(&directory, &id, "session").exists());
        let reopened = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
        assert_eq!(listed(&reopened, &id), created.project);
    }
    let count = service.list().unwrap().projects.len();
    assert_eq!(count, PROJECT_COLORS.len());
    // The same colors set_color refuses are refused here, and nothing is added.
    for color in ["magenta", "Teal", "", "#008080"] {
        let invalid = service.create(request(color)).unwrap_err();
        assert_eq!(invalid.code, "invalid_document", "{color}");
    }
    assert_eq!(service.list().unwrap().projects.len(), count);
}

#[test]
fn set_color_persists_bumps_the_revision_and_rejects_unknown_colors() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let created = create_with_preset(&service, preset.clone());
    let id = created.project.id.clone();
    assert_eq!(created.project.color, None);

    let colored = service
        .set_color(ColorRequest {
            project_id: id.clone(),
            expected_revision: 1,
            color: Some("teal".into()),
        })
        .unwrap();
    assert_eq!(colored.color.as_deref(), Some("teal"));
    assert_eq!(colored.revision, 2);
    assert!(colored.has_preset);
    assert_eq!(
        read_json(&document(&directory, &id, "project"))["color"],
        "teal"
    );
    // A fresh service instance reads it back from disk.
    let reopened = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
    assert_eq!(listed(&reopened, &id), colored);
    let loaded = load(&reopened, &id, Source::Preset).unwrap();
    assert_eq!(loaded.project, colored);
    assert_eq!(loaded.workspace, preset);

    let stale = service
        .set_color(ColorRequest {
            project_id: id.clone(),
            expected_revision: 1,
            color: Some("blue".into()),
        })
        .unwrap_err();
    assert_eq!(stale.code, "revision_conflict");
    let before = std::fs::read(document(&directory, &id, "project")).unwrap();
    for color in ["magenta", "Teal", "", "#008080"] {
        let invalid = service
            .set_color(ColorRequest {
                project_id: id.clone(),
                expected_revision: 2,
                color: Some(color.into()),
            })
            .unwrap_err();
        assert_eq!(invalid.code, "invalid_document", "{color}");
    }
    assert_eq!(
        std::fs::read(document(&directory, &id, "project")).unwrap(),
        before
    );
    assert_eq!(listed(&service, &id), colored);

    for (revision, color) in PROJECT_COLORS.into_iter().enumerate() {
        let revision = 2 + revision as u64;
        let changed = service
            .set_color(ColorRequest {
                project_id: id.clone(),
                expected_revision: revision,
                color: Some(color.into()),
            })
            .unwrap();
        assert_eq!(changed.color.as_deref(), Some(color));
        assert_eq!(changed.revision, revision + 1);
    }
    let revision = 2 + PROJECT_COLORS.len() as u64;
    let cleared = service
        .set_color(ColorRequest {
            project_id: id.clone(),
            expected_revision: revision,
            color: None,
        })
        .unwrap();
    assert_eq!(cleared.color, None);
    assert_eq!(cleared.revision, revision + 1);
    assert!(cleared.has_preset);
    assert!(read_json(&document(&directory, &id, "project"))["color"].is_null());
    // Color changes are project revisions: the next session save must name the new one.
    assert_eq!(
        save_session(&service, &id, 1, 0, &preset).unwrap_err().code,
        "revision_conflict"
    );
    save_session(&service, &id, revision + 1, 0, &preset).unwrap();
}

#[test]
fn create_takes_a_color() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, _preset) = fixture();
    let created = service
        .create(CreateRequest {
            name: "colored".into(),
            root_path: "C:\\source".into(),
            color: Some("violet".into()),
            workspace: None,
        })
        .unwrap();
    assert_eq!(created.project.color.as_deref(), Some("violet"));
    assert!(!created.project.has_preset);
    assert_eq!(
        read_json(&document(&directory, &created.project.id, "project"))["color"],
        "violet"
    );
    assert_eq!(listed(&service, &created.project.id), created.project);
}

#[test]
fn presets_of_two_projects_are_independent() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (_directory, service, preset) = fixture();
    let a = create(&service).project.id;
    let b = create(&service).project.id;
    let first = with_columns(&preset, 30.0);
    let second = with_columns(&preset, 70.0);

    save_preset(&service, &a, 0, &first);
    assert!(listed(&service, &a).has_preset);
    assert!(!listed(&service, &b).has_preset);
    assert_eq!(listed(&service, &b).revision, 0);
    assert_eq!(load(&service, &a, Source::Preset).unwrap().workspace, first);
    assert_eq!(
        load(&service, &b, Source::Preset).unwrap_err().code,
        "no_preset"
    );

    save_preset(&service, &b, 0, &second);
    assert_eq!(load(&service, &a, Source::Preset).unwrap().workspace, first);
    assert_eq!(
        load(&service, &b, Source::Preset).unwrap().workspace,
        second
    );

    service
        .delete_preset(RemoveRequest {
            project_id: a.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert_eq!(
        load(&service, &a, Source::Preset).unwrap_err().code,
        "no_preset"
    );
    let kept = load(&service, &b, Source::Preset).unwrap();
    assert_eq!(kept.workspace, second);
    assert_eq!(kept.project.revision, 1);
    assert!(kept.project.has_preset);
}

#[test]
fn duplicate_copies_preset_color_and_working_state() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 71.0);
    let source = service
        .create(CreateRequest {
            name: "source".into(),
            root_path: "C:\\source".into(),
            color: Some("violet".into()),
            workspace: None,
        })
        .unwrap()
        .project
        .id;
    save_preset(&service, &source, 0, &preset);
    save_session(&service, &source, 1, 0, &working).unwrap();
    let source_project = std::fs::read(document(&directory, &source, "project")).unwrap();
    let source_session = std::fs::read(document(&directory, &source, "session")).unwrap();

    let stale = service
        .duplicate(NameRequest {
            project_id: source.clone(),
            expected_revision: 0,
            name: "copy".into(),
        })
        .unwrap_err();
    assert_eq!(stale.code, "revision_conflict");
    let copy = service
        .duplicate(NameRequest {
            project_id: source.clone(),
            expected_revision: 1,
            name: "copy".into(),
        })
        .unwrap();
    let id = copy.project.id.clone();
    assert_ne!(id, source);
    assert_eq!(copy.project.name, "copy");
    assert_eq!(copy.project.root_path, "C:\\source");
    assert_eq!(copy.project.revision, 0);
    assert_eq!(copy.project.color.as_deref(), Some("violet"));
    assert!(copy.project.has_preset);
    // It opens with the source's working state, stored as its own first session.
    assert_eq!(copy.workspace, working);
    assert_eq!(copy.source, Source::Session);
    assert_eq!(copy.session_revision, 1);
    assert!(!copy.read_only);
    let opened = load(&service, &id, Source::Session).unwrap();
    assert_eq!(opened.workspace, working);
    assert_eq!(opened.session_revision, 1);
    assert_eq!(opened.project, copy.project);
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap().workspace,
        preset
    );
    save_session(&service, &id, 0, 1, &preset).unwrap();

    // The source is untouched, and the two are independent afterwards.
    assert_eq!(
        std::fs::read(document(&directory, &source, "project")).unwrap(),
        source_project
    );
    assert_eq!(
        std::fs::read(document(&directory, &source, "session")).unwrap(),
        source_session
    );
    service
        .delete_preset(RemoveRequest {
            project_id: id.clone(),
            expected_revision: 0,
        })
        .unwrap();
    service
        .set_color(ColorRequest {
            project_id: id,
            expected_revision: 1,
            color: None,
        })
        .unwrap();
    let original = load(&service, &source, Source::Preset).unwrap();
    assert_eq!(original.workspace, preset);
    assert_eq!(original.project.color.as_deref(), Some("violet"));
    assert_eq!(
        load(&service, &source, Source::Session).unwrap().workspace,
        working
    );
}

#[test]
fn duplicate_without_a_usable_session_opens_with_the_preset_or_initial_workspace() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    // No preset, no session: the copy is as bare as the source.
    let bare = create(&service).project.id;
    let copy = service
        .duplicate(NameRequest {
            project_id: bare,
            expected_revision: 0,
            name: "bare copy".into(),
        })
        .unwrap();
    assert!(!copy.project.has_preset);
    assert_eq!(copy.project.color, None);
    assert_eq!(copy.workspace, Workspace::initial());
    assert_eq!(copy.source, Source::Preset);
    assert_eq!(copy.session_revision, 0);
    assert!(!document(&directory, &copy.project.id, "session").exists());
    assert_eq!(
        load(&service, &copy.project.id, Source::Preset)
            .unwrap_err()
            .code,
        "no_preset"
    );

    // A preset but no session: the copy opens with the preset and writes no session.
    let source = create_with_preset(&service, preset.clone()).project.id;
    let copy = service
        .duplicate(NameRequest {
            project_id: source.clone(),
            expected_revision: 1,
            name: "preset copy".into(),
        })
        .unwrap();
    assert!(copy.project.has_preset);
    assert_eq!(copy.workspace, preset);
    assert_eq!(copy.source, Source::Preset);
    assert_eq!(copy.session_revision, 0);
    assert!(!document(&directory, &copy.project.id, "session").exists());

    // A session written for a later project revision is not a usable working state.
    let ahead = Session {
        schema_version: SCHEMA_VERSION,
        project_id: source.clone(),
        project_revision: 2,
        revision: 1,
        workspace: with_columns(&preset, 44.0),
    };
    std::fs::write(
        document(&directory, &source, "session"),
        serialize_session(&ahead).unwrap(),
    )
    .unwrap();
    let copy = service
        .duplicate(NameRequest {
            project_id: source.clone(),
            expected_revision: 1,
            name: "ahead copy".into(),
        })
        .unwrap();
    assert_eq!(copy.workspace, preset);
    assert_eq!(copy.source, Source::Preset);
    assert!(!document(&directory, &copy.project.id, "session").exists());

    // Neither is one this version cannot read; it stays byte-identical.
    let future = br#"{"schemaVersion":3,"futureSessionField":true}"#;
    std::fs::write(document(&directory, &source, "session"), future).unwrap();
    let copy = service
        .duplicate(NameRequest {
            project_id: source.clone(),
            expected_revision: 1,
            name: "future copy".into(),
        })
        .unwrap();
    assert!(copy.project.has_preset);
    assert_eq!(copy.workspace, preset);
    assert_eq!(copy.source, Source::Preset);
    assert_eq!(copy.session_revision, 0);
    assert!(!document(&directory, &copy.project.id, "session").exists());
    assert_eq!(
        std::fs::read(document(&directory, &source, "session")).unwrap(),
        future
    );
}

#[test]
fn version_one_documents_load_and_are_rewritten_as_version_two() {
    let _guard = TEST_LOCK.lock().unwrap();
    let legacy: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/projects/project-v1.json"
    ))
    .unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 58.0);
    let id = service
        .create(CreateRequest {
            name: "legacy".into(),
            root_path: "C:\\source".into(),
            color: None,
            workspace: Some(working.clone()),
        })
        .unwrap()
        .project
        .id;
    let project_path = document(&directory, &id, "project");
    let session_path = document(&directory, &id, "session");
    // Version 1 on disk: a preset that was only ever the creation-time copy
    // (revision 0), no color, and workspaces without a tall side.
    let mut project = read_json(&project_path);
    project["schemaVersion"] = 1.into();
    project.as_object_mut().unwrap().remove("color");
    project["preset"] = legacy["preset"].clone();
    write_json(&project_path, &project);
    let mut session = read_json(&session_path);
    session["schemaVersion"] = 1.into();
    session["workspace"]
        .as_object_mut()
        .unwrap()
        .remove("tallSide");
    write_json(&session_path, &session);

    let listed_project = listed(&service, &id);
    assert!(!listed_project.has_preset);
    assert_eq!(listed_project.revision, 0);
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap_err().code,
        "no_preset"
    );
    let opened = load(&service, &id, Source::Session).unwrap();
    assert!(!opened.read_only);
    assert!(opened.warnings.is_empty());
    assert_eq!(opened.workspace, working);
    assert_eq!(opened.source, Source::Session);
    assert_eq!(opened.session_revision, 1);
    // Reading alone rewrites nothing.
    assert_eq!(read_json(&project_path)["schemaVersion"], 1);
    assert_eq!(read_json(&session_path)["schemaVersion"], 1);

    // The next session save writes version 2.
    let saved = save_session(&service, &id, 0, 1, &working).unwrap();
    assert_eq!(saved.session_revision, 2);
    let written = read_json(&session_path);
    assert_eq!(written["schemaVersion"], 2);
    assert_eq!(written["revision"], 2);
    assert_eq!(written["workspace"]["tallSide"], "left");
    assert_eq!(read_json(&project_path)["schemaVersion"], 1);

    // The next project write does the same, without inventing a preset.
    let renamed = service
        .rename(NameRequest {
            project_id: id.clone(),
            expected_revision: 0,
            name: "current".into(),
        })
        .unwrap();
    assert_eq!(renamed.revision, 1);
    assert!(!renamed.has_preset);
    let written = read_json(&project_path);
    assert_eq!(written["schemaVersion"], 2);
    assert!(written["preset"].is_null());
    assert!(written["color"].is_null());
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap_err().code,
        "no_preset"
    );
    assert_eq!(
        load(&service, &id, Source::Session).unwrap().workspace,
        working
    );
}

#[test]
fn version_one_project_with_a_later_revision_keeps_its_preset_through_writes() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let created = create_with_preset(&service, with_columns(&preset, 36.0));
    let id = created.project.id;
    let path = document(&directory, &id, "project");
    let mut project = read_json(&path);
    assert_eq!(project["revision"], 1);
    project["schemaVersion"] = 1.into();
    project.as_object_mut().unwrap().remove("color");
    project["preset"]
        .as_object_mut()
        .unwrap()
        .remove("tallSide");
    write_json(&path, &project);

    let listed_project = listed(&service, &id);
    assert!(listed_project.has_preset);
    assert_eq!(listed_project.revision, 1);
    let restored = load(&service, &id, Source::Preset).unwrap();
    assert!(!restored.read_only);
    assert_eq!(restored.workspace, with_columns(&preset, 36.0));
    assert_eq!(read_json(&path)["schemaVersion"], 1);

    let colored = service
        .set_color(ColorRequest {
            project_id: id.clone(),
            expected_revision: 1,
            color: Some("amber".into()),
        })
        .unwrap();
    assert_eq!(colored.revision, 2);
    assert!(colored.has_preset);
    let written = read_json(&path);
    assert_eq!(written["schemaVersion"], 2);
    assert_eq!(written["color"], "amber");
    assert_eq!(written["preset"]["columns"], 36.0);
    assert_eq!(written["preset"]["tallSide"], "left");
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap().workspace,
        with_columns(&preset, 36.0)
    );
}

#[test]
fn three_pane_workspace_with_a_right_tall_side_survives_preset_and_session() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (_directory, service, preset) = fixture();
    let mut three = preset;
    three.layout = 3;
    three.active_pane = 2;
    three.tall_side = TallSide::Right;
    let id = create(&service).project.id;
    save_preset(&service, &id, 0, &three);
    let mut working = three.clone();
    working.tall_side = TallSide::Left;
    working.active_pane = 1;
    save_session(&service, &id, 1, 0, &working).unwrap();
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap().workspace,
        three
    );
    assert_eq!(
        load(&service, &id, Source::Session).unwrap().workspace,
        working
    );
    let mut invalid = three;
    invalid.active_pane = 3;
    assert_eq!(
        save_session(&service, &id, 1, 1, &invalid)
            .unwrap_err()
            .code,
        "invalid_document"
    );
    assert!(
        service
            .save_preset(PresetRequest {
                project_id: id,
                expected_revision: 1,
                workspace: invalid,
            })
            .is_err()
    );
}

/// A project created with a working state, with both documents turned into
/// version 1 on disk. Returns the id and the version 1 bytes of each.
fn version_one_project(
    directory: &tempfile::TempDir,
    service: &ProjectService,
    working: &Workspace,
) -> (String, Vec<u8>, Vec<u8>) {
    let legacy: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/projects/project-v1.json"
    ))
    .unwrap();
    let id = service
        .create(CreateRequest {
            name: "legacy".into(),
            root_path: "C:\\source".into(),
            color: None,
            workspace: Some(working.clone()),
        })
        .unwrap()
        .project
        .id;
    let project_path = document(directory, &id, "project");
    let session_path = document(directory, &id, "session");
    let mut project = read_json(&project_path);
    project["schemaVersion"] = 1.into();
    project.as_object_mut().unwrap().remove("color");
    project["preset"] = legacy["preset"].clone();
    write_json(&project_path, &project);
    let mut session = read_json(&session_path);
    session["schemaVersion"] = 1.into();
    session["workspace"]
        .as_object_mut()
        .unwrap()
        .remove("tallSide");
    write_json(&session_path, &session);
    let project = std::fs::read(&project_path).unwrap();
    let session = std::fs::read(&session_path).unwrap();
    (id, project, session)
}
fn version_one_copy(directory: &tempfile::TempDir, id: &str, kind: &str) -> std::path::PathBuf {
    directory
        .path()
        .join("foundation/projects-v1")
        .join(format!("{id}.{kind}.v1.json"))
}

#[test]
fn the_first_rewrite_of_a_version_one_document_keeps_its_original_once() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 58.0);
    let (id, project_v1, session_v1) = version_one_project(&directory, &service, &working);
    let session_copy = version_one_copy(&directory, &id, "session");
    let project_copy = version_one_copy(&directory, &id, "project");
    // Reading copies nothing.
    load(&service, &id, Source::Session).unwrap();
    assert!(!session_copy.exists() && !project_copy.exists());

    save_session(&service, &id, 0, 1, &working).unwrap();
    assert_eq!(std::fs::read(&session_copy).unwrap(), session_v1);
    assert!(!project_copy.exists());
    assert_eq!(
        read_json(&document(&directory, &id, "session"))["schemaVersion"],
        2
    );
    // A second save writes over a version 2 document and leaves the copy alone.
    save_session(&service, &id, 0, 2, &with_columns(&working, 61.0)).unwrap();
    assert_eq!(std::fs::read(&session_copy).unwrap(), session_v1);

    service
        .rename(NameRequest {
            project_id: id.clone(),
            expected_revision: 0,
            name: "current".into(),
        })
        .unwrap();
    assert_eq!(std::fs::read(&project_copy).unwrap(), project_v1);
    service
        .rename(NameRequest {
            project_id: id.clone(),
            expected_revision: 1,
            name: "later".into(),
        })
        .unwrap();
    assert_eq!(std::fs::read(&project_copy).unwrap(), project_v1);

    // The copies are not documents: listing and loading do not see them.
    let catalog = service.list().unwrap();
    assert!(catalog.warnings.is_empty());
    assert_eq!(catalog.projects.len(), 1);
    let opened = load(&service, &id, Source::Session).unwrap();
    assert!(opened.warnings.is_empty());
    assert!(!opened.read_only);
    assert_eq!(opened.workspace, with_columns(&working, 61.0));
}

#[test]
fn a_copy_that_exists_already_is_never_replaced() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 58.0);
    let (id, _, _) = version_one_project(&directory, &service, &working);
    let session_copy = version_one_copy(&directory, &id, "session");
    std::fs::write(&session_copy, b"kept from before").unwrap();
    save_session(&service, &id, 0, 1, &working).unwrap();
    assert_eq!(std::fs::read(&session_copy).unwrap(), b"kept from before");
}

#[test]
fn a_copy_that_cannot_be_written_stops_the_upgrade_and_keeps_the_original() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let working = with_columns(&preset, 58.0);
    let (id, project_v1, session_v1) = version_one_project(&directory, &service, &working);
    // Something that is not a file stands where each copy would go.
    std::fs::create_dir(version_one_copy(&directory, &id, "session")).unwrap();
    std::fs::create_dir(version_one_copy(&directory, &id, "project")).unwrap();
    assert!(save_session(&service, &id, 0, 1, &working).is_err());
    assert!(
        service
            .rename(NameRequest {
                project_id: id.clone(),
                expected_revision: 0,
                name: "current".into(),
            })
            .is_err()
    );
    assert_eq!(
        std::fs::read(document(&directory, &id, "session")).unwrap(),
        session_v1
    );
    assert_eq!(
        std::fs::read(document(&directory, &id, "project")).unwrap(),
        project_v1
    );
    // The version 1 documents still open as before.
    let opened = load(&service, &id, Source::Session).unwrap();
    assert_eq!(opened.workspace, working);
    assert!(opened.warnings.is_empty());
}
