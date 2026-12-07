//! The OOM sweep's mouth (`script/check_oom.rb`, `rake oom`): the answers the
//! layer's two hooks ask for, and the methods that arm them.
//!
//! In a build with `--features alloc-inject` (`NUPUR_ALLOC_INJECT=1`) the layer
//! asks, before each allocating C call (`raise`) and each fallible heap copy
//! (`alloc`), whether this one should fail. Each hook counts its calls from the
//! last arming, and answers yes for exactly the nth. Otherwise the methods
//! refuse, so the sweep stops on the wrong build instead of sweeping nothing.

use nupur::args::integer_arg;
use nupur::function;
use nupur::rb::{prelude::*, Error, RModule, Ruby, Value};

#[cfg(feature = "alloc-inject")]
mod hooks {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// One hook's state: the calls since it was armed, and the call that
    /// fails (0: none).
    pub struct Hook {
        calls: AtomicU64,
        failing: AtomicU64,
    }

    impl Hook {
        const fn new() -> Hook {
            Hook {
                calls: AtomicU64::new(0),
                failing: AtomicU64::new(0),
            }
        }

        pub fn arm(&self, nth: u64) {
            self.calls.store(0, Relaxed);
            self.failing.store(nth, Relaxed);
        }

        pub fn calls(&self) -> u64 {
            self.calls.load(Relaxed)
        }

        fn hit(&self) -> bool {
            let n = self.calls.fetch_add(1, Relaxed).saturating_add(1);
            n == self.failing.load(Relaxed)
        }
    }

    pub static RAISE: Hook = Hook::new();
    pub static ALLOC: Hook = Hook::new();

    pub fn raise_hit() -> bool {
        RAISE.hit()
    }

    pub fn alloc_hit() -> bool {
        ALLOC.hit()
    }
}

/// Register both hooks, once, before any method runs.
#[cfg(feature = "alloc-inject")]
pub fn install() {
    nupur::inject::install(nupur::inject::Injectors {
        raise: hooks::raise_hit,
        alloc: hooks::alloc_hit,
    });
}

/// Whether this build carries the hooks.
fn inject_p(_: &Ruby) -> bool {
    cfg!(feature = "alloc-inject")
}

#[cfg(not(feature = "alloc-inject"))]
fn refused() -> Error {
    Error::new(
        nupur::rb::Builtin::NotImplementedError,
        "rebuild with NUPUR_ALLOC_INJECT=1 (rake oom does this)",
    )
}

/// `__raise_inject(n)`: the nth allocating C call from now raises
/// `NoMemoryError` in place of its allocation; 0 disarms.
fn raise_inject(_: &Ruby, nth: Value) -> Result<(), Error> {
    let nth = integer_arg(nth)?.to_u64()?;
    #[cfg(feature = "alloc-inject")]
    {
        hooks::RAISE.arm(nth);
        Ok(())
    }
    #[cfg(not(feature = "alloc-inject"))]
    {
        let _ = nth;
        Err(refused())
    }
}

/// `__raise_inject_calls`: the allocating C calls since the last arming,
/// armed or not, so the sweep can size itself from a disarmed run.
fn raise_inject_calls(_: &Ruby) -> Result<u64, Error> {
    #[cfg(feature = "alloc-inject")]
    {
        Ok(hooks::RAISE.calls())
    }
    #[cfg(not(feature = "alloc-inject"))]
    {
        Err(refused())
    }
}

/// `__alloc_inject(n)`: the nth fallible heap copy from now fails; 0
/// disarms.
fn alloc_inject(_: &Ruby, nth: Value) -> Result<(), Error> {
    let nth = integer_arg(nth)?.to_u64()?;
    #[cfg(feature = "alloc-inject")]
    {
        hooks::ALLOC.arm(nth);
        Ok(())
    }
    #[cfg(not(feature = "alloc-inject"))]
    {
        let _ = nth;
        Err(refused())
    }
}

/// `__alloc_inject_calls`: the fallible heap copies since the last arming.
fn alloc_inject_calls(_: &Ruby) -> Result<u64, Error> {
    #[cfg(feature = "alloc-inject")]
    {
        Ok(hooks::ALLOC.calls())
    }
    #[cfg(not(feature = "alloc-inject"))]
    {
        Err(refused())
    }
}

pub fn define(m: RModule) -> Result<(), Error> {
    m.define_module_function("__alloc_inject?", function!(inject_p, 0))?;
    m.define_module_function("__raise_inject", function!(raise_inject, 1))?;
    m.define_module_function("__raise_inject_calls", function!(raise_inject_calls, 0))?;
    m.define_module_function("__alloc_inject", function!(alloc_inject, 1))?;
    m.define_module_function("__alloc_inject_calls", function!(alloc_inject_calls, 0))?;
    Ok(())
}
