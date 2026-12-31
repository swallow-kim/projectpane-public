fn main() {
    // First: ssh.exe passes its question as the first argument, and a server
    // chooses the text.
    #[cfg(windows)]
    if let Some(code) = projectpane_core::platform::ssh::askpass::helper_main() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--shell-menu") {
        if projectpane_core::platform::explorer::shell_host_main::run().is_err() {
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--pick-folder") {
        if projectpane_core::platform::explorer::folder_picker::run().is_err() {
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--watch") {
        if projectpane_core::platform::change_watch::run().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if projectpane_core::platform::worker::run().is_err() {
        // Do not log paths, names, or raw OS errors.
        std::process::exit(1);
    }
}
