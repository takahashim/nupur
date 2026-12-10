//! Strings and their encodings.

use super::*;

/// `rb_utf8_str_new` of `bytes`: raises `NoMemoryError`. The String is tagged
/// UTF-8 without a check: `bytes` that were not would make a wrong String,
/// never a memory error.
#[inline]
pub(crate) fn utf8_str_new(ruby: &Ruby, bytes: &[u8]) -> Result<RString, Error> {
    let gvl = ruby.sys();
    let b = c_text(bytes, "string too large")?;
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_utf8_str_new(inside, b))?;
    Ok(RString::from_proof(v))
}

/// [`utf8_str_new`] of each of `texts` into `out`, in one protected call:
/// the String of `texts[i]` in `out[i]`. Every length is checked before the
/// call, so the call makes Strings and nothing else; a `NoMemoryError`
/// midway leaves the Strings made so far in `out`, for the GC. `out` is
/// the caller's, where the GC sees what it holds (a value on the heap is
/// `ruby_value_on_heap`'s), and as long as `texts`; another length is an
/// internal error.
#[inline]
pub(crate) fn utf8_strs_new(ruby: &Ruby, texts: &[&[u8]], out: &mut [Value]) -> Result<(), Error> {
    let gvl = ruby.sys();
    if texts.len() != out.len() {
        return Err(crate::rb::error::internal_error(
            "as many Strings as texts are made",
        ));
    }
    for t in texts {
        if !fits_long(t.len()) {
            return Err(crate::rb::error::arg_error("string too large"));
        }
    }
    let (ts, n) = (texts.as_ptr(), texts.len());
    let dst = out.as_mut_ptr().cast::<nupur_sys::value::Value>();
    let all = call_allocating(gvl, |inside| {
        for i in 0..n {
            // SAFETY: `i < n`, the length of both `texts` and `out`, which
            // the caller lends for the call.
            let t = unsafe { *ts.add(i) };
            /* Checked above: each length fits a `long`; if one did not, no
             * String is made for it, and nothing stands in its slot. */
            let Some(b) = nupur_sys::c_args::CBytes::new(t) else {
                return false;
            };
            let v = nupur_sys::raising::rb_utf8_str_new(inside, b);
            // SAFETY: `i < n`, the length of `out`, which the caller lends
            // for the call; the slot is `out`'s.
            unsafe { dst.add(i).write(v.as_value()) };
        }
        true
    })?;
    if all {
        Ok(())
    } else {
        Err(crate::rb::error::internal_error(
            "a text's length passed the check and then did not fit",
        ))
    }
}

/// `rb_str_new` of `bytes`: an ASCII-8BIT String, which carries any bytes.
/// Raises `NoMemoryError`.
#[inline]
pub(crate) fn binary_str_new(ruby: &Ruby, bytes: &[u8]) -> Result<RString, Error> {
    let gvl = ruby.sys();
    let b = c_text(bytes, "string too large")?;
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_str_new(inside, b))?;
    Ok(RString::from_proof(v))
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
pub(crate) unsafe fn utf8_str_unwritten(ruby: &Ruby, len: usize) -> Result<RString, Error> {
    let gvl = ruby.sys();
    // SAFETY: the caller's contract: the String is written, or emptied,
    // before Ruby code can see it.
    let v = call_allocating(gvl, |inside| unsafe {
        nupur_sys::raising::rb_utf8_str_new_unwritten(inside, len)
    })?
    .ok_or_else(|| crate::rb::error::arg_error("string too large"))?;
    Ok(RString::from_proof(v))
}

/// `rb_enc_interned_str` of `bytes` in `enc`: raises `NoMemoryError`.
#[inline]
pub(crate) fn enc_interned_str(ruby: &Ruby, bytes: &[u8], enc: Encoding) -> Result<RString, Error> {
    let (b, e) = (c_text(bytes, "string too large")?, enc.proof());
    let v = call_allocating(ruby.sys(), |inside| {
        nupur_sys::raising::rb_enc_interned_str(inside, b, e)
    })?;
    Ok(RString::from_proof(v))
}

/// `rb_str_dup`: raises `NoMemoryError`.
#[inline]
pub(crate) fn str_dup(s: RString) -> Result<RString, Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let s = s.proof();
    let d = call_allocating(gvl, |inside| nupur_sys::raising::rb_str_dup(inside, s))?;
    Ok(RString::from_proof(d))
}

/// `rb_enc_str_coderange`: Ruby's scan of `s` for its coderange, cached in
/// the String's flags, so the next read of them answers without a scan.
/// Protected, as the survey finds a path to a raise.
#[inline]
pub(crate) fn enc_str_coderange(s: RString) -> Result<(), Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let s = s.proof();
    call(gvl, |inside| {
        nupur_sys::raising::rb_enc_str_coderange(inside, s)
    })
    .map(|_| ())
}

/// `rb_str_locktmp`: Ruby refuses every change to `s` until it is
/// unlocked, raising a `RuntimeError` for one already locked.
#[inline]
pub(crate) fn str_locktmp(s: RString) -> Result<nupur_sys::non_raising::LockedStr, Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let s = s.proof();
    call(gvl, |inside| nupur_sys::raising::rb_str_locktmp(inside, s))
}

/// `rb_enc_associate`: `s` itself, tagged `enc`. A frozen String is
/// [`refused`]'s `FrozenError`; nothing checks that its bytes are valid in
/// `enc` (Ruby's check of that is commented out), so a String may come back
/// broken in it.
#[inline]
pub(crate) fn enc_associate(s: RString, enc: Encoding) -> Result<RString, Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let (v, e) = (s.proof(), enc.proof());
    let r = call(gvl, |inside| {
        nupur_sys::raising::rb_enc_associate(inside, v, e)
    })?
    .map_err(|why| refusal(s.as_value(), why))?;
    Ok(RString::from_proof(r))
}

/// `rb_str_encode` to `enc` with `flags`: raises `Encoding::ConverterNotFoundError`
/// when Ruby has no converter, and - without replacement flags -
/// `Encoding::InvalidByteSequenceError` / `UndefinedConversionError`; the new
/// String's allocation raises `NoMemoryError`.
#[inline]
pub(crate) fn str_encode(s: RString, enc: Encoding, flags: c_int) -> Result<RString, Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let (v, e) = (s.proof(), enc.proof());
    let r = call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_str_encode(inside, v, e, flags)
    })?;
    Ok(RString::from_proof(r))
}

/// `rb_to_encoding` of an `Encoding` or a String: raises `ArgumentError` for
/// an unknown name. Any other value is a `TypeError` here, before the call,
/// which would convert it with its `to_str`.
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "rb_to_encoding: a name's encoding is required, which loads it; each caller allows it"
    )
)]
#[inline]
pub(crate) fn to_encoding(ruby: &Ruby, v: Value) -> Result<Encoding, Error> {
    let gvl = ruby.sys();
    use crate::rb::ReprValue;
    if !v.is_kind_of(ruby.class_encoding()) && RString::from_value(v).is_none() {
        return Err(crate::rb::error::type_error(
            "an Encoding or a String was expected",
        ));
    }
    let r = v.as_sys();
    let e = call(gvl, |inside| nupur_sys::raising::rb_to_encoding(inside, r))?;
    e.map(Encoding::from_sys)
        .ok_or_else(|| crate::rb::error::internal_error("rb_to_encoding answered no encoding"))
}

/// `rb_enc_find_index` + `rb_enc_from_index`: may autoload the encoding,
/// which can raise (`LoadError`) and is a GC point; `None` for a name Ruby
/// does not know. Not `rb_enc_find`, which answers ASCII-8BIT for one.
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "rb_enc_find_index: an encoding not loaded yet is required; each caller allows it"
    )
)]
#[inline]
pub(crate) fn enc_find(ruby: &Ruby, name: &core::ffi::CStr) -> Result<Option<Encoding>, Error> {
    let gvl = ruby.sys();
    let e = call(gvl, |inside| {
        nupur_sys::raising::rb_enc_find_index(inside, name)
    })?;
    Ok(e.map(Encoding::from_sys))
}
