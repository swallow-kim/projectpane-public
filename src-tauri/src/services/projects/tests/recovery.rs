use super::*;
#[test]
fn future_unknown_corrupt_originals_and_settings_remain_byte_identical() {
    let _guard = TEST_LOCK.lock().unwrap();
    for damage in ["future", "unknown", "corrupt"] {
        let (directory, service, preset) = fixture();
        let created = create(&service);
        let id = created.project.id;
        let path = document(&directory, &id, "project");
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let damaged = match damage {
            "future" => {
                value["schemaVersion"] = 3.into();
                serde_json::to_vec(&value).unwrap()
            }
            "unknown" => {
                value["unrecognized"] = true.into();
                serde_json::to_vec(&value).unwrap()
            }
            _ => b"{broken".to_vec(),
        };
        std::fs::write(&path, &damaged).unwrap();
        assert!(
            service
                .save_session(SessionRequest {
                    project_id: id.clone(),
                    expected_project_revision: 0,
                    expected_session_revision: 0,
                    workspace: preset.clone()
                })
                .is_err()
        );
        assert!(
            service
                .rename(NameRequest {
                    project_id: id.clone(),
                    expected_revision: 0,
                    name: "bad".into()
                })
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        assert!(!path.with_extension("json.bak").exists());
        assert_eq!(service.list().unwrap().warnings.len(), 1);
        let settings = directory
            .path()
            .join("foundation/projects-v1/settings.json");
        let future = br#"{"schemaVersion":2,"lastProjectId":null,"future":true}"#;
        std::fs::write(&settings, future).unwrap();
        assert!(
            service
                .create(CreateRequest {
                    name: "blocked".into(),
                    root_path: "C:\\source".into(),
                    color: None,
                    workspace: Some(preset),
                })
                .is_err()
        );
        assert_eq!(std::fs::read(settings).unwrap(), future);
    }
}

#[test]
fn repaired_workspace_is_read_only_and_can_be_saved_as_new() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let created = create_with_preset(&service, preset.clone());
    let id = created.project.id;
    let path = document(&directory, &id, "project");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["preset"]["columns"] = 0.into();
    let original = serde_json::to_vec(&value).unwrap();
    std::fs::write(&path, &original).unwrap();
    let recovered = service
        .load(LoadRequest {
            project_id: id.clone(),
            source: Source::Preset,
        })
        .unwrap();
    assert!(recovered.read_only);
    assert!(recovered.project.has_preset);
    assert_eq!(recovered.workspace.columns, 50.0);
    assert_eq!(recovered.workspace, preset);
    assert!(
        service
            .save_session(SessionRequest {
                project_id: id.clone(),
                expected_project_revision: 1,
                expected_session_revision: 0,
                workspace: preset.clone()
            })
            .is_err()
    );
    // A damaged original is not overwritten by any project write either.
    assert!(
        service
            .save_preset(PresetRequest {
                project_id: id.clone(),
                expected_revision: 1,
                workspace: preset
            })
            .is_err()
    );
    assert!(
        service
            .delete_preset(RemoveRequest {
                project_id: id.clone(),
                expected_revision: 1
            })
            .is_err()
    );
    assert!(
        service
            .set_color(ColorRequest {
                project_id: id,
                expected_revision: 1,
                color: Some("teal".into())
            })
            .is_err()
    );
    let copied = service
        .create(CreateRequest {
            name: "recovered copy".into(),
            root_path: recovered.project.root_path,
            color: None,
            workspace: Some(recovered.workspace.clone()),
        })
        .unwrap();
    assert!(!copied.read_only);
    // The recovered workspace is the copy's working state, not its preset.
    assert_eq!(copied.workspace, recovered.workspace);
    assert_eq!(copied.source, Source::Session);
    assert_eq!(copied.session_revision, 1);
    assert!(!copied.project.has_preset);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn validated_backup_recovers_without_overwriting_corrupt_original() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let created = create_with_preset(&service, preset.clone());
    let id = created.project.id;
    service
        .rename(NameRequest {
            project_id: id.clone(),
            expected_revision: 1,
            name: "new".into(),
        })
        .unwrap();
    let path = document(&directory, &id, "project");
    let backup = std::fs::read(path.with_extension("json.bak")).unwrap();
    std::fs::write(&path, b"corrupt").unwrap();
    let recovered = service
        .load(LoadRequest {
            project_id: id,
            source: Source::Preset,
        })
        .unwrap();
    assert!(recovered.read_only);
    assert_eq!(recovered.project.name, "original");
    assert_eq!(recovered.project.revision, 1);
    assert!(recovered.project.has_preset);
    assert_eq!(recovered.workspace, preset);
    assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
    assert_eq!(
        std::fs::read(path.with_extension("json.bak")).unwrap(),
        backup
    );
}

#[test]
fn future_session_blocks_autosave_and_returns_read_only_preset() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let created = create_with_preset(&service, preset.clone());
    let id = created.project.id;
    let path = document(&directory, &id, "session");
    let original = br#"{"schemaVersion":3,"futureSessionField":true}"#;
    std::fs::write(&path, original).unwrap();
    let loaded = service
        .load(LoadRequest {
            project_id: id.clone(),
            source: Source::Session,
        })
        .unwrap();
    assert!(loaded.read_only);
    assert_eq!(loaded.source, Source::Preset);
    assert_eq!(loaded.workspace, preset);
    assert_eq!(loaded.warnings.len(), 1);
    assert_eq!(loaded.warnings[0].code, "unsupported_schema");
    let failure = service
        .save_session(SessionRequest {
            project_id: id,
            expected_project_revision: 1,
            expected_session_revision: 0,
            workspace: preset,
        })
        .unwrap_err();
    assert_eq!(failure.code, "unsupported_schema");
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn future_session_without_a_preset_opens_the_initial_workspace_read_only() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let id = create(&service).project.id;
    let path = document(&directory, &id, "session");
    let original = br#"{"schemaVersion":3,"futureSessionField":true}"#;
    std::fs::write(&path, original).unwrap();
    let loaded = load(&service, &id, Source::Session).unwrap();
    assert!(loaded.read_only);
    assert_eq!(loaded.source, Source::Preset);
    assert!(!loaded.project.has_preset);
    assert_eq!(loaded.workspace, Workspace::initial());
    assert_eq!(
        load(&service, &id, Source::Preset).unwrap_err().code,
        "no_preset"
    );
    let failure = service
        .save_session(SessionRequest {
            project_id: id,
            expected_project_revision: 0,
            expected_session_revision: 0,
            workspace: preset,
        })
        .unwrap_err();
    assert_eq!(failure.code, "unsupported_schema");
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn repaired_version_one_project_follows_the_upgrade_rule() {
    let _guard = TEST_LOCK.lock().unwrap();
    let legacy: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/projects/project-v1.json"
    ))
    .unwrap();
    for (revision, kept) in [(0, false), (1, true)] {
        let (directory, service, preset) = fixture();
        let created = if kept {
            create_with_preset(&service, preset.clone())
        } else {
            create(&service)
        };
        assert_eq!(created.project.revision, revision);
        let id = created.project.id;
        let path = document(&directory, &id, "project");
        let mut value = read_json(&path);
        value["schemaVersion"] = 1.into();
        value.as_object_mut().unwrap().remove("color");
        value["preset"] = legacy["preset"].clone();
        value["preset"]["columns"] = 0.into();
        write_json(&path, &value);
        let original = std::fs::read(&path).unwrap();
        let loaded = load(&service, &id, Source::Session).unwrap();
        assert!(loaded.read_only, "revision {revision}");
        assert_eq!(loaded.project.has_preset, kept, "revision {revision}");
        if kept {
            assert_eq!(loaded.workspace, preset);
            assert_eq!(
                load(&service, &id, Source::Preset).unwrap().workspace,
                preset
            );
        } else {
            // Version 1 at revision 0 never had a saved preset, damaged or not.
            assert_eq!(loaded.workspace, Workspace::initial());
            assert_eq!(
                load(&service, &id, Source::Preset).unwrap_err().code,
                "no_preset"
            );
        }
        assert_eq!(service.list().unwrap().projects[0].has_preset, kept);
        assert!(
            service
                .rename(NameRequest {
                    project_id: id,
                    expected_revision: revision,
                    name: "blocked".into()
                })
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}

#[test]
fn a_missing_session_opens_the_preset_or_initial_workspace_without_a_warning() {
    let _guard = TEST_LOCK.lock().unwrap();
    let legacy: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/projects/project-v1.json"
    ))
    .unwrap();
    let (directory, service, preset) = fixture();
    // Created without a workspace: no session until the first autosave.
    let fresh = create(&service).project.id;
    // A saved preset and no session.
    let with_preset = create_with_preset(&service, preset.clone()).project.id;
    // A project document written by 1.11.0 (version 1) that never got a session.
    let written_by_1_11 = create_with_preset(&service, preset.clone()).project.id;
    let path = document(&directory, &written_by_1_11, "project");
    let mut value = read_json(&path);
    value["schemaVersion"] = 1.into();
    value.as_object_mut().unwrap().remove("color");
    value["preset"] = legacy["preset"].clone();
    write_json(&path, &value);
    for (id, workspace) in [
        (&fresh, Workspace::initial()),
        (&with_preset, preset.clone()),
        (&written_by_1_11, preset.clone()),
    ] {
        assert!(!document(&directory, id, "session").exists());
        // Switching away and back asks for the session.
        let loaded = load(&service, id, Source::Session).unwrap();
        assert!(loaded.warnings.is_empty(), "{id}: {:?}", loaded.warnings);
        assert!(!loaded.read_only, "{id}");
        assert_eq!(loaded.source, Source::Preset, "{id}");
        assert_eq!(loaded.session_revision, 0, "{id}");
        if id != &written_by_1_11 {
            assert_eq!(loaded.workspace, workspace, "{id}");
        }
        assert!(!document(&directory, id, "session").exists());
    }
}

#[test]
fn a_damaged_session_still_warns_and_blocks_saving() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, preset) = fixture();
    let id = create_with_preset(&service, preset.clone()).project.id;
    let path = document(&directory, &id, "session");
    std::fs::write(&path, b"{ not a session").unwrap();
    let loaded = load(&service, &id, Source::Session).unwrap();
    assert!(loaded.read_only);
    assert_eq!(loaded.source, Source::Preset);
    assert_eq!(loaded.workspace, preset);
    assert_eq!(loaded.warnings.len(), 1);
    assert_eq!(loaded.warnings[0].code, "invalid_document");
}

#[test]
fn opening_a_project_of_2_1_0_hands_over_its_trees_and_takes_them_out_of_every_file() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (directory, service, workspace) = fixture();
    let created = create(&service);
    let id = created.project.id;
    service
        .save_preset(PresetRequest {
            project_id: id.clone(),
            expected_revision: 0,
            workspace: workspace.clone(),
        })
        .unwrap();
    service
        .save_session(SessionRequest {
            project_id: id.clone(),
            expected_project_revision: 1,
            expected_session_revision: created.session_revision,
            workspace,
        })
        .unwrap();
    let trees = serde_json::json!([
        { "id": "tree-window", "placement": { "kind": "window" }, "visible": true, "width": 300 }
    ]);
    let paths = ["project", "session"].map(|kind| document(&directory, &id, kind));
    let mut plain = Vec::new();
    for (path, at) in paths.iter().zip(["preset", "workspace"]) {
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        plain.push(value.clone());
        value[at]["trees"] = trees.clone();
        let bytes = serde_json::to_vec(&value).unwrap();
        std::fs::write(path, &bytes).unwrap();
        std::fs::write(path.with_extension("json.bak"), &bytes).unwrap();
    }
    let load = || {
        service
            .load(LoadRequest {
                project_id: id.clone(),
                source: Source::Session,
            })
            .unwrap()
    };
    let loaded = load();
    assert!(!loaded.read_only);
    assert_eq!(
        serde_json::to_value(&loaded.workspace.trees).unwrap(),
        trees
    );
    let mut written = Vec::new();
    for (path, plain) in paths.iter().zip(&plain) {
        for path in [path.clone(), path.with_extension("json.bak")] {
            let bytes = std::fs::read(&path).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(&value, plain);
        }
        written.push(std::fs::metadata(path).unwrap().modified().unwrap());
    }
    // Only once: the next time nothing is left to write.
    assert!(load().workspace.trees.is_empty());
    for (path, written) in paths.iter().zip(written) {
        assert_eq!(
            std::fs::metadata(path).unwrap().modified().unwrap(),
            written
        );
    }
}
