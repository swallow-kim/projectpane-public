use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FaultCode {
    InvalidRequest,
    InvalidPath,
    UnsupportedProvider,
    DestinationStreamsUnsupported,
    UnsafeReparsePoint,
    InvalidState,
    NotFound,
    AccessDenied,
    IoError,
    ResourceLimit,
    PayloadLimit,
    ProtocolError,
    WorkerUnavailable,
    Busy,
    DestinationExists,
    Cancelled,
    Timeout,
    StaleRequest,
    NoAssociation,
    LaunchCancelled,
    LaunchFailed,
    ShellHostExited,
    ShellHostUnresponsive,
    ShellHostExitsRepeatedly,
    ShellCommandInterrupted,
}

impl FaultCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidPath => "invalid_path",
            Self::UnsupportedProvider => "unsupported_provider",
            Self::DestinationStreamsUnsupported => "destination_streams_unsupported",
            Self::UnsafeReparsePoint => "unsafe_reparse_point",
            Self::InvalidState => "invalid_state",
            Self::NotFound => "not_found",
            Self::AccessDenied => "access_denied",
            Self::IoError => "io_error",
            Self::ResourceLimit => "resource_limit",
            Self::PayloadLimit => "payload_limit",
            Self::ProtocolError => "protocol_error",
            Self::WorkerUnavailable => "worker_unavailable",
            Self::Busy => "busy",
            Self::DestinationExists => "destination_exists",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::StaleRequest => "stale_request",
            Self::NoAssociation => "no_association",
            Self::LaunchCancelled => "launch_cancelled",
            Self::LaunchFailed => "launch_failed",
            Self::ShellHostExited => "shell_host_exited",
            Self::ShellHostUnresponsive => "shell_host_unresponsive",
            Self::ShellHostExitsRepeatedly => "shell_host_exits_repeatedly",
            Self::ShellCommandInterrupted => "shell_command_interrupted",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Fault {
    pub code: FaultCode,
}

impl Fault {
    pub const fn new(code: FaultCode) -> Self {
        Self { code }
    }
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        Self::new(match error.kind() {
            io::ErrorKind::NotFound => FaultCode::NotFound,
            io::ErrorKind::PermissionDenied => FaultCode::AccessDenied,
            _ => FaultCode::IoError,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preservation_faults_round_trip_without_changing_fault_shape() {
        for code in [
            FaultCode::DestinationStreamsUnsupported,
            FaultCode::UnsafeReparsePoint,
            FaultCode::UnsupportedProvider,
        ] {
            let fault = Fault::new(code);
            let json = serde_json::json!({ "code": code.as_str() });
            assert_eq!(serde_json::to_value(&fault).unwrap(), json);
            assert_eq!(serde_json::from_value::<Fault>(json).unwrap(), fault);
        }
    }

    #[test]
    fn shell_fault_codes_have_stable_names() {
        for (code, name) in [
            (FaultCode::ShellHostExited, "shell_host_exited"),
            (FaultCode::ShellHostUnresponsive, "shell_host_unresponsive"),
            (
                FaultCode::ShellHostExitsRepeatedly,
                "shell_host_exits_repeatedly",
            ),
            (
                FaultCode::ShellCommandInterrupted,
                "shell_command_interrupted",
            ),
        ] {
            assert_eq!(code.as_str(), name);
            assert_eq!(serde_json::to_value(code).unwrap(), name);
        }
    }
}
