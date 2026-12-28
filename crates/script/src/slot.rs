//! Lends the tick's [`EngineApi`] to the VM's callbacks, which must be
//! `'static`. The only `unsafe` of the bindings.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use game::api::EngineApi;

struct Lent(NonNull<EngineApi<'static>>);

// SAFETY: the pointer is only followed under the slot's mutex, while `lend`
// holds the exclusive borrow it came from.
unsafe impl Send for Lent {}

#[derive(Clone, Default)]
pub(crate) struct ApiSlot(Arc<Mutex<Option<Lent>>>);

impl ApiSlot {
    /// Make `api` reachable through [`ApiSlot::with`] while `run` runs.
    pub fn lend<R>(&self, api: &mut EngineApi<'_>, run: impl FnOnce() -> R) -> R {
        /// Takes the pointer back on return and on unwind.
        struct TakeBack<'a>(&'a ApiSlot);
        impl Drop for TakeBack<'_> {
            fn drop(&mut self) {
                self.0.set(None);
            }
        }
        self.set(Some(Lent(NonNull::from(api).cast())));
        let _take_back = TakeBack(self);
        run()
    }

    fn set(&self, lent: Option<Lent>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = lent;
    }

    /// Use the lent API. `f` must not call back into the VM.
    pub fn with<R>(&self, f: impl for<'a> FnOnce(&mut EngineApi<'a>) -> R) -> mlua::Result<R> {
        let mut slot = match self.0.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return Err(mlua::Error::runtime("the engine API is already in use"));
            }
        };
        let Some(lent) = slot.as_mut() else {
            return Err(mlua::Error::runtime(
                "the engine API is only available during a tick",
            ));
        };
        // SAFETY: `lend` borrows the API mutably until it has cleared the slot,
        // and the lock makes this the only reference. `for<'a>` keeps `f` from
        // assuming anything about the erased lifetime or letting it escape.
        Ok(f(unsafe { lent.0.as_mut() }))
    }
}
