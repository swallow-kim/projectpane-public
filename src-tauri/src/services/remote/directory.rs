//! Which servers there are: the ones saved in the app and those of the ssh
//! config. And what another login to one of them takes, without the passwords.
//!
//! Everything here waits for the disk.
use super::logins::Logins;
use crate::{
    domain::{
        Fault, FaultCode,
        remote::{SavedLogin, SavedServer, ServerName},
    },
    persistence::servers::{ServerStore, ServersChange},
    platform::ssh::{config::config_hosts, launch::SshTarget},
};
use std::{
    mem,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

pub struct Directory {
    /// Where `.ssh\config` is.
    home: PathBuf,
    store: ServerStore,
    logins: Arc<Logins>,
    /// Held from reading the file until it is written.
    editing: Mutex<()>,
}

pub struct Listed {
    pub name: ServerName,
    /// `None` for a host of the ssh config.
    pub saved: Option<SavedServer>,
    pub saved_login: bool,
}

impl Directory {
    pub fn new(home: PathBuf, store: ServerStore, logins: Arc<Logins>) -> Self {
        Self {
            home,
            store,
            logins,
            editing: Mutex::default(),
        }
    }

    /// All servers, the saved ones first. When those cannot be read the others
    /// are still there.
    pub fn list(&self) -> (Vec<Listed>, Option<FaultCode>) {
        let (saved, logins, fault) = match self.store.load() {
            Ok(document) => (document.servers, document.logins, None),
            Err(fault) => (Vec::new(), Vec::new(), Some(fault.code)),
        };
        let mut hosts = config_hosts(&self.home);
        hosts.retain(|host| saved.iter().all(|server| &server.name != host));
        let own = saved
            .into_iter()
            .map(|server| (server.name.clone(), Some(server)));
        let servers = own
            .chain(hosts.into_iter().map(|host| (host, None)))
            .map(|(name, saved)| Listed {
                saved_login: logins
                    .iter()
                    .any(|login| login.server == name && !login.credentials.is_empty()),
                name,
                saved,
            })
            .collect();
        (servers, fault)
    }

    /// Where a server is, and what is known about its login.
    pub fn find(&self, server: &ServerName) -> Result<(SshTarget, SavedLogin), Fault> {
        let document = self.store.load();
        let saved = document.iter().flat_map(|document| &document.servers);
        let target = if let Some(saved) = saved.into_iter().find(|saved| &saved.name == server) {
            SshTarget::Saved(saved.clone())
        } else if config_hosts(&self.home).contains(server) {
            SshTarget::ConfigHost(server.clone())
        } else {
            return Err(document.err().unwrap_or(Fault::new(FaultCode::NotFound)));
        };
        Ok((target, self.login(server)))
    }

    /// What is known about the login to a server.
    pub fn login(&self, server: &ServerName) -> SavedLogin {
        let logins = self.store.load().map(|document| document.logins);
        let mut logins = logins.unwrap_or_default().into_iter();
        logins
            .find(|login| &login.server == server)
            .unwrap_or_else(|| nothing_about(server))
    }

    /// `Web` and `web` would look like one server.
    pub fn is_taken(&self, name: &ServerName) -> Result<bool, Fault> {
        let saved = self.store.load()?.servers;
        let mut names = saved
            .into_iter()
            .map(|server| server.name)
            .chain(config_hosts(&self.home));
        Ok(names.any(|taken| taken.as_str().eq_ignore_ascii_case(name.as_str())))
    }

    pub fn add(&self, server: SavedServer) -> Result<(), Fault> {
        if self.is_taken(&server.name)? {
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        self.edit(|next| {
            next.servers.push(server);
            Ok(true)
        })
    }

    /// Gives the server of this name as it was.
    pub fn replace(&self, server: SavedServer) -> Result<SavedServer, Fault> {
        let mut old = Err(Fault::new(FaultCode::NotFound));
        self.edit(|next| {
            let mut servers = next.servers.iter_mut();
            if let Some(place) = servers.find(|old| old.name == server.name) {
                old = Ok(mem::replace(place, server));
            }
            Ok(old.is_ok())
        })?;
        old
    }

    /// Removes a saved server with everything that belongs to it.
    pub fn remove(&self, server: &ServerName) -> Result<(), Fault> {
        self.edit(|next| {
            let before = next.servers.len();
            next.servers.retain(|saved| &saved.name != server);
            if next.servers.len() == before {
                return Err(Fault::new(FaultCode::NotFound));
            }
            next.favorites
                .retain(|favorite| favorite.path.server() != server);
            self.take_login(next, server)?;
            Ok(true)
        })
    }

    /// Writes down what another login takes, if it is news.
    pub fn remember(&self, login: SavedLogin) -> Result<(), Fault> {
        self.edit(|next| {
            let place = next
                .logins
                .iter()
                .position(|old| old.server == login.server);
            let old = place.map(|place| next.logins.remove(place));
            let nothing = nothing_about(&login.server);
            let is_news = old.as_ref().unwrap_or(&nothing) != &login;
            // Most servers open with a key, and then there is nothing to say.
            if login != nothing {
                next.logins.push(login);
            }
            Ok(is_news)
        })
    }

    /// Removes the stored passwords of a server. Gives whether it had some;
    /// then a login takes the person again.
    pub fn forget_login(&self, server: &ServerName) -> Result<bool, Fault> {
        let mut had_some = false;
        self.edit(|next| {
            let old = self.take_login(next, server)?;
            had_some = old.is_some_and(|old| !old.credentials.is_empty());
            if had_some {
                next.logins.push(SavedLogin {
                    needs_person: true,
                    ..nothing_about(server)
                });
            }
            Ok(had_some)
        })?;
        Ok(had_some)
    }

    /// Removes all that is known about the login to a server.
    pub fn drop_login(&self, server: &ServerName) -> Result<(), Fault> {
        self.edit(|next| Ok(self.take_login(next, server)?.is_some()))
    }

    /// Takes the login out of the list, and its passwords out of Windows unless
    /// another server opens with them too.
    fn take_login(
        &self,
        next: &mut ServersChange,
        server: &ServerName,
    ) -> Result<Option<SavedLogin>, Fault> {
        let place = next.logins.iter().position(|login| &login.server == server);
        let Some(old) = place.map(|place| next.logins.remove(place)) else {
            return Ok(None);
        };
        for key in &old.credentials {
            let mut others = next.logins.iter();
            if !others.any(|other| other.credentials.contains(key)) {
                self.logins.forget(key)?;
            }
        }
        Ok(Some(old))
    }

    /// Changes the file, unless `change` gives `false`.
    fn edit(
        &self,
        change: impl FnOnce(&mut ServersChange) -> Result<bool, Fault>,
    ) -> Result<(), Fault> {
        let _editing = self.editing.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.store.load()?;
        let mut next = ServersChange {
            servers: now.servers,
            favorites: now.favorites,
            logins: now.logins,
        };
        if change(&mut next)? {
            self.store.save(now.revision, next)?;
        }
        Ok(())
    }
}

/// As good as no entry.
fn nothing_about(server: &ServerName) -> SavedLogin {
    SavedLogin {
        server: server.clone(),
        credentials: Vec::new(),
        needs_person: false,
    }
}
