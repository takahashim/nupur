//! What a refused C call is answered with ([`refusal`]), and Ruby's own check of a
//! pending interrupt.

#![forbid(unsafe_code)]

use super::*;

/// The `Err` for a wrapper of `nupur_sys` that refused `v`, and why: a frozen
/// object's `FrozenError` (worded here, not by the C's `inspect`), a key that
/// is not one Ruby hashes in C, a hidden object, which no caller of the layer
/// holds.
#[cold]
pub(crate) fn refusal(v: Value, why: nupur_sys::state::Refused) -> Error {
    use nupur_sys::state::Refused;
    match why {
        Refused::Frozen => Error::frozen(v),
        Refused::NotPlainKey => crate::rb::value::not_plain_key(),
        Refused::NoClass => {
            crate::rb::error::internal_error("a hidden object reached a call that needs its class")
        }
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
