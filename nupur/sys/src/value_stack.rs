//! A stack of values kept in a Ruby Array of its owner's: the GC marks what
//! it holds through the Array, so it may grow past any buffer on the native
//! stack.
//!
//! The Array is hidden (`rb_obj_hide`: no Ruby code can find it), never
//! shown, and write-barrier unprotected (`rb_gc_writebarrier_unprotect`:
//! the GC rescans it whole, so a value is stored into its buffer as a plain
//! store). Its length is its capacity, the slots past what its owner has
//! pushed holding `nil` or a value left from before. Its owner keeps it on
//! the native stack, where the GC's scan pins it: a GC moves neither the
//! Array nor its buffer (embedded in it, or malloc'd); only
//! [`grow`](ValueStack::grow) moves the buffer.

#![allow(unsafe_code)]

use crate::kind::Ary;
use crate::protect::{Plain, Protected};
use crate::value::Value;

/// The fewest slots a stack starts with.
const FIRST: usize = 16;

/// A stack this small starts as an Array of `nil`s, made in one call.
const SMALL: usize = 64;

/// The most slots a stack grows to: 2^24, as [`raising::rb_ary_new_capa`]
/// holds an Array's room - 128MB of values.
///
/// [`raising::rb_ary_new_capa`]: crate::raising::rb_ary_new_capa
pub const MAX: usize = 1 << 24;

/// The Array, and its buffer and length as last read.
pub struct ValueStack {
    ary: Ary,
    base: *mut Value,
    cap: usize,
}

impl Plain for ValueStack {}

impl ValueStack {
    /// A stack of at least `need` slots (16 at the fewest, [`MAX`]
    /// at the most), every one `nil`. Raises `NoMemoryError`.
    pub fn new(inside: &Protected, need: usize) -> ValueStack {
        let first = need.clamp(FIRST, MAX);
        let nil = inside.ruby().qnil();
        /* A small one made of `nil`s at once, its length its capacity; a
         * larger one grown to it. */
        let ary = if first <= SMALL {
            let nils = [nil; SMALL];
            let vals = crate::c_args::CValues::new(&nils[..first]);
            match vals {
                Some(v) => crate::raising::rb_ary_new_from_values(inside, v),
                None => crate::raising::rb_ary_new_capa(inside, 0),
            }
        } else {
            crate::raising::rb_ary_new_capa(inside, crate::int::capacity(first))
        };
        crate::raising::rb_gc_writebarrier_unprotect(inside, ary.as_value());
        // SAFETY: the Array made just now, which nothing else holds: hidden,
        // it is never shown; unprotected, every store into it is seen by the
        // GC's rescan. Grown to its room, `nil` filled: unfrozen, and the
        // length within `ARY_MAX_SIZE`.
        unsafe {
            crate::non_raising::rb_obj_hide(ary.as_value());
            if first > SMALL {
                crate::raising::rb_ary_resize(inside, ary, crate::int::capacity(first));
            }
        }
        let mut s = ValueStack {
            ary,
            base: core::ptr::null_mut(),
            cap: 0,
        };
        s.reread();
        s
    }

    fn reread(&mut self) {
        /* The stack's own, written through by its owner: unprotected. */
        self.base = crate::non_raising::array_ptr(self.ary).cast_mut();
        self.cap = crate::non_raising::array_len(self.ary);
    }

    /// The slots, and how many there are. Slot `i < cap` may be read and
    /// written until [`grow`](Self::grow).
    #[inline(always)]
    pub fn parts(&self) -> (*mut Value, usize) {
        (self.base, self.cap)
    }

    /// Room for at least `need` slots, the slots held keeping their values;
    /// `false`, and nothing changed, past [`MAX`]. Raises `NoMemoryError`.
    /// The buffer moves: [`parts`](Self::parts) is to be read again.
    pub fn grow(&mut self, inside: &Protected, need: usize) -> bool {
        if need <= self.cap {
            return true;
        }
        if need > MAX {
            return false;
        }
        let to = need.max(self.cap.saturating_mul(2)).min(MAX);
        // SAFETY: the stack's own Array, never frozen (hidden: no Ruby code
        // has it); a length within `MAX`, below `ARY_MAX_SIZE`.
        unsafe { crate::raising::rb_ary_resize(inside, self.ary, crate::int::capacity(to)) };
        self.reread();
        true
    }

    /// Slot `i`, if `i < cap`: the value last stored there.
    #[inline(always)]
    pub fn get(&self, i: usize) -> Option<Value> {
        // SAFETY: `i < cap`, a slot of the buffer.
        (i < self.cap).then(|| unsafe { self.base.add(i).read() })
    }

    /// Store `nil` in the slots below `upto`, so what they held is not kept
    /// alive through a stale reference to the Array.
    pub fn forget(&mut self, upto: usize, nil: Value) {
        let n = upto.min(self.cap);
        for i in 0..n {
            // SAFETY: `i < cap`, a slot of the buffer; unprotected, a plain
            // store.
            unsafe { self.base.add(i).write(nil) };
        }
    }
}
