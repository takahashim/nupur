//! Typed data and Ruby's allocator.

use super::*;
use nupur_sys::data_type::DataType;

/// `rb_check_typeddata`: raises `TypeError` for a value that is not of `ty`.
#[inline]
pub(crate) fn check_typeddata(
    v: nupur_sys::value::Value,
    ty: &DataType,
) -> Result<*mut c_void, Error> {
    call(v.ruby(), |inside| {
        nupur_sys::raising::rb_check_typeddata(inside, v, ty)
    })?
    .map_err(|why| refusal(crate::rb::Value::from_sys(v), why))
}

/// `rb_data_typed_object_zalloc`: raises `NoMemoryError`. For an embeddable
/// type small enough, the zeroed data is the object's own slot.
#[inline]
pub(crate) unsafe fn typed_object_zalloc(
    klass: nupur_sys::non_raising::Cls,
    size: usize,
    ty: &'static DataType,
) -> Result<nupur_sys::value::Value, Error> {
    let size = nupur_sys::size_t::try_from(size)
        .map_err(|_| crate::rb::error::internal_error("a wrapped object too large"))?;
    call_allocating(klass.as_value().ruby(), |inside| unsafe {
        nupur_sys::raising::rb_data_typed_object_zalloc(inside, klass, size, ty)
    })
}
