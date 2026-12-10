//! How a raise becomes an error value, and how one is raised again: the
//! protection Nupur runs every C call that can raise under ([`call`]), what
//! a protected call that came back with a raise or a non-local exit leaves
//! behind - the thread's error info (`$!`), and an exit pending until the
//! trampoline resumes it - and the calls that leave on purpose
//! ([`exc_raise`], [`resume`]).
//!
//! Nothing here knows Nupur's types: a raise comes back as the raw
//! exception ([`Caught`]), which Nupur makes its `Error`. The calls that take
//! the GVL's token ([`call`], [`keeping_errinfo`]) are safe; the ones that
//! leave on purpose or forget what is pending ([`exc_raise`], [`resume`],
//! [`reset_pending_exit`], [`forget_errinfo`]) are `unsafe fn`s, whose
//! contract is the GVL and what they skip.

#![allow(unsafe_code)]

use core::ffi::c_int;
use core::marker::PhantomData;

use rb_sys::VALUE;

use crate::value::{Ruby, Value, QNIL};

/// The proof that code runs inside [`call`]'s `rb_protect`, where a raise
/// comes back to the caller instead of `longjmp`ing over its frames.
///
/// Only the thunk makes one, and lends it to the protected closure for the
/// call alone: the closure takes `&Protected` for any lifetime, and its result
/// is a `T` chosen outside, so the reference cannot leave the call. It is
/// neither `Send` nor `Sync`, so a GVL-released body cannot carry it either.
///
/// Not made outside this crate, so a wrapper of [`crate::raising`] cannot be
/// called outside the protection (each names the error it must fail with,
/// which `cargo +nightly test --doc -p nupur_sys` checks; stable's rustdoc
/// does not):
///
/// ```compile_fail,E0451
/// let made = nupur_sys::protect::Protected { _not_send: core::marker::PhantomData };
/// let _ = unsafe { nupur_sys::raising::rb_hash_new(&made) };
/// ```
///
/// kept out of a place that outlives the call:
///
/// ```compile_fail,E0521
/// let kept = core::cell::Cell::new(None);
/// let at = &kept;
/// # let ruby = unsafe { nupur_sys::value::Ruby::assume_gvl() };
/// let _ = nupur_sys::protect::call(&ruby, move |p| at.set(Some(p)));
/// ```
///
/// and from another thread:
///
/// ```compile_fail,E0277
/// fn sent<T: Send>(_: T) {}
/// # let ruby = unsafe { nupur_sys::value::Ruby::assume_gvl() };
/// let _ = nupur_sys::protect::call(&ruby, |p| sent(p));
/// ```
pub struct Protected {
    _not_send: PhantomData<*mut ()>,
}

impl Protected {
    /// The GVL's token, which the protection implies (`rb_protect` runs only
    /// under it), lent for the borrow of this one.
    #[inline(always)]
    pub fn ruby(&self) -> &crate::value::Ruby {
        crate::value::Ruby::lent()
    }
}

/// The right to hand the thread to other code: the caller's Ruby, a hook, a
/// Fiber, another thread. Held as `&mut Turn`, so while one call is running
/// Ruby nothing else of this thread's can be - the exclusivity a borrow
/// needs to say "no Ruby runs while this is held": whatever is borrowed from
/// the same `&mut Turn` cannot be had across the call.
///
/// A call that can run the caller's Ruby takes the proof [`Yielding`], which
/// only [`call_yielding`] lends, and which it lends for a `&mut Turn`
/// alone (`crate::raising`'s `runs_ruby`). It is neither `Send` nor `Sync`.
///
/// Made only of the GVL's token ([`Turn::of_gvl`]) for now: the trampoline
/// that lends the method's one is to come, and each use of `of_gvl` is a
/// place that has none to take yet.
pub struct Turn {
    _not_send: PhantomData<*mut ()>,
}

impl Turn {
    /// A turn, on the GVL's word: the one maker, until a method's trampoline
    /// lends one to the code it calls.
    #[inline(always)]
    pub fn of_gvl(_: &Ruby) -> Turn {
        Turn {
            _not_send: PhantomData,
        }
    }
}

/// The proof that code runs inside [`call_yielding`]'s `rb_protect`, as
/// [`Protected`] is [`call`]'s, and that the thread's [`Turn`] was handed
/// over: the wrappers of [`crate::raising`] that run the caller's Ruby take
/// it. It is a `&Protected` too (`Deref`), so a call that needs only the
/// protection can be made with it.
///
/// Lent to the protected closure for the call alone, as `Protected` is, and
/// not made outside this crate:
///
/// ```compile_fail,E0451
/// let made = nupur_sys::protect::Yielding { protected: todo!() };
/// ```
///
/// A wrapper that runs Ruby cannot be called with the protection alone:
///
/// ```compile_fail,E0308
/// # let ruby = unsafe { nupur_sys::value::Ruby::assume_gvl() };
/// let _ = nupur_sys::protect::call(&ruby, |p| {
///     let v = ruby.qnil();
///     let _ = nupur_sys::raising::rb_yield(p, v);
/// });
/// ```
pub struct Yielding {
    protected: Protected,
}

impl core::ops::Deref for Yielding {
    type Target = Protected;
    #[inline(always)]
    fn deref(&self) -> &Protected {
        &self.protected
    }
}

/// The `rb_protect` state of a non-local exit that is not a raise caught as an
/// exception (a `break`, a `throw`, a thread kill): never 0, which is
/// `rb_protect`'s "no exit". Made only where a protected call reports one, so
/// [`resume`] cannot be handed 0 - `rb_jump_tag(0)` is no jump.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingExit(core::num::NonZero<c_int>);

impl PendingExit {
    /// The state, as the C API has it.
    #[inline]
    pub fn state(self) -> c_int {
        self.0.get()
    }
}

/// A value a protected call may answer with: one that owns nothing a
/// `longjmp` over its frame would skip the destructor of. Every `Copy` type
/// is, and so is [`LockedStr`](crate::non_raising::LockedStr), which is a
/// handle with no `Drop`.
pub trait Plain {}

impl<T: Copy> Plain for T {}

impl Plain for crate::non_raising::LockedStr {}

/// What a protected call came back with instead of its value.
#[derive(Clone, Copy)]
pub enum Caught {
    /// A raise: the exception Ruby left in `$!`, taken (`$!` is clear again).
    /// A live value, which the caller keeps on its stack.
    Exception(Value),
    /// Any other non-local exit (a `break` or `throw` out of a block, a thread
    /// kill), by its `rb_protect` state - now pending ([`pending_exit`]).
    Jump(PendingExit),
    /// The closure did not run, though `rb_protect` reported no exit: an
    /// internal error, never an answer.
    NotRun,
}

/// The raise sweep's hook (`script/check_raise_injection.rb`): in an
/// `alloc-inject` build the armed allocating call raises `NoMemoryError` in
/// place of its allocation, as a real failure would - so the sweep can make
/// every one of them raise in turn. Nothing in any other build. It takes the
/// token, so the raise is protected like the call's. Whether a call is armed
/// is the extension's to answer ([`set_raise_injector`]).
#[inline(always)]
pub fn injected_raise(_: &Protected) {
    #[cfg(feature = "alloc-inject")]
    if RAISE_INJECTOR.get().is_some_and(|armed| armed()) {
        /* Raises without allocating: Ruby keeps the exception preallocated.
         * SAFETY: inside the protection, which the token proves. */
        unsafe { rb_sys::rb_memerror() }
    }
}

/// The function that answers whether the next allocating call raises.
#[cfg(feature = "alloc-inject")]
static RAISE_INJECTOR: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();

/// Register the raise sweep's answer, once (Nupur's `inject::install`, which
/// registers the allocation half with it); a second registration is ignored.
#[cfg(feature = "alloc-inject")]
pub fn set_raise_injector(armed: fn() -> bool) {
    let _ = RAISE_INJECTOR.set(armed);
}

thread_local! {
    /// A non-local exit that is not an exception (a `break` or `throw` out of a
    /// block, a thread kill) a protected call came back with, not yet resumed by
    /// the trampoline: its `rb_protect` state, 0 for none.
    ///
    /// Ruby resumes such an exit (`rb_jump_tag`) from what it left in the
    /// thread's error info - the throw data, a kill's marker - and every raise
    /// overwrites that. So once one is pending, no protected call runs C at
    /// all, each answering the same exit, [`keeping_errinfo`] puts nothing back,
    /// and the GVL is not released (`nupur::gvl::without_gvl` answers the exit
    /// too). The trampoline resumes it however the method ends - an `Err` of
    /// another kind, or an `Ok` from a method that dropped the exit's `Err` -
    /// so it is resumed on the thread that caught it, and none is left behind
    /// for the next method.
    ///
    /// The native thread's own, not the process's: two Ractors run their
    /// methods at once, each under its own GVL, and a global would let one
    /// forget the other's exit or resume it on the wrong thread. Nothing between
    /// the exit and its resumption can release the GVL (only a C call can, and
    /// none runs), so the Ruby thread that caught it is still on this native
    /// thread when it is resumed - with M:N threads too, which switch only where
    /// the GVL is released.
    static PENDING_JUMP: core::cell::Cell<c_int> = const { core::cell::Cell::new(0) };
}

/// Forget a pending exit: a new method starts. The trampoline resumes every
/// exit before its method returns, so none is pending here; this is the
/// belt to that brace.
///
/// # Safety
///
/// Nothing pending may be lost: called where a method starts, or where the
/// exit just caught is one the caller made itself and has no one to resume
/// for (the load-time self-check's). A `throw`, `break` or thread kill
/// forgotten anywhere else never reaches its `catch`, its block or its
/// thread.
#[inline]
pub unsafe fn reset_pending_exit() {
    PENDING_JUMP.set(0);
}

/// The `rb_protect` state of the exit pending, or `None`.
#[inline]
pub fn pending_exit() -> Option<PendingExit> {
    core::num::NonZero::new(PENDING_JUMP.get()).map(PendingExit)
}

/// Resume the non-local exit `state` stands for, which a protected call
/// caught: the one way a pending exit leaves the layer.
///
/// # Safety
///
/// Under the GVL, as a trampoline's last act, with nothing owned on the
/// frames it leaves: `rb_jump_tag` `longjmp`s.
#[inline]
pub unsafe fn resume(exit: PendingExit) -> ! {
    // SAFETY: the exit is resumed right here, so nothing is lost.
    unsafe { reset_pending_exit() };
    // SAFETY: the state is one `rb_protect` reported (`PendingExit` is made
    // nowhere else), and not 0; resuming it is the point, and the caller owns
    // nothing it skips.
    unsafe { rb_sys::rb_jump_tag(exit.state()) }
}

/// Run `f` - one C call, and the `Copy` values it reads - under a bare
/// `rb_protect`; a raise comes back as [`Caught::Exception`], and `$!` is
/// cleared (an error the caller handles rather than raises is run under
/// [`keeping_errinfo`]). Once an exit is pending, `f` does not run: the call
/// answers that exit.
///
/// `F: Copy` and `T: Plain` are what keep the thunk's frame free of anything a
/// skipped destructor would leak: a closure is `Copy` only when everything it
/// captures is, so it owns nothing, and neither does its result. There is no
/// `catch_unwind` here (a raise crossing one is undefined behaviour); a panic
/// in the thunk would abort at its `extern "C"` boundary, and the closures
/// Nupur passes hold no Rust that panics. The one C call that calls back into
/// Rust, `rb_hash_foreach`, latches its callback's panic inside the callback,
/// and the callback raises nothing.
///
/// The GVL is the token's (`&Ruby`): a thread that has none cannot call.
#[inline]
pub fn call<T: Plain, F: FnOnce(&Protected) -> T + Copy>(_: &Ruby, f: F) -> Result<T, Caught> {
    struct Slot<F, T> {
        f: F,
        out: Option<T>,
    }
    unsafe extern "C" fn thunk<T: Plain, F: FnOnce(&Protected) -> T + Copy>(arg: VALUE) -> VALUE {
        crate::no_unwind::must_not_unwind::<crate::no_unwind::ProtectThunk, _>(|| {
            // SAFETY: `arg` is the `Slot` `call` passed, live for the call.
            let slot = unsafe { &mut *(arg as *mut Slot<F, T>) };
            let inside = Protected {
                _not_send: PhantomData,
            };
            slot.out = Some((slot.f)(&inside));
            QNIL
        })
    }
    if let Some(state) = pending_exit() {
        return Err(Caught::Jump(state));
    }
    let mut slot = Slot { f, out: None };
    let mut state: c_int = 0;
    // SAFETY: the thunk reads only `slot`, which outlives the call; the GVL
    // is held (the token).
    unsafe {
        rb_sys::rb_protect(
            Some(thunk::<T, F>),
            &mut slot as *mut Slot<F, T> as VALUE,
            &mut state,
        );
    }
    match (core::num::NonZero::new(state), slot.out) {
        (None, Some(out)) => Ok(out),
        (None, None) => Err(Caught::NotRun),
        // SAFETY: a protected call just returned, under the caller's GVL.
        (Some(state), _) => Err(unsafe { caught(PendingExit(state)) }),
    }
}

/// [`call`] for a C call that can run the caller's Ruby: `f` is lent the
/// [`Yielding`] such a wrapper takes, for a `&mut Turn` - the exclusive
/// borrow of the thread's right to hand it over, held for the whole call.
/// Everything else is [`call`]'s.
#[inline]
pub fn call_yielding<T: Plain, F: FnOnce(&Yielding) -> T + Copy>(
    _: &mut Turn,
    f: F,
) -> Result<T, Caught> {
    call(Ruby::lent(), move |_| {
        let inside = Yielding {
            protected: Protected {
                _not_send: PhantomData,
            },
        };
        f(&inside)
    })
}

/// Run `f`, protected calls whose error the caller handles rather than
/// raises - a lookup that may fail, a name that may not be made - with `$!`
/// put back as it was after, as Ruby's own C does around one
/// (`load_encoding` saves `rb_errinfo()` and restores it): a caught raise
/// clears it, and a handled one must not clear the caller's. Not every call
/// does this: the read costs a call into libruby, and an error that is raised
/// replaces `$!` anyway.
///
/// Nothing is put back once an exit is pending: Ruby resumes it from the
/// error info the exit left there, which `before` would overwrite.
///
/// The GVL is the token's (`&Ruby`).
#[inline]
pub fn keeping_errinfo<T>(_: &Ruby, f: impl FnOnce() -> T) -> T {
    // SAFETY: under the GVL (the token); a read.
    let before = unsafe { rb_sys::rb_errinfo() };
    let out = f();
    if pending_exit().is_none() {
        // SAFETY: as above; `before` was `$!` a moment ago, kept on this
        // frame's stack since.
        unsafe { restore_errinfo(before) };
    }
    out
}

/// Put `$!` back to `before`. Only nil or an exception goes back, which is
/// all `rb_set_errinfo` takes without raising.
///
/// # Safety
///
/// Under the GVL; `before` a live value.
#[inline]
unsafe fn restore_errinfo(before: VALUE) {
    // SAFETY: live, under the GVL (the contract).
    let v = unsafe { Value::from_raw(before) };
    let exception = crate::non_raising::rb_eException(v.ruby())
        .as_cls()
        .namespace();
    if v.is_nil() || crate::non_raising::obj_is_kind_of_module(v, exception) {
        // SAFETY: nil or an exception, which `rb_set_errinfo` takes
        // without raising.
        unsafe { rb_sys::rb_set_errinfo(before) };
    }
}

/// The `rb_protect` state of a raise (`TAG_RAISE` in CRuby's `vm_core.h`).
/// Not part of the documented API - the state is called opaque - but it is
/// how a raise is told from a `throw` or a `break`, whose state must be
/// resumed untouched; magnus reads the same value. Unchanged since 1.9.
const TAG_RAISE: c_int = 6;

/// `$!`, taken: the exception a raise left there, with `$!` set back to
/// `nil` (`rb_errinfo`, `rb_set_errinfo`). Raises nothing.
///
/// # Safety
///
/// Under the GVL.
#[inline]
unsafe fn take_errinfo() -> VALUE {
    // SAFETY: under the GVL (the contract); both read or write the current
    // thread's error info.
    unsafe {
        let exc = rb_sys::rb_errinfo();
        rb_sys::rb_set_errinfo(QNIL);
        exc
    }
}

/// Clear the error info a protected call left behind: [`call`] takes it only
/// for a raise it recognises, so an exit it did not (the load-time self-check
/// under a Ruby that numbers its states otherwise) leaves the exception there,
/// to become the `cause` of whatever is raised next.
///
/// # Safety
///
/// Under the GVL.
#[inline]
pub unsafe fn forget_errinfo() {
    // SAFETY: the contract.
    let _ = unsafe { take_errinfo() };
}

/// `rb_exc_raise`: raise `exc`. Raises, by design.
///
/// # Safety
///
/// Under the GVL, with nothing owned on the frames it leaves; `exc` an
/// exception object.
#[inline]
pub unsafe fn exc_raise(exc: Value) -> ! {
    // SAFETY: the contract.
    unsafe { rb_sys::rb_exc_raise(exc.as_raw()) }
}

/// What a non-zero `rb_protect` state stands for: the exception Ruby left in
/// `$!` for a raise (taken, so `$!` is clear again), or the state itself for
/// any other exit - which is then pending ([`PENDING_JUMP`]).
///
/// # Safety
///
/// Under the GVL, right after the protected call returned.
#[inline]
unsafe fn caught(state: PendingExit) -> Caught {
    if state.state() == TAG_RAISE {
        // SAFETY: the contract.
        let exc = unsafe { take_errinfo() };
        if exc != QNIL {
            // SAFETY: the exception Ruby just left in `$!`, taken, under
            // the caller's GVL.
            return Caught::Exception(unsafe { Value::from_raw(exc) });
        }
    }
    PENDING_JUMP.set(state.state());
    Caught::Jump(state)
}
