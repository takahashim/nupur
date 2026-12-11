//! The GC callbacks Ruby drives for every [`TypedType`](super::TypedType)
//! and [`EmbeddedType`](super::EmbeddedType): the one monomorphised bridge
//! from Ruby's collector to [`Payload`](super::Payload), over an envelope
//! of `N` value slots, `M` table slots and a body `B`.

#![allow(unsafe_code)]

use core::ffi::c_void;
use core::ptr::NonNull;

use super::body::Body;
use super::Envelope;
use super::Payload;

/// The GC hooks of the type of body `B` with `N` value slots and `M` table
/// slots: what `nupur_sys`' callbacks do with an envelope. The callbacks -
/// the `extern "C"` functions, each a site that must not unwind - are
/// `nupur_sys`'s ([`Callbacks::of`](nupur_sys::data_type::Callbacks::of)),
/// which skip an object with no data and free a non-embeddable type's.
pub(super) struct Hooks<B, const N: usize, const M: usize>(core::marker::PhantomData<fn() -> B>);

// SAFETY: a type of these hooks is made only by `DataKind::of`, whose
// objects only `wrap_built` makes, with `rb_data_typed_object_zalloc`: the
// data is an envelope of `B`, `N` and `M`, live from its writing until the
// free callback. `mark` marks that envelope's slots alone.
unsafe impl<B: Body, const N: usize, const M: usize> nupur_sys::data_type::GcHooks
    for Hooks<B, N, M>
{
    /// The envelope's slots, read without a reference to the payload, which
    /// a method may be reading when the collector runs.
    #[inline(always)]
    fn mark(data: NonNull<c_void>, marking: &nupur_sys::data_type::Marking) {
        // SAFETY: an envelope of `B`, `N` and `M` (the impl's contract);
        // only the slots are read.
        let (roots, tables) = unsafe {
            let e = data.as_ptr() as *const Envelope<B, N, M>;
            (
                core::ptr::addr_of!((*e).roots).read(),
                core::ptr::addr_of!((*e).tables).read(),
            )
        };
        for r in roots.into_iter().chain(tables.map(|t| t.erase())) {
            marking.mark(r);
        }
    }

    /// The body dropped in place, where it lived all its life - not a copy
    /// on the collector's stack, whose address would be a stranger's to
    /// anything the payload registered itself with - and `quietly`: a type
    /// whose drop the compiler cannot show unwind-free (a tree's recursive
    /// glue) is caught rather than unwound into the collector. What it
    /// reported is read before the drop and given back after.
    #[inline(always)]
    fn free(data: NonNull<c_void>, freeing: &nupur_sys::data_type::Freeing) {
        // SAFETY: an envelope of `B`, `N` and `M` (the impl's contract), at
        // its last access: the object is being collected, so the body is
        // read once more, dropped, and never read again.
        let reported = unsafe {
            let body = core::ptr::addr_of_mut!((*(data.as_ptr() as *mut Envelope<B, N, M>)).body);
            let reported = B::reported(body);
            crate::caught::quietly((), || core::ptr::drop_in_place(body));
            reported
        };
        freeing.give_back(reported);
    }

    /// The bytes the object owns beyond what Ruby counts itself: what the
    /// payload owns beyond its struct, and what the object reported outside
    /// Ruby's heap ([`External`](super::External)); and for a plain type the
    /// whole envelope, its padding included (Ruby counts its slot, not the
    /// data it points at) - for an embeddable one Ruby counts the envelope
    /// itself, as part of the slot it is embedded in, or by the allocation's
    /// own size when it is not.
    #[inline(always)]
    fn memsize(data: NonNull<c_void>, embeddable: bool) -> usize {
        // SAFETY: an envelope of `B`, `N` and `M` (the impl's contract); the
        // payload is read through a shared reference, as a method reads it.
        let (payload, reported) = unsafe {
            let body = core::ptr::addr_of!((*(data.as_ptr() as *const Envelope<B, N, M>)).body);
            (&*B::payload(body.cast_mut()), B::reported(body))
        };
        /* `quietly`: the size is advisory, so a panic in it - an overflow
         * check in a sum, say - answers 0 rather than unwinding into the
         * collector. (Not so for mark: a value left unmarked is freed while
         * still referenced, so it must be unwind-free itself.) */
        crate::caught::quietly(0, || {
            let beyond = payload
                .memsize()
                .saturating_sub(core::mem::size_of::<B::Payload>())
                .saturating_add(reported);
            if embeddable {
                beyond
            } else {
                beyond.saturating_add(core::mem::size_of::<Envelope<B, N, M>>())
            }
        })
    }
}
