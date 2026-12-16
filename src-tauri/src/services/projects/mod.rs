mod api;
mod documents;
mod favorites;
use super::id;
pub use favorites::{Favorite, Favorites, SaveFavorites};
mod editing;
mod loading;
mod mutations;
mod ordering;
mod turn;

// All store-using tests share the production process-wide writer. Serialize
// independent fixtures, while keeping each test's deliberate races intact.
#[cfg(test)]
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

use crate::persistence::projects::ProjectStore;
pub use api::*;
pub use turn::ProjectTurn;

pub struct ProjectService {
    store: ProjectStore,
}
impl ProjectService {
    fn transaction<T>(
        &self,
        operation: impl FnOnce(&crate::persistence::projects::Transaction<'_>) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        self.store.transaction(|tx| {
            editing::recover(tx)?;
            operation(tx)
        })
    }

    pub const fn new(store: ProjectStore) -> Self {
        Self { store }
    }
}

#[cfg(all(test, windows))]
mod tests;
