//! Line protocol between the app and the shell menu host process: one JSON
//! object per line, each line at most `MAX_FRAME` bytes.
use super::context_menu::MenuPhase;
use crate::domain::{Fault, FaultCode, MAX_ACTIVATION_BATCH};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellRequest {
    Warm {
        id: u64,
        path: String,
    },
    Prepare {
        id: u64,
        key: u64,
        paths: Vec<String>,
    },
    Show {
        id: u64,
        key: Option<u64>,
        parent: u64,
        paths: Vec<String>,
    },
    /// The menu of the empty space of the open folder `path`; answered as `Show`.
    ShowBackground {
        id: u64,
        parent: u64,
        path: String,
    },
    /// `id` is the id of the `Show` or `ShowBackground` to cancel.
    Cancel {
        id: u64,
    },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellEvent {
    /// Sent once, as the first line after start.
    Ready {
        pid: u32,
    },
    Phase {
        id: u64,
        phase: MenuPhase,
    },
    /// `Show`: `Ok(true)` means the command was handed to `InvokeCommand`,
    /// `Ok(false)` means cancelled or inactive. `Warm`/`Prepare`: `Ok(false)`.
    Done {
        id: u64,
        result: Result<bool, Fault>,
    },
}

fn check_paths(paths: &[String]) -> Result<(), Fault> {
    if paths.is_empty() {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    if paths.len() > MAX_ACTIVATION_BATCH {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    if paths.iter().any(String::is_empty) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(())
}

/// Accepts 1..=`MAX_ACTIVATION_BATCH` non-empty paths.
pub fn validate(request: &ShellRequest) -> Result<(), Fault> {
    match request {
        ShellRequest::Warm { path, .. } | ShellRequest::ShowBackground { path, .. } => {
            check_paths(std::slice::from_ref(path))
        }
        ShellRequest::Prepare { paths, .. } | ShellRequest::Show { paths, .. } => {
            check_paths(paths)
        }
        ShellRequest::Cancel { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_request_round_trips_as_one_line() {
        let request = ShellRequest::Show {
            id: 7,
            key: Some(42),
            parent: 0x1234,
            paths: vec!["C:\\t\\a.txt".into()],
        };
        let line = serde_json::to_string(&request).unwrap();
        assert!(line.contains("\"type\":\"show\""));
        assert!(!line.contains('\n'));
        assert_eq!(
            serde_json::from_str::<ShellRequest>(&line).unwrap(),
            request
        );
    }

    #[test]
    fn background_request_round_trips_and_needs_a_path() {
        let request = |path: &str| ShellRequest::ShowBackground {
            id: 7,
            parent: 0x1234,
            path: path.into(),
        };
        let line = serde_json::to_string(&request("C:\\t")).unwrap();
        assert!(line.contains("\"type\":\"show_background\""));
        assert_eq!(
            serde_json::from_str::<ShellRequest>(&line).unwrap(),
            request("C:\\t")
        );
        assert_eq!(validate(&request("C:\\t")), Ok(()));
        assert_eq!(
            validate(&request("")),
            Err(Fault::new(FaultCode::InvalidRequest))
        );
    }

    #[test]
    fn done_event_carries_fault_code() {
        let event = ShellEvent::Done {
            id: 7,
            result: Err(Fault::new(FaultCode::ShellHostExited)),
        };
        let line = serde_json::to_string(&event).unwrap();
        assert!(line.contains("\"shell_host_exited\""));
        assert_eq!(serde_json::from_str::<ShellEvent>(&line).unwrap(), event);
        let ok = ShellEvent::Done {
            id: 1,
            result: Ok(true),
        };
        let line = serde_json::to_string(&ok).unwrap();
        assert_eq!(serde_json::from_str::<ShellEvent>(&line).unwrap(), ok);
    }

    #[test]
    fn validate_accepts_1_to_128_paths() {
        let show = |count: usize| ShellRequest::Show {
            id: 1,
            key: None,
            parent: 0,
            paths: vec!["C:\\t\\a.txt".to_string(); count],
        };
        assert_eq!(validate(&show(1)), Ok(()));
        assert_eq!(validate(&show(128)), Ok(()));
        assert_eq!(
            validate(&show(0)),
            Err(Fault::new(FaultCode::InvalidRequest))
        );
        assert_eq!(
            validate(&show(129)),
            Err(Fault::new(FaultCode::ResourceLimit))
        );
        let empty = ShellRequest::Prepare {
            id: 1,
            key: 1,
            paths: vec![String::new()],
        };
        assert_eq!(validate(&empty), Err(Fault::new(FaultCode::InvalidRequest)));
    }
}
