//! What an object is asked or told outside a method call: its hidden
//! instance variables, its hiding from `ObjectSpace`, and its freezing -
//! each a C read or a protected call that runs no Ruby code.

#![allow(unsafe_code)]

use super::error::Error;
use super::value::{AsSys, HiddenId, ReprValue, Value};

/// `rb_attr_get`: a hidden ivar's value, or nil. Runs no Ruby code (an
/// attribute read, not a method call), and raises nothing in any Ractor (a
/// [`HiddenId`] is a name the Ractor checks do not apply to).
///
/// Ruby keeps objects of its own under names of this kind - a Struct
/// class's `__members__` is an Array with no class (`rb_obj_hide`'s) - and
/// a hidden object handed on crashes whoever reads its class. One is
/// answered as nil, as an ivar never set is.
#[inline]
pub fn ivar_get(obj: Value, id: HiddenId) -> Value {
    // SAFETY: a live object, and a `HiddenId` is never an `@` name.
    Value::from_sys(unsafe { nupur_sys::non_raising::attr_get_hidden(obj.as_sys(), id.as_raw()) })
}

/// Set the hidden ivar `id` (a name without `@`, so Ruby code cannot see it)
/// of `obj` to `v`: `FrozenError` for a frozen object, and `NoMemoryError`.
#[inline]
pub fn ivar_set(obj: Value, id: HiddenId, v: impl ReprValue) -> Result<(), Error> {
    crate::raw::ivar_set(obj, id, v.as_value())
}

/// `rb_obj_hide`: take `v`'s class away, so `ObjectSpace` does not list it.
///
/// # Safety
/// `v` is an object no Ruby code holds and none will be handed while it is
/// hidden: a hidden object has no class, and Ruby code given one crashes.
#[inline]
pub(crate) unsafe fn obj_hide(v: Value) {
    // SAFETY: a live object; hiding writes only its class field.
    unsafe { nupur_sys::non_raising::rb_obj_hide(v.as_sys()) };
}

/// Freeze `v` (`rb_obj_freeze`); a failed allocation of its frozen shape is
/// `Err` (`NoMemoryError`).
pub fn freeze(v: impl ReprValue) -> Result<(), Error> {
    crate::raw::obj_freeze(v.as_value())
}
