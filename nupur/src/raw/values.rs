//! Arrays, Hashes, Ranges and numbers (`build` spells some of these for a caller).

use super::*;

/* ---- Arrays ---- */

/// `rb_ary_new_capa`: raises `NoMemoryError`.
#[inline]
pub(crate) fn ary_new_capa(ruby: &Ruby, capa: usize) -> Result<RArray, Error> {
    let gvl = ruby.sys();
    let n = crate::int::capacity(capa);
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_ary_new_capa(inside, n))?;
    Ok(RArray::from_proof(v))
}

/// `rb_ary_new_from_values`: a new Array of `vals`, in one call. Raises
/// `NoMemoryError`.
#[inline]
pub(crate) fn ary_from_values(ruby: &Ruby, vals: &[Value]) -> Result<RArray, Error> {
    let gvl = ruby.sys();
    let vals = c_values(vals, "too many values for one Array")?;
    let v = call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_ary_new_from_values(inside, vals)
    })?;
    Ok(RArray::from_proof(v))
}

/// `rb_ary_push`: raises `NoMemoryError`; a frozen Array is
/// [`check_frozen`]'s `FrozenError`, before the call.
#[inline]
pub(crate) fn ary_push(a: RArray, v: Value) -> Result<(), Error> {
    let gvl_of = a.as_sys();
    let gvl = gvl_of.ruby();
    check_frozen(a.as_value())?;
    let (a, v) = (a.proof(), v.as_sys());
    call_allocating(gvl, |inside| nupur_sys::raising::rb_ary_push(inside, a, v)).map(|_| ())
}

/// `rb_ary_cat`: append `vals` to `a`, in one call. Raises `NoMemoryError`;
/// a frozen Array is refused as [`ary_push`] refuses it.
#[inline]
pub(crate) fn ary_cat(a: RArray, vals: &[Value]) -> Result<(), Error> {
    let gvl_of = a.as_sys();
    let gvl = gvl_of.ruby();
    check_frozen(a.as_value())?;
    let vals = c_values(vals, "too many values for one Array")?;
    let a = a.proof();
    call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_ary_cat(inside, a, vals)
    })
    .map(|_| ())
}

/* ---- Hashes ---- */

/// A key whose hash Ruby computes itself ([`crate::rb::value::plain_key`]),
/// or the `TypeError` for one whose `#hash` and `#eql?` would be called.
#[inline]
pub(super) fn plain_key_or_refuse(k: Value) -> Result<(), Error> {
    if crate::rb::value::plain_key(k) {
        return Ok(());
    }
    Err(not_plain_key())
}

/// The `TypeError` for a key that is not one Ruby hashes itself.
#[cold]
pub(crate) fn not_plain_key() -> Error {
    crate::rb::error::type_error("a Hash key must be a Symbol or a String (not a subclass's)")
}

/// `rb_hash_new`: raises `NoMemoryError`.
#[inline]
pub(crate) fn hash_new(ruby: &Ruby) -> Result<RHash, Error> {
    let gvl = ruby.sys();
    let v = call_allocating(gvl, nupur_sys::raising::rb_hash_new)?;
    Ok(RHash::from_proof(v))
}

/// `rb_hash_aset` for a Symbol or String key, whose hash Ruby computes
/// itself ([`crate::rb::value::plain_key`]): any other key - an instance of a
/// String subclass included - would have its `#hash` and `#eql?` called, so
/// it is a `TypeError` here. Raises `NoMemoryError`; a frozen Hash is
/// refused as [`ary_push`] refuses a frozen Array.
#[inline]
pub(crate) fn hash_aset(h: RHash, k: Value, v: Value) -> Result<(), Error> {
    let gvl_of = h.as_sys();
    let gvl = gvl_of.ruby();
    check_frozen(h.as_value())?;
    plain_key_or_refuse(k)?;
    let (h, k, v) = (h.proof(), k.as_sys(), v.as_sys());
    call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_hash_aset(inside, h, k, v)
    })
    .map(|_| ())
}

/// `rb_hash_lookup2` at `key`, `Ok(None)` for no entry. The key must be a
/// Symbol or a plain String, hashed and compared in C - any other is a
/// `TypeError` here, as [`hash_aset`]'s, since its own `#hash` would run - but
/// a key already IN the Hash may be any object, and one whose hash collides
/// is compared by calling `key.eql?(stored)` (`rb_any_cmp`, then `rb_eql`):
/// Symbol's or String's own, the caller's Ruby where a program redefined it,
/// which can raise or `throw`. That comes back as `Err`,
/// to be passed on: read as "no entry", the exception would be lost and the
/// keyword taken as absent. In the raise sweep's set (`call_allocating`), so
/// that path is run.
pub(crate) fn hash_lookup(h: RHash, key: Value) -> Result<Option<Value>, Error> {
    let gvl_of = h.as_sys();
    let gvl = gvl_of.ruby();
    plain_key_or_refuse(key)?;
    let (h, key) = (h.proof(), key.as_sys());
    let v = call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_hash_lookup2(inside, h, key)
    })?;
    Ok(v.map(Value::from_sys))
}

/// `pairs` as `rb_hash_bulk_insert` takes them: an even count, and every
/// key one Ruby hashes in C ([`plain_key_or_refuse`]).
#[inline]
fn pairs_or_refuse(pairs: &[Value]) -> Result<(), Error> {
    if !pairs.len().is_multiple_of(2) {
        return Err(crate::rb::error::arg_error(
            "an odd number of keys and values",
        ));
    }
    for k in pairs.iter().step_by(2) {
        plain_key_or_refuse(*k)?;
    }
    Ok(())
}

/// A new Hash of `pairs`, whole: `rb_hash_new_capa` and
/// `rb_hash_bulk_insert` in one protected call. No Ruby code runs between
/// the two (a collection runs none, and every key is one Ruby hashes in
/// C), so none can have the Hash before it is whole - and freeze it or walk
/// it, which `rb_hash_bulk_insert` does not check. Raises `NoMemoryError`.
#[inline]
pub(crate) fn hash_of_pairs(ruby: &Ruby, pairs: &[Value]) -> Result<RHash, Error> {
    let gvl = ruby.sys();
    pairs_or_refuse(pairs)?;
    let capa = nupur_sys::int::capacity(pairs.len() / 2);
    let p = c_pairs(pairs, "too many keys and values for one Hash")?;
    let v = call_allocating(gvl, |inside| {
        let h = nupur_sys::raising::rb_hash_new_capa(inside, capa);
        // SAFETY: the Hash made just now, which nothing else holds, and keys
        // checked plain (`pairs_or_refuse` above): none runs Ruby code.
        unsafe { nupur_sys::raising::rb_hash_bulk_insert(inside, p, h) };
        h
    })?;
    Ok(RHash::from_proof(v))
}

/// A Hash no Ruby code can find: `rb_hash_new`, then `rb_obj_hide` with
/// nothing between, so `ObjectSpace` never lists it - an object's private
/// table ([`crate::table::IntTable`]), which is never shown. Raises
/// `NoMemoryError`. Hand it to no Ruby code: a hidden object has no class.
pub(crate) fn hidden_hash_new(ruby: &Ruby) -> Result<RHash, Error> {
    let h = hash_new(ruby)?;
    // SAFETY: the Hash just made, referenced only from this frame.
    unsafe { crate::rb::object::obj_hide(crate::rb::ReprValue::as_value(h)) };
    Ok(h)
}

/// A Hash being filled, hidden from its first batch ([`of_pairs`]) until
/// it is shown ([`show_with`]): no Ruby code can find it, so nothing
/// freezes it, walks it or writes into it meanwhile - which is what lets
/// [`bulk_insert`] use `rb_hash_bulk_insert`, Ruby's own fill of a Hash it
/// has just made, which checks neither a frozen Hash nor one under
/// iteration.
///
/// [`of_pairs`]: HiddenHash::of_pairs
/// [`show_with`]: HiddenHash::show_with
/// [`bulk_insert`]: HiddenHash::bulk_insert
pub(crate) struct HiddenHash(RHash);

impl HiddenHash {
    /// `pairs` - key, value, key, value - in one call (`rb_hash_bulk_insert`),
    /// a later key's value replacing an earlier one's; a String key is
    /// frozen as `rb_hash_aset` freezes one. A key must be one Ruby hashes
    /// in C, as [`hash_aset`] requires - anything else, or an odd count, is
    /// refused before the call. Raises `NoMemoryError`.
    #[inline]
    pub(crate) fn bulk_insert(&self, pairs: &[Value]) -> Result<(), Error> {
        pairs_or_refuse(pairs)?;
        bulk_insert_hidden(self, pairs)
    }

    /// A hidden Hash holding `pairs`, made in one protected call
    /// ([`hash_of_pairs`]) and hidden before any Ruby code runs.
    #[inline]
    pub(crate) fn of_pairs(ruby: &Ruby, pairs: &[Value]) -> Result<HiddenHash, Error> {
        let h = hash_of_pairs(ruby, pairs)?;
        // SAFETY: the Hash just made, referenced only from this frame.
        unsafe { crate::rb::object::obj_hide(crate::rb::ReprValue::as_value(h)) };
        Ok(HiddenHash(h))
    }

    /// [`bulk_insert`](Self::bulk_insert) of `pairs`, then
    /// [`show`](Self::show), in one protected call.
    #[inline]
    pub(crate) fn show_with(self, ruby: &Ruby, pairs: &[Value]) -> Result<RHash, Error> {
        pairs_or_refuse(pairs)?;
        let p = c_pairs(pairs, "too many keys and values for one Hash")?;
        let (hs, h) = (self.0.proof(), self.0.as_sys());
        let class = ruby.class_hash().proof();
        call_allocating(ruby.sys(), |inside| {
            // SAFETY: a Hash hidden by `HiddenHash`: no Ruby code can have it
            // frozen or be walking it; every key is plain (`pairs_or_refuse`
            // above), so none runs Ruby as it is inserted; shown as the Hash
            // class after.
            unsafe {
                nupur_sys::raising::rb_hash_bulk_insert(inside, p, hs);
                nupur_sys::raising::rb_obj_reveal(inside, h, class)
            }
        })?;
        Ok(self.0)
    }

    /// How many keys it holds.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// `rb_hash_bulk_insert` of `pairs`, checked, into a [`HiddenHash`], which
/// no Ruby code can have frozen or be walking. Every key is one Ruby hashes
/// in C (`pairs_or_refuse`, which the callers make first): no Ruby code runs
/// as they are inserted.
#[inline]
fn bulk_insert_hidden(h: &HiddenHash, pairs: &[Value]) -> Result<(), Error> {
    let p = c_pairs(pairs, "too many keys and values for one Hash")?;
    let h = h.0.proof();
    // SAFETY: a hidden Hash (by the type), and keys checked plain by the
    // caller (`pairs_or_refuse`).
    call_allocating(h.as_value().ruby(), |inside| unsafe {
        nupur_sys::raising::rb_hash_bulk_insert(inside, p, h)
    })
}

/// `rb_hash_lookup2` at the Fixnum `n`: a Fixnum hashes and compares by
/// value in C, so no Ruby code runs; protected all the same, and a raise
/// passed on, as [`hash_lookup`]'s is.
#[inline]
pub(crate) fn table_get(h: RHash, n: u32) -> Result<Option<Value>, Error> {
    let gvl_of = h.as_sys();
    let gvl = gvl_of.ruby();
    let ruby = h.as_sys();
    let h = h.proof();
    /* No entry has a key past a Fixnum - past 2^30 - 1 on Windows. */
    let Some(key) = ruby.ruby().fixnum(i64::from(n)) else {
        return Ok(None);
    };
    let v = call(gvl, |inside| {
        nupur_sys::raising::rb_hash_lookup2(inside, h, key)
    })?;
    Ok(v.map(Value::from_sys))
}

/// `rb_hash_aset` at the Fixnum `n`: raises `NoMemoryError`.
#[inline]
pub(crate) fn table_set(h: RHash, n: u32, v: Value) -> Result<(), Error> {
    let gvl_of = h.as_sys();
    let gvl = gvl_of.ruby();
    /* No entry for a key past a Fixnum: refused, never wrapped round. */
    let key = h.as_sys().ruby().fixnum(i64::from(n)).ok_or_else(|| {
        Error::new(
            crate::rb::Builtin::RangeError,
            "a table key past a Fixnum (2^30 - 1 on Windows)",
        )
    })?;
    let (h, v) = (h.proof(), v.as_sys());
    call_allocating(gvl, |inside| {
        nupur_sys::raising::rb_hash_aset(inside, h, key, v)
    })
    .map(|_| ())
}

/* ---- Ranges ---- */

/// `rb_range_values`: a Range's ends and whether it excludes its end. For a
/// Range (or a subclass's instance) the fields are read, and no Ruby runs.
pub(crate) fn range_values(r: Range) -> Result<(Value, Value, bool), Error> {
    let gvl_of = r.as_sys();
    let gvl = gvl_of.ruby();
    let r = r.proof();
    let (beg, end, excl) = call(gvl, |inside| nupur_sys::raising::rb_range_values(inside, r))?;
    /* The Range's own ends, live while it is. */
    Ok((Value::from_sys(beg), Value::from_sys(end), excl))
}

/// `rb_range_beg_len` with `err = 0` over a collection of `count` elements:
/// the start and the length it selects, `None` for a start outside it, and
/// `RangeError` for a bound too large for a `long`. A Range whose ends are
/// not Integers or nil is a `TypeError`, checked here: the C would convert
/// such an end with its `to_int`.
#[inline]
pub(crate) fn range_beg_len(r: Range, count: usize) -> Result<Option<(usize, usize)>, Error> {
    let gvl_of = r.as_sys();
    let gvl = gvl_of.ruby();
    /* Checked here, not left to the caller: an end of any other kind would
     * have its `to_int` run by the C, the caller's Ruby. */
    let (beg, end, _) = range_values(r)?;
    if [beg, end]
        .iter()
        .any(|&e| !crate::rb::ReprValue::is_nil(e) && Integer::from_value(e).is_none())
    {
        return Err(crate::rb::error::type_error(
            "a Range whose ends are Integers (or nil) was expected",
        ));
    }
    let count = count
        .try_into()
        .map_err(|_| crate::rb::error::arg_error("a collection too large for a long"))?;
    let r = r.proof();
    let Some((beg, len)) = call(gvl, |inside| {
        nupur_sys::raising::rb_range_beg_len(inside, r, count)
    })?
    else {
        return Ok(None);
    };
    /* Within `0..=count` both, when the C answers true. */
    match (usize::try_from(beg), usize::try_from(len)) {
        (Ok(beg), Ok(len)) => Ok(Some((beg, len))),
        _ => Err(crate::rb::error::internal_error(
            "rb_range_beg_len answered a negative bound",
        )),
    }
}

/* ---- numbers ---- */

/// `rb_ll2inum`: raises `NoMemoryError` for a value past a Fixnum (a Bignum).
#[inline]
pub(crate) fn int_from_i64(ruby: &Ruby, n: i64) -> Result<Integer, Error> {
    /* A Fixnum is the value's own bits: no allocation, nothing to raise, no
     * protected call - the common case (a length, an index, a count). */
    if let Some(v) = ruby.sys().fixnum(n) {
        // SAFETY: a Fixnum, as `fixnum` made it.
        return Ok(unsafe { Integer::from_known(Value::from_sys(v)) });
    }
    bignum_from_i64(ruby, n)
}

/// [`int_from_i64`] past a Fixnum, out of line: the Fixnum path, inlined
/// where an Integer is made, then holds no protected call.
#[cold]
#[inline(never)]
fn bignum_from_i64(ruby: &Ruby, n: i64) -> Result<Integer, Error> {
    let gvl = ruby.sys();
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_ll2inum(inside, n))?;
    Ok(Integer::from_proof(v))
}

/// `rb_ull2inum`: as [`int_from_i64`].
#[inline]
pub(crate) fn int_from_u64(ruby: &Ruby, n: u64) -> Result<Integer, Error> {
    /* As `int_from_i64`. */
    if let Some(v) = ruby.sys().posfixnum(n) {
        // SAFETY: a Fixnum, as `posfixnum` made it.
        return Ok(unsafe { Integer::from_known(Value::from_sys(v)) });
    }
    bignum_from_u64(ruby, n)
}

/// [`int_from_u64`] past a Fixnum, out of line as [`bignum_from_i64`].
#[cold]
#[inline(never)]
fn bignum_from_u64(ruby: &Ruby, n: u64) -> Result<Integer, Error> {
    let gvl = ruby.sys();
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_ull2inum(inside, n))?;
    Ok(Integer::from_proof(v))
}

/// `rb_float_new`: raises `NoMemoryError` for a value that is not a flonum.
#[inline]
pub(crate) fn float_new(ruby: &Ruby, f: f64) -> Result<Float, Error> {
    /* A flonum is the value's own bits, as a Fixnum is: no allocation,
     * nothing to raise, no protected call. */
    if let Some(v) = ruby.sys().flonum(f) {
        // SAFETY: a flonum, as `flonum` made it.
        return Ok(unsafe { Float::from_known(Value::from_sys(v)) });
    }
    heap_float(ruby, f)
}

/// [`float_new`] past a flonum, out of line as [`bignum_from_i64`].
#[cold]
#[inline(never)]
fn heap_float(ruby: &Ruby, f: f64) -> Result<Float, Error> {
    let gvl = ruby.sys();
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_float_new(inside, f))?;
    Ok(Float::from_proof(v))
}

/// `rb_big2ll`: raises `RangeError` past an `i64`. Of a Bignum, which
/// `Integer::split` found; a Fixnum is no [`Big`](nupur_sys::non_raising::Big).
pub(crate) fn big2ll(n: nupur_sys::non_raising::Big) -> Result<i64, Error> {
    Ok(i64::from(call(n.as_value().ruby(), |inside| {
        nupur_sys::raising::rb_big2ll(inside, n)
    })?))
}

/// `rb_big2ull`: raises `RangeError` past a `u64`. For a non-negative
/// Bignum only: a negative one would wrap, which `Integer::to_u64`, its one
/// caller, refuses first.
pub(crate) fn big2ull(n: nupur_sys::non_raising::Big) -> Result<u64, Error> {
    Ok(u64::from(call(n.as_value().ruby(), |inside| {
        nupur_sys::raising::rb_big2ull(inside, n)
    })?))
}

/// `rb_big2str(n, 10)`: a Bignum's decimal digits, as a new US-ASCII String.
/// Raises `NoMemoryError`. Of a Bignum, which `Integer::split` found;
/// `Integer::to_decimal` writes a Fixnum itself.
pub(crate) fn big2str(n: nupur_sys::non_raising::Big) -> Result<RString, Error> {
    let v = call_allocating(n.as_value().ruby(), |inside| {
        nupur_sys::raising::rb_big2str(inside, n)
    })?;
    Ok(RString::from_proof(v))
}

/// `rb_str_to_inum(s, 10, 1)`: the Integer `s`'s decimal digits spell, which
/// may be a Bignum. Raises `ArgumentError` for anything but digits and
/// `NoMemoryError`. Its one caller, `build::int_from_decimal`, checks the
/// digits first and hands a String of its own, so no caller's String (whose
/// encoding or subclass the C would read) reaches it.
pub(crate) fn str_to_inum(s: RString) -> Result<Integer, Error> {
    let gvl_of = s.as_sys();
    let gvl = gvl_of.ruby();
    let s = s.proof();
    let v = call_allocating(gvl, |inside| nupur_sys::raising::rb_str_to_inum(inside, s))?;
    Ok(Integer::from_proof(v))
}
