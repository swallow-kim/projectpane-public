use super::Listing;
use crate::domain::*;

impl Listing {
    pub(super) fn respond(&mut self, request: Request) -> Result<WorkerResponse, Fault> {
        // A sync answers for a failed tracker itself (TrackerFailed); any other
        // request lets go of its folder handle at once.
        if !matches!(request, Request::Sync) {
            self.release_failed_tracker();
        }
        match request {
            Request::Locate { entry_id } => self.locate(&entry_id).map(WorkerResponse::Located),
            Request::FindPrefix { prefix, after } => {
                self.find_prefix(&prefix, after).map(WorkerResponse::Found)
            }
            Request::Activate {
                entry_id,
                follow_links: false,
            } => self
                .activation_target(&entry_id)
                .map(WorkerResponse::Target),
            Request::Activate {
                entry_id,
                follow_links: true,
            } => self.open_target(&entry_id).map(WorkerResponse::Target),
            Request::ActivateMany { entry_ids } => self
                .activation_targets(&entry_ids)
                .map(WorkerResponse::Targets),
            Request::Sync => self.sync().map(WorkerResponse::Synced),
            Request::SearchOpen {
                path,
                query,
                exclude,
            } => self
                .search_open(path, &query, &exclude)
                .map(WorkerResponse::Search),
            Request::SearchRead { offset } => self.search_read(offset).map(WorkerResponse::Search),
            Request::FoldersOpen { path } => self.folders_open(path).map(WorkerResponse::Folders),
            Request::FoldersNext => self.folders_next().map(WorkerResponse::Folders),
            other => self.handle(other).map(WorkerResponse::Batch),
        }
    }
}
