//! Passwords in Windows Credential Manager.
//!
//! One generic entry per server or key file, for this Windows account on this
//! PC. Every call names exactly one entry; nothing here lists any.
use crate::domain::{Fault, FaultCode, remote::CredentialKey};
use std::{
    fmt, ptr, slice,
    sync::{Mutex, MutexGuard, PoisonError},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    },
};

/// The most bytes Windows keeps in one entry (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
pub const MAX_SECRET_BYTES: usize = 5 * 512;

/// A password or a code. It is never printed, and its memory is overwritten
/// when it is dropped.
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zeros are valid UTF-8, and nothing reads the text any more.
        wipe(unsafe { self.0.as_bytes_mut() });
    }
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: a valid, exclusive reference. Volatile, so that the write is
        // not left out because nobody reads it.
        unsafe { ptr::write_volatile(byte, 0) };
    }
}

pub struct Stored {
    /// Whom the password is for, as Windows shows it.
    pub user: String,
    pub secret: Secret,
}

pub trait CredentialStore: Send + Sync {
    /// `None` when nothing is stored.
    fn read(&self, key: &CredentialKey) -> Result<Option<Stored>, Fault>;
    /// Replaces what was stored, whomever that was for.
    fn write(&self, key: &CredentialKey, user: &str, secret: &Secret) -> Result<(), Fault>;
    /// Also fine when nothing was stored.
    fn remove(&self, key: &CredentialKey) -> Result<(), Fault>;
}

pub struct WindowsCredentials;

/// Windows loses changes that are made at the same time: a new entry is missing
/// or a removed one comes back. So the app makes one after the other.
fn my_turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CredentialStore for WindowsCredentials {
    fn read(&self, key: &CredentialKey) -> Result<Option<Stored>, Fault> {
        let _turn = my_turn();
        let name = wide(&key.to_string());
        let mut found: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: a NUL-terminated name and a place for the one result.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) } == 0 {
            return missing_or_fault(|| None);
        }
        // SAFETY: Windows returned one entry, which stays valid and is only
        // ours until CredFree. An empty secret may have a null pointer.
        unsafe {
            let entry = &*found;
            let blob: &mut [u8] = if entry.CredentialBlob.is_null() {
                &mut []
            } else {
                slice::from_raw_parts_mut(entry.CredentialBlob, entry.CredentialBlobSize as usize)
            };
            let user = text(entry.UserName);
            let secret = str::from_utf8(blob).ok().map(Secret::new);
            wipe(blob);
            CredFree(found.cast());
            Ok(user
                .zip(secret)
                .map(|(user, secret)| Stored { user, secret }))
        }
    }

    fn write(&self, key: &CredentialKey, user: &str, secret: &Secret) -> Result<(), Fault> {
        let bytes = secret.expose().as_bytes();
        if bytes.len() > MAX_SECRET_BYTES {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        let (mut name, mut user) = (wide(&key.to_string()), wide(user));
        let entry = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            UserName: user.as_mut_ptr(),
            CredentialBlobSize: bytes.len() as u32,
            // Only read by CredWriteW.
            CredentialBlob: bytes.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        let _turn = my_turn();
        // SAFETY: every pointer in the entry outlives the call.
        if unsafe { CredWriteW(&entry, 0) } == 0 {
            return Err(last_fault());
        }
        Ok(())
    }

    fn remove(&self, key: &CredentialKey) -> Result<(), Fault> {
        let _turn = my_turn();
        let name = wide(&key.to_string());
        // SAFETY: a NUL-terminated name.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return missing_or_fault(|| ());
        }
        Ok(())
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// # Safety
/// `text` is null or ends with a NUL.
unsafe fn text(text: *const u16) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller promises the NUL.
    unsafe {
        let length = (0..).take_while(|&n| *text.add(n) != 0).count();
        String::from_utf16(slice::from_raw_parts(text, length)).ok()
    }
}

fn missing_or_fault<T>(missing: impl FnOnce() -> T) -> Result<T, Fault> {
    // SAFETY: reads the calling thread's last error.
    match unsafe { GetLastError() } {
        ERROR_NOT_FOUND => Ok(missing()),
        _ => Err(Fault::new(FaultCode::IoError)),
    }
}

fn last_fault() -> Fault {
    std::io::Error::last_os_error().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::ServerName;
    use std::{
        process,
        sync::atomic::{AtomicU32, Ordering},
        thread,
    };

    static ENTRIES: AtomicU32 = AtomicU32::new(0);

    /// An entry of its own for one test, gone again at the end.
    struct Entry(CredentialKey);

    impl Entry {
        fn new() -> Self {
            let number = ENTRIES.fetch_add(1, Ordering::Relaxed);
            Self::of(&format!("test-{}-{number}.example.com", process::id()))
        }

        fn of(server: &str) -> Self {
            Self(CredentialKey::Server(ServerName::parse(server).unwrap()))
        }

        /// Whom it is for, and the password.
        fn read(&self) -> Option<(String, String)> {
            let Stored { user, secret } = WindowsCredentials.read(&self.0).unwrap()?;
            Some((user, secret.expose().to_owned()))
        }

        fn write(&self, user: &str, secret: &str) -> Result<(), FaultCode> {
            WindowsCredentials
                .write(&self.0, user, &Secret::new(secret))
                .map_err(|fault| fault.code)
        }
    }

    fn stored(user: &str, secret: &str) -> Option<(String, String)> {
        Some((user.to_owned(), secret.to_owned()))
    }

    impl Drop for Entry {
        fn drop(&mut self) {
            let _ = WindowsCredentials.remove(&self.0);
        }
    }

    #[test]
    fn a_password_is_stored_replaced_and_removed() {
        let entry = Entry::new();
        assert_eq!(entry.read(), None);
        for (user, password) in [
            ("deploy@db.example.com", "비밀 p\"w'\n"),
            ("deploy@db.example.com", "new"),
            // A server that has moved keeps no password for the old address.
            ("Deploy@[::1]:2222 (웹)", ""),
        ] {
            entry.write(user, password).unwrap();
            assert_eq!(entry.read(), stored(user, password));
        }
        WindowsCredentials.remove(&entry.0).unwrap();
        assert_eq!(entry.read(), None);
        WindowsCredentials.remove(&entry.0).unwrap();
    }

    #[test]
    fn a_password_that_is_too_long_leaves_the_old_one() {
        let entry = Entry::new();
        let longest = "k".repeat(MAX_SECRET_BYTES);
        entry.write("deploy", &longest).unwrap();
        assert_eq!(
            entry.write("deploy", &"n".repeat(MAX_SECRET_BYTES + 1)),
            Err(FaultCode::PayloadLimit)
        );
        assert_eq!(entry.read(), stored("deploy", &longest));
    }

    #[test]
    fn servers_whose_names_differ_only_in_case_have_a_password_each() {
        let number = ENTRIES.fetch_add(1, Ordering::Relaxed);
        let entries = ["web", "Web", "WEB"]
            .map(|name| Entry::of(&format!("{name}-{}-{number}.example.com", process::id())));
        for (entry, password) in entries.iter().zip(["one", "two", "three"]) {
            entry.write("deploy", password).unwrap();
        }
        assert_eq!(
            entries.each_ref().map(Entry::read),
            ["one", "two", "three"].map(|password| stored("deploy", password))
        );
    }

    #[test]
    fn passwords_of_several_servers_can_change_at_the_same_time() {
        let entries: Vec<_> = (0..8).map(|_| Entry::new()).collect();
        thread::scope(|threads| {
            for entry in &entries {
                threads.spawn(|| {
                    for password in ["one", "two", "three", "four"] {
                        entry.write("deploy", password).unwrap();
                        assert_eq!(entry.read(), stored("deploy", password));
                        WindowsCredentials.remove(&entry.0).unwrap();
                        assert_eq!(entry.read(), None);
                    }
                });
            }
        });
        // None has come back.
        for entry in &entries {
            assert_eq!(entry.read(), None);
        }
    }

    #[test]
    fn a_secret_is_never_printed() {
        assert_eq!(
            format!("{:?}", Some(Secret::new("hunter2"))),
            "Some(Secret)"
        );
    }
}
