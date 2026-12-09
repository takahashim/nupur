//! The GC callbacks Ruby drives for every [`TypedType`](super::TypedType)
//! and [`EmbeddedType`](super::EmbeddedType): the one monomorphised bridge
//! from Ruby's collector to [`Payload`](super::Payload), over an envelope
//! of `N` value slots, `M` table slots and a body `B`.

#![allow(unsafe_code)]

use core::ffi::c_void;

use super::body::Body;
use super::Envelope;
use super::Payload;

/* The GC callbacks below are the crate's only `extern "C"` functions with no
 * panic latch, and deliberately so. They run from Ruby's collector, where
 * there is no frame to raise into: `mark_cb` cannot report a failure without
 * risking premature collection of what it did not mark, and `free_cb` cannot
 * report one without leaking or freeing twice. So a panic here keeps the old
 * behaviour - Rust turns the unwind at the boundary into an abort - which is
 * the honest answer when the alternative is a corrupted heap. Keep their
 * bodies trivial; that is what makes the choice cheap.
 *
 * Each passes over a null data pointer. `rb_data_typed_object_zalloc` makes
 * the object before it allocates a non-embedded type's data, so a failed
 * allocation leaves an object with none; CRuby's collector does not call a
 * callback for it today, but that is its implementation, not its documented
 * contract, and one branch here means nothing rests on it. */

pub(super) unsafe extern "C" fn mark_cb<B: Body, const N: usize, const M: usize>(ptr: *mut c_void) {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::GcMark, _>(|| {
        if ptr.is_null() {
            return;
        }
        // SAFETY: Ruby hands back the data pointer of an object `wrap_built`
        // made, which holds a live envelope (see `wrap_built`). Only the slots
        // are read: no reference to the payload is made, which a method may be
        // reading when the collector runs.
        let (roots, tables) = unsafe {
            let e = ptr as *const Envelope<B, N, M>;
            (
                core::ptr::addr_of!((*e).roots).read(),
                core::ptr::addr_of!((*e).tables).read(),
            )
        };
        for r in roots.into_iter().chain(tables) {
            // SAFETY: this is a dmark callback, in Ruby's mark phase, with the
            // GVL held; a slot holds a live value (or `Qfalse`); and this
            // frame loses nothing to a longjmp (the no_unwind guard's Drop
            // does nothing unless unwinding).
            unsafe { nupur_sys::non_raising::gc_mark_in_dmark(r) };
        }
    })
}

/// Give back what the payload reported, once it is dropped.
///
/// # Safety
/// From a free callback (`gc_give_back_in_dfree`'s contract).
#[inline]
unsafe fn give_back(reported: usize) {
    if reported != 0 {
        let n = nupur_sys::ssize_t::try_from(reported).unwrap_or(nupur_sys::ssize_t::MAX);
        // SAFETY: from a free callback, the caller's contract.
        unsafe { nupur_sys::non_raising::gc_give_back_in_dfree(n) };
    }
}

/// Drop the body of the envelope at `ptr`, where it lived all its life,
/// and give back what the object had reported: what both free callbacks
/// do, in this order - the report is read before the drop, and given back
/// after.
///
/// In place, not a copy on the collector's stack, whose address would be a
/// stranger's to anything the payload registered itself with - and
/// `quietly`: a type whose drop the compiler cannot show unwind-free (a
/// tree's recursive glue) is caught rather than unwound into the collector.
/// Inlined, so each callback's site is proved with it (`rake no_unwind`).
///
/// # Safety
/// From a free callback, on the non-null data pointer of an object
/// `wrap_built` made: its last access, so the payload is dropped exactly
/// once and never read again.
#[inline(always)]
unsafe fn drop_body<B: Body, const N: usize, const M: usize>(ptr: *mut c_void) {
    // SAFETY: the contract: a live envelope, as `mark_cb`'s, whose body is
    // read once more, dropped, and never read again; a free callback.
    unsafe {
        let body = core::ptr::addr_of_mut!((*(ptr as *mut Envelope<B, N, M>)).body);
        let reported = B::reported(body);
        crate::caught::quietly((), || core::ptr::drop_in_place(body));
        give_back(reported);
    }
}

pub(super) unsafe extern "C" fn free_cb<B: Body, const N: usize, const M: usize>(ptr: *mut c_void) {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::GcFree, _>(|| {
        if ptr.is_null() {
            return;
        }
        // SAFETY: the object is being collected, so this is its last
        // access; the data came from `rb_data_typed_object_zalloc`'s
        // `xcalloc`, so it goes back to `ruby_xfree`, as
        // `TypedData_Make_Struct`'s data does.
        unsafe {
            drop_body::<B, N, M>(ptr);
            nupur_sys::non_raising::xfree_in_dfree(ptr);
        }
    })
}

pub(super) unsafe extern "C" fn free_embedded_cb<B: Body, const N: usize, const M: usize>(
    ptr: *mut c_void,
) {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::GcFreeEmbedded, _>(|| {
        if ptr.is_null() {
            return;
        }
        // SAFETY: as `free_cb`, for an embeddable type: the memory is left
        // to Ruby - the object's own slot when it was embedded, and data
        // Ruby frees after this callback when it was not.
        unsafe { drop_body::<B, N, M>(ptr) };
    })
}

/// The bytes the object owns beyond what Ruby counts itself: what the
/// payload owns beyond its struct, and what the object reported outside
/// Ruby's heap ([`External`](super::External)); and for a plain type the
/// whole envelope, its padding included (Ruby counts its slot, not the data
/// it points at) - for an embeddable one Ruby counts the envelope itself, as
/// part of the slot it is embedded in, or by the allocation's own size when
/// it is not.
pub(super) unsafe extern "C" fn memsize_cb<
    B: Body,
    const N: usize,
    const M: usize,
    const EMBEDDABLE: bool,
>(
    ptr: *const c_void,
) -> nupur_sys::size_t {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::GcMemsize, _>(|| {
        if ptr.is_null() {
            return 0;
        }
        /* `quietly`: the size is advisory, so a panic in it - an overflow
         * check in a sum, say - answers 0 rather than unwinding into the
         * collector. (Not so for mark: a value left unmarked is freed while
         * still referenced, so it must be unwind-free itself.) */
        // SAFETY: as `mark_cb`; the payload is read through a shared
        // reference, as a method reads it.
        let (data, reported) = unsafe {
            let body = core::ptr::addr_of!((*(ptr as *const Envelope<B, N, M>)).body);
            (&*B::payload(body.cast_mut()), B::reported(body))
        };
        let bytes = crate::caught::quietly(0, || {
            let beyond = data
                .memsize()
                .saturating_sub(core::mem::size_of::<B::Payload>())
                .saturating_add(reported);
            if EMBEDDABLE {
                beyond
            } else {
                beyond.saturating_add(core::mem::size_of::<Envelope<B, N, M>>())
            }
        });
        nupur_sys::size_t::try_from(bytes).unwrap_or(nupur_sys::size_t::MAX)
    })
}
