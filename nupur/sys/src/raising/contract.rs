//! The calls whose precondition only the caller can state - raw memory, a
//! callback, an object nothing else holds, a name's kind - so each is an
//! `unsafe fn` with its contract. The list to shrink: a contract that a type
//! or a check can take over moves out of here.

use super::*;

raising! {
    fn rb_data_typed_object_zalloc(klass: Value, size: size_t, type_: &'static DataType) -> Value;
    fn rb_hash_foreach(hash: Value, each: HashEach, arg: *mut c_void);
    fn rb_obj_classname(obj: Value) -> *const core::ffi::c_char;
    fn rb_obj_reveal(obj: Value, klass: Cls) -> Value;
}

unsafe extern "C" {
    /* Ruby's `rb_ractor_shareable_p` is inline in its header, and this, the
     * walk it falls back on, is declared only inside it: rb-sys binds
     * neither. C's `bool` is Rust's. */
    #[link_name = "rb_ractor_shareable_p_continue"]
    fn ractor_shareable_p_continue(obj: VALUE) -> bool;
}

/// `rb_ractor_shareable_p_continue`, inside the protection: the walk of an
/// object not marked shareable, which marks what it finds shareable.
///
/// # Safety
/// `obj` and everything it reaches is not hidden; the walk reads their
/// classes. It runs no Ruby: an unfrozen object ends it.
#[inline(always)]
pub unsafe fn rb_ractor_shareable_p_continue(_: &Protected, obj: Value) -> bool {
    // SAFETY: the caller's (the module's contract); the token is the
    // protection and the GVL.
    unsafe { ractor_shareable_p_continue(obj.into_c()) }
}

/// `rb_hash_bulk_insert`, inside the protection.
///
/// # Safety
/// `hash` is one no Ruby code can have frozen or be walking - a Hash made
/// just now, or hidden from Ruby until it is whole: the C inserts without
/// checking either, and does not stop a write to a frozen Hash. And no key
/// runs Ruby code as it is hashed or compared (`hash`, `eql?`): a Symbol, or
/// a String of the String class itself - which Ruby hashes in C - because
/// code run midway could freeze or walk the Hash, or write into it.
///
/// A key that is not one Ruby hashes in C is refused before anything is
/// inserted ([`Refused::NotPlainKey`]), which the caller's contract no
/// longer has to hold.
#[inline(always)]
pub unsafe fn rb_hash_bulk_insert(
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
/// nothing made.
///
/// # Safety
/// Before Ruby code can see the String, every one of its `len` bytes is
/// written or its length set to 0: its buffer holds whatever the allocation
/// held, and nothing but `rb_utf8_str_new` with bytes may be given it. Nothing
/// scans the String for its coderange meanwhile (`rb_enc_str_coderange`,
/// and everything that reads it): Ruby would cache the answer for the
/// garbage, and keep it after the bytes are written.
#[inline(always)]
pub unsafe fn rb_utf8_str_new_unwritten(_: &Protected, len: usize) -> Option<Str> {
    let len = crate::int::Length::new(len)?;
    // SAFETY: a null pointer is what the C takes for an unwritten String; the
    // caller's contract for what follows; the token is the protection and the
    // GVL.
    Some(unsafe { FromC::from_c(rb_sys::rb_utf8_str_new(core::ptr::null(), len.get())) })
}

/// `rb_ivar_set`, inside the protection.
///
/// # Safety
/// `name` is no `@` name - Ruby's Ractor checks on an ivar apply to those
/// alone - and one the extension owns, not one Ruby keeps its own state
/// under. When Ractors share `obj` - a class, a module, an object marked
/// shareable - `val` is shareable: the C does not check it for a name
/// without `@`, and would hand `val` to every Ractor that reads it.
///
/// A frozen `obj` (the C's `FrozenError`, worded by calling its `inspect`)
/// is [`Refused::Frozen`], and a hidden one (a new ivar's shape is read from
/// its class, which it has none of) [`Refused::NoClass`].
#[inline(always)]
pub unsafe fn rb_ivar_set(
    _: &Protected,
    obj: Value,
    name: Id,
    val: Value,
) -> Result<Value, Refused> {
    classed(obj)?;
    unfrozen(obj)?;
    // SAFETY: the caller's contract, and `obj` unfrozen with a class (above);
    // the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_ivar_set(
            obj.into_c(),
            name.into_c(),
            val.into_c(),
        ))
    })
}
