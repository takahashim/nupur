//! How a raise becomes an `Err`, and how one is raised again, in Nupur's
//! types: the protection every wrapper of [`super`] runs its C call under
//! ([`call`]), the exit a protected call left pending, `$!`, and the calls
//! that leave on purpose ([`exc_raise`], [`resume`]).
//!
//! The protection itself is `nupur_sys::protect`'s - the `rb_protect` thunk,
//! the pending exit, `$!` - and each function here is its safe face: it holds
//! the proof of the GVL its caller has, and makes the raw exception a
//! `nupur_sys` call came back with an [`Error`].
//!
//! The rest of `raw` is the wrappers, every one a C call made inside
//! [`call`]; `rake dylint` holds it to that (`unraising_call_in_raw`).

#![allow(unsafe_code)]

use crate::rb::value::AsSys;
use crate::rb::{Error, Ruby, Value};
use nupur_sys::protect::{Caught, Protected, Turn, Yielding};

/// Forget a pending exit (`nupur_sys::protect::reset_pending_exit`).
///
/// # Safety
///
/// As there: nothing pending may be lost.
#[inline]
pub(crate) unsafe fn reset_pending_exit() {
    // SAFETY: the caller's.
    unsafe { nupur_sys::protect::reset_pending_exit() }
}

use nupur_sys::protect::injected_raise;
#[cfg(feature = "alloc-inject")]
pub(crate) use nupur_sys::protect::set_raise_injector;

/// The exit pending, as the `Err` that resumes it, or `None`.
#[inline]
pub(crate) fn pending_exit() -> Option<Error> {
    nupur_sys::protect::pending_exit().map(Error::jump)
}

/// Resume the non-local exit `state` stands for, which a protected call
/// caught: the one way a pending exit leaves the layer.
///
/// # Safety
///
/// A `longjmp` over every Rust frame up to Ruby's, which runs no
/// destructor: only a trampoline's last act (`rb::method::raise`), with
/// nothing owned on the way, and `state` one a protected call caught.
#[inline]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        ffi_without_gvl_proof,
        reason = "crate-private: only a trampoline's raise resumes an exit, with the GVL"
    )
)]
pub(crate) unsafe fn resume(state: nupur_sys::protect::PendingExit) -> ! {
    // SAFETY: the contract; a trampoline holds the GVL.
    unsafe { nupur_sys::protect::resume(state) }
}

/// Run `f` - one C call, and the `Copy` values it reads - under
/// `nupur_sys::protect::call`; a raise comes back as `Err`, and `$!` is
/// cleared (an error the caller handles rather than raises is run under
/// [`keeping_errinfo`]). `F: Copy` and `T: Plain` are that call's: the
/// thunk's frame owns nothing a skipped destructor would leak. `f` is lent
/// the `&Protected` that `nupur_sys::raising`'s wrappers take.
#[inline]
pub(super) fn call<T: nupur_sys::protect::Plain, F: FnOnce(&Protected) -> T + Copy>(
    gvl: &nupur_sys::value::Ruby,
    f: F,
) -> Result<T, Error> {
    match nupur_sys::protect::call(gvl, f) {
        Ok(out) => Ok(out),
        Err(caught) => Err(error_of(caught)),
    }
}

/// [`call`] for a C call that allocates, and so can raise `NoMemoryError`:
/// an OOM sweep's raise hook may make it raise before the C call
/// (`injected_raise`), so the path that handles that `Err` is run. A call
/// that cannot raise for want of memory is [`call`]'s.
#[inline]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        unraising_call_in_raw,
        reason = "the C call is `f`'s, which the lint checks where `call_allocating` is called"
    )
)]
pub(super) fn call_allocating<T: nupur_sys::protect::Plain, F: FnOnce(&Protected) -> T + Copy>(
    gvl: &nupur_sys::value::Ruby,
    f: F,
) -> Result<T, Error> {
    call(gvl, move |inside| {
        injected_raise(inside);
        f(inside)
    })
}

/// [`call`] for a C call that runs the caller's Ruby
/// (`nupur_sys::protect::call_yielding`): `f` is lent the `&Yielding` that
/// `nupur_sys::raising`'s `runs_ruby` wrappers take, for the `&mut Turn`.
#[inline]
pub(super) fn call_yielding<T: nupur_sys::protect::Plain, F: FnOnce(&Yielding) -> T + Copy>(
    turn: &mut Turn,
    f: F,
) -> Result<T, Error> {
    match nupur_sys::protect::call_yielding(turn, f) {
        Ok(out) => Ok(out),
        Err(caught) => Err(error_of(caught)),
    }
}

/// [`call_yielding`] for a C call that allocates, as [`call_allocating`] is
/// [`call`]'s.
#[inline]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        unraising_call_in_raw,
        reason = "the C call is `f`'s, which the lint checks where `call_yielding_allocating` is called"
    )
)]
pub(super) fn call_yielding_allocating<
    T: nupur_sys::protect::Plain,
    F: FnOnce(&Yielding) -> T + Copy,
>(
    turn: &mut Turn,
    f: F,
) -> Result<T, Error> {
    call_yielding(turn, move |inside| {
        injected_raise(inside);
        f(inside)
    })
}

/// The thread's [`Turn`], on the GVL's word: every call that runs the
/// caller's Ruby takes one, and the places that call this are the ones with
/// none to take yet (a method's trampoline is to lend one).
#[inline]
pub(super) fn turn(gvl: &nupur_sys::value::Ruby) -> Turn {
    Turn::of_gvl(gvl)
}

/// The `Err` a protected call's [`Caught`] stands for.
#[inline]
fn error_of(caught: Caught) -> Error {
    match caught {
        Caught::Exception(exc) => Error::exception(Value::from_sys(exc)),
        Caught::Jump(state) => Error::jump(state),
        Caught::NotRun => crate::rb::error::internal_error("a protected call did not run"),
    }
}

/// Run `f`, protected calls whose error the caller handles rather than
/// raises, with `$!` put back as it was after
/// (`nupur_sys::protect::keeping_errinfo`).
#[inline]
pub(crate) fn keeping_errinfo<T>(gvl: &nupur_sys::value::Ruby, f: impl FnOnce() -> T) -> T {
    nupur_sys::protect::keeping_errinfo(gvl, f)
}

/// Clear the error info a protected call left behind
/// (`nupur_sys::protect::forget_errinfo`).
#[inline]
pub(crate) fn forget_errinfo(_: &Ruby) {
    // SAFETY: the token is the GVL.
    unsafe { nupur_sys::protect::forget_errinfo() }
}

/// `rb_exc_raise`: raise `exc`. Raises, by design.
///
/// # Safety
///
/// As [`resume`]: a trampoline's last act, with nothing owned on the way,
/// and `exc` an exception object.
#[inline]
pub(crate) unsafe fn exc_raise(exc: Value) -> ! {
    // SAFETY: the contract; `exc` is a live Ruby value, and so the proof of
    // the GVL.
    unsafe { nupur_sys::protect::exc_raise(exc.as_sys()) }
}
