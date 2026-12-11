//! A stack of values ([`Stack`]): the first in a buffer of its own, on the
//! native stack where its owner keeps it, then in a Ruby Array of its own,
//! which the GC marks, so it may grow past any buffer on the native stack.
//! A run of C calls over it, in one protected call, holds it as a
//! [`Frame`], which hands out values only as a slice below its top.
//!
//! The Array is hidden (`rb_obj_hide`: no Ruby code can find it), never
//! shown, and write-barrier unprotected (`rb_gc_writebarrier_unprotect`:
//! the GC rescans it whole, so a value is stored into its buffer as a plain
//! store). Its length is its capacity, the slots past what its owner has
//! pushed holding `nil` or a value left from before. Its owner keeps it on
//! the native stack, where the GC's scan pins it: a GC moves neither the
//! Array nor its buffer (embedded in it, or malloc'd); only its growth
//! moves the buffer.

#![allow(unsafe_code)]

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use crate::kind::Ary;
use crate::protect::Protected;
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
struct ValueStack {
    ary: Ary,
    base: *mut Value,
    cap: usize,
}

impl ValueStack {
    /// A stack of at least `need` slots (16 at the fewest, [`MAX`]
    /// at the most), every one `nil`. Raises `NoMemoryError`.
    fn new(inside: &Protected, need: usize) -> ValueStack {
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
    fn parts(&self) -> (*mut Value, usize) {
        (self.base, self.cap)
    }

    /// Room for at least `need` slots, the slots held keeping their values;
    /// `false`, and nothing changed, past [`MAX`]. Raises `NoMemoryError`.
    /// The buffer moves: [`parts`](Self::parts) is to be read again.
    fn grow(&mut self, inside: &Protected, need: usize) -> bool {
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
    fn get(&self, i: usize) -> Option<Value> {
        // SAFETY: `i < cap`, a slot of the buffer.
        (i < self.cap).then(|| unsafe { self.base.add(i).read() })
    }

    /// Store `nil` in the slots below `upto`, so what they held is not kept
    /// alive through a stale reference to the Array.
    fn forget(&mut self, upto: usize, nil: Value) {
        let n = upto.min(self.cap);
        for i in 0..n {
            // SAFETY: `i < cap`, a slot of the buffer; unprotected, a plain
            // store.
            unsafe { self.base.add(i).write(nil) };
        }
    }
}

/// A stack of values: its first `N` in a buffer inside it - not cleared as
/// it is made, a slot read only once written - and past that in a hidden
/// Array of its own ([`MAX`] at the most). Its owner keeps it on the native
/// stack, where the GC's scan finds the values in its buffer and pins the
/// Array, whose buffer a [`Frame`] writes through.
pub struct Stack<const N: usize> {
    small: [MaybeUninit<Value>; N],
    /// The slots of `small` written: every one below it.
    init: usize,
    big: Option<ValueStack>,
    top: usize,
    /// The most values held since the stack was last empty, for
    /// [`truncate`](Self::truncate) to forget.
    high: usize,
}

impl<const N: usize> Default for Stack<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Stack<N> {
    #[inline(always)]
    pub const fn new() -> Self {
        Stack {
            small: [const { MaybeUninit::uninit() }; N],
            init: 0,
            big: None,
            top: 0,
            high: 0,
        }
    }

    /// How many values it holds.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.top
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.top == 0
    }

    /// The value at `i`, if it is below the top.
    #[inline]
    pub fn get(&self, i: usize) -> Option<Value> {
        if i >= self.top {
            return None;
        }
        match &self.big {
            Some(big) => big.get(i),
            None if i < self.init => {
                let slot = *self.small.get(i)?;
                // SAFETY: below `init`, so written.
                Some(unsafe { slot.assume_init() })
            }
            None => None,
        }
    }

    /// Drop the values from `len` on. Emptied, the slots of the Array it
    /// wrote to are set to `nil`: a stale reference to the Array left on the
    /// native stack then keeps no value it held alive.
    pub fn truncate(&mut self, len: usize, nil: Value) {
        if len < self.top {
            self.top = len;
        }
        if self.top == 0 {
            if let Some(big) = self.big.as_mut() {
                big.forget(self.high, nil);
            }
            self.high = 0;
        }
    }

    /// The stack, held for a run of C calls: [`Frame::finish`] leaves the
    /// top where the run did. A run cut short by a raise leaves it where it
    /// was, every slot below it still one written.
    #[inline(always)]
    pub fn frame(&mut self) -> Frame<'_> {
        let Stack {
            small,
            init,
            big,
            top,
            high,
        } = self;
        /* The small buffer is reached only through `base` while the frame
         * is out; the other fields, each borrowed on its own. */
        /* Every slot below the top holds a value: on the small buffer,
         * those below `init`, and the frame writes each slot it pushes to. */
        let (base, cap, held) = match big {
            Some(b) => {
                let (base, cap) = b.parts();
                (base, cap, cap)
            }
            None => (small.as_mut_ptr().cast::<Value>(), N, (*init).min(N)),
        };
        let held = (*top).min(held);
        Frame {
            init,
            big,
            top_out: top,
            high,
            base,
            cap,
            top: held,
            _buf: PhantomData,
        }
    }
}

/// A [`Stack`] held for a run of C calls, inside one protected call: it
/// pushes values and lends those on top, as the C array a call takes, until
/// [`finish`](Self::finish). Its buffer moves only as it makes room, which
/// takes it whole (`&mut`), so no slice it lent is out then.
pub struct Frame<'s> {
    init: &'s mut usize,
    big: &'s mut Option<ValueStack>,
    top_out: &'s mut usize,
    high: &'s mut usize,
    base: *mut Value,
    /// The slots of the buffer.
    cap: usize,
    /// The values held: every slot below it holds one.
    top: usize,
    _buf: PhantomData<&'s mut [Value]>,
}

/// [`Frame`]'s refusal: past [`MAX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Past;

impl Frame<'_> {
    /// How many values it holds.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.top
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.top == 0
    }

    /// Room for `k` more on top, the buffer read again if it moved.
    #[inline(always)]
    fn room(&mut self, inside: &Protected, k: usize) -> Result<(), Past> {
        let need = self.top.checked_add(k).ok_or(Past)?;
        if need > self.cap {
            self.spill(inside, need)?;
        }
        Ok(())
    }

    /// Room for `need` values: the Array grown, or made - twice the small
    /// buffer at the least - and the values on top copied into it.
    #[inline(never)]
    fn spill(&mut self, inside: &Protected, need: usize) -> Result<(), Past> {
        match self.big {
            Some(st) => {
                if !st.grow(inside, need) {
                    return Err(Past);
                }
                (self.base, self.cap) = st.parts();
            }
            None => {
                if need > MAX {
                    return Err(Past);
                }
                let st = self.big.insert(ValueStack::new(
                    inside,
                    need.max(self.cap.saturating_mul(2)),
                ));
                let (base, cap) = st.parts();
                // SAFETY: the `top <= cap` values of the small buffer, every
                // one written, into the Array's, unprotected (plain stores);
                // the two are apart.
                unsafe { core::ptr::copy_nonoverlapping(self.base.cast_const(), base, self.top) };
                (self.base, self.cap) = (base, cap);
            }
        }
        Ok(())
    }

    /// Push `v`.
    #[inline(always)]
    pub fn push(&mut self, inside: &Protected, v: Value) -> Result<(), Past> {
        self.room(inside, 1)?;
        // SAFETY: `top < cap`, inside the buffer.
        unsafe { self.base.add(self.top).write(v) };
        self.top += 1;
        Ok(())
    }

    /// Push `src`, by a copy.
    #[inline(always)]
    pub fn give(&mut self, inside: &Protected, src: &[Value]) -> Result<(), Past> {
        let k = src.len();
        self.room(inside, k)?;
        // SAFETY: `top + k <= cap`, inside the buffer, which `src` - borrowed
        // apart from this frame - is no part of. Copied four, then two, then
        // one at a time: sizes the compiler knows, no call to `memcpy`.
        unsafe {
            let (mut from, mut to, mut left) = (src.as_ptr(), self.base.add(self.top), k);
            while left >= 4 {
                core::ptr::copy_nonoverlapping(from, to, 4);
                (from, to, left) = (from.add(4), to.add(4), left - 4);
            }
            if left >= 2 {
                core::ptr::copy_nonoverlapping(from, to, 2);
                (from, to, left) = (from.add(2), to.add(2), left - 2);
            }
            if left == 1 {
                to.write(from.read());
            }
        }
        self.top += k;
        Ok(())
    }

    /// The `n` values on top, bottom first, if it holds them: lent until
    /// the frame is next changed, kept where the GC sees them meanwhile.
    #[inline(always)]
    pub fn top_values(&self, n: usize) -> Option<&[Value]> {
        let from = self.top.checked_sub(n)?;
        // SAFETY: `from + n = top <= cap`: slots of the buffer, every one
        // holding a value, unchanged while `&self` is lent.
        Some(unsafe { core::slice::from_raw_parts(self.base.add(from).cast_const(), n) })
    }

    /// The value on top, if it holds one.
    #[inline(always)]
    pub fn last(&self) -> Option<Value> {
        self.top_values(1).and_then(|v| v.first().copied())
    }

    /// Drop the `n` values on top: `false`, and nothing dropped, if it does
    /// not hold them.
    #[inline(always)]
    pub fn cut(&mut self, n: usize) -> bool {
        match self.top.checked_sub(n) {
            Some(from) => {
                self.top = from;
                true
            }
            None => false,
        }
    }

    /// Leave the stack's top where the run did, and say where.
    #[inline(always)]
    pub fn finish(self) -> usize {
        if self.big.is_none() {
            *self.init = (*self.init).max(self.top);
        }
        *self.top_out = self.top;
        *self.high = (*self.high).max(self.top);
        self.top
    }
}
