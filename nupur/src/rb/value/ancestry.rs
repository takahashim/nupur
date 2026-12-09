//! Whether a value is an instance of a class, and a class a descendant of
//! another: Ruby's ancestry, read without running Ruby code. Both C
//! functions raise `TypeError` for an argument that is not a class or
//! module, so each is asked only after that is checked, and answers
//! `false` instead.

#![allow(unsafe_code)]

use super::{AsSys, RClass, RModule, Value};

/// Whether `v` is a class or a module - what `rb_obj_is_kind_of` and
/// `rb_class_inherited_p` require, and raise `TypeError` without.
#[inline]
fn is_module(v: Value) -> bool {
    RClass::from_value(v).is_some() || RModule::from_value(v).is_some()
}

/// `rb_obj_is_kind_of`: an instance of `class` or of one deriving from it?
/// `false` when `class` is not a class or module, rather than the
/// `TypeError` the C function raises. Runs no Ruby code.
#[inline]
pub(crate) fn obj_is_kind_of(v: Value, class: Value) -> bool {
    if !is_module(class) {
        return false;
    }
    // SAFETY: both live; `class` is a class or module, checked above.
    unsafe { nupur_sys::non_raising::obj_is_kind_of_module(v.as_sys(), class.as_sys()) }
}

/// `rb_class_inherited_p`: is `sub` `sup` or a descendant of it? `false`
/// when either is not a class or module. Runs no Ruby code.
#[inline]
pub(crate) fn class_inherits(sub: Value, sup: Value) -> bool {
    if !is_module(sub) || !is_module(sup) {
        return false;
    }
    // SAFETY: both live classes or modules, checked above.
    unsafe { nupur_sys::non_raising::class_inherited_p_of_modules(sub.as_sys(), sup.as_sys()) }
}
