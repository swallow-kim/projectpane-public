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
    domain::{
        Fault, FaultCode,
        remote::{CredentialKey, ServerName},
    },
    platform::credentials::{CredentialStore, Secret, Stored},
};

/// Whom a password is for, and the password.
type Entry = (String, String);

#[derive(Default)]
pub struct MemoryCredentials {
    stored: Mutex<HashMap<String, Entry>>,
    /// Takes nothing more.
    pub full: AtomicBool,
    /// The next one that is read is gone after that.
    pub loses: AtomicBool,
    paused: Mutex<Option<Paused>>,
}

type Paused = (Step, Arc<AtomicBool>, mpsc::Receiver<()>);

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    /// Has read it already, so whatever happens now is not known to the reader.
    Read,
    Write,
    Remove,
}

/// A step waits until this is dropped. Only for a runtime with more threads.
pub struct Pause {
    reached: Arc<AtomicBool>,
    _goes_on: mpsc::Sender<()>,
}

impl Pause {
    pub fn is_reached(&self) -> bool {
        self.reached.load(Ordering::SeqCst)
    }
}

/// The entry for the password of a server in the list.
pub fn password_of(server: &str) -> CredentialKey {
    CredentialKey::Server(ServerName::parse(server).unwrap())
}

/// As Windows compares the names of entries.
fn folded(key: &CredentialKey) -> String {
    key.to_string().to_lowercase()
}

impl MemoryCredentials {
    pub fn get(&self, key: &CredentialKey) -> Option<Entry> {
        self.stored.lock().unwrap().get(&folded(key)).cloned()
    }

    pub fn set(&self, key: &CredentialKey, user: &str, secret: &str) {
        self.write(key, user, &Secret::new(secret)).unwrap();
    }

    pub fn pause_at_the_next(&self, step: Step) -> Pause {
        let (goes_on, waits) = mpsc::channel();
        let reached = Arc::default();
        *self.paused.lock().unwrap() = Some((step, Arc::clone(&reached), waits));
        Pause {
            reached,
            _goes_on: goes_on,
        }
    }

    fn pause_at(&self, step: Step) {
        let paused = self.paused.lock().unwrap().take_if(|(at, ..)| *at == step);
        if let Some((_, reached, waits)) = paused {
            reached.store(true, Ordering::SeqCst);
            // Ends with an error when the other end is dropped.
            let _ = tokio::task::block_in_place(|| waits.recv());
        }
    }

    pub fn len(&self) -> usize {
        self.stored.lock().unwrap().len()
    }
}

impl CredentialStore for MemoryCredentials {
    fn read(&self, key: &CredentialKey) -> Result<Option<Stored>, Fault> {
        let found = self.get(key).map(|(user, secret)| Stored {
            user,
            secret: Secret::new(secret),
        });
        if found.is_some() && self.loses.swap(false, Ordering::SeqCst) {
            self.stored.lock().unwrap().remove(&folded(key));
        }
        self.pause_at(Step::Read);
        Ok(found)
    }

    fn write(&self, key: &CredentialKey, user: &str, secret: &Secret) -> Result<(), Fault> {
        if self.full.load(Ordering::SeqCst) {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        self.pause_at(Step::Write);
        let entry = (user.to_owned(), secret.expose().to_owned());
        self.stored.lock().unwrap().insert(folded(key), entry);
        Ok(())
    }

    fn remove(&self, key: &CredentialKey) -> Result<(), Fault> {
        self.pause_at(Step::Remove);
        self.stored.lock().unwrap().remove(&folded(key));
        Ok(())
    }
}
