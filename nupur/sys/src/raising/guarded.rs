//! The calls with a precondition of state, which no type shows: the object is
//! not frozen, a key is one Ruby hashes in C, an object has a class. Each
//! wrapper checks it itself, inside the protection, and answers
//! [`Refused`](crate::state::Refused) where the C would run the caller's
//! Ruby (a `FrozenError` worded by `inspect`, a key's `#hash`) or crash.
//!
//! The definitions here also run the hooks a class or module has
//! (`inherited`, `method_added`, `const_added`): the caller's Ruby, which the
//! lints do not yet name.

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

/// `rb_define_method`, inside the protection: [`Refused::Frozen`] for a
/// frozen class or module (the C would word its `FrozenError` with the
/// class's `to_s`, the caller's Ruby). Every definition below refuses so.
#[inline(always)]
pub fn rb_define_method(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: a class or module, unfrozen, an ASCII name, and a function of
    // the arity it is given with, by their types; the token is the
    // protection and the GVL.
    unsafe { rb_sys::rb_define_method(klass.into_c(), name.ptr(), Some(func.ptr()), func.arity()) };
    Ok(())
}

/// `rb_define_private_method`, inside the protection.
#[inline(always)]
pub fn rb_define_private_method(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: as `rb_define_method`.
    unsafe {
        rb_sys::rb_define_private_method(klass.into_c(), name.ptr(), Some(func.ptr()), func.arity())
    };
    Ok(())
}

/// `rb_define_module_function`, inside the protection.
#[inline(always)]
pub fn rb_define_module_function(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: as `rb_define_method`.
    unsafe {
        rb_sys::rb_define_module_function(
            klass.into_c(),
            name.ptr(),
            Some(func.ptr()),
            func.arity(),
        )
    };
    Ok(())
}

/// `rb_define_singleton_method`, inside the protection: [`Refused::NoClass`],
/// and nothing defined, for a hidden object, which has no class to hang a
/// singleton class on, and [`Refused::Frozen`] for a frozen heap object (an
/// immediate is the C's own `TypeError`).
#[inline(always)]
pub fn rb_define_singleton_method(
    _: &Protected,
    obj: Value,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    classed(obj)?;
    if !crate::non_raising::special_const_p(obj) {
        unfrozen(obj)?;
    }
    // SAFETY: as `rb_define_method`; an object with no singleton class (an
    // immediate) is the C's `TypeError`, raised inside the protection.
    unsafe {
        rb_sys::rb_define_singleton_method(obj.into_c(), name.ptr(), Some(func.ptr()), func.arity())
    };
    Ok(())
}

/// `rb_const_set`, inside the protection: refused for a frozen namespace,
/// whose `FrozenError` the C would word with its `to_s`.
#[inline(always)]
pub fn rb_const_set(_: &Protected, space: Nsp, name: Id, val: Value) -> Result<(), Refused> {
    unfrozen(space.as_value())?;
    // SAFETY: a class or module, unfrozen, a name and a value, by their
    // types; the token is the protection and the GVL.
    unsafe { rb_sys::rb_const_set(space.into_c(), name.into_c(), val.into_c()) };
    Ok(())
}

/// `rb_define_class_under`, inside the protection: refused for a frozen
/// `outer`. `super_` is asked for its own superclass first, which raises
/// `TypeError` for a class that was never initialised (`Class.allocate`): the
/// C would take it as a superclass and define a class whose ancestry is
/// broken.
#[inline(always)]
pub fn rb_define_class_under(
    _: &Protected,
    outer: Nsp,
    name: AsciiName<'_>,
    super_: Cls,
) -> Result<Cls, Refused> {
    unfrozen(outer.as_value())?;
    // SAFETY: classes and an ASCII name, by their types; the token is the
    // protection and the GVL. The superclass read raises only in the
    // protection, for a class never initialised.
    unsafe {
        rb_sys::rb_class_superclass(super_.into_c());
        Ok(FromC::from_c(rb_sys::rb_define_class_under(
            outer.into_c(),
            name.ptr(),
            super_.into_c(),
        )))
    }
}

/// `rb_define_module_under`, inside the protection: refused for a frozen
/// `outer`.
#[inline(always)]
pub fn rb_define_module_under(
    _: &Protected,
    outer: Nsp,
    name: AsciiName<'_>,
) -> Result<Mdl, Refused> {
    unfrozen(outer.as_value())?;
    // SAFETY: a class or module and an ASCII name, by their types; the token
    // is the protection and the GVL.
    Ok(unsafe { FromC::from_c(rb_sys::rb_define_module_under(outer.into_c(), name.ptr())) })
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
