//! Class, module and method definitions, and the constants they hang from, at `Init_`.

use super::*;

/// A name `rb_define_*` takes: those intern it with `rb_intern`, as
/// US-ASCII, so a name past ASCII would define a method or constant no Ruby
/// source can name. Refused here, with the reason.
fn ascii_name(name: &core::ffi::CStr) -> Result<*const c_char, Error> {
    if !name.to_bytes().is_ascii() {
        return Err(crate::rb::error::arg_error(
            "a name to define is ASCII: Ruby's C interns it as US-ASCII",
        ));
    }
    Ok(name.as_ptr())
}

/// `rb_define_class_under`, its superclass `sup`: raises `TypeError` when
/// `name` is bound to something else, or to a class with another
/// superclass, and `NoMemoryError`. A name past ASCII and a frozen `outer`
/// are refused before the call.
pub(crate) fn define_class_under(
    outer: impl crate::rb::class::Module,
    name: &core::ffi::CStr,
    sup: RClass,
) -> Result<RClass, Error> {
    check_frozen(outer.as_value())?;
    let (outer, name, sup) = (outer.as_sys(), ascii_name(name)?, sup.as_sys());
    let v = call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_define_class_under(inside, outer, name, sup)
    })?;
    typed::<RClass>(v)
}

/// `rb_define_module_under`: raises `TypeError` when `name` is bound to
/// something that is not a module, and `NoMemoryError`; refuses as
/// [`define_class_under`].
pub(crate) fn define_module_under(
    outer: impl crate::rb::class::Module,
    name: &core::ffi::CStr,
) -> Result<RModule, Error> {
    check_frozen(outer.as_value())?;
    let (outer, name) = (outer.as_sys(), ascii_name(name)?);
    let v = call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_define_module_under(inside, outer, name)
    })?;
    typed::<RModule>(v)
}

/// `rb_define_module`: a top-level module; raises as `define_module_under`.
pub(crate) fn define_module(_: &Ruby, name: &core::ffi::CStr) -> Result<RModule, Error> {
    let name = ascii_name(name)?;
    let v =
        call_allocating(|inside| unsafe { nupur_sys::raising::rb_define_module(inside, name) })?;
    typed::<RModule>(v)
}

/// `rb_module_new`: an anonymous module. Raises `NoMemoryError`.
pub(crate) fn module_new(_: &Ruby) -> Result<RModule, Error> {
    let v = call_allocating(|inside| unsafe { nupur_sys::raising::rb_module_new(inside) })?;
    typed::<RModule>(v)
}

/// `rb_include_module`: raises `ArgumentError` for a cyclic include, and
/// `NoMemoryError`; a frozen class is refused before the call.
pub(crate) fn include_module(
    klass: impl crate::rb::class::Module,
    module: RModule,
) -> Result<(), Error> {
    check_frozen(klass.as_value())?;
    let (klass, module) = (klass.as_sys(), module.as_sys());
    call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_include_module(inside, klass, module)
    })
}

/// `rb_undef_alloc_func`: raises `TypeError` for a singleton class, which
/// may not have an allocator of its own taken.
pub(crate) fn undef_alloc_func(klass: RClass) -> Result<(), Error> {
    let k = klass.as_sys();
    call(|inside| unsafe { nupur_sys::raising::rb_undef_alloc_func(inside, k) })
}

/// `rb_define_method` / `_private_method` / `_module_function`: raise
/// `NoMemoryError`; a frozen target and a name past ASCII are refused before
/// the call. The target is a class or module by its type, as the C reads its
/// method table unchecked.
pub(crate) fn define_method(
    target: impl crate::rb::class::Module,
    name: &core::ffi::CStr,
    func: crate::rb::method::Func,
    visibility: crate::rb::class::Visibility,
) -> Result<(), Error> {
    use crate::rb::class::Visibility;
    check_frozen(target.as_value())?;
    let (target, name, ptr, arity) = (
        target.as_sys(),
        ascii_name(name)?,
        Some(func.ptr),
        func.arity,
    );
    match visibility {
        Visibility::Public => call_allocating(|inside| unsafe {
            nupur_sys::raising::rb_define_method(inside, target, name, ptr, arity)
        }),
        Visibility::Private => call_allocating(|inside| unsafe {
            nupur_sys::raising::rb_define_private_method(inside, target, name, ptr, arity)
        }),
        Visibility::ModuleFunction => call_allocating(|inside| unsafe {
            nupur_sys::raising::rb_define_module_function(inside, target, name, ptr, arity)
        }),
    }
}

/// `rb_define_singleton_method` on any object: raises `TypeError` for one
/// that can have no singleton class (an immediate), and `NoMemoryError`; a
/// frozen object and a name past ASCII are refused before the call.
pub(crate) fn define_singleton_method(
    obj: Value,
    name: &core::ffi::CStr,
    func: crate::rb::method::Func,
) -> Result<(), Error> {
    /* An immediate is the C's `TypeError`, not a frozen object's. */
    if !obj.is_immediate() {
        check_frozen(obj)?;
    }
    let (obj, name, ptr, arity) = (obj.as_sys(), ascii_name(name)?, Some(func.ptr), func.arity);
    call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_define_singleton_method(inside, obj, name, ptr, arity)
    })
}

/// `rb_const_set`: raises `NoMemoryError`. A frozen namespace is refused
/// before the call, whose `FrozenError` would be worded with its `#to_s`.
pub(crate) fn const_set(
    ruby: &Ruby,
    outer: impl crate::rb::class::Module,
    name: &core::ffi::CStr,
    v: Value,
) -> Result<(), Error> {
    check_frozen(outer.as_value())?;
    let id = intern_cstr(ruby, name)?.as_raw();
    let (outer, v) = (outer.as_sys(), v.as_sys());
    call_allocating(|inside| unsafe { nupur_sys::raising::rb_const_set(inside, outer, id, v) })
}

/// The constant `name` of `outer` (`rb_const_get`): raises `NameError` for
/// none, and runs Ruby code - an autoload's `require`, a `const_missing` -
/// so it is named among those that run the caller's Ruby.
pub(crate) fn const_get(
    ruby: &Ruby,
    outer: impl crate::rb::class::Module,
    name: &core::ffi::CStr,
) -> Result<Value, Error> {
    let id = intern_cstr(ruby, name)?.as_raw();
    let outer = outer.as_sys();
    let v = call(|inside| unsafe { nupur_sys::raising::rb_const_get(inside, outer, id) })?;
    Ok(Value::from_sys(v))
}

/// Whether `outer` itself holds a constant `id` (`rb_const_defined_at`),
/// an autoload counting as one; nothing is loaded. Raises nothing in
/// practice; protected as every C call that is not classified.
pub(crate) fn const_defined_at(
    outer: impl crate::rb::class::Module,
    id: crate::rb::Id,
) -> Result<bool, Error> {
    let (outer, id) = (outer.as_sys(), id.as_raw());
    let r = call(|inside| unsafe { nupur_sys::raising::rb_const_defined_at(inside, outer, id) })?;
    Ok(r != 0)
}

/// Whether `outer`'s constant `id` is an autoload not yet loaded
/// (`rb_autoload_p`, whose answer is the feature to require or `nil`);
/// nothing is loaded. Protected as every C call that is not classified.
pub(crate) fn autoload_pending(
    outer: impl crate::rb::class::Module,
    id: crate::rb::Id,
) -> Result<bool, Error> {
    let (outer, id) = (outer.as_sys(), id.as_raw());
    let v = call(|inside| unsafe { nupur_sys::raising::rb_autoload_p(inside, outer, id) })?;
    Ok(!crate::rb::ReprValue::is_nil(Value::from_sys(v)))
}
