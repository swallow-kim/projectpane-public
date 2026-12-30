//! Stored passwords in memory, so that no test touches those of Windows.

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use projectpane_core::{
    domain::{Fault, FaultCode, remote::CredentialKey},
    platform::credentials::{CredentialStore, Secret},
};

#[derive(Default)]
pub struct MemoryCredentials {
    stored: Mutex<HashMap<CredentialKey, String>>,
    /// Takes nothing more.
    pub full: AtomicBool,
}

impl MemoryCredentials {
    pub fn get(&self, key: &CredentialKey) -> Option<String> {
        self.stored.lock().unwrap().get(key).cloned()
    }

    pub fn set(&self, key: &CredentialKey, secret: &str) {
        self.write(key, &Secret::new(secret)).unwrap();
    }

    pub fn len(&self) -> usize {
        self.stored.lock().unwrap().len()
    }
}

impl CredentialStore for MemoryCredentials {
    fn read(&self, key: &CredentialKey) -> Result<Option<Secret>, Fault> {
        Ok(self.get(key).map(Secret::new))
    }

    fn write(&self, key: &CredentialKey, secret: &Secret) -> Result<(), Fault> {
        if self.full.load(Ordering::SeqCst) {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        let secret = secret.expose().to_owned();
        self.stored.lock().unwrap().insert(key.clone(), secret);
        Ok(())
    }

    fn remove(&self, key: &CredentialKey) -> Result<(), Fault> {
        self.stored.lock().unwrap().remove(key);
        Ok(())
    }
}
