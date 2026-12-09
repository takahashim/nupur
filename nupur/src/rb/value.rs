//! Ruby's values, as types: [`Value`] and the class-checked handles over it.
//!
//! Each is a `VALUE` and nothing else - `Copy`, the size of a pointer, and
//! neither `Send` nor `Sync`, since a Ruby value is only good on a Ruby thread
//! holding the GVL. A handle (`RString`, `RHash`, ...) is made only by its
//! `from_value`, which reads the value's type from its bits and header and so
//! runs no Ruby and raises nothing; a method that could do either goes through
//! `raw`'s protected calls.
//!
//! Like any Ruby value in an extension, one is good while the GC can find it:
//! on the machine stack (the conservative scan), or in a wrapped object's slot
//! (`typed::TypedType`'s `roots`). `rake dylint`'s `ruby_value_on_heap` reports one
//! kept anywhere else, by the [`ReprValue`] these implement.

#![allow(unsafe_code)]

use nupur_sys::non_raising;
use nupur_sys::ruby_value_type;

use super::error::Error;

// Whether a value is an instance of a class, a class a descendant of one.
mod ancestry;
pub(crate) use ancestry::class_inherits;
// What a String's header says of it: its coderange and encoding index.
mod header;
pub(crate) use header::Coderange;
// An Integer as a Rust number or as decimal digits.
mod integer;
// Interned names: a method's, a constant's, a hidden ivar's.
mod id;
pub use id::{HiddenId, HiddenName, Id, OwnedId};

/// Any Ruby value.
#[derive(Clone, Copy)]
#[repr(transparent)]
///
/// `nupur_sys`'s [`nupur_sys::value::Value`] underneath, which is the proof
/// of the GVL its calls take: a value exists only where Ruby runs.
pub struct Value(pub(crate) nupur_sys::value::Value);

impl Value {
    /// The value a `nupur_sys` call returned, which is one already.
    #[inline(always)]
    pub(crate) const fn from_sys(v: nupur_sys::value::Value) -> Value {
        Value(v)
    }

    /// Whether it is an immediate (a Fixnum, a Symbol, a flonum, `nil`): a
    /// value with no header, which no flag of an object's describes.
    #[inline]
    pub(crate) fn is_immediate(self) -> bool {
        non_raising::special_const_p(self.0)
    }
}

/// What every Ruby value type is: a `Value` underneath.
///
/// The lint `ruby_value_on_heap` finds Ruby values by this trait, so every
/// type that holds one directly implements it.
pub trait ReprValue: Copy {
    /// The plain value.
    fn as_value(self) -> Value;

    /// `nil`?
    #[inline]
    fn is_nil(self) -> bool {
        self.as_value().0.is_nil()
    }

    /// Ruby's truthiness: anything but `nil` and `false`.
    #[inline]
    fn to_bool(self) -> bool {
        non_raising::rb_test(self.as_value().0)
    }

    /// Frozen? An immediate (a Fixnum, a Symbol, `nil`) is always frozen.
    #[inline]
    fn is_frozen(self) -> bool {
        let v = self.as_value().0;
        non_raising::frozen_value_p(v)
    }

    /// Whether this is the same object (or immediate) as `other`: Ruby's
    /// `equal?`, which no method can redefine here.
    #[inline]
    fn is(self, other: impl ReprValue) -> bool {
        self.as_value().0.is(other.as_value().0)
    }

    /// A hash of which object this is, for a cache keyed by identity
    /// ([`is`](Self::is)): the same for the same object as long as it stays
    /// where it is - which a value on the stack does, the GC's stack scan
    /// pinning it - so the cache's keys are kept on the stack too.
    #[inline]
    fn identity_hash(self) -> u64 {
        self.as_value().0.identity_hash()
    }

    /// Whether this value's class is `class` itself, as its header holds
    /// it - what `RBASIC_CLASS(v) == class` reads in C. An instance of a
    /// subclass is not, nor one with a singleton class (a `def s.to_json`
    /// makes one), nor an immediate (a Fixnum, a Symbol, a flonum, `nil`),
    /// which has no header. No method is called.
    #[inline]
    fn has_class(self, class: RClass) -> bool {
        let v = self.as_value().0;
        non_raising::header_klass_is(v, class.as_value().0)
    }

    /// `Ok` unfrozen, and Ruby's own `FrozenError` frozen - the message
    /// naming the receiver, `#receiver` set - returned, not raised. The
    /// normal case, an unfrozen value, makes no call.
    #[inline]
    fn check_frozen(self) -> Result<(), Error> {
        crate::raw::check_frozen(self.as_value())
    }

    /// An instance of `class` or of a class deriving from it? Reads the
    /// ancestry, runs no Ruby (`rb_obj_is_kind_of`).
    #[inline]
    fn is_kind_of(self, class: impl ReprValue) -> bool {
        ancestry::obj_is_kind_of(self.as_value(), class.as_value())
    }
}

impl ReprValue for Value {
    #[inline]
    fn as_value(self) -> Value {
        self
    }
}

/// `nupur_sys`'s value underneath a typed one, for its calls and nothing
/// else.
pub(crate) trait AsSys {
    /// `nupur_sys`'s value, for its calls: the proof of the GVL they take.
    #[allow(clippy::wrong_self_convention, reason = "a Copy value, read by value")]
    fn as_sys(self) -> nupur_sys::value::Value;
}

impl<T: ReprValue> AsSys for T {
    #[inline]
    fn as_sys(self) -> nupur_sys::value::Value {
        self.as_value().0
    }
}

/// The value of a type `rb_type` names.
#[inline]
fn of_type(v: Value, t: ruby_value_type) -> bool {
    non_raising::rb_type(v.0) == t
}

macro_rules! handle {
    ($(#[$doc:meta])* $name:ident, $test:expr) => {
        $(#[$doc])*
        #[derive(Clone, Copy)]
        #[repr(transparent)]
        pub struct $name(Value);

        impl $name {
            /// `v` as this type, or `None` when it is something else.
            #[inline]
            pub fn from_value(v: Value) -> Option<$name> {
                let test: fn(Value) -> bool = $test;
                test(v).then_some($name(v))
            }

            /// `v`, which the caller knows to be one: a value this layer
            /// made as one, or a Ruby global of that kind.
            ///
            #[inline]
            #[allow(dead_code)]
            pub(crate) fn from_known(v: Value) -> $name {
                debug_assert!({
                    let test: fn(Value) -> bool = $test;
                    test(v)
                });
                $name(v)
            }
        }

        impl ReprValue for $name {
            #[inline]
            fn as_value(self) -> Value {
                self.0
            }
        }
    };
}

/// A handle that holds `nupur_sys`'s proof of its kind (`$kind`), made by
/// the one test `from_value` runs: the reads of `nupur_sys` that need the
/// kind take the proof, so none tests it again.
macro_rules! proven {
    ($(#[$doc:meta])* $name:ident, $kind:ty) => {
        $(#[$doc])*
        #[derive(Clone, Copy)]
        #[repr(transparent)]
        pub struct $name($kind);

        impl $name {
            /// `v` as this type, or `None` when it is something else.
            #[inline]
            pub fn from_value(v: Value) -> Option<$name> {
                <$kind>::new(v.0).map($name)
            }

            /// `v`, which the caller knows to be one: a value this layer
            /// made as one, or a Ruby global of that kind.
            ///
            /// # Safety
            /// `v` is of this type: its tag was just read, or the layer made
            /// it as one. A type never changes after the object is made.
            #[inline]
            #[allow(dead_code)]
            pub(crate) unsafe fn from_known(v: Value) -> $name {
                debug_assert!(<$kind>::new(v.0).is_some());
                // SAFETY: the caller's.
                $name(unsafe { <$kind>::new_unchecked(v.0) })
            }

            /// The proof of the kind, for `nupur_sys`'s reads.
            #[inline(always)]
            #[allow(dead_code)]
            pub(crate) fn proof(self) -> $kind {
                self.0
            }
        }

        impl ReprValue for $name {
            #[inline]
            fn as_value(self) -> Value {
                Value(self.0.as_value())
            }
        }
    };
}

proven!(
    /// A String.
    RString,
    non_raising::Str
);
proven!(
    /// An Array.
    RArray,
    non_raising::Ary
);
proven!(
    /// A Hash.
    RHash,
    non_raising::Hsh
);
proven!(
    /// A Symbol, static or dynamic.
    Symbol,
    non_raising::Sym
);
proven!(
    /// An Integer: a Fixnum or a Bignum.
    Integer,
    non_raising::Int
);
proven!(
    /// A Float.
    Float,
    non_raising::Flo
);
handle!(
    /// A Range (or an instance of a subclass).
    Range,
    // SAFETY: `rb_cRange` is a Class.
    |v| v.is_kind_of(unsafe {
        RClass::from_known(Value::from_sys(non_raising::rb_cRange(v.0.ruby())))
    })
);
proven!(
    /// A Class.
    RClass,
    non_raising::Cls
);
proven!(
    /// A Module that is not a Class.
    RModule,
    non_raising::Mdl
);
handle!(
    /// A Class deriving from `Exception`, for raising.
    ExceptionClass,
    /* `rb_eException` read directly, not through `Ruby::exception_exception`:
     * that is an `ExceptionClass::from_known`, whose debug assertion is this
     * test, so a debug build would recurse without end. */
    |v| of_type(v, ruby_value_type::RUBY_T_CLASS)
        && class_inherits(v, Value::from_sys(non_raising::rb_eException(v.0.ruby())))
);

impl ExceptionClass {
    /// The Class it is: an exception class is a Class by its test.
    #[inline]
    pub(crate) fn as_class(self) -> RClass {
        // SAFETY: an `ExceptionClass` is a Class (`RUBY_T_CLASS`) by its
        // test, and a type never changes.
        unsafe { RClass::from_known(self.0) }
    }
}

impl RString {
    /// The length in bytes.
    #[inline]
    pub fn len(self) -> usize {
        non_raising::string_len(self.0)
    }

    /// Empty?
    #[inline]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The bytes, borrowed from the String.
    ///
    /// # Safety
    /// The slice is good only while nothing can move, grow, shrink or free
    /// the String's buffer: no Ruby code and no allocation may run while it
    /// is held.
    #[inline]
    pub(crate) unsafe fn as_slice(&self) -> &[u8] {
        let (p, n) = non_raising::string_parts(self.0);
        if n == 0 || p.is_null() {
            return &[];
        }
        // SAFETY: a live String, by type; the caller's contract.
        unsafe { core::slice::from_raw_parts(p as *const u8, n) }
    }
}

impl RArray {
    /// The length.
    #[inline]
    pub fn len(self) -> usize {
        non_raising::array_len(self.0)
    }

    /// Empty?
    #[inline]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Element `i`, `nil` past the end: read inline (`RARRAY_AREF` after a
    /// length check), raising nothing.
    #[inline]
    pub fn entry(self, i: usize) -> Value {
        non_raising::array_get(self.0, i)
            .map_or_else(|| Value(self.0.as_value().ruby().qnil()), Value)
    }

    /// The elements, read one at a time, the length read afresh before
    /// each.
    pub fn each(self) -> impl Iterator<Item = Value> {
        (0..).map_while(move |i: usize| (i < self.len()).then(|| self.entry(i)))
    }
}

impl RHash {
    /// The number of pairs.
    #[inline]
    pub fn len(self) -> usize {
        non_raising::hash_len(self.0)
    }

    /// Empty?
    #[inline]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The value at `key`, or `None` when there is none. A key is a Symbol
    /// or a String ([`HashKey`]), which Ruby hashes and compares in C; a key
    /// of the Hash's own of another kind that collides with it is compared
    /// by calling `key.eql?` - Symbol's or String's own, Ruby code only
    /// where a program has redefined it - which can raise: `Err`, passed on
    /// (`raw::hash_lookup`).
    #[inline]
    pub fn get(self, key: impl HashKey) -> Result<Option<Value>, Error> {
        crate::raw::hash_lookup(self, key.as_value())
    }
}

/// A Hash key Ruby hashes in C, and compares in C with a key of its own
/// kind. A String is one only when its class is String itself
/// (`plain_key`): Ruby takes the C path for two Strings only then, and
/// calls `eql?` - the caller's Ruby - for a subclass's instance, so the
/// lookup refuses one. A stored key of another kind whose hash collides is
/// still compared by calling the lookup key's `eql?` ([`RHash::get`]), which
/// is why the lookup returns `Result`.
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
    // SAFETY: `rb_cString` is a Class.
    let string =
        unsafe { RClass::from_known(Value::from_sys(non_raising::rb_cString(k.0.ruby()))) };
    RString::from_value(k).is_some_and(|s| s.has_class(string))
}

impl Range {
    /// The first end, the last end and whether the last is excluded.
    #[inline]
    pub fn values(self) -> Result<(Value, Value, bool), Error> {
        crate::raw::range_values(self)
    }

    /// The part of a collection of `count` elements this Range selects, as
    /// `Array#[]` reads one (`rb_range_beg_len`): the start and the length,
    /// `None` for a start outside the collection, `RangeError` for a bound
    /// too large, and a `TypeError` for an end that is not an Integer or
    /// nil - whose `to_int` the C would run.
    #[inline]
    pub fn beg_len(self, count: usize) -> Result<Option<(usize, usize)>, Error> {
        crate::raw::range_beg_len(self, count)
    }
}

impl Symbol {
    /// The Symbol's name, as Ruby holds it (`rb_sym2str`): a frozen String
    /// in the Symbol's own encoding.
    #[inline]
    pub fn name(self) -> Result<RString, Error> {
        crate::raw::sym2str(self)
    }
}

impl Float {
    /// As an `f64`.
    #[inline]
    pub fn to_f64(self) -> f64 {
        non_raising::float_value(self.0)
    }
}

/* ---- a value's kind, read once ---- */

/// What a value is, for a reader that dispatches on it: one read of its
/// type (`rb_type`), and the handle for it, rather than a type test per
/// kind. A Bignum is told from a Fixnum ([`Kind::Bignum`], [`Kind::Fixnum`]);
/// a heap Float and a flonum are not - both are [`Kind::Float`].
#[derive(Clone, Copy)]
pub enum Kind {
    Nil,
    True,
    False,
    /// An Integer that is an immediate.
    Fixnum(Integer),
    /// An Integer on the heap.
    Bignum(Integer),
    Float(Float),
    String(RString),
    Symbol(Symbol),
    Array(RArray),
    Hash(RHash),
    /// Anything else: an object, a class, a Range, a Struct, ...
    Other,
}

impl Value {
    /// This value's [`Kind`]: one read of its type, no call - nor a call of
    /// this, which a writer asks of every value it writes.
    #[inline(always)]
    pub fn kind(self) -> Kind {
        use ruby_value_type as T;
        match non_raising::rb_type(self.0) {
            T::RUBY_T_NIL => Kind::Nil,
            T::RUBY_T_TRUE => Kind::True,
            T::RUBY_T_FALSE => Kind::False,
            /* Each arm's tag was just read: the value is of that type. */
            // SAFETY: as the match says.
            T::RUBY_T_FIXNUM => Kind::Fixnum(unsafe { Integer::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_BIGNUM => Kind::Bignum(unsafe { Integer::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_FLOAT => Kind::Float(unsafe { Float::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_STRING => Kind::String(unsafe { RString::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_SYMBOL => Kind::Symbol(unsafe { Symbol::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_ARRAY => Kind::Array(unsafe { RArray::from_known(self) }),
            // SAFETY: as above.
            T::RUBY_T_HASH => Kind::Hash(unsafe { RHash::from_known(self) }),
            _ => Kind::Other,
        }
    }
}

/* ---- immediates and identity ---- */

/// VALUE identity: [`ReprValue::is`], as a function of two values.
#[inline]
pub fn same_value(a: impl ReprValue, b: impl ReprValue) -> bool {
    a.is(b)
}
