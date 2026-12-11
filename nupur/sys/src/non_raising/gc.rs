//! What a TypedData type's GC callbacks call: marking, giving back what the
//! object reported, freeing. Their contract is the proof they run in a
//! callback.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use super::*;

/// `rb_gc_mark`, from a TypedData type's mark callback.
///
/// # Safety
///
/// Called from a `dmark` callback in Ruby's mark phase, on one of the
/// object's slots (a live value, or `Qfalse`, which a mark ignores), with
/// nothing on the frames above it that a `longjmp` would leak.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_gc_mark raises NoMemoryError only when the mark stack cannot grow, a longjmp the contract's frame loses nothing to and every C extension's dmark is exposed to alike"
    )
)]
pub unsafe fn gc_mark_in_dmark(root: Root) {
    // SAFETY: the contract.
    unsafe { rb_sys::rb_gc_mark(root.as_raw()) }
}

/// `rb_gc_adjust_memory_usage(-n)`, from a TypedData type's free callback:
/// give back the `n` bytes the object had reported, as Ruby's own `xfree`
/// does from there. Takes no token: the callback is an entry Ruby calls,
/// and its contract is what proves the GVL.
///
/// # Safety
///
/// Called from a `dfree` callback, which the GC runs on a Ruby thread
/// holding the GVL, with `n` not negative: a negative `n` would report
/// bytes, not give them back, and a report can start a GC from the callback.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(ffi_without_gvl_proof, reason = "the dfree contract is the proof")
)]
pub unsafe fn gc_give_back_in_dfree(n: ssize_t) {
    // SAFETY: the contract; with `n` not negative, a counter adjustment that
    // only subtracts.
    unsafe { rb_sys::rb_gc_adjust_memory_usage(n.saturating_neg()) }
}

/// `ruby_xfree`, from a TypedData type's free callback: free the data
/// `rb_data_typed_object_zalloc`'s `xcalloc` made.
///
/// # Safety
///
/// Called from a `dfree` callback (as [`gc_give_back_in_dfree`]), on that
/// object's data, once.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(ffi_without_gvl_proof, reason = "the dfree contract is the proof")
)]
pub unsafe fn xfree_in_dfree(ptr: *mut c_void) {
    // SAFETY: the contract.
    unsafe { rb_sys::ruby_xfree(ptr) }
}
