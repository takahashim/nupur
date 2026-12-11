//! The calls with a precondition of state, which no type shows: the object is
//! not frozen, a key is one Ruby hashes in C, an object has a class. Each
//! wrapper checks it itself, inside the protection, and answers
//! [`Refused`](crate::state::Refused) where the C would run the caller's
//! Ruby (a `FrozenError` worded by `inspect`, a key's `#hash`) or crash.

use super::*;

/// `rb_ary_push`, inside the protection: [`Refused::Frozen`], and nothing
/// pushed, for a frozen Array - the C would raise `FrozenError` worded by
/// calling the Array's `inspect`, the caller's Ruby (and a crash for a hidden
/// Array).
#[inline(always)]
pub fn rb_ary_push(_: &Protected, ary: Ary, elem: Value) -> Result<Value, Refused> {
    unfrozen(ary.as_value())?;
    // SAFETY: an Array, unfrozen (above), and a value, by their types; the
    // token is the protection and the GVL.
    Ok(unsafe { Value::from_raw(rb_sys::rb_ary_push(ary.into_c(), elem.into_c())) })
}

/// `rb_ary_cat`, inside the protection: refused for a frozen Array, as
/// [`rb_ary_push`].
#[inline(always)]
pub fn rb_ary_cat(_: &Protected, ary: Ary, vals: CValues<'_>) -> Result<Value, Refused> {
    unfrozen(ary.as_value())?;
    // SAFETY: an Array, unfrozen (above), `vals` valid for its length, by
    // their types; the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_ary_cat(
            ary.into_c(),
            vals.ptr().cast(),
            vals.len().get(),
        ))
    })
}

/// `rb_hash_aset`, inside the protection: refused, and nothing stored, for a
/// frozen Hash (as [`rb_ary_push`]) or a key that is not one Ruby hashes in C
/// ([`crate::non_raising::plain_key_p`]): any other has its `#hash` and
/// `#eql?` called, the caller's Ruby.
#[inline(always)]
pub fn rb_hash_aset(_: &Protected, hash: Hsh, key: Value, val: Value) -> Result<Value, Refused> {
    unfrozen(hash.as_value())?;
    plain_key(key)?;
    // SAFETY: a Hash, unfrozen (above), a key Ruby hashes in C (above), and a
    // value; the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_hash_aset(
            hash.into_c(),
            key.into_c(),
            val.into_c(),
        ))
    })
}

/// `rb_enc_associate`, inside the protection: `s` tagged `enc`; refused for
/// a frozen String (as [`rb_ary_push`]).
#[inline(always)]
pub fn rb_enc_associate(_: &Protected, s: Str, enc: Enc) -> Result<Str, Refused> {
    unfrozen(s.as_value())?;
    // SAFETY: a String, unfrozen (above), and an encoding, by their types;
    // the token is the protection and the GVL.
    Ok(unsafe { FromC::from_c(rb_sys::rb_enc_associate(s.into_c(), enc.into_c())) })
}

/// `rb_enumeratorize_with_size` of `recv.meth` with no arguments and no size
/// function, inside the protection: the Enumerator that calls `meth` on
/// `recv` when it is iterated; [`Refused::NoClass`] for a hidden `recv`.
#[inline(always)]
pub fn rb_enumeratorize_with_size(_: &Protected, recv: Value, meth: Sym) -> Result<Value, Refused> {
    classed(recv)?;
    // SAFETY: a value with a class and a Symbol, by their types; no
    // arguments (a null `argv` of count 0) and no size function; the token
    // is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_enumeratorize_with_size(
            recv.into_c(),
            meth.into_c(),
            0,
            core::ptr::null(),
            None,
        ))
    })
}

/// `rb_include_module`, inside the protection: refused for a frozen `klass`.
#[inline(always)]
pub fn rb_include_module(_: &Protected, klass: Nsp, module: Mdl) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: a class or module and a module, by their types; the token is
    // the protection and the GVL.
    unsafe { rb_sys::rb_include_module(klass.into_c(), module.into_c()) };
    Ok(())
}

/// `rb_hash_lookup2`, inside the protection: the value `key` has in `hash`,
/// or `None` for no entry. The C's "no value" marker is kept inside. A key
/// that is not one Ruby hashes in C is refused, as [`rb_hash_aset`] refuses it.
#[inline(always)]
pub fn rb_hash_lookup2(_: &Protected, hash: Hsh, key: Value) -> Result<Option<Value>, Refused> {
    plain_key(key)?;
    // SAFETY: a Hash and a key Ruby hashes in C; the token is the protection
    // and the GVL. `Qundef` is the answer for no entry, and is not handed out.
    let v = unsafe { rb_sys::rb_hash_lookup2(hash.into_c(), key.into_c(), crate::value::QUNDEF) };
    Ok((v != crate::value::QUNDEF).then(|| unsafe { Value::from_raw(v) }))
}

/// A new Hash of `pairs` (key, value, key, value), made and filled in one
/// call: `rb_hash_new_capa` and `rb_hash_bulk_insert` with nothing between,
/// so no Ruby code can have the Hash - to freeze it or walk it, which the
/// bulk insert does not check - before it is whole. A key that is not one
/// Ruby hashes in C is refused, and nothing is made visible.
#[inline(always)]
pub fn rb_hash_new_of_pairs(
    inside: &Protected,
    capa: core::ffi::c_long,
    pairs: CPairs<'_>,
) -> Result<Hsh, Refused> {
    let hash = rb_hash_new_capa(inside, capa);
    // SAFETY: the Hash made just now, which nothing else holds, in the same
    // protected call: no Ruby code has run since.
    unsafe { rb_hash_bulk_insert(inside, pairs, hash) }?;
    Ok(hash)
}

/// `rb_ivar_set`, inside the protection: a hidden ivar of `obj` (an
/// [`OwnedIvar`]: no `@`, behind the extension's own prefix) set to `val`.
///
/// A frozen `obj` (the C's `FrozenError`, worded by calling its `inspect`)
/// is [`Refused::Frozen`], and a hidden one (a new ivar's shape is read from
/// its class, which it has none of) [`Refused::NoClass`]. When Ractors share
/// `obj` - a class, a module, an object marked shareable - `val` must be
/// marked shareable, or it is [`Refused::NotShareable`]: Ruby checks `@`
/// names alone, and would hand `val` to every Ractor that reads it.
/// ([`rb_ractor_shareable_p_continue`] walks a value not marked yet, and marks
/// it when it is.)
#[inline(always)]
pub fn rb_ivar_set(
    _: &Protected,
    obj: Value,
    name: OwnedIvar,
    val: Value,
) -> Result<Value, Refused> {
    classed(obj)?;
    unfrozen(obj)?;
    if shared(obj) && !marked_shareable_p(val) {
        return Err(Refused::NotShareable);
    }
    // SAFETY: a value with a class, unfrozen, an owned name (no `@`), and a
    // `val` that is shareable where `obj` is shared (above); the token is the
    // protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_ivar_set(
            obj.into_c(),
            name.id().into_c(),
            val.into_c(),
        ))
    })
}

/// `rb_check_typeddata`, inside the protection: the data pointer of `obj`,
/// a TypedData object of `data_type`; a value of another type raises
/// `TypeError`. [`Refused::NoClass`], and nothing read, for a hidden `obj`:
/// the C reads its class to word the `TypeError`.
#[inline(always)]
pub fn rb_check_typeddata(
    _: &Protected,
    obj: Value,
    data_type: &DataType,
) -> Result<*mut c_void, Refused> {
    classed(obj)?;
    // SAFETY: a `Value` is an object (never `Qundef`, which only the C
    // makes) with a class, and a type's own table; the token is the
    // protection and the GVL.
    Ok(unsafe { rb_sys::rb_check_typeddata(obj.into_c(), data_type.into_c()) })
}

/// `rb_obj_reveal`, inside the protection: a hidden `obj` (`rb_obj_hide`'s)
/// shown as an instance of `klass`. [`Refused::NotHidden`], and nothing
/// written, for an object that has its class already - showing it would
/// replace that class.
#[inline(always)]
pub fn rb_obj_reveal(_: &Protected, obj: Value, klass: Cls) -> Result<(), Refused> {
    hidden(obj)?;
    // SAFETY: a hidden object, so one with no class to overwrite and one
    // nothing else holds; a class; the token is the protection and the GVL.
    unsafe { rb_sys::rb_obj_reveal(obj.into_c(), klass.into_c()) };
    Ok(())
}
