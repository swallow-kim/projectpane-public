//! What the error text of ssh.exe means.
//!
//! The text itself goes nowhere: it holds addresses and names. The greeting of
//! the server is in it as well, so a server can choose the code. That only
//! changes what the person is told about this one server.
use crate::domain::FaultCode;

/// From the most telling to the least; the order of the lines says nothing.
const MEANINGS: [(&str, FaultCode); 16] = [
    // Before "Host key verification failed.", which follows it.
    (
        "REMOTE HOST IDENTIFICATION HAS CHANGED",
        FaultCode::HostKeyChanged,
    ),
    ("REVOKED HOST KEY DETECTED", FaultCode::HostKeyChanged),
    ("Host key verification failed.", FaultCode::HostKeyRejected),
    ("bad configuration options", FaultCode::SshConfigInvalid),
    ("Bad owner or permissions on", FaultCode::SshConfigInvalid),
    ("Could not resolve hostname", FaultCode::HostNotFound),
    ("connect to host ", FaultCode::HostUnreachable),
    (
        "timed out during banner exchange",
        FaultCode::HostUnreachable,
    ),
    ("Unable to negotiate with", FaultCode::HostUnsupported),
    ("Protocol major versions differ", FaultCode::HostUnsupported),
    // Before the refusal that follows when no other key helps.
    ("UNPROTECTED PRIVATE KEY FILE", FaultCode::KeyFileExposed),
    ("Too many authentication failures", FaultCode::AuthFailed),
    (": Permission denied (", FaultCode::AuthFailed),
    ("subsystem request failed", FaultCode::SftpUnavailable),
    // Hangs up at once, or is no SSH server. Also the last word when the way
    // over a jump host fails, so everything else counts more.
    ("kex_exchange_identification: ", FaultCode::HostUnreachable),
    ("banner exchange: ", FaultCode::HostUnreachable),
];

/// Why ssh.exe ended, from what it wrote.
pub(super) fn classify(errors: &str) -> FaultCode {
    MEANINGS
        .iter()
        .find(|(text, _)| errors.contains(text))
        .map_or(FaultCode::RemoteDisconnected, |(_, code)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_of_ssh_becomes_a_code() {
        for (text, code) in [
            (
                "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
                 @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
                 @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
                 IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\n\
                 Host key verification failed.\r\n",
                FaultCode::HostKeyChanged,
            ),
            (
                "Host key verification failed.\r\n",
                FaultCode::HostKeyRejected,
            ),
            (
                "C:\\Users\\me/.ssh/config: line 3: Bad configuration option: usekeychain\r\n\
                 C:\\Users\\me/.ssh/config: terminating, 1 bad configuration options\r\n",
                FaultCode::SshConfigInvalid,
            ),
            (
                "Bad owner or permissions on C:\\Users\\me/.ssh/config\r\n",
                FaultCode::SshConfigInvalid,
            ),
            (
                "ssh: Could not resolve hostname db.example.com: No such host is known. \r\n",
                FaultCode::HostNotFound,
            ),
            (
                "ssh: connect to host 127.0.0.1 port 1: Connection refused\r\n",
                FaultCode::HostUnreachable,
            ),
            (
                "ssh: connect to host 127.0.0.1 port 1: Connection timed out\r\n",
                FaultCode::HostUnreachable,
            ),
            (
                "banner exchange: Connection to UNKNOWN port -1: Connection refused\r\n",
                FaultCode::HostUnreachable,
            ),
            (
                "Connection timed out during banner exchange\r\n\
                 Connection to 127.0.0.1 port 1 timed out\r\n",
                FaultCode::HostUnreachable,
            ),
            (
                "kex_exchange_identification: read: Unknown error\r\n\
                 banner exchange: Connection to 127.0.0.1 port 1: Unknown error\r\n",
                FaultCode::HostUnreachable,
            ),
            (
                "Unable to negotiate with 127.0.0.1 port 22: no matching host key type found. \
                 Their offer: ssh-rsa,ssh-dss\r\n",
                FaultCode::HostUnsupported,
            ),
            (
                "Protocol major versions differ: 2 vs. 1\r\n\
                 banner exchange: Connection to 127.0.0.1 port 1: could not read \
                 protocol version\r\n",
                FaultCode::HostUnsupported,
            ),
            (
                "@         WARNING: UNPROTECTED PRIVATE KEY FILE!          @\r\n\
                 Permissions for 'C:\\\\keys\\\\id' are too open.\r\n\
                 me@db.example.com: Permission denied (publickey).\r\n",
                FaultCode::KeyFileExposed,
            ),
            (
                "me@db.example.com: Permission denied (publickey,password).\r\n",
                FaultCode::AuthFailed,
            ),
            (
                "Received disconnect from 127.0.0.1 port 22:2: Too many authentication failures\r\n",
                FaultCode::AuthFailed,
            ),
            (
                "subsystem request failed on channel 0\r\n",
                FaultCode::SftpUnavailable,
            ),
            (
                "Timeout, server 127.0.0.1 not responding.\r\n",
                FaultCode::RemoteDisconnected,
            ),
            ("", FaultCode::RemoteDisconnected),
            ("something new\r\n", FaultCode::RemoteDisconnected),
        ] {
            assert_eq!(classify(text), code, "{text}");
        }
    }

    #[test]
    fn behind_a_jump_host_the_real_cause_counts() {
        let text = "me@jump.example.com: Permission denied (password).\r\n\
            kex_exchange_identification: Connection closed by remote host\r\n";
        assert_eq!(classify(text), FaultCode::AuthFailed);
    }
}
