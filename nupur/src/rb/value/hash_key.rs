//! What a Hash may be keyed with: a key Ruby hashes in C, and compares in
//! C with a key of its own kind, so no `#hash` or `#eql?` of the caller's
//! runs as it is stored or looked up. The type a lookup takes, the check a
//! store makes, and the error for a key refused, all here.

#![forbid(unsafe_code)]

use nupur_sys::non_raising;

use super::{RClass, RString, ReprValue, Symbol, Value};
use crate::rb::error::Error;

/// A Hash key Ruby hashes in C, and compares in C with a key of its own
/// kind. A String is one only when its class is String itself
/// (`plain_key`): Ruby takes the C path for two Strings only then, and
/// calls `eql?` - the caller's Ruby - for a subclass's instance, so the
/// lookup refuses one. A stored key of another kind whose hash collides is
/// still compared by calling the lookup key's `eql?`
/// ([`RHash::get`](super::RHash::get)), which is why the lookup returns
/// `Result`.
pub trait HashKey: ReprValue {}
impl HashKey for Symbol {}
impl HashKey for RString {}

/// Whether `k` is a key Ruby hashes and compares in C: a Symbol, or a String
/// whose class is String itself. Reads the header; runs no Ruby.
#[inline]
pub(crate) fn plain_key(k: Value) -> bool {
    if Symbol::from_value(k).is_some() {
        return true;
    }
    let string = RClass::from_proof(non_raising::rb_cString(k.0.ruby()));
    RString::from_value(k).is_some_and(|s| s.has_class(string))
}

/// `Ok` for a [`plain_key`], and [`not_plain_key`]'s `TypeError` for one
/// whose `#hash` and `#eql?` would be called.
#[inline]
pub(crate) fn plain_key_or_refuse(k: Value) -> Result<(), Error> {
    if plain_key(k) {
        return Ok(());
    }
    Err(not_plain_key())
}

/// `pairs` - key, value, key, value - as a Hash is filled from them: an
/// even count, and every key a [`plain_key`].
#[inline]
pub(crate) fn plain_pairs_or_refuse(pairs: &[Value]) -> Result<(), Error> {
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

/// The `TypeError` for a key that is not a [`plain_key`].
#[cold]
pub(crate) fn not_plain_key() -> Error {
    crate::rb::error::type_error("a Hash key must be a Symbol or a String (not a subclass's)")
}
