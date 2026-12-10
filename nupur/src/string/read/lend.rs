//! Lending a String's bytes to a closure while nothing can change them: the
//! only two ways the layer hands out a slice of a String
//! ([`RString::with_bytes`], [`RString::with_locked_bytes`]).

#![allow(unsafe_code)]

use crate::rb::value::AsSys;
use crate::rb::{Error, RString};

impl RString {
    /// The String's bytes, lent to `f`, then the String kept alive to the
    /// end of the call - what both loans do once the String cannot change.
    ///
    /// # Safety
    ///
    /// Nothing may change the String while `f` runs: `f` touches no Ruby,
    /// or the String is frozen or locked for the call.
    #[inline(always)]
    unsafe fn lend<R>(self, f: impl FnOnce(&[u8]) -> R) -> R {
        // SAFETY: the slice lives for `f`'s call alone, the String unchanged
        // meanwhile (the caller's), and live: `self` is held to the end.
        let r = f(unsafe { self.as_slice() });
        nupur_sys::value::keep_alive(self.as_sys());
        r
    }

    /// The String's bytes, lent to `f` for the length of the call: one of
    /// the two ways the layer hands out a slice of a String, for a reader that must
    /// not pay for a copy (a JSON generator escaping as it reads).
    ///
    /// `f` is `Send`, so it can hold no Ruby value and no GVL token - neither
    /// is `Send` - and so it can run no Ruby code, make no Ruby object and
    /// reach no Ruby value, this String included: nothing can grow, shrink,
    /// move or free the buffer while it is lent. The String itself is kept
    /// alive, and in place, by this frame, which holds it until `f` returns.
    /// What `f` answers cannot borrow the slice. `rake dylint` holds `f`'s
    /// body as it holds a GVL-released one (`ruby_in_gvl_released_body`).
    #[inline(always)]
    pub fn with_bytes<R>(self, f: impl FnOnce(&[u8]) -> R + Send) -> R {
        // SAFETY: `f` can touch no Ruby (above), so nothing changes the
        // String while it runs.
        unsafe { self.lend(f) }
    }

    /// The String's bytes, lent to `f` while the String cannot change: the
    /// other way a slice is handed out, for
    /// a reader that makes Ruby objects as it goes (a JSON parser), and so
    /// cannot take [`with_bytes`](Self::with_bytes), whose closure may not
    /// touch Ruby.
    ///
    /// A frozen String cannot change: Ruby refuses every change to it, so
    /// it is lent as it is. That is also the only kind another Ractor can
    /// hold - a String shareable between Ractors is frozen - and so the
    /// only kind two Ractors may read at once; nothing is written to it,
    /// so they race on nothing. An unfrozen String, which only its own
    /// Ractor can reach, is locked (`rb_str_locktmp`) for the loan: Ruby
    /// then refuses every change to it (`String#<<`, `replace`, `clear`, ...
    /// raise), whoever asks. Either way the String is kept alive, and in
    /// place, by this frame, which the GC's stack scan sees, until `f`
    /// returns; a lock is released on every way out, a panic included. An
    /// unfrozen String already locked - by another reader, or by `f`
    /// reading it again - is Ruby's `RuntimeError`, returned.
    pub fn with_locked_bytes<R>(self, f: impl FnOnce(&[u8]) -> R) -> Result<R, Error> {
        use crate::rb::ReprValue;
        if self.is_frozen() {
            // SAFETY: a frozen String's bytes never change.
            return Ok(unsafe { self.lend(f) });
        }
        let locked = crate::raw::str_locktmp(self)?;
        let unlock = Unlock(Some(locked), self);
        // SAFETY: the String is locked until `unlock` drops, after `f`.
        let r = unsafe { self.lend(f) };
        drop(unlock);
        Ok(r)
    }
}

/// Unlocks a String [`RString::with_locked_bytes`] locked, when dropped: its
/// lock, and the String, kept alive to the end.
struct Unlock(Option<nupur_sys::non_raising::LockedStr>, RString);

impl Drop for Unlock {
    #[cfg_attr(
        dylint_lib = "nupur_lints",
        allow(
            ffi_without_gvl_proof,
            reason = "it guards the String `with_locked_bytes` locked, with the String as its proof, and lives only in that frame"
        )
    )]
    fn drop(&mut self) {
        /* Run while a panic unwinds, too, where a second panic aborts. Not
         * a protected call, which refuses to run while an exit is pending
         * and would leave the String locked: unlocking a String that is
         * locked raises nothing (`str_unlocktmp`). */
        crate::no_unwind::must_not_unwind::<crate::no_unwind::DropUnlock, _>(|| {
            if let Some(locked) = self.0.take() {
                nupur_sys::non_raising::str_unlocktmp(locked);
            }
            nupur_sys::value::keep_alive(self.1.as_sys());
        })
    }
}
