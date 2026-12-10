//! The checks made before a C call, or in place of one: the frozen check
//! every mutator of Ruby's C makes with the caller's Ruby, made here without
//! it, and Ruby's own of a pending interrupt.

#![forbid(unsafe_code)]

use super::*;

/// `FrozenError` for a frozen `v`, returned rather than raised: the check
/// `rb_check_frozen` makes, and every mutator of Ruby's C makes again.
///
/// Not Ruby's own, which words its message with `v.inspect` - the caller's
/// Ruby, run on a path the layer holds to run none - so each mutator here
/// checks first, and the C's own check never finds a frozen value. The
/// message names `v` as [`crate::describe::Describe`] does, without a call,
/// and `#receiver` is `v`, as Ruby's (`Error::frozen`). An unfrozen value,
/// every mutator's normal case, makes no call.
#[inline]
pub(crate) fn check_frozen(v: Value) -> Result<(), Error> {
    if !crate::rb::ReprValue::is_frozen(v) {
        return Ok(());
    }
    Err(Error::frozen(v))
}

/// The `Err` for a wrapper of `nupur_sys` that refused `v`, as a frozen
/// object (`FrozenError`, worded here, not by the C's `inspect`) or, for a
/// value that is not frozen, one with no class: a hidden object, which no
/// caller of the layer holds.
#[cold]
pub(crate) fn refused(v: Value) -> Error {
    if crate::rb::ReprValue::is_frozen(v) {
        Error::frozen(v)
    } else {
        crate::rb::error::internal_error("a hidden object reached a call that needs its class")
    }
}

/// `rb_thread_check_ints`: raises a pending interrupt (`Interrupt`,
/// `Thread#raise`'s exception, a `Timeout`), or ends the thread. It also
/// runs what is due on this thread: a `trap` handler, a finalizer, another
/// thread's turn - the caller's Ruby.
#[inline]
pub(crate) fn thread_check_ints(ruby: &Ruby) -> Result<(), Error> {
    let gvl = ruby.sys();
    call(gvl, nupur_sys::raising::rb_thread_check_ints)
}
