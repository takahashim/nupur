//! The calls whose precondition only the caller can state - a callback and
//! the data it is handed, a class and size fit for a data type - so each is
//! an `unsafe fn` with its contract. The list to shrink: a contract that a
//! type or a check can take over moves out of here. The crate-private ones
//! are each called by the one type that holds their contract (`Hidden`,
//! `UnfilledStr`, `ValueStack`).

use super::*;

raising! {
    fn rb_data_typed_object_zalloc(klass: Cls, size: size_t, type_: &'static DataType) -> Value;
    fn rb_hash_foreach(hash: Hsh, each: HashEach, arg: *mut c_void);
}

/// `rb_hash_bulk_insert`, inside the protection. Crate-private: a Hash
/// filled whole before Ruby code can see it is
/// [`rb_hash_new_of_pairs`](super::rb_hash_new_of_pairs)'s, or a
/// [`Hidden`](crate::hidden::Hidden) Hash's.
///
/// # Safety
/// `hash` is one no Ruby code can have frozen or be walking - a Hash made
/// just now, or hidden from Ruby until it is whole: the C inserts without
/// checking either, and does not stop a write to a frozen Hash.
///
/// A key that runs Ruby code as it is hashed or compared (`hash`, `eql?`) is
/// refused before anything is inserted ([`Refused::NotPlainKey`]): only a
/// Symbol, a Fixnum, or a String of the String class itself - which Ruby
/// hashes in C - goes in, so no code run midway can freeze or walk the Hash,
/// or write into it. The caller's contract has no part in that.
#[inline(always)]
pub(crate) unsafe fn rb_hash_bulk_insert(
    _: &Protected,
    pairs: CPairs<'_>,
    hash: Hsh,
) -> Result<(), Refused> {
    for key in pairs.keys() {
        plain_key(key)?;
    }
    // SAFETY: `pairs` valid for its even length, a Hash, by their types, and
    // the caller's contract for its state; the token is the protection and the
    // GVL.
    unsafe { rb_sys::rb_hash_bulk_insert(pairs.len().get(), pairs.ptr().cast(), hash.into_c()) };
    Ok(())
}

/// `rb_utf8_str_new(NULL, len)`, inside the protection: a UTF-8 String of
/// `len` bytes left unwritten - `None` for a length a `long` cannot hold, with
/// nothing made. Crate-private: an
/// [`UnfilledStr`](crate::unfilled::UnfilledStr)'s, which hides it at once.
///
/// # Safety
/// Before Ruby code can see the String, every one of its `len` bytes is
/// written or its length set to 0: its buffer holds whatever the allocation
/// held, and nothing but `rb_utf8_str_new` with bytes may be given it. Nothing
/// scans the String for its coderange meanwhile (`rb_enc_str_coderange`,
/// and everything that reads it): Ruby would cache the answer for the
/// garbage, and keep it after the bytes are written.
#[inline(always)]
pub(crate) unsafe fn rb_utf8_str_new_unwritten(_: &Protected, len: usize) -> Option<Str> {
    let len = crate::int::Length::new(len)?;
    // SAFETY: a null pointer is what the C takes for an unwritten String; the
    // caller's contract for what follows; the token is the protection and the
    // GVL.
    Some(unsafe { FromC::from_c(rb_sys::rb_utf8_str_new(core::ptr::null(), len.get())) })
}

/// `rb_obj_reveal`, inside the protection: `obj` shown as an instance of
/// `klass`. Crate-private: [`Hidden`](crate::hidden::Hidden), which keeps
/// the class it took, is the one caller, and the one way to show an object.
///
/// # Safety
///
/// `obj` was hidden by `rb_obj_hide` and nothing else refers to it; it is
/// shown once, and `klass` is the class it had.
#[inline(always)]
pub(crate) unsafe fn rb_obj_reveal(_: &Protected, obj: Value, klass: Cls) {
    // SAFETY: the caller's; the token is the protection and the GVL.
    unsafe { rb_sys::rb_obj_reveal(obj.into_c(), klass.into_c()) };
}

/// `rb_ary_resize`, inside the protection: `ary` `len` long, the slots
/// added `nil`. Crate-private: a [`ValueStack`](crate::value_stack::ValueStack)'s.
///
/// # Safety
///
/// `ary` is not frozen (the C words its `FrozenError` with `inspect`, the
/// caller's Ruby), and `len` is within `ARY_MAX_SIZE` (past it, `IndexError`):
/// `NoMemoryError` is then all it raises.
#[inline(always)]
pub(crate) unsafe fn rb_ary_resize(_: &Protected, ary: Ary, len: core::ffi::c_long) {
    // SAFETY: the caller's; the token is the protection and the GVL.
    unsafe { rb_sys::rb_ary_resize(ary.into_c(), len) };
}
