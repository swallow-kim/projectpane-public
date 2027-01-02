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
    // Servers. Versions before 2.4 do not know these, so they never go into
    // the project files or the operation log.
    /// The OpenSSH client of Windows is not installed.
    SshMissing,
    /// It is, but too old to be used safely.
    SshOutdated,
    SshConfigInvalid,
    /// Only a person can answer what the server asks.
    LoginNeeded,
    AuthFailed,
    KeyFileMissing,
    /// Others on this PC can read the key file, so OpenSSH does not use it.
    KeyFileExposed,
    /// The server is not the one that was there before.
    HostKeyChanged,
    HostKeyRejected,
    HostNotFound,
    HostUnreachable,
    /// It only knows ciphers or keys that the OpenSSH on this PC refuses.
    HostUnsupported,
    SftpUnavailable,
    /// The server writes text where SFTP should begin.
    RemoteNoise,
    RemoteDisconnected,
    /// The file on the server is not the one that was read before.
    RemoteChanged,
    /// A file that was begun under another name is still on the server.
    PartLeft,
    /// The file on the server is not the old one any more, and not the new one.
    PartlyWritten,
    /// Links on this PC are not followed.
    LinkSkipped,
    /// Nothing can be called that where it should go.
    NameNotAllowed,
    /// Another name differs only in case, which is the same to Windows.
    NameCaseConflict,
    /// The name on the server is not UTF-8.
    NameNotText,
    /// The link leads to a folder that it is in.
    LinkLoop,
    /// A device, a pipe or a socket.
    SpecialFile,
    /// What should be copied and what should be replaced is one file.
    SameFile,
    /// A folder should go into itself.
    IntoItself,
    /// A server has refused to move something to a folder on another disk. That
    /// can be the reason.
    OtherDisk,
    /// The top of a server, or the folder that a login begins in.
    ProtectedFolder,
    /// Something in the folder could not be removed.
    FolderKept,
    /// It has been copied up to where it ended at first.
    SourceGrew,
    /// It has been copied without its permissions or without its time.
    NotAllKept,
    /// The server has not said whether it was done.
    OutcomeUnknown,
    /// Nobody tells how large the file is, and it has no end soon.
    SizeUnknown,
    /// A file that could not be removed is not read-only any more.
    ModeNotRestored,
    /// There was nothing to change.
    AlreadySo,
    /// The name stands for another server, or for another user of it, since the
    /// work was prepared.
    ServerChanged,
    /// Too much to open in an editor by a double click.
    TooLargeToEdit,
    /// A program, or something that Windows would run.
    ProgramNotOpened,
    /// A newer version of the app wrote the file.
    NewerData,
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
            Self::SshMissing => "ssh_missing",
            Self::SshOutdated => "ssh_outdated",
            Self::SshConfigInvalid => "ssh_config_invalid",
            Self::LoginNeeded => "login_needed",
            Self::AuthFailed => "auth_failed",
            Self::KeyFileMissing => "key_file_missing",
            Self::KeyFileExposed => "key_file_exposed",
            Self::HostKeyChanged => "host_key_changed",
            Self::HostKeyRejected => "host_key_rejected",
            Self::HostNotFound => "host_not_found",
            Self::HostUnreachable => "host_unreachable",
            Self::HostUnsupported => "host_unsupported",
            Self::SftpUnavailable => "sftp_unavailable",
            Self::RemoteNoise => "remote_noise",
            Self::RemoteDisconnected => "remote_disconnected",
            Self::RemoteChanged => "remote_changed",
            Self::PartLeft => "part_left",
            Self::PartlyWritten => "partly_written",
            Self::LinkSkipped => "link_skipped",
            Self::NameNotAllowed => "name_not_allowed",
            Self::NameCaseConflict => "name_case_conflict",
            Self::NameNotText => "name_not_text",
            Self::LinkLoop => "link_loop",
            Self::SpecialFile => "special_file",
            Self::SameFile => "same_file",
            Self::IntoItself => "into_itself",
            Self::OtherDisk => "other_disk",
            Self::ProtectedFolder => "protected_folder",
            Self::FolderKept => "folder_kept",
            Self::SourceGrew => "source_grew",
            Self::NotAllKept => "not_all_kept",
            Self::OutcomeUnknown => "outcome_unknown",
            Self::SizeUnknown => "size_unknown",
            Self::ModeNotRestored => "mode_not_restored",
            Self::AlreadySo => "already_so",
            Self::ServerChanged => "server_changed",
            Self::TooLargeToEdit => "too_large_to_edit",
            Self::ProgramNotOpened => "program_not_opened",
            Self::NewerData => "newer_data",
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
    fn server_fault_codes_have_stable_names() {
        for (code, name) in [
            (FaultCode::SshMissing, "ssh_missing"),
            (FaultCode::SshOutdated, "ssh_outdated"),
            (FaultCode::SshConfigInvalid, "ssh_config_invalid"),
            (FaultCode::LoginNeeded, "login_needed"),
            (FaultCode::NewerData, "newer_data"),
            (FaultCode::AuthFailed, "auth_failed"),
            (FaultCode::KeyFileMissing, "key_file_missing"),
            (FaultCode::KeyFileExposed, "key_file_exposed"),
            (FaultCode::HostKeyChanged, "host_key_changed"),
            (FaultCode::HostKeyRejected, "host_key_rejected"),
            (FaultCode::HostNotFound, "host_not_found"),
            (FaultCode::HostUnreachable, "host_unreachable"),
            (FaultCode::HostUnsupported, "host_unsupported"),
            (FaultCode::SftpUnavailable, "sftp_unavailable"),
            (FaultCode::RemoteNoise, "remote_noise"),
            (FaultCode::RemoteDisconnected, "remote_disconnected"),
            (FaultCode::RemoteChanged, "remote_changed"),
            (FaultCode::PartLeft, "part_left"),
            (FaultCode::PartlyWritten, "partly_written"),
            (FaultCode::LinkSkipped, "link_skipped"),
            (FaultCode::NameNotAllowed, "name_not_allowed"),
            (FaultCode::NameCaseConflict, "name_case_conflict"),
            (FaultCode::NameNotText, "name_not_text"),
            (FaultCode::LinkLoop, "link_loop"),
            (FaultCode::SpecialFile, "special_file"),
            (FaultCode::SameFile, "same_file"),
            (FaultCode::IntoItself, "into_itself"),
            (FaultCode::OtherDisk, "other_disk"),
            (FaultCode::ProtectedFolder, "protected_folder"),
            (FaultCode::FolderKept, "folder_kept"),
            (FaultCode::SourceGrew, "source_grew"),
            (FaultCode::NotAllKept, "not_all_kept"),
            (FaultCode::OutcomeUnknown, "outcome_unknown"),
            (FaultCode::SizeUnknown, "size_unknown"),
            (FaultCode::ModeNotRestored, "mode_not_restored"),
            (FaultCode::AlreadySo, "already_so"),
            (FaultCode::ServerChanged, "server_changed"),
            (FaultCode::TooLargeToEdit, "too_large_to_edit"),
            (FaultCode::ProgramNotOpened, "program_not_opened"),
        ] {
            assert_eq!(code.as_str(), name);
            assert_eq!(serde_json::to_value(code).unwrap(), name);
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
