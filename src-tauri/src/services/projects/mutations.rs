use super::{documents::*, *};
use crate::{domain::projects::*, persistence::projects::Transaction};
use std::io;

impl ProjectService {
    pub fn create(&self, request: CreateRequest) -> Result<Loaded, ProjectError> {
        self.transaction(|tx| {
            create(
                tx,
                request.name,
                request.root_path,
                None,
                request.color,
                request.workspace,
            )
        })
        .map_err(Into::into)
    }
    pub fn rename(&self, request: NameRequest) -> Result<Metadata, ProjectError> {
        self.transaction(|tx| {
            let mut value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            value.name = request.name;
            value.revision = next(value.revision)?;
            write_project(tx, &value)?;
            Ok(metadata(&value))
        })
        .map_err(Into::into)
    }
    pub fn duplicate(&self, request: NameRequest) -> Result<Loaded, ProjectError> {
        self.transaction(|tx| {
            let value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            // The copy opens with the original's working state and keeps its preset.
            // A session that cannot be read must not block the copy.
            let working = session(tx, &value.id)
                .ok()
                .flatten()
                .filter(|saved| saved.project_revision <= value.revision)
                .map(|saved| saved.workspace);
            create(
                tx,
                request.name,
                value.root_path,
                value.preset,
                value.color,
                working,
            )
        })
        .map_err(Into::into)
    }
    pub fn remove(&self, request: RemoveRequest) -> Result<Removed, ProjectError> {
        self.transaction(|tx| {
            let value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            let mut catalog = manifest(tx)?;
            catalog
                .projects
                .retain(|item| item.id != request.project_id);
            // Clear selection first: a crash can leave an unselected valid project,
            // never a selected ID whose manifest membership has already disappeared.
            if settings(tx)?.last_project_id.as_deref() == Some(&request.project_id) {
                select(tx, None)?;
            }
            write_manifest(tx, &catalog)?;
            // Files are intentional recoverable orphans; the source root is never touched.
            Ok(Removed {
                removed_project_id: request.project_id,
            })
        })
        .map_err(Into::into)
    }
    pub fn save_preset(&self, request: PresetRequest) -> Result<Metadata, ProjectError> {
        self.transaction(|tx| {
            let mut value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            value.preset = Some(request.workspace);
            value.revision = next(value.revision)?;
            write_project(tx, &value)?;
            Ok(metadata(&value))
        })
        .map_err(Into::into)
    }
    pub fn delete_preset(&self, request: RemoveRequest) -> Result<Metadata, ProjectError> {
        self.transaction(|tx| {
            let mut value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            if value.preset.is_none() {
                return Err(api::fail("no_preset"));
            }
            value.preset = None;
            value.revision = next(value.revision)?;
            write_project(tx, &value)?;
            Ok(metadata(&value))
        })
        .map_err(Into::into)
    }
    pub fn set_color(&self, request: ColorRequest) -> Result<Metadata, ProjectError> {
        self.transaction(|tx| {
            let mut value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_revision)?;
            value.color = request.color;
            value.revision = next(value.revision)?;
            write_project(tx, &value)?;
            Ok(metadata(&value))
        })
        .map_err(Into::into)
    }
    pub fn save_session(&self, request: SessionRequest) -> Result<SessionSaved, ProjectError> {
        self.transaction(|tx| {
            let value = project(tx, &request.project_id)?;
            expect(value.revision, request.expected_project_revision)?;
            let previous = session(tx, &value.id)?;
            let revision = previous.as_ref().map_or(0, |session| session.revision);
            expect(revision, request.expected_session_revision)?;
            if previous.is_some_and(|session| session.project_revision > value.revision) {
                return Err(api::fail("revision_conflict"));
            }
            let saved = Session {
                schema_version: SCHEMA_VERSION,
                project_id: value.id.clone(),
                project_revision: value.revision,
                revision: next(revision)?,
                workspace: request.workspace,
            };
            let bytes = serialize_session(&saved).map_err(contract)?;
            tx.write(&format!("{}.session.json", value.id), &bytes, |bytes| {
                let original = parse_session(bytes).map_err(contract)?;
                if original.project_id != value.id {
                    return Err(api::fail("invalid_document"));
                }
                Ok(())
            })?;
            Ok(SessionSaved {
                project_id: value.id,
                project_revision: value.revision,
                session_revision: saved.revision,
            })
        })
        .map_err(Into::into)
    }
}

fn create(
    tx: &Transaction<'_>,
    name: String,
    root_path: String,
    preset: Option<Workspace>,
    color: Option<String>,
    working: Option<Workspace>,
) -> io::Result<Loaded> {
    let mut catalog = manifest(tx)?;
    if catalog.projects.len() >= MAX_PROJECTS {
        return Err(api::fail("catalog_limit"));
    }
    settings(tx)?;
    let id = id::new_id()?;
    // A UUID collision must not adopt an orphan or replace an existing document.
    if tx.read(&format!("{id}.project.json"))?.is_some()
        || tx.read(&format!("{id}.session.json"))?.is_some()
    {
        return Err(api::fail("revision_conflict"));
    }
    let value = Project {
        schema_version: SCHEMA_VERSION,
        id: id.clone(),
        revision: 0,
        name,
        root_path,
        preset,
        color,
    };
    // A given working state is stored as the first session, so it survives a close
    // before the first autosave without becoming a preset.
    let first = working
        .map(|workspace| Session {
            schema_version: SCHEMA_VERSION,
            project_id: id.clone(),
            project_revision: 0,
            revision: 1,
            workspace,
        })
        .map(|session| serialize_session(&session).map(|bytes| (session, bytes)))
        .transpose()
        .map_err(contract)?;
    let mut loaded = Loaded {
        project: metadata(&value),
        workspace: first.as_ref().map_or_else(
            || value.preset.clone().unwrap_or_else(Workspace::initial),
            |(session, _)| session.workspace.clone(),
        ),
        session_revision: first.as_ref().map_or(0, |_| 1),
        source: if first.is_some() {
            Source::Session
        } else {
            Source::Preset
        },
        read_only: false,
        warnings: Vec::new(),
    };
    loading::bounded(&loaded)?;
    write_project(tx, &value)?;
    if let Some((_, bytes)) = &first {
        // The store validates the new bytes with this too, so it must accept them.
        // No session exists under this id: that was checked above.
        tx.write(&format!("{id}.session.json"), bytes, |bytes| {
            let written = parse_session(bytes).map_err(contract)?;
            if written.project_id != id {
                return Err(api::fail("invalid_document"));
            }
            Ok(())
        })?;
    }
    catalog.projects.push(ManifestProject {
        id: id.clone(),
        root_path: value.root_path.clone(),
    });
    write_manifest(tx, &catalog)?;
    if select(tx, Some(id.clone())).is_err() {
        loaded.warnings.push(Warning {
            code: "selection_save_failed".into(),
            project_id: Some(id),
        });
    }
    Ok(loaded)
}
