//! The calls whose types are the whole of their precondition: each argument
//! is a kind, a name or a number the C takes as it is, so the wrapper is safe
//! and does nothing but call. What the C reads of a value's state is not one
//! of these (`guarded`).

use super::*;

safe_raising! {
    fn rb_big2ll(arg1: Big) -> core::ffi::c_longlong;
    fn rb_big2ull(arg1: Big) -> core::ffi::c_ulonglong;
    fn rb_ary_new_capa(capa: core::ffi::c_long) -> Ary;
    fn rb_enc_from_encoding(enc: Enc) -> Value;
    fn rb_autoload_p(space: Nsp, name: Id) -> Value;
    fn rb_const_defined_at(space: Nsp, name: Id) -> core::ffi::c_int;
    fn rb_define_module(name: AsciiName) -> Mdl;
    fn rb_undef_alloc_func(klass: Cls);
    fn rb_enc_str_coderange(str_: Str) -> core::ffi::c_int;
    fn rb_float_new(d: f64) -> Flo;
    fn rb_gc_register_mark_object(object: Value);
    fn rb_hash_new() -> Hsh;
    fn rb_id2sym(id: Id) -> Sym;
    fn rb_ll2inum(num: core::ffi::c_longlong) -> Int;
    fn rb_module_new() -> Mdl;
    fn rb_obj_freeze(obj: Value) -> Value;
    fn rb_str_dup(str_: Str) -> Str;
    fn rb_sym2str(symbol: Sym) -> Str;
    fn rb_thread_check_ints();
    fn rb_ull2inum(num: core::ffi::c_ulonglong) -> Int;
}

/// The most room `rb_hash_new_capa` is asked for: a capacity is a hint, and
/// a count past this makes the table's size arithmetic wrap in some Rubies
/// (3.3's `st.c`) or the process run out of memory.
const HASH_CAPA_MAX: core::ffi::c_long = 1 << 24;

/// `rb_hash_new_capa`, inside the protection: a Hash with room for about
/// `capa` entries, `capa` held to 2^24 (and 0 from below).
#[inline(always)]
pub fn rb_hash_new_capa(_: &Protected, capa: core::ffi::c_long) -> Hsh {
    // SAFETY: a count within what the C sizes a table for; the token is the
    // protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_hash_new_capa(capa.clamp(0, HASH_CAPA_MAX))) }
}

/// `rb_ary_new_from_values`, inside the protection.
#[inline(always)]
pub fn rb_ary_new_from_values(_: &Protected, vals: CValues<'_>) -> Ary {
    // SAFETY: `vals` valid for its length, by its type; the token is the
    // protection and the GVL.
    unsafe {
        FromC::from_c(rb_sys::rb_ary_new_from_values(
            vals.len().get(),
            vals.ptr().cast(),
        ))
    }
}

/// `rb_str_locktmp`, inside the protection: Ruby refuses every change to
/// `s` until the [`LockedStr`] is unlocked ([`str_unlocktmp`]). A String
/// already locked raises `RuntimeError`.
///
/// [`str_unlocktmp`]: crate::non_raising::str_unlocktmp
#[inline(always)]
pub fn rb_str_locktmp(_: &Protected, s: Str) -> LockedStr {
    // SAFETY: a String, by its kind; the token is the protection and the GVL.
    unsafe { rb_sys::rb_str_locktmp(s.into_c()) };
    LockedStr(s)
}

/// `rb_str_new`, inside the protection.
#[inline(always)]
pub fn rb_str_new(_: &Protected, bytes: CBytes<'_>) -> Str {
    // SAFETY: `bytes` valid for its length (or none, for a String left
    // unwritten), by its type; the token is the protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_str_new(bytes.ptr(), bytes.len().get())) }
}

/// `rb_utf8_str_new`, inside the protection.
#[inline(always)]
pub fn rb_utf8_str_new(_: &Protected, bytes: CBytes<'_>) -> Str {
    // SAFETY: as `rb_str_new`.
    unsafe { FromC::from_c(rb_sys::rb_utf8_str_new(bytes.ptr(), bytes.len().get())) }
}

/// `rb_enc_find_index` and `rb_enc_from_index`, inside the protection: the
/// encoding named `name`, `None` for a name Ruby does not know. The lookup
/// loads an encoding not yet loaded, so the one answered is complete: only a
/// loaded encoding is an [`Enc`], whose fields no one writes again.
#[inline(always)]
pub fn rb_enc_find_index(_: &Protected, name: &core::ffi::CStr) -> Option<Enc> {
    // SAFETY: a NUL-terminated name, by its type; the token is the
    // protection and the GVL.
    let index = unsafe { rb_sys::rb_enc_find_index(name.as_ptr()) };
    if index < 0 {
        return None;
    }
    // SAFETY: an index the lookup just answered, so its encoding is loaded.
    unsafe { crate::non_raising::enc_loaded_at(index) }
}

/// `rb_enc_interned_str`, inside the protection.
#[inline(always)]
pub fn rb_enc_interned_str(_: &Protected, bytes: CBytes<'_>, enc: Enc) -> Str {
    // SAFETY: `bytes` valid for its length, a live encoding, by their types;
    // the token is the protection and the GVL.
    unsafe {
        FromC::from_c(rb_sys::rb_enc_interned_str(
            bytes.ptr(),
            bytes.len().get(),
            enc.as_ptr(),
        ))
    }
}

/// `rb_intern3`, inside the protection: the name of `bytes` in `enc`.
#[inline(always)]
pub fn rb_intern3(_: &Protected, bytes: CBytes<'_>, enc: Enc) -> Id {
    // SAFETY: as `rb_enc_interned_str`.
    Id::from_raw(unsafe { rb_sys::rb_intern3(bytes.ptr(), bytes.len().get(), enc.as_ptr()) })
}

/// `rb_check_typeddata`, inside the protection: the data pointer of `obj`,
/// a TypedData object of `data_type`; a value of another type raises
/// `TypeError`.
#[inline(always)]
pub fn rb_check_typeddata(_: &Protected, obj: Value, data_type: &DataType) -> *mut c_void {
    // SAFETY: a `Value` is an object (never `Qundef`, which only the C
    // makes), and a type's own table; the token is the protection and the
    // GVL.
    unsafe { rb_sys::rb_check_typeddata(obj.into_c(), data_type.into_c()) }
}

/// `rb_range_values`, inside the protection: a Range's first end, last end
/// and whether it excludes the last. The fields are read: for a Range, which
/// `Rng` proves, no method is called.
#[inline(always)]
pub fn rb_range_values(_: &Protected, range: Rng) -> (Value, Value, bool) {
    let nil = range.as_value().ruby().qnil();
    let (mut beg, mut end) = (nil.as_raw(), nil.as_raw());
    let mut excl: core::ffi::c_int = 0;
    // SAFETY: a Range, by its kind; the three out-pointers are locals of
    // this frame, live for the call; the token is the protection and the GVL.
    let is_range =
        unsafe { rb_sys::rb_range_values(range.into_c(), &mut beg, &mut end, &mut excl) };
    debug_assert!(is_range != 0);
    // SAFETY: the Range's own ends, or nil: values, never `Qundef`.
    unsafe { (Value::from_raw(beg), Value::from_raw(end), excl != 0) }
}

/// `rb_big2str(x, 10)`, inside the protection: the decimal digits of a
/// Bignum, as a new US-ASCII String. The base is fixed at 10, as every
/// caller has it.
#[inline(always)]
pub fn rb_big2str(_: &Protected, x: Big) -> Str {
    // SAFETY: a Bignum, which `Big` proves; a valid base; the token is the
    // protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_big2str(x.into_c(), 10)) }
}

/// `rb_str_to_inum(str, 10, 1)`, inside the protection: the Integer the
/// decimal digits of `str` spell, and `ArgumentError` for anything else. The
/// base is fixed: the C reverses a negative base's sign before it checks it,
/// which overflows for `INT_MIN`.
#[inline(always)]
pub fn rb_str_to_inum(_: &Protected, str_: Str) -> Int {
    // SAFETY: a String, by its kind; base 10 and `badcheck` are the C's own
    // values; the token is the protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_str_to_inum(str_.into_c(), 10, 1)) }
}

/// `rb_str_encode` to the encoding `to`, inside the protection, with
/// `ecflags` and no options (`ecopts` is nil: any other value is not an
/// options Hash the C would crash on). Runs Ruby's converters.
#[inline(always)]
pub fn rb_str_encode(_: &Protected, s: Str, to: Enc, ecflags: core::ffi::c_int) -> Str {
    // SAFETY: a String, an Encoding object made of `to`, and nil for the
    // options, which the C accepts; the token is the protection and the GVL.
    unsafe {
        let to = rb_sys::rb_enc_from_encoding(to.into_c());
        FromC::from_c(rb_sys::rb_str_encode(
            s.into_c(),
            to,
            ecflags,
            crate::value::QNIL,
        ))
    }
}
