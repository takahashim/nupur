//! A fixed buffer of `Copy` values filled from the front, whose slots never
//! written stay uninitialized: one of thousands on the stack costs nothing
//! to make, where an initialized one is cleared on every call that makes
//! it. A [`Machine`](crate::build::Machine)'s stack and a
//! [`Program`](crate::build::Program)'s steps.

use core::mem::MaybeUninit;

/// `N` slots, every one below `init` written.
pub(crate) struct Slots<T: Copy, const N: usize> {
    buf: [MaybeUninit<T>; N],
    /// The slots written: every one below it, never past `N`.
    init: usize,
}

impl<T: Copy, const N: usize> Slots<T, N> {
    #[inline(always)]
    pub(crate) const fn new() -> Self {
        Slots {
            buf: [const { MaybeUninit::uninit() }; N],
            init: 0,
        }
    }

    /// The value at `i`, if it was written.
    #[inline]
    pub(crate) fn get(&self, i: usize) -> Option<T> {
        if i >= self.init {
            return None;
        }
        let slot = *self.buf.get(i)?;
        // SAFETY: below `init`, so written.
        Some(unsafe { slot.assume_init() })
    }

    /// The first `n` values, if they were all written.
    #[inline]
    pub(crate) fn prefix(&self, n: usize) -> Option<&[T]> {
        if n > self.init {
            return None;
        }
        let s: &[MaybeUninit<T>] = self.buf.get(..n)?;
        // SAFETY: every slot below `n <= init` is written, and a
        // `MaybeUninit<T>` is laid out as a `T`.
        Some(unsafe { &*(core::ptr::from_ref(s) as *const [T]) })
    }

    /// Write `t` at `i`, at most one past the slots written: `false`, and
    /// nothing written, past that or past `N`.
    #[inline]
    pub(crate) fn set(&mut self, i: usize, t: T) -> bool {
        if i > self.init {
            return false;
        }
        let Some(slot) = self.buf.get_mut(i) else {
            return false;
        };
        slot.write(t);
        if i == self.init {
            self.init = i + 1;
        }
        true
    }

    /// The buffer, for a writer in place, and how many of its slots are
    /// written; [`set_init`](Self::set_init) says how many are after.
    #[inline]
    pub(crate) fn parts_mut(&mut self) -> (&mut [MaybeUninit<T>; N], usize) {
        (&mut self.buf, self.init)
    }

    /// Take the slots below `init` as written, if that is more than are.
    ///
    /// # Safety
    ///
    /// Every slot below `init` is written.
    #[inline]
    pub(crate) unsafe fn set_init(&mut self, init: usize) {
        if init > self.init && init <= N {
            self.init = init;
        }
    }
}
