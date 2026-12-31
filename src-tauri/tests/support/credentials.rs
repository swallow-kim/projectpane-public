//! Stored passwords in memory, so that no test touches those of Windows.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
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
    paused: Mutex<Option<(Arc<AtomicBool>, mpsc::Receiver<()>)>>,
}

/// A write waits until this is dropped. Only for a runtime with more threads.
pub struct Pause {
    reached: Arc<AtomicBool>,
    _goes_on: mpsc::Sender<()>,
}

impl Pause {
    pub fn is_reached(&self) -> bool {
        self.reached.load(Ordering::SeqCst)
    }
}

impl MemoryCredentials {
    pub fn get(&self, key: &CredentialKey) -> Option<String> {
        self.stored.lock().unwrap().get(key).cloned()
    }

    pub fn set(&self, key: &CredentialKey, secret: &str) {
        self.write(key, &Secret::new(secret)).unwrap();
    }

    pub fn pause_at_the_next_write(&self) -> Pause {
        let (goes_on, waits) = mpsc::channel();
        let reached = Arc::default();
        *self.paused.lock().unwrap() = Some((Arc::clone(&reached), waits));
        Pause {
            reached,
            _goes_on: goes_on,
        }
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
        let paused = self.paused.lock().unwrap().take();
        if let Some((reached, waits)) = paused {
            reached.store(true, Ordering::SeqCst);
            // Ends with an error when the other end is dropped.
            let _ = tokio::task::block_in_place(|| waits.recv());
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
