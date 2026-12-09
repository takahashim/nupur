//! What follows an object's slots in its envelope: the payload, and for a
//! type whose data is apart from the object ([`TypedType`](super::TypedType))
//! the [`External`] the object reports through. An embedded type's payload
//! is `Copy`, so it owns nothing outside Ruby's heap, and its body is the
//! payload alone.
//!
//! The layer holds the `External`, not the payload, so that what an object
//! reported is always what its free callback gives back: no payload can
//! hold one the callback does not know of.

#![allow(unsafe_code)]

use super::{External, Payload};

/// An envelope's body, as the GC callbacks and the wrap see it.
pub(super) trait Body: Sized {
    type Payload: Payload;

    /// The body of an object just made, around its payload.
    fn of(data: Self::Payload) -> Self;

    /// The payload of the body at `p`.
    ///
    /// # Safety
    /// `p` points at a live body.
    unsafe fn payload(p: *mut Self) -> *mut Self::Payload;

    /// What the object has reported to the GC and not given back: a plain
    /// read, made in the collector.
    ///
    /// # Safety
    /// `p` points at a live body.
    unsafe fn reported(p: *const Self) -> usize;
}

/// The body of a [`TypedType`](super::TypedType)'s object: the object's
/// [`External`], and its payload.
#[repr(C)]
pub(super) struct Counted<T> {
    pub(super) external: External,
    pub(super) data: T,
}

impl<T: Payload> Body for Counted<T> {
    type Payload = T;

    #[inline]
    fn of(data: T) -> Counted<T> {
        Counted {
            external: External::new(),
            data,
        }
    }

    #[inline(always)]
    unsafe fn payload(p: *mut Self) -> *mut T {
        // SAFETY: the caller's contract; no reference is made.
        unsafe { core::ptr::addr_of_mut!((*p).data) }
    }

    #[inline(always)]
    unsafe fn reported(p: *const Self) -> usize {
        // SAFETY: the caller's contract; the counter is an atomic, which a
        // shared reference may read while the payload is borrowed.
        unsafe { (*core::ptr::addr_of!((*p).external)).reported() }
    }
}

/// The body of an [`EmbeddedType`](super::EmbeddedType)'s object: its
/// payload alone, which reports nothing.
#[repr(transparent)]
pub(super) struct Plain<T>(pub(super) T);

impl<T: Payload> Body for Plain<T> {
    type Payload = T;

    #[inline]
    fn of(data: T) -> Plain<T> {
        Plain(data)
    }

    #[inline(always)]
    unsafe fn payload(p: *mut Self) -> *mut T {
        p.cast()
    }

    #[inline(always)]
    unsafe fn reported(_: *const Self) -> usize {
        0
    }
}
