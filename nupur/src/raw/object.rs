//! What any object is told or asked: its freezing, its hidden instance
//! variables, its being shown again after `rb_obj_hide`, its keeping as a
//! GC root, whether Ractors may share it, and its class's name.

use super::*;

/// `rb_obj_freeze`: raises `NoMemoryError` - freezing moves an object with
/// instance variables to a frozen shape, which may allocate.
pub(crate) fn obj_freeze(v: Value) -> Result<(), Error> {
    let gvl_of = v.as_sys();
    let gvl = gvl_of.ruby();
    let v = v.as_sys();
    call_allocating(gvl, |inside| nupur_sys::raising::rb_obj_freeze(inside, v)).map(|_| ())
}

/// `rb_ivar_set` for a hidden ivar (a name without `@`, so Ruby code cannot
/// see it): raises `NoMemoryError`; a frozen object (an immediate is one)
/// is `FrozenError`, refused by the wrapper.
///
/// # Safety
/// When Ractors share `obj` - a class, a module, an object marked shareable -
/// `v` is shareable, which Ruby does not check for a name without `@`
/// (`rb::object::ivar_set` and `wrap_hidden` do); `id` is an
/// [`OwnedId`](crate::rb::OwnedId), a name of the extension's own.
#[inline]
pub(crate) unsafe fn ivar_set(obj: Value, id: crate::rb::OwnedId, v: Value) -> Result<(), Error> {
    let gvl_of = obj.as_sys();
    let gvl = gvl_of.ruby();
    let (o, v, id) = (obj.as_sys(), v.as_sys(), id.as_raw());
    // SAFETY: the caller's; the wrapper refuses a frozen or hidden `obj`.
    call_allocating(gvl, |inside| unsafe {
        nupur_sys::raising::rb_ivar_set(inside, o, id, v)
    })?
    .map(|_| ())
    .map_err(|why| refusal(obj, why))
}

/// `rb_obj_reveal`: show `obj`, hidden by `rb_obj_hide`, as an instance of
/// `klass`. Raises `NoMemoryError`: the class is written with a write
/// barrier, which may grow the remembered set (found by the C API raise
/// survey, takahashim.github.io/ruby-c-apis - Ruby's header says nothing of
/// it). On `Err` the object stays hidden.
///
/// # Safety
/// `obj` is an object hidden by `rb_obj_hide` (`rb::object::obj_hide`) and
/// not revealed since: a visible object would have its class overwritten.
/// `klass` is a Class by its type.
pub(crate) unsafe fn obj_reveal(obj: Value, klass: RClass) -> Result<(), Error> {
    let gvl_of = obj.as_sys();
    let gvl = gvl_of.ruby();
    let (o, k) = (obj.as_sys(), klass.proof());
    // SAFETY: `obj` is hidden, the caller's contract.
    call_allocating(gvl, |inside| unsafe {
        nupur_sys::raising::rb_obj_reveal(inside, o, k)
    })
    .map(|_| ())
}

/// `rb_gc_register_mark_object`: raises `NoMemoryError` when the root table
/// cannot grow.
pub(crate) fn gc_register_mark_object(v: Value) -> Result<(), Error> {
    let gvl_of = v.as_sys();
    let gvl = gvl_of.ruby();
    let v = v.as_sys();
    call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_gc_register_mark_object(inside, v)
    })
}

/// `rb_ractor_make_shareable` of `v`, frozen already, every value it
/// reaches marked shareable already: so the call only marks `v` itself, and
/// calls no `#freeze` - which on anything not frozen would be the caller's
/// Ruby. The one caller, a shareable wrapped type's birth
/// (`typed::TypedType::share`), holds both. Raises `NoMemoryError`.
///
/// # Safety
/// `v` is frozen, and every value it reaches is marked shareable already:
/// otherwise `rb_ractor_make_shareable` freezes what it reaches, calling
/// `#freeze` - the caller's Ruby - and may mark an object shareable that
/// another Ractor can then mutate.
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "v is frozen and all it reaches is marked shareable: no #freeze is called"
    )
)]
pub(crate) unsafe fn mark_shareable(v: Value) -> Result<(), Error> {
    let gvl_of = v.as_sys();
    let gvl = gvl_of.ruby();
    let v = v.as_sys();
    call_yielding_allocating(&mut turn(gvl), |inside| {
        nupur_sys::raising::rb_ractor_make_shareable(inside, v)
    })
    .map(|_| ())
}

/// Whether `v`, an object not marked shareable, is shareable between
/// Ractors all the same: the walk `rb_ractor_shareable_p` falls back on,
/// which marks it and all it reaches when it is, and runs no Ruby (no
/// `#freeze`; an unfrozen object stops it). Its table is a Hash:
/// `NoMemoryError`.
#[inline]
pub(crate) fn shareable_walk(v: Value) -> Result<bool, Error> {
    let gvl_of = v.as_sys();
    let gvl = gvl_of.ruby();
    let v = v.as_sys();
    call_allocating(gvl, |inside| unsafe {
        nupur_sys::raising::rb_ractor_shareable_p_continue(inside, v)
    })
}

/// The longest class name [`with_classname`] hands on; a longer one is cut.
const CLASSNAME_MAX: usize = 128;

/// `rb_obj_classname`: the name of `v`'s class, handed to `f` as bytes. Raises
/// `NoMemoryError`: an anonymous class's name (`#<Class:0x...>`) is a String
/// made on each call, referenced by nothing once the call returns - so `f`
/// is handed a copy, up to [`CLASSNAME_MAX`] bytes, and may do anything.
pub(crate) fn with_classname<R>(v: Value, f: impl FnOnce(&[u8]) -> R) -> Result<R, Error> {
    let gvl_of = v.as_sys();
    let gvl = gvl_of.ruby();
    let v = v.as_sys();
    let p = call_allocating(gvl, |inside| unsafe {
        nupur_sys::raising::rb_obj_classname(inside, v)
    })?;
    if p.is_null() {
        return Ok(f(b"Object"));
    }
    /* Copied out at once, before `f` runs: the name may be a temporary
     * String nothing references, which a collection `f` set off could free.
     * A name past the buffer is cut - it is written into a message. */
    let mut buf = [0u8; CLASSNAME_MAX];
    // SAFETY: a NUL-terminated C string owned by the class or by that
    // temporary String, read and copied here with nothing run between.
    let name = unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes();
    /* At a character boundary, so a cut name ends in a whole character. */
    let n = crate::msg::floor_char_boundary(name, CLASSNAME_MAX);
    if let (Some(d), Some(s)) = (buf.get_mut(..n), name.get(..n)) {
        d.copy_from_slice(s);
    }
    Ok(f(buf.get(..n).unwrap_or_default()))
}
