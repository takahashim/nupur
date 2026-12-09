//! Symbols and ids.

use super::*;

/// `rb_intern3` of a UTF-8 name: raises `NoMemoryError` when the symbol table
/// cannot grow (interning valid UTF-8 raises nothing else).
#[inline]
pub(crate) fn intern(_: &Ruby, name: &str) -> Result<Id, Error> {
    let (p, n) = c_bytes(name.as_bytes(), "a name too long for the C API")?;
    call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_intern3(
            inside,
            p,
            n,
            nupur_sys::non_raising::rb_utf8_encoding(inside.ruby()),
        )
    })
    .map(Id::from_raw)
}

/// A NUL-terminated name, interned as UTF-8 by [`intern`]: `ArgumentError`
/// for one that is not UTF-8. Not `rb_intern`, which interns its name as
/// US-ASCII, so a name past ASCII would be one no Ruby source spells.
#[inline]
pub(crate) fn intern_cstr(ruby: &Ruby, name: &core::ffi::CStr) -> Result<Id, Error> {
    let name = name
        .to_str()
        .map_err(|_| crate::rb::error::arg_error("a name that is not UTF-8"))?;
    intern(ruby, name)
}

/// The Symbol of the UTF-8 `name`: [`intern`] and `rb_id2sym`, which raises
/// `NoMemoryError` when a dynamic Symbol is made.
#[inline]
pub(crate) fn sym(ruby: &Ruby, name: &str) -> Result<Symbol, Error> {
    id_sym(ruby, intern(ruby, name)?)
}

/// `rb_id2sym`: the Symbol of `id`, which raises `NoMemoryError` when a
/// dynamic Symbol is made.
#[inline]
pub(crate) fn id_sym(_: &Ruby, id: Id) -> Result<Symbol, Error> {
    let id = id.as_raw();
    let v = call_allocating(|inside| unsafe { nupur_sys::raising::rb_id2sym(inside, id) })?;
    typed::<Symbol>(v)
}

/// `rb_sym2str`: raises `NoMemoryError` when a static Symbol's name String is
/// made for the first time. Runs no Ruby code.
#[inline]
pub(crate) fn sym2str(sym: Symbol) -> Result<RString, Error> {
    let v = sym.as_sys();
    let s = call_allocating(|inside| unsafe { nupur_sys::raising::rb_sym2str(inside, v) })?;
    typed::<RString>(s)
}
