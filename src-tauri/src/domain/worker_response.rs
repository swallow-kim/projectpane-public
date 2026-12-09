use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum WorkerResponse {
    Batch(Batch),
    Located(LocatedEntry),
    Target(ActivationTarget),
    Targets(Vec<ActivationTarget>),
    Found(PrefixMatch),
}

impl WorkerResponse {
    pub(crate) fn validate(&self, request: &Request) -> Result<(), Fault> {
        match (self, request) {
            (Self::Batch(batch), _) => batch.validate(request),
            (Self::Located(location), Request::Locate { .. })
                if location.revision > 0
                    && location.revision <= 9_007_199_254_740_991
                    && location.index.is_none_or(|i| i < MAX_ENTRIES) =>
            {
                Ok(())
            }
            (Self::Found(found), Request::FindPrefix { .. })
                if found.revision > 0
                    && found.revision <= 9_007_199_254_740_991
                    && found.index.is_none_or(|i| i < MAX_ENTRIES)
                    && found.index.is_some() == found.entry_id.is_some()
                    && found.entry_id.as_ref().is_none_or(|id| {
                        !id.is_empty() && id.len() <= MAX_ENTRY_ID && id.is_ascii()
                    }) =>
            {
                Ok(())
            }
            (Self::Target(target), Request::Activate { .. }) => {
                AbsolutePath::new(target.path.clone()).map(|_| ())
            }
            (Self::Targets(targets), Request::ActivateMany { entry_ids })
                if !entry_ids.is_empty()
                    && entry_ids.len() <= MAX_ACTIVATION_BATCH
                    && targets.len() == entry_ids.len() =>
            {
                for target in targets {
                    AbsolutePath::new(target.path.clone())?;
                }
                Ok(())
            }
            _ => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(response: &Result<WorkerResponse, Fault>) -> Result<WorkerResponse, Fault> {
        serde_json::from_slice(&serde_json::to_vec(response).unwrap()).unwrap()
    }
    fn find() -> Request {
        Request::FindPrefix {
            prefix: "a".into(),
            after: None,
        }
    }

    #[test]
    fn a_found_reply_round_trips_as_found_even_when_empty() {
        let missing = Ok(WorkerResponse::Found(PrefixMatch {
            revision: 3,
            index: None,
            entry_id: None,
        }));
        assert_eq!(
            serde_json::to_string(&missing).unwrap(),
            r#"{"Ok":{"revision":3,"index":null,"entryId":null}}"#
        );
        let decoded = wire(&missing).unwrap();
        assert!(matches!(
            decoded,
            WorkerResponse::Found(PrefixMatch {
                revision: 3,
                index: None,
                entry_id: None
            })
        ));
        assert!(decoded.validate(&find()).is_ok());
        let found = wire(&Ok(WorkerResponse::Found(PrefixMatch {
            revision: 3,
            index: Some(2),
            entry_id: Some("entry-2".into()),
        })))
        .unwrap();
        assert!(found.validate(&find()).is_ok());
        // A found reply answers only a find request.
        assert_eq!(
            found
                .validate(&Request::Locate {
                    entry_id: "entry-2".into()
                })
                .unwrap_err()
                .code,
            FaultCode::ProtocolError
        );
        // A located reply still decodes as located.
        let located = wire(&Ok(WorkerResponse::Located(LocatedEntry {
            revision: 3,
            index: None,
        })))
        .unwrap();
        assert!(matches!(located, WorkerResponse::Located(_)));
        assert_eq!(
            located.validate(&find()).unwrap_err().code,
            FaultCode::ProtocolError
        );
    }

    #[test]
    fn a_found_reply_without_both_fields_is_refused() {
        // Without `entryId` the reply reads as a located entry, which a find refuses.
        let partial: Result<WorkerResponse, Fault> =
            serde_json::from_str(r#"{"Ok":{"revision":3,"index":null}}"#).unwrap();
        assert!(matches!(partial, Ok(WorkerResponse::Located(_))));
        assert!(partial.unwrap().validate(&find()).is_err());
        for (revision, index, entry_id) in [
            (3, Some(1), None),
            (3, None, Some("entry-1")),
            (0, None, None),
            (3, Some(MAX_ENTRIES), Some("entry-1")),
            (3, Some(1), Some("")),
            (3, Some(1), Some("한글")),
        ] {
            let reply = WorkerResponse::Found(PrefixMatch {
                revision,
                index,
                entry_id: entry_id.map(str::to_owned),
            });
            assert_eq!(
                reply.validate(&find()).unwrap_err().code,
                FaultCode::ProtocolError,
                "{revision} {index:?} {entry_id:?}"
            );
        }
    }
}
