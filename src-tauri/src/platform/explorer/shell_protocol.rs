//! Line protocol between the app and the shell menu host process: one JSON
//! object per line, each line at most `MAX_FRAME` bytes.
use super::{context_menu::MenuPhase, extensions::class_id};
use crate::domain::{ExtensionItem, Fault, FaultCode, MAX_ACTIVATION_BATCH};
use serde::{Deserialize, Serialize};

/// What an extension's menu is for.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionTarget {
    /// The selected items, all in one folder.
    Items { paths: Vec<String> },
    /// The empty space of an open folder.
    Space { path: String },
}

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
    /// The items of each extension in `classes`, read one after another:
    /// `Reading` and `Items` for each, then `Done` with `Ok(false)`.
    ListExtensions {
        id: u64,
        target: ExtensionTarget,
        /// `{CLSID}`.
        classes: Vec<String>,
    },
    /// Runs the item `command` of the extension `class` if it is still called
    /// `label`. Answered with `Reading`, then as `Show`.
    RunExtension {
        id: u64,
        parent: u64,
        target: ExtensionTarget,
        class: String,
        command: u32,
        label: String,
    },
    /// `id` is the id of the `Show`, `ShowBackground` or `RunExtension` to cancel.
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
    /// The host starts to load the extension `class`: what happens until the
    /// next event is its doing.
    Reading {
        id: u64,
        class: String,
    },
    /// The items of the extension `class`; none for one that failed.
    Items {
        id: u64,
        class: String,
        items: Vec<ExtensionItem>,
    },
    /// `Show`: `Ok(true)` means the command was handed to `InvokeCommand`,
    /// `Ok(false)` means cancelled or inactive. `Warm`/`Prepare`: `Ok(false)`.
    Done {
        id: u64,
        result: Result<bool, Fault>,
    },
}

/// The most extensions read for one menu.
pub const MAX_EXTENSIONS: usize = 128;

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

fn check_target(target: &ExtensionTarget) -> Result<(), Fault> {
    check_paths(match target {
        ExtensionTarget::Items { paths } => paths,
        ExtensionTarget::Space { path } => std::slice::from_ref(path),
    })
}

fn check_class(class: &str) -> Result<(), Fault> {
    class_id(class)
        .map(drop)
        .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
}

/// Accepts 1..=`MAX_ACTIVATION_BATCH` non-empty paths and well-formed classes.
pub fn validate(request: &ShellRequest) -> Result<(), Fault> {
    match request {
        ShellRequest::ListExtensions {
            target, classes, ..
        } => {
            if classes.is_empty() {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            if classes.len() > MAX_EXTENSIONS {
                return Err(Fault::new(FaultCode::ResourceLimit));
            }
            classes.iter().try_for_each(|class| check_class(class))?;
            check_target(target)
        }
        ShellRequest::RunExtension { target, class, .. } => {
            check_class(class)?;
            check_target(target)
        }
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
    fn extension_requests_need_a_target_and_classes() {
        const ZIP: &str = "{AAAAAAAA-0000-0000-0000-000000000001}";
        let list = |path: &str, classes: &[&str]| ShellRequest::ListExtensions {
            id: 7,
            target: ExtensionTarget::Items {
                paths: vec![path.into()],
            },
            classes: classes.iter().map(|&class| class.into()).collect(),
        };
        let line = serde_json::to_string(&list("C:\\t", &[ZIP])).unwrap();
        assert!(line.contains("\"type\":\"list_extensions\""));
        assert_eq!(
            serde_json::from_str::<ShellRequest>(&line).unwrap(),
            list("C:\\t", &[ZIP])
        );
        let refused = |code| Err(Fault::new(code));
        assert_eq!(validate(&list("C:\\t", &[ZIP])), Ok(()));
        assert_eq!(
            validate(&list("", &[ZIP])),
            refused(FaultCode::InvalidRequest)
        );
        assert_eq!(
            validate(&list("C:\\t", &[])),
            refused(FaultCode::InvalidRequest)
        );
        assert_eq!(
            validate(&list("C:\\t", &[ZIP, "txtfile"])),
            refused(FaultCode::InvalidRequest)
        );
        assert_eq!(
            validate(&list("C:\\t", &[ZIP; MAX_EXTENSIONS + 1])),
            refused(FaultCode::ResourceLimit)
        );
        let run = |path: &str, class: &str| ShellRequest::RunExtension {
            id: 7,
            parent: 0x1234,
            target: ExtensionTarget::Space { path: path.into() },
            class: class.into(),
            command: 3,
            label: "Zip".into(),
        };
        assert_eq!(validate(&run("C:\\t", ZIP)), Ok(()));
        assert_eq!(validate(&run("", ZIP)), refused(FaultCode::InvalidRequest));
        assert_eq!(
            validate(&run("C:\\t", "")),
            refused(FaultCode::InvalidRequest)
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
