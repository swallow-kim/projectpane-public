//! File name search under one folder: requests, replies and their limits.
use super::{AbsolutePath, EntryKind, Fault, FaultCode};
use serde::{Deserialize, Serialize};

/// Directory entries one search looks at before it stops as capped.
pub const MAX_SEARCH_VISITED: usize = 50_000;
/// Matches one search keeps before it stops as capped.
pub const MAX_SEARCH_RESULTS: usize = 2_000;
/// Most matches in one reply.
pub const SEARCH_PAGE_SIZE: usize = 256;
pub const MAX_SEARCH_QUERY_UNITS: usize = 256;
pub const MAX_SEARCH_EXCLUDES: usize = 64;
pub const MAX_SEARCH_EXCLUDE_UNITS: usize = 255;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Names one search. A later search carries a higher `generation`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchIdentity {
    pub search_id: String,
    pub generation: u64,
}

impl SearchIdentity {
    pub fn validate(&self) -> Result<(), Fault> {
        let id = &self.search_id;
        if self.generation == 0
            || self.generation > MAX_SAFE_INTEGER
            || id.is_empty()
            || id.len() > 80
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartNameSearch {
    pub identity: SearchIdentity,
    /// The absolute folder to search under.
    pub root: String,
    pub query: String,
    /// Folder names that are neither reported nor entered, at any depth.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl StartNameSearch {
    /// Checks everything but the root's existence. No file system access.
    pub fn validate(&self) -> Result<(), Fault> {
        self.identity.validate()?;
        validate_search_terms(&self.query, &self.exclude)?;
        AbsolutePath::new(self.root.clone()).map(|_| ())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadNameSearch {
    pub identity: SearchIdentity,
    /// How many matches the caller already holds.
    pub offset: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelNameSearch {
    pub identity: SearchIdentity,
}

/// The query and excluded folder names of a search.
pub fn validate_search_terms(query: &str, exclude: &[String]) -> Result<(), Fault> {
    let query_ok = !query.is_empty()
        && !query.contains('\0')
        && query.len() <= MAX_SEARCH_QUERY_UNITS * 3
        && query.encode_utf16().count() <= MAX_SEARCH_QUERY_UNITS;
    let name_ok = |name: &String| {
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains(['\\', '/', '\0'])
            && name.len() <= MAX_SEARCH_EXCLUDE_UNITS * 3
            && name.encode_utf16().count() <= MAX_SEARCH_EXCLUDE_UNITS
    };
    if !query_ok || exclude.len() > MAX_SEARCH_EXCLUDES || !exclude.iter().all(name_ok) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchStatus {
    /// The walk is still reading folders.
    Running,
    /// Every folder under the root was read (or counted as skipped).
    Complete,
    /// A limit ended the walk; `capReason` says which. More matches may exist.
    Capped,
    Cancelled,
    /// The walk ended early for the reason in `fault`.
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchCapReason {
    VisitedLimit,
    ResultLimit,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchItem {
    /// Stays the same for this match for the life of its search.
    pub id: String,
    pub name: String,
    /// Relative to the search root, separated by `\`, or by `/` on a server.
    pub path: String,
    pub kind: EntryKind,
    #[serde(deserialize_with = "Option::deserialize")]
    pub modified_at_ms: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub size_bytes: Option<u64>,
    /// On a server: its id in a listing of its folder. Several can look the same
    /// there, as a name that no path can hold is shown by other letters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
}

/// Matches from `offset` on and how far the walk has come.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchBatch {
    pub offset: usize,
    pub items: Vec<SearchItem>,
    /// Matches found so far.
    pub total: usize,
    /// Directory entries looked at so far.
    pub visited: usize,
    /// Folders that could not be read, or not to their end.
    pub skipped_directories: usize,
    pub status: SearchStatus,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cap_reason: Option<SearchCapReason>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub fault: Option<FaultCode>,
}

impl SearchBatch {
    /// Whether a worker's reply keeps the limits and agrees with itself.
    pub(crate) fn validate(&self, offset: usize) -> Result<(), Fault> {
        let status_ok = match self.status {
            SearchStatus::Capped => self.cap_reason.is_some() && self.fault.is_none(),
            SearchStatus::Error => self.cap_reason.is_none() && self.fault.is_some(),
            SearchStatus::Running | SearchStatus::Complete | SearchStatus::Cancelled => {
                self.cap_reason.is_none() && self.fault.is_none()
            }
        };
        let item_ok = |item: &SearchItem| {
            !item.id.is_empty()
                && item.id.len() <= 32
                && item.id.is_ascii()
                && !item.path.is_empty()
                && item.path.ends_with(item.name.as_str())
                && !item.path.contains('\0')
                && item.size_bytes.is_none_or(|size| size <= MAX_SAFE_INTEGER)
                && item
                    .modified_at_ms
                    .is_none_or(|ms| ms.unsigned_abs() <= 8_640_000_000_000_000)
        };
        if !status_ok
            || self.offset != offset
            || self.total > MAX_SEARCH_RESULTS
            || self.visited > MAX_SEARCH_VISITED
            || self.skipped_directories > MAX_SEARCH_VISITED + 1
            || self.offset > self.total
            || self.items.len() > SEARCH_PAGE_SIZE
            || self.items.len() > self.total - self.offset
            || !self.items.iter().all(item_ok)
        {
            return Err(Fault::new(FaultCode::ProtocolError));
        }
        Ok(())
    }
}

/// What the webview gets for a start or a read.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchReply {
    pub identity: SearchIdentity,
    pub batch: SearchBatch,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(query: &str, exclude: &[&str]) -> StartNameSearch {
        StartNameSearch {
            identity: SearchIdentity {
                search_id: "search-1".into(),
                generation: 1,
            },
            root: if cfg!(windows) { r"C:\root" } else { "/root" }.into(),
            query: query.into(),
            exclude: exclude.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn refused(request: &StartNameSearch) -> FaultCode {
        request.validate().unwrap_err().code
    }

    #[test]
    fn a_query_has_one_to_256_utf16_units_and_no_nul() {
        assert!(request("a", &[]).validate().is_ok());
        assert!(request(&"가".repeat(256), &[]).validate().is_ok());
        assert_eq!(refused(&request("", &[])), FaultCode::InvalidRequest);
        assert_eq!(
            refused(&request(&"a".repeat(257), &[])),
            FaultCode::InvalidRequest
        );
        // One character outside the basic plane is two units.
        assert!(request(&"😀".repeat(128), &[]).validate().is_ok());
        assert_eq!(
            refused(&request(&"😀".repeat(129), &[])),
            FaultCode::InvalidRequest
        );
        assert_eq!(refused(&request("a\0b", &[])), FaultCode::InvalidRequest);
    }

    #[test]
    fn excluded_names_are_plain_names_and_at_most_64() {
        assert!(
            request("a", &[".git", "node_modules", "대상 폴더"])
                .validate()
                .is_ok()
        );
        for bad in ["", ".", "..", "a\\b", "a/b", "a\0"] {
            assert_eq!(
                refused(&request("a", &[bad])),
                FaultCode::InvalidRequest,
                "{bad:?}"
            );
        }
        let long = "n".repeat(256);
        assert_eq!(
            refused(&request("a", &[long.as_str()])),
            FaultCode::InvalidRequest
        );
        let many: Vec<String> = (0..65).map(|index| format!("name{index}")).collect();
        let mut over = request("a", &[]);
        over.exclude = many.clone();
        assert_eq!(refused(&over), FaultCode::InvalidRequest);
        over.exclude.truncate(64);
        assert!(over.validate().is_ok());
    }

    #[test]
    fn the_root_must_be_absolute_and_the_identity_well_formed() {
        let mut relative = request("a", &[]);
        relative.root = "relative".into();
        assert_eq!(refused(&relative), FaultCode::InvalidPath);
        for (search_id, generation) in [("", 1), ("has space", 1), ("ok", 0), ("ok", 1 << 53)] {
            let mut bad = request("a", &[]);
            bad.identity = SearchIdentity {
                search_id: search_id.into(),
                generation,
            };
            assert_eq!(refused(&bad), FaultCode::InvalidRequest, "{search_id:?}");
        }
    }

    #[test]
    fn requests_are_camel_case_and_refuse_unknown_fields() {
        let start: StartNameSearch = serde_json::from_value(serde_json::json!({
            "identity": { "searchId": "s", "generation": 3 },
            "root": "C:\\root",
            "query": "name",
        }))
        .unwrap();
        assert!(start.exclude.is_empty());
        assert!(
            serde_json::from_value::<StartNameSearch>(serde_json::json!({
                "identity": { "searchId": "s", "generation": 3 },
                "root": "C:\\root",
                "query": "name",
                "exclude": [],
                "depth": 2,
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ReadNameSearch>(serde_json::json!({
                "identity": { "searchId": "s", "generation": 3 },
            }))
            .is_err()
        );
    }

    #[test]
    fn a_reply_has_the_documented_field_names() {
        let reply = SearchReply {
            identity: SearchIdentity {
                search_id: "s".into(),
                generation: 3,
            },
            batch: SearchBatch {
                offset: 0,
                items: vec![SearchItem {
                    id: "r-0".into(),
                    name: "메모.txt".into(),
                    path: "문서\\메모.txt".into(),
                    kind: EntryKind::File,
                    modified_at_ms: None,
                    size_bytes: Some(3),
                    entry_id: None,
                }],
                total: 1,
                visited: 2,
                skipped_directories: 0,
                status: SearchStatus::Capped,
                cap_reason: Some(SearchCapReason::ResultLimit),
                fault: None,
            },
        };
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({
                "identity": { "searchId": "s", "generation": 3 },
                "batch": {
                    "offset": 0,
                    "items": [{
                        "id": "r-0",
                        "name": "메모.txt",
                        "path": "문서\\메모.txt",
                        "kind": "file",
                        "modifiedAtMs": null,
                        "sizeBytes": 3,
                    }],
                    "total": 1,
                    "visited": 2,
                    "skippedDirectories": 0,
                    "status": "capped",
                    "capReason": "result_limit",
                    "fault": null,
                },
            })
        );
        assert!(reply.batch.validate(0).is_ok());
    }

    #[test]
    fn a_worker_reply_that_breaks_a_limit_or_contradicts_itself_is_refused() {
        let good = SearchBatch {
            offset: 0,
            items: Vec::new(),
            total: 0,
            visited: 0,
            skipped_directories: 0,
            status: SearchStatus::Running,
            cap_reason: None,
            fault: None,
        };
        assert!(good.validate(0).is_ok());
        let cases: [fn(&mut SearchBatch); 6] = [
            |batch| batch.total = MAX_SEARCH_RESULTS + 1,
            |batch| batch.visited = MAX_SEARCH_VISITED + 1,
            |batch| batch.offset = 1,
            |batch| batch.status = SearchStatus::Capped,
            |batch| batch.cap_reason = Some(SearchCapReason::VisitedLimit),
            |batch| batch.status = SearchStatus::Error,
        ];
        for change in cases {
            let mut bad = good.clone();
            change(&mut bad);
            assert_eq!(
                bad.validate(0).unwrap_err().code,
                FaultCode::ProtocolError,
                "{bad:?}"
            );
        }
        // The reply answers the offset that was asked for.
        assert!(good.validate(1).is_err());
    }
}
