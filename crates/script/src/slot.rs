//! Lends the host's state (a tick's API, a mode's setup) to the VM's
//! callbacks, which must be `'static`. The only `unsafe` of the bindings.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use game::api::{EngineApi, ModeApi, ModeSetup};

/// What a slot lends: a type, whatever lifetime it borrows for.
pub(crate) trait Lend: 'static {
    type At<'a>;
    /// Said when nothing is lent.
    const CLOSED: &'static str;
}

pub(crate) struct Engine;

impl Lend for Engine {
    type At<'a> = EngineApi<'a>;
    const CLOSED: &'static str = "the engine API is only available during a tick";
}

pub(crate) struct Tick;

impl Lend for Tick {
    type At<'a> = ModeApi<'a>;
    const CLOSED: &'static str = "the engine API is only available during a tick";
}

pub(crate) struct Setup;

impl Lend for Setup {
    type At<'a> = ModeSetup;
    const CLOSED: &'static str = "the mode setup is only available during init";
}

pub(crate) type ApiSlot = Slot<Engine>;
pub(crate) type ModeSlot = Slot<Tick>;
pub(crate) type SetupSlot = Slot<Setup>;

struct Lent<P>(NonNull<P>);

// SAFETY: the pointer is only followed under the slot's mutex, while `lend`
// holds the exclusive borrow it came from.
unsafe impl<P> Send for Lent<P> {}

type Held<T> = Mutex<Option<Lent<<T as Lend>::At<'static>>>>;

pub(crate) struct Slot<T: Lend>(Arc<Held<T>>);

impl<T: Lend> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Lend> Default for Slot<T> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(None)))
    }
}

impl<T: Lend> Slot<T> {
    /// Make `value` reachable through [`Slot::with`] while `run` runs.
    pub fn lend<R>(&self, value: &mut T::At<'_>, run: impl FnOnce() -> R) -> R {
        /// Takes the pointer back on return and on unwind.
        struct TakeBack<'a, T: Lend>(&'a Slot<T>);
        impl<T: Lend> Drop for TakeBack<'_, T> {
            fn drop(&mut self) {
                self.0.set(None);
            }
        }
        self.set(Some(Lent(NonNull::from(value).cast())));
        let _take_back = TakeBack(self);
        run()
    }

    fn set(&self, lent: Option<Lent<T::At<'static>>>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = lent;
    }

    /// Whether something is lent now. Not to be asked from inside `with`.
    pub fn is_lent(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Use what is lent. `f` must not call back into the VM.
    pub fn with<R>(&self, f: impl for<'a> FnOnce(&mut T::At<'a>) -> R) -> mlua::Result<R> {
        let mut slot = match self.0.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return Err(mlua::Error::runtime("the engine API is already in use"));
            }
        };
        let Some(lent) = slot.as_mut() else {
            return Err(mlua::Error::runtime(T::CLOSED));
        };
        // SAFETY: `lend` borrows the value mutably until it has cleared the
        // slot, and the lock makes this the only reference. `for<'a>` keeps `f`
        // from assuming anything about the erased lifetime or letting it escape.
        Ok(f(unsafe { lent.0.as_mut() }))
    }
}
