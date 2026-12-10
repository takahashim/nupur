//! The calls that run the caller's Ruby by design: a method call, a yield,
//! `respond_to?`, a conversion, an exception made or raised, an encoding
//! loaded by name (a `require`), the interrupts and handlers due on the thread,
//! a class, module, method or constant defined (the `inherited`,
//! `method_added` and `const_added` hooks already defined run). A wrapper here
//! may check a state first too (a frozen namespace). A wrapper here
//! only passes the call on; `rake dylint`'s `runs_callers_ruby` names every
//! call of one, by this module, and each sanctioned call is an `allow` at the
//! site that makes it.

#![cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "the wrappers pass each call on; its caller is checked"
    )
)]

use super::*;

safe_raising! {
    fn rb_define_module(name: AsciiName) -> Mdl;
    fn rb_thread_check_ints();
    fn rb_exc_new_str(etype: Exc, str_: Str) -> Value;
    fn rb_const_get(space: Nsp, name: Id) -> Value;
    fn rb_ractor_make_shareable(obj: Value) -> Value;
    fn rb_yield(val: Value) -> Value;
}

/// `rb_exc_raise`, inside the protection: raise `exc`. Raises, by design.
///
/// The C calls `exc`'s `exception` and `backtrace` and runs `TracePoint`'s
/// `:raise` hooks: the caller's Ruby.
///
/// # Safety
///
/// `exc` is an exception object, not hidden (it is sent methods).
#[inline(always)]
pub unsafe fn rb_exc_raise(_: &Protected, exc: Value) -> ! {
    // SAFETY: the contract; the token is the protection.
    unsafe { rb_sys::rb_exc_raise(exc.as_raw()) }
}

/// `rb_respond_to`, inside the protection: whether `obj` responds to `mid`
/// (`respond_to?`, which a class may redefine: the caller's Ruby). A hidden
/// object, which has no class to ask, answers `false`.
#[inline(always)]
pub fn rb_respond_to(_: &Protected, obj: Value, mid: Id) -> bool {
    if crate::non_raising::hidden_p(obj) {
        return false;
    }
    // SAFETY: a value with a class, and a name; the token is the protection
    // and the GVL.
    unsafe { rb_sys::rb_respond_to(obj.into_c(), mid.into_c()) != 0 }
}

/// `rb_class_new_instance_kw` of two arguments, the second the keywords:
/// `klass.new(positional, **keywords)`, inside the protection. Runs the
/// class's `initialize`.
#[inline(always)]
pub fn rb_class_new_instance_kw(
    _: &Protected,
    klass: Cls,
    positional: Value,
    keywords: Hsh,
) -> Value {
    let argv = [positional.as_raw(), keywords.as_value().as_raw()];
    // SAFETY: a Class and two values, by their types; the last of the two
    // is a Hash, as `kw_splat` (`RB_PASS_KEYWORDS`) asks; `argv` is valid for
    // the call; the token is the protection and the GVL.
    unsafe {
        Value::from_raw(rb_sys::rb_class_new_instance_kw(
            2,
            argv.as_ptr(),
            klass.into_c(),
            1,
        ))
    }
}

/// `rb_funcallv`, inside the protection.
#[inline(always)]
pub fn rb_funcallv(_: &Protected, recv: Value, mid: Id, args: CArgs<'_>) -> Value {
    // SAFETY: a value, a name, and `args` valid for its count, by their
    // types; the token is the protection and the GVL.
    unsafe {
        Value::from_raw(rb_sys::rb_funcallv(
            recv.into_c(),
            mid.into_c(),
            args.len(),
            args.ptr().cast(),
        ))
    }
}

/// `rb_funcallv_public`, inside the protection.
#[inline(always)]
pub fn rb_funcallv_public(_: &Protected, recv: Value, mid: Id, args: CArgs<'_>) -> Value {
    // SAFETY: as `rb_funcallv`.
    unsafe {
        Value::from_raw(rb_sys::rb_funcallv_public(
            recv.into_c(),
            mid.into_c(),
            args.len(),
            args.ptr().cast(),
        ))
    }
}

/// `rb_yield_values2`, inside the protection.
#[inline(always)]
pub fn rb_yield_values2(_: &Protected, vals: CArgs<'_>) -> Value {
    // SAFETY: `vals` valid for its count, by its type; the token is the
    // protection and the GVL.
    unsafe { Value::from_raw(rb_sys::rb_yield_values2(vals.len(), vals.ptr().cast())) }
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

/// `rb_to_encoding`, inside the protection: the encoding `obj` (an
/// `Encoding`, or a name) names. `None` for a hidden object,
/// which the C would send a method to. A name Ruby does not know raises.
#[inline(always)]
pub fn rb_to_encoding(_: &Protected, obj: Value) -> Option<Enc> {
    if crate::non_raising::hidden_p(obj) {
        return None;
    }
    // SAFETY: a value Ruby can call, as checked; the token is the protection
    // and the GVL.
    Enc::from_c(unsafe { rb_sys::rb_to_encoding(obj.into_c()) })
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
