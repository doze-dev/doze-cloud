//! A key's first RSA material is made once, however many calls want it at once.
//!
//! An RSA key gets its material at its first use (`rsa_ops.rs`, `Core::ensure_material`), made off the actor on a blocking thread
//! (`offload.rs`): half a second to two seconds at 4,096 bits. Before, every call that asked before the first one's material was in
//! made its own, and all but one were thrown away (the actor keeps the first): eight concurrent first Signs made eight keys and held
//! eight threads. Now the first call to ask leads: it makes the material and hands it to the actor; the others wait here, holding no
//! thread, and are asked again once the leader's material is in, when they find it there.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{Mutex as Turn, OwnedMutexGuard};

/// The keys whose material is being made, by region and key id (a multi-Region key has one id in every region).
type Key = (String, String);

/// The keys whose first material a call is making now.
#[derive(Debug, Default)]
pub(crate) struct Making(Mutex<HashMap<Key, Arc<Turn<()>>>>);

/// What a call that needs a key's first material does.
pub(crate) enum Role<'a> {
    /// Make it, and hold this until the actor has it.
    Lead(Leading<'a>),
    /// Another call is making it: wait for it, then ask again.
    Wait(Arc<Turn<()>>),
}

/// A call making a key's material. Dropped once the actor has it (or the call gave up): the waiters are then let go.
pub(crate) struct Leading<'a> {
    making: &'a Making,
    key: Key,
    _held: Option<OwnedMutexGuard<()>>,
}

impl Making {
    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Arc<Turn<()>>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The role of a call that needs the first material of key `id` in `region`.
    pub(crate) fn role(&self, region: &str, id: String) -> Role<'_> {
        let key = (region.to_owned(), id);
        let mut making = self.lock();
        if let Some(turn) = making.get(&key) {
            return Role::Wait(Arc::clone(turn));
        }
        let turn = Arc::new(Turn::new(()));
        // A new lock is free: this always holds it.
        let held = Arc::clone(&turn).try_lock_owned().ok();
        making.insert(key.clone(), turn);
        Role::Lead(Leading {
            making: self,
            key,
            _held: held,
        })
    }
}

/// Waits until the call making the material is done with it.
pub(crate) async fn wait(turn: Arc<Turn<()>>) {
    drop(turn.lock().await);
}

impl Drop for Leading<'_> {
    /// Forgets the key (a call that asks from now on finds the material in the actor), then lets the waiters go.
    fn drop(&mut self) {
        self.making.lock().remove(&self.key);
    }
}
