//! Passwords in Windows Credential Manager.
//!
//! One generic entry per login or key file, for this Windows account on this
//! PC. Every call names exactly one entry; nothing here lists any.
use crate::domain::{Fault, FaultCode, remote::CredentialKey};
use std::{fmt, ptr, slice};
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

pub trait CredentialStore: Send + Sync {
    /// `None` when nothing is stored.
    fn read(&self, key: &CredentialKey) -> Result<Option<Secret>, Fault>;
    /// Replaces what was stored.
    fn write(&self, key: &CredentialKey, secret: &Secret) -> Result<(), Fault>;
    /// Also fine when nothing was stored.
    fn remove(&self, key: &CredentialKey) -> Result<(), Fault>;
}

pub struct WindowsCredentials;

impl CredentialStore for WindowsCredentials {
    fn read(&self, key: &CredentialKey) -> Result<Option<Secret>, Fault> {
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
            // Windows does not tell apart `Me` and `me`, but a server does.
            let same = text(entry.UserName) == Some(user(key));
            let secret = str::from_utf8(blob).ok().map(Secret::new);
            wipe(blob);
            CredFree(found.cast());
            Ok(secret.filter(|_| same))
        }
    }

    fn write(&self, key: &CredentialKey, secret: &Secret) -> Result<(), Fault> {
        let bytes = secret.expose().as_bytes();
        if bytes.len() > MAX_SECRET_BYTES {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        let (mut name, mut user) = (wide(&key.to_string()), wide(&user(key)));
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
        // SAFETY: every pointer in the entry outlives the call.
        if unsafe { CredWriteW(&entry, 0) } == 0 {
            return Err(last_fault());
        }
        Ok(())
    }

    fn remove(&self, key: &CredentialKey) -> Result<(), Fault> {
        let name = wide(&key.to_string());
        // SAFETY: a NUL-terminated name.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return missing_or_fault(|| ());
        }
        Ok(())
    }
}

/// What Windows shows as the user of the entry.
fn user(key: &CredentialKey) -> String {
    match key {
        CredentialKey::Login { user, .. } => user.clone(),
        CredentialKey::KeyFile { path } => path.clone(),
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
    use std::{
        process,
        sync::atomic::{AtomicU32, Ordering},
    };

    static ENTRIES: AtomicU32 = AtomicU32::new(0);

    /// An entry of its own for one test, gone again at the end.
    struct Entry(CredentialKey);

    impl Entry {
        fn new(user: &str) -> Self {
            let number = ENTRIES.fetch_add(1, Ordering::Relaxed);
            let host = format!("{}-{number}.test.example.com", process::id());
            Self(CredentialKey::login(user, &host, 22).unwrap())
        }

        fn read(&self) -> Option<String> {
            let secret = WindowsCredentials.read(&self.0).unwrap()?;
            Some(secret.expose().to_owned())
        }

        fn write(&self, secret: &str) -> Result<(), FaultCode> {
            WindowsCredentials
                .write(&self.0, &Secret::new(secret))
                .map_err(|fault| fault.code)
        }
    }

    impl Drop for Entry {
        fn drop(&mut self) {
            let _ = WindowsCredentials.remove(&self.0);
        }
    }

    #[test]
    fn a_password_is_stored_replaced_and_removed() {
        let entry = Entry::new("deploy");
        assert_eq!(entry.read(), None);
        for password in ["비밀 p\"w'\n", "new", ""] {
            entry.write(password).unwrap();
            assert_eq!(entry.read().as_deref(), Some(password));
        }
        WindowsCredentials.remove(&entry.0).unwrap();
        assert_eq!(entry.read(), None);
        WindowsCredentials.remove(&entry.0).unwrap();
    }

    #[test]
    fn a_password_that_is_too_long_leaves_the_old_one() {
        let entry = Entry::new("deploy");
        entry.write(&"k".repeat(MAX_SECRET_BYTES)).unwrap();
        assert_eq!(
            entry.write(&"n".repeat(MAX_SECRET_BYTES + 1)),
            Err(FaultCode::PayloadLimit)
        );
        assert_eq!(entry.read(), Some("k".repeat(MAX_SECRET_BYTES)));
    }

    #[test]
    fn a_user_who_differs_only_in_case_gets_no_password() {
        let entry = Entry::new("deploy");
        entry.write("x").unwrap();
        let CredentialKey::Login { host, port, .. } = &entry.0 else {
            unreachable!();
        };
        let other = CredentialKey::login("Deploy", host, *port).unwrap();
        assert!(WindowsCredentials.read(&other).unwrap().is_none());
        assert_eq!(entry.read().as_deref(), Some("x"));
    }

    #[test]
    fn a_secret_is_never_printed() {
        assert_eq!(
            format!("{:?}", Some(Secret::new("hunter2"))),
            "Some(Secret)"
        );
    }
}
