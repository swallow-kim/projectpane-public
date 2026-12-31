//! Which servers there are: the ones saved in the app and those of the ssh
//! config. And what another login to one of them takes, without the passwords.
//!
//! Everything here waits for the disk.
use super::logins::{LoginRecord, Logins};
use crate::{
    domain::{
        Fault, FaultCode,
        remote::{CredentialKey, RemoteFavorite, RemotePath, SavedLogin, SavedServer, ServerName},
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

/// What the window shows of the file, and why that is not there.
#[derive(Default)]
pub struct Listing {
    pub servers: Vec<Listed>,
    pub favorites: Vec<RemoteFavorite>,
    pub fault: Option<FaultCode>,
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
    pub fn list(&self) -> Listing {
        let (saved, fault) = match self.store.load() {
            Ok(document) => (Some(document), None),
            Err(fault) => (None, Some(fault.code)),
        };
        let (saved, logins, favorites) = saved.map_or_else(Default::default, |document| {
            (document.servers, document.logins, document.favorites)
        });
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
        Listing {
            servers,
            favorites,
            fault,
        }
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

    /// The folder the person wants to see first. `None` when the server says.
    pub fn first_folder(&self, server: &ServerName) -> Option<RemotePath> {
        let saved = self.store.load().ok()?.servers;
        let saved = saved.into_iter().find(|saved| &saved.name == server)?;
        RemotePath::typed(saved.name, &saved.start_path).ok()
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

    /// Adds a favorite folder at the end or, with `replaces`, puts it in the
    /// place of the one with that path.
    pub fn save_favorite(
        &self,
        favorite: RemoteFavorite,
        replaces: Option<&RemotePath>,
    ) -> Result<(), Fault> {
        self.edit(|next| {
            let mut paths = next.favorites.iter().map(|known| &known.path);
            let taken = paths.clone().position(|path| path == &favorite.path);
            let old = match replaces {
                None => None,
                Some(old) => {
                    let place = paths.position(|path| path == old);
                    Some(place.ok_or(Fault::new(FaultCode::NotFound))?)
                }
            };
            if taken.is_some() && taken != old {
                return Err(Fault::new(FaultCode::DestinationExists));
            }
            match old {
                Some(place) => next.favorites[place] = favorite,
                None => next.favorites.push(favorite),
            }
            Ok(true)
        })
    }

    pub fn remove_favorite(&self, path: &RemotePath) -> Result<(), Fault> {
        self.edit(|next| {
            let before = next.favorites.len();
            next.favorites.retain(|favorite| &favorite.path != path);
            Ok(next.favorites.len() < before)
        })
    }

    /// Writes down what a login that has worked says about the next one. Gives
    /// `false` when a password it used is not stored any more.
    pub fn remember(&self, server: &ServerName, login: &LoginRecord) -> Result<bool, Fault> {
        let mut all_there = true;
        self.change_login(server, |known| {
            // The person can have removed it in the meantime.
            all_there = login.credentials.iter().all(|key| self.logins.has(key));
            known.needs_person = login.typed || !all_there;
            for key in &login.credentials {
                if !known.credentials.contains(key) {
                    known.credentials.push(key.clone());
                }
            }
        })?;
        Ok(all_there)
    }

    /// Writes down what a login that has not worked says about the next one.
    pub fn remember_failure(&self, server: &ServerName, needs_person: bool) -> Result<(), Fault> {
        self.change_login(server, |known| known.needs_person |= needs_person)
    }

    /// Whatever is stored stays in the list as long as Windows has it, also when
    /// a login did not need it. Otherwise nobody could remove it any more.
    fn change_login(
        &self,
        server: &ServerName,
        change: impl FnOnce(&mut SavedLogin),
    ) -> Result<(), Fault> {
        self.edit(|next| {
            let place = next.logins.iter().position(|login| &login.server == server);
            let nothing = nothing_about(server);
            let mut login = place.map_or(&nothing, |place| &next.logins[place]).clone();
            change(&mut login);
            login.credentials.retain(|key| self.logins.has(key));
            let own = CredentialKey::Server(server.clone());
            login.refused = self.logins.is_refused(server) && self.logins.has(&own);
            let is_news = place.map_or(&nothing, |place| &next.logins[place]) != &login;
            // Most servers open with a key, and then there is nothing to say.
            match (place, login == nothing) {
                (Some(place), false) => next.logins[place] = login,
                (Some(place), true) => drop(next.logins.remove(place)),
                (None, false) => next.logins.push(login),
                (None, true) => {}
            }
            Ok(is_news)
        })
    }

    /// The servers that open with a stored password of this one, which is one of
    /// them if it has any.
    pub fn sharing(&self, server: &ServerName) -> Result<Vec<ServerName>, Fault> {
        let logins = self.store.load()?.logins;
        let own = credentials_of(&logins, server);
        let sharing = logins
            .into_iter()
            .filter(|login| login.credentials.iter().any(|key| own.contains(key)));
        Ok(sharing.map(|login| login.server).collect())
    }

    /// Removes the stored passwords of a server, for all that open with them.
    /// Gives those servers. Their logins take the person again.
    pub fn forget_login(&self, server: &ServerName) -> Result<Vec<ServerName>, Fault> {
        let mut changed = Vec::new();
        self.edit(|next| {
            self.forget_password(server)?;
            let own = credentials_of(&next.logins, server);
            for key in &own {
                self.logins.forget(key)?;
            }
            for login in &mut next.logins {
                let before = login.credentials.len();
                login.credentials.retain(|key| !own.contains(key));
                if login.credentials.len() < before {
                    login.needs_person = true;
                    login.refused &= &login.server != server;
                    changed.push(login.server.clone());
                }
            }
            Ok(!changed.is_empty())
        })?;
        Ok(changed)
    }

    /// Gives a server another name, for all that is known about its login.
    pub fn move_login(&self, from: &ServerName, to: &ServerName) -> Result<(), Fault> {
        let old = CredentialKey::Server(from.clone());
        let new = CredentialKey::Server(to.clone());
        self.edit(|next| {
            self.logins.rename(&old, &new)?;
            let mut logins = next.logins.iter_mut();
            let Some(login) = logins.find(|login| &login.server == from) else {
                return Ok(false);
            };
            login.server = to.clone();
            let mut keys = login.credentials.iter_mut();
            if let Some(key) = keys.find(|key| **key == old) {
                *key = new;
            }
            Ok(true)
        })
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
        self.forget_password(server)?;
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

    /// Also when the list does not say that there is one, as the app can end
    /// before that is written.
    fn forget_password(&self, server: &ServerName) -> Result<(), Fault> {
        self.logins.forget(&CredentialKey::Server(server.clone()))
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

fn credentials_of(logins: &[SavedLogin], server: &ServerName) -> Vec<CredentialKey> {
    let mut logins = logins.iter();
    let login = logins.find(|login| &login.server == server);
    login.map_or_else(Vec::new, |login| login.credentials.clone())
}

/// As good as no entry.
fn nothing_about(server: &ServerName) -> SavedLogin {
    SavedLogin {
        server: server.clone(),
        credentials: Vec::new(),
        needs_person: false,
        refused: false,
    }
}
