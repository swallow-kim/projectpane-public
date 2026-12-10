use super::*;
use crate::persistence::projects::ProjectStore;

fn fixture() -> (tempfile::TempDir, ProjectService, Loaded) {
    let directory = tempfile::tempdir().unwrap();
    let service = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
    let mut created = service
        .create(CreateRequest {
            name: "original".into(),
            root_path: "C:\\source".into(),
            color: None,
            workspace: None,
        })
        .unwrap();
    // A saved preset (project revision 1) and a session (revision 1), so a root
    // change has both workspaces to rebase.
    created.workspace = preset();
    created.project = service
        .save_preset(PresetRequest {
            project_id: created.project.id.clone(),
            expected_revision: 0,
            workspace: created.workspace.clone(),
        })
        .unwrap();
    service
        .save_session(SessionRequest {
            project_id: created.project.id.clone(),
            expected_project_revision: 1,
            expected_session_revision: 0,
            workspace: created.workspace.clone(),
        })
        .unwrap();
    (directory, service, created)
}
fn preset() -> Workspace {
    parse_project(include_bytes!(
        "../../../../../tests/fixtures/projects/project-v2.json"
    ))
    .unwrap()
    .preset
    .unwrap()
}
fn paths(root: &str, workspace: &Workspace) -> Vec<Option<String>> {
    workspace
        .panes
        .iter()
        .flat_map(|p| &p.tabs)
        .map(|t| resolve_path_ref(root, &t.path).unwrap())
        .collect()
}
#[test]
fn edit_rebases_both_workspaces_preserves_paths_and_allows_later_saves() {
    let _guard = TEST_LOCK.lock().unwrap();
    for root in [
        "D:\\new",
        "\\\\server\\share\\new",
        "\\\\wsl.localhost\\Ubuntu\\home\\Me",
    ] {
        let (_directory, service, created) = fixture();
        let original_paths = paths(&created.project.root_path, &created.workspace);
        let result = service
            .edit(EditRequest {
                project_id: created.project.id.clone(),
                expected_revision: 1,
                name: "edited".into(),
                root_path: root.into(),
            })
            .unwrap();
        assert_eq!(result.project.root_path, root);
        assert_eq!(result.project.revision, 2);
        assert!(result.project.has_preset);
        assert_eq!(result.source, Source::Session);
        assert_eq!(result.session_revision, 2);
        assert_eq!(paths(root, &result.workspace), original_paths);
        let preset = service
            .load(LoadRequest {
                project_id: created.project.id.clone(),
                source: Source::Preset,
            })
            .unwrap();
        assert_eq!(paths(root, &preset.workspace), original_paths);
        service
            .rename(NameRequest {
                project_id: created.project.id.clone(),
                expected_revision: 2,
                name: "again".into(),
            })
            .unwrap();
        service
            .save_session(SessionRequest {
                project_id: created.project.id.clone(),
                expected_project_revision: 3,
                expected_session_revision: 2,
                workspace: result.workspace,
            })
            .unwrap();
        assert_eq!(
            service
                .edit(EditRequest {
                    project_id: created.project.id.clone(),
                    expected_revision: 1,
                    name: "stale".into(),
                    root_path: "E:\\wrong".into()
                })
                .unwrap_err()
                .code,
            "revision_conflict"
        );
        assert_eq!(
            service
                .edit(EditRequest {
                    project_id: created.project.id,
                    expected_revision: 0,
                    name: "stale".into(),
                    root_path: "E:\\wrong".into()
                })
                .unwrap_err()
                .code,
            "revision_conflict"
        );
    }
}
#[test]
fn unfinished_root_edit_recovers_at_every_document_boundary() {
    let _guard = TEST_LOCK.lock().unwrap();
    for stage in 0..=6 {
        let (directory, service, created) = fixture();
        let old_paths = paths(&created.project.root_path, &created.workspace);
        service
            .store
            .transaction(|tx| {
                let intent = Intent {
                    schema_version: 1,
                    id: created.project.id.clone(),
                    revision: 1,
                    old_root: "C:\\source".into(),
                    new_root: "D:\\target".into(),
                    name: "recovered".into(),
                    session_revision: Some(1),
                };
                let (project, session, catalog) = prepare(tx, &intent)?;
                journal(tx, Some(&intent))?;
                for step in 0..stage {
                    match step % 3 {
                        0 => {
                            let bytes = serialize_session(session.as_ref().unwrap()).unwrap();
                            tx.write(&format!("{}.session.json", intent.id), &bytes, |b| {
                                parse_session(b).map(|_| ()).map_err(contract)
                            })?;
                        }
                        1 => write_project(tx, &project)?,
                        _ => write_manifest(tx, &catalog)?,
                    }
                }
                Ok(())
            })
            .unwrap();
        // Fresh service instance exercises restart recovery, not in-memory state.
        let restarted = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
        let loaded = restarted
            .load(LoadRequest {
                project_id: created.project.id.clone(),
                source: Source::Session,
            })
            .unwrap();
        assert!(!loaded.read_only);
        assert_eq!(loaded.project.root_path, "D:\\target");
        assert_eq!(loaded.project.revision, 2);
        assert_eq!(loaded.project.name, "recovered");
        assert_eq!(loaded.session_revision, 2);
        assert_eq!(
            paths(&loaded.project.root_path, &loaded.workspace),
            old_paths
        );
        let preset = restarted
            .load(LoadRequest {
                project_id: created.project.id.clone(),
                source: Source::Preset,
            })
            .unwrap();
        assert!(!preset.read_only);
        assert_eq!(
            paths(&preset.project.root_path, &preset.workspace),
            old_paths
        );
        restarted
            .store
            .transaction(|tx| {
                assert!(parse(&tx.read(JOURNAL)?.unwrap())?.is_none());
                let backup = parse_session(
                    &tx.read_backup(&format!("{}.session.json", created.project.id))?
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    paths(&loaded.project.root_path, &backup.workspace),
                    old_paths
                );
                Ok(())
            })
            .unwrap();
    }
}
#[test]
fn invalid_edit_leaves_documents_unchanged() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (_directory, service, created) = fixture();
    for (name, root) in [
        ("", "D:\\target"),
        ("valid", "relative"),
        ("valid", "C:\\..\\bad"),
    ] {
        assert!(
            service
                .edit(EditRequest {
                    project_id: created.project.id.clone(),
                    expected_revision: 1,
                    name: name.into(),
                    root_path: root.into()
                })
                .is_err()
        );
        let loaded = service
            .load(LoadRequest {
                project_id: created.project.id.clone(),
                source: Source::Session,
            })
            .unwrap();
        assert_eq!(loaded.project, created.project);
        assert_eq!(loaded.session_revision, 1);
    }
}

#[test]
fn case_only_wsl_root_change_never_redirects_existing_tabs() {
    let _guard = TEST_LOCK.lock().unwrap();
    let (_directory, service, created) = fixture();
    let first = service
        .edit(EditRequest {
            project_id: created.project.id.clone(),
            expected_revision: 1,
            name: "wsl".into(),
            root_path: "\\\\wsl.localhost\\Ubuntu\\home\\User".into(),
        })
        .unwrap();
    let mut workspace = first.workspace;
    workspace.panes[0].tabs[0].path = PathRef::Relative {
        value: "src".into(),
    };
    service
        .save_session(SessionRequest {
            project_id: created.project.id.clone(),
            expected_project_revision: 2,
            expected_session_revision: 2,
            workspace,
        })
        .unwrap();
    let second = service
        .edit(EditRequest {
            project_id: created.project.id,
            expected_revision: 2,
            name: "wsl".into(),
            root_path: "\\\\wsl.localhost\\Ubuntu\\home\\user".into(),
        })
        .unwrap();
    assert_eq!(
        resolve_path_ref(
            &second.project.root_path,
            &second.workspace.panes[0].tabs[0].path
        )
        .unwrap(),
        Some("\\\\wsl.localhost\\Ubuntu\\home\\User\\src".into())
    );
}

#[test]
fn legacy_project_without_session_can_change_root() {
    let _guard = TEST_LOCK.lock().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let service = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
    let original = service
        .create(CreateRequest {
            name: "legacy".into(),
            root_path: "c:/source/./child".into(),
            color: None,
            workspace: None,
        })
        .unwrap();
    let saved = service
        .save_preset(PresetRequest {
            project_id: original.project.id.clone(),
            expected_revision: 0,
            workspace: preset(),
        })
        .unwrap();
    // Put the document back into its version 1 form: no color, no tall side.
    // Its revision is 1, so the preset counts as saved.
    let path = directory
        .path()
        .join("foundation/projects-v1")
        .join(format!("{}.project.json", saved.id));
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy["schemaVersion"] = 1.into();
    legacy.as_object_mut().unwrap().remove("color");
    legacy["preset"].as_object_mut().unwrap().remove("tallSide");
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let edited = service
        .edit(EditRequest {
            project_id: saved.id.clone(),
            expected_revision: 1,
            name: "updated".into(),
            root_path: "D:/target/./".into(),
        })
        .unwrap();
    assert_eq!(edited.source, Source::Preset);
    assert_eq!(edited.session_revision, 0);
    assert_eq!(edited.project.root_path, "D:\\target");
    assert_eq!(edited.project.revision, 2);
    assert!(edited.project.has_preset);
    assert_eq!(
        paths(&edited.project.root_path, &edited.workspace),
        paths("C:\\source\\child", &preset())
    );
    // The rebased preset is what a later preset load returns, and the document
    // is now written in the current version.
    let reloaded = service
        .load(LoadRequest {
            project_id: saved.id,
            source: Source::Preset,
        })
        .unwrap();
    assert!(!reloaded.read_only);
    assert_eq!(reloaded.workspace, edited.workspace);
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["schemaVersion"], 2);
    assert!(written["preset"].is_object());
}

#[test]
fn project_without_preset_or_session_changes_root_and_stays_without_preset() {
    let _guard = TEST_LOCK.lock().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let service = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
    let original = service
        .create(CreateRequest {
            name: "plain".into(),
            root_path: "C:\\source".into(),
            color: Some("teal".into()),
            workspace: None,
        })
        .unwrap();
    let id = original.project.id;
    let edited = service
        .edit(EditRequest {
            project_id: id.clone(),
            expected_revision: 0,
            name: "moved".into(),
            root_path: "D:\\target".into(),
        })
        .unwrap();
    assert_eq!(edited.project.root_path, "D:\\target");
    assert_eq!(edited.project.revision, 1);
    assert_eq!(edited.project.color.as_deref(), Some("teal"));
    assert!(!edited.project.has_preset);
    assert_eq!(edited.source, Source::Preset);
    assert_eq!(edited.session_revision, 0);
    assert_eq!(edited.workspace, Workspace::initial());
    assert_eq!(
        service
            .load(LoadRequest {
                project_id: id.clone(),
                source: Source::Preset,
            })
            .unwrap_err()
            .code,
        "no_preset"
    );
    let reloaded = service
        .load(LoadRequest {
            project_id: id,
            source: Source::Session,
        })
        .unwrap();
    assert!(!reloaded.read_only);
    assert_eq!(reloaded.project, edited.project);
    assert_eq!(reloaded.workspace, Workspace::initial());
}

#[test]
fn project_with_only_a_session_rebases_it_and_stays_without_preset() {
    let _guard = TEST_LOCK.lock().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let service = ProjectService::new(ProjectStore::new(directory.path(), None).unwrap());
    let mut working = preset();
    working.panes[0].tabs[0].path = PathRef::Relative {
        value: "src".into(),
    };
    let original = service
        .create(CreateRequest {
            name: "working".into(),
            root_path: "C:\\source".into(),
            color: None,
            workspace: Some(working.clone()),
        })
        .unwrap();
    assert_eq!(original.session_revision, 1);
    let id = original.project.id;
    let edited = service
        .edit(EditRequest {
            project_id: id.clone(),
            expected_revision: 0,
            name: "working".into(),
            root_path: "D:\\target".into(),
        })
        .unwrap();
    assert!(!edited.project.has_preset);
    assert_eq!(edited.source, Source::Session);
    assert_eq!(edited.session_revision, 2);
    assert_eq!(
        paths("D:\\target", &edited.workspace),
        paths("C:\\source", &working)
    );
    assert_eq!(
        service
            .load(LoadRequest {
                project_id: id.clone(),
                source: Source::Preset,
            })
            .unwrap_err()
            .code,
        "no_preset"
    );
    service
        .save_session(SessionRequest {
            project_id: id,
            expected_project_revision: 1,
            expected_session_revision: 2,
            workspace: edited.workspace,
        })
        .unwrap();
}
