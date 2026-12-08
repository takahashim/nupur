//! Strings and their encodings.

use super::*;

/// `rb_utf8_str_new` of `bytes`: raises `NoMemoryError`. The String is tagged
/// UTF-8 without a check: `bytes` that were not would make a wrong String,
/// never a memory error.
#[inline]
pub(crate) fn utf8_str_new(_: &Ruby, bytes: &[u8]) -> Result<RString, Error> {
    let (p, n) = (
        bytes.as_ptr() as *const c_char,
        c_len(bytes.len(), "string too large")?,
    );
    let v = call_allocating(|inside| unsafe { nupur_sys::raising::rb_utf8_str_new(inside, p, n) })?;
    typed(v, RString::from_value, "a C call made no String")
}

/// [`utf8_str_new`] of each of `texts` into `out`, in one protected call:
/// the String of `texts[i]` in `out[i]`. Every length is checked before the
/// call, so the call makes Strings and nothing else; a `NoMemoryError`
/// midway leaves the Strings made so far in `out`, for the GC. `out` is
/// the caller's, where the GC sees what it holds (a value on the heap is
/// `ruby_value_on_heap`'s), and as long as `texts`; another length is an
/// internal error.
#[inline]
pub(crate) fn utf8_strs_new(_: &Ruby, texts: &[&[u8]], out: &mut [Value]) -> Result<(), Error> {
    if texts.len() != out.len() {
        return Err(crate::rb::error::internal_error(
            "as many Strings as texts are made",
        ));
    }
    for t in texts {
        /* A length past a `long` would be cut to one by `capacity`. */
        if usize::try_from(nupur_sys::int::capacity(t.len())).ok() != Some(t.len()) {
            return Err(crate::rb::error::arg_error("string too large"));
        }
    }
    let (ts, n) = (texts.as_ptr(), texts.len());
    let dst = out.as_mut_ptr().cast::<nupur_sys::value::Value>();
    call_allocating(|inside| {
        for i in 0..n {
            // SAFETY: `i < n`, the length of both `texts` and `out`, which
            // the caller lends for the call.
            let t = unsafe { *ts.add(i) };
            /* Checked above: each length fits a `long`, so it is exact. */
            let len = nupur_sys::int::capacity(t.len());
            // SAFETY: `t` is a live slice of `len` bytes; the slot is `out`'s.
            unsafe {
                let v = nupur_sys::raising::rb_utf8_str_new(inside, t.as_ptr().cast(), len);
                dst.add(i).write(v);
            }
        }
    })
}

/// `rb_str_new` of `bytes`: an ASCII-8BIT String, which carries any bytes.
/// Raises `NoMemoryError`.
#[inline]
pub(crate) fn binary_str_new(_: &Ruby, bytes: &[u8]) -> Result<RString, Error> {
    let (p, n) = (
        bytes.as_ptr() as *const c_char,
        c_len(bytes.len(), "string too large")?,
    );
    let v = call_allocating(|inside| unsafe { nupur_sys::raising::rb_str_new(inside, p, n) })?;
    typed(v, RString::from_value, "a C call made no String")
}

/// A UTF-8 String of `len` bytes whose content is NOT written:
/// `rb_utf8_str_new(NULL, len)`, which raises `NoMemoryError`. What
/// `string::utf8_str_filled` writes in place.
///
/// # Safety
/// Before Ruby code can see the String, every one of its `len` bytes is
/// written or its length set to 0: its buffer holds whatever the allocation
/// held.
#[inline]
pub(crate) unsafe fn utf8_str_unwritten(_: &Ruby, len: usize) -> Result<RString, Error> {
    let n = c_len(len, "string too large")?;
    let v = call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_utf8_str_new(inside, core::ptr::null(), n)
    })?;
    typed(v, RString::from_value, "a C call made no String")
}

/// `rb_enc_interned_str` of `bytes` in `enc`: raises `NoMemoryError`.
#[inline]
pub(crate) fn enc_interned_str(bytes: &[u8], enc: Encoding) -> Result<RString, Error> {
    let (p, n, e) = (
        bytes.as_ptr() as *const c_char,
        c_len(bytes.len(), "string too large")?,
        enc.as_raw(),
    );
    let v = call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_enc_interned_str(inside, p, n, e)
    })?;
    typed(v, RString::from_value, "a C call made no String")
}

/// `rb_str_dup`: raises `NoMemoryError`.
#[inline]
pub(crate) fn str_dup(s: RString) -> Result<RString, Error> {
    let v = s.as_sys();
    let d = call_allocating(|inside| unsafe { nupur_sys::raising::rb_str_dup(inside, v) })?;
    typed(d, RString::from_value, "a C call made no String")
}

/// `rb_enc_str_coderange`: Ruby's scan of `s` for its coderange, cached in
/// the String's flags, so the next read of them answers without a scan.
/// Protected, as the survey finds a path to a raise.
#[inline]
pub(crate) fn enc_str_coderange(s: RString) -> Result<(), Error> {
    let v = s.as_sys();
    call(|inside| unsafe { nupur_sys::raising::rb_enc_str_coderange(inside, v) }).map(|_| ())
}

/// `rb_str_locktmp`: Ruby refuses every change to `s` until it is
/// unlocked, raising a `RuntimeError` for one already locked.
#[inline]
pub(crate) fn str_locktmp(s: RString) -> Result<(), Error> {
    let v = s.as_sys();
    call(|inside| unsafe { nupur_sys::raising::rb_str_locktmp(inside, v) }).map(|_| ())
}

/// `rb_enc_associate`: `s` itself, tagged `enc`. A frozen String is
/// [`check_frozen`]'s `FrozenError`, before the call; nothing checks that its bytes are valid in `enc` (Ruby's
/// check of that is commented out), so a String may come back broken in
/// it.
#[inline]
pub(crate) fn enc_associate(s: RString, enc: Encoding) -> Result<RString, Error> {
    check_frozen(s.as_value())?;
    let (v, e) = (s.as_sys(), enc.as_raw());
    let r = call(|inside| unsafe { nupur_sys::raising::rb_enc_associate(inside, v, e) })?;
    typed(r, RString::from_value, "a C call made no String")
}

/// `rb_str_encode` to `enc` with `flags`: raises `Encoding::ConverterNotFoundError`
/// when Ruby has no converter, and - without replacement flags -
/// `Encoding::InvalidByteSequenceError` / `UndefinedConversionError`; the new
/// String's allocation raises `NoMemoryError`.
#[inline]
pub(crate) fn str_encode(s: RString, enc: Encoding, flags: c_int) -> Result<RString, Error> {
    let (v, e) = (s.as_sys(), enc.as_raw());
    /* The Encoding object first, in a protection of its own: one C call
     * that can raise to each. */
    let to = call(|inside| unsafe { nupur_sys::raising::rb_enc_from_encoding(inside, e) })?;
    let r = call_allocating(|inside| unsafe {
        nupur_sys::raising::rb_str_encode(inside, v, to, flags, inside.ruby().qnil())
    })?;
    typed(r, RString::from_value, "a C call made no String")
}

/// `rb_to_encoding` of an `Encoding` or a String: raises `ArgumentError` for
/// an unknown name. Any other value is a `TypeError` here, before the call,
/// which would convert it with its `to_str`.
#[inline]
pub(crate) fn to_encoding(ruby: &Ruby, v: Value) -> Result<Encoding, Error> {
    use crate::rb::ReprValue;
    if !v.is_kind_of(ruby.class_encoding()) && RString::from_value(v).is_none() {
        return Err(crate::rb::error::type_error(
            "an Encoding or a String was expected",
        ));
    }
    let r = v.as_sys();
    let e = call(|inside| unsafe { nupur_sys::raising::rb_to_encoding(inside, r) })?;
    // SAFETY: Ruby's encodings live for the process.
    Ok(unsafe { Encoding::from_raw(e) })
}

/// `rb_enc_find_index` + `rb_enc_from_index`: may autoload the encoding,
/// which can raise (`LoadError`) and is a GC point; `None` for a name Ruby
/// does not know. Not `rb_enc_find`, which answers ASCII-8BIT for one.
#[inline]
pub(crate) fn enc_find(_: &Ruby, name: &core::ffi::CStr) -> Result<Option<Encoding>, Error> {
    let p = name.as_ptr();
    let e = call(|inside| unsafe {
        let index = nupur_sys::raising::rb_enc_find_index(inside, p);
        if index < 0 {
            core::ptr::null_mut()
        } else {
            nupur_sys::non_raising::rb_enc_from_index(inside.ruby(), index)
        }
    })?;
    // SAFETY: a non-null answer is one of Ruby's encodings, which live for
    // the process.
    Ok((!e.is_null()).then(|| unsafe { Encoding::from_raw(e) }))
}
