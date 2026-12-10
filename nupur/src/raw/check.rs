//! What a refused C call is answered with, and Ruby's own check of a
//! pending interrupt.

#![forbid(unsafe_code)]

use super::*;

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
