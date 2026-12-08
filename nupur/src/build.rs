//! Ruby objects made from Rust values - Arrays, Hashes, Integers, Floats,
//! Symbols - each a protected call of `raw`'s, so a failed
//! allocation is `Err`. The one way a caller makes one: `raw`'s constructors
//! are the crate's own. Each answers its own type, which every function
//! taking a value takes as it is (`impl ReprValue`). A String is `string`'s
//! (`string::utf8_str`).

#![forbid(unsafe_code)]

use crate::rb::ReprValue;
use crate::rb::{Error, Float, Integer, RArray, RHash, Ruby, Symbol, Value};

use super::raw;

/// An empty Array with room for `capa` elements.
pub fn ary(ruby: &Ruby, capa: usize) -> Result<RArray, Error> {
    raw::ary_new_capa(ruby, capa)
}

/// Append `v` to `a`.
pub fn push(a: RArray, v: impl ReprValue) -> Result<(), Error> {
    raw::ary_push(a, v.as_value())
}

/// A new Array of `vals`, made in one protected call rather than a push
/// each. `vals` is held on the caller's stack, where the GC sees it.
pub fn ary_from(ruby: &Ruby, vals: &[Value]) -> Result<RArray, Error> {
    raw::ary_from_values(ruby, vals)
}

/// Append `vals` to `a`, in one protected call.
pub fn ary_cat(a: RArray, vals: &[Value]) -> Result<(), Error> {
    raw::ary_cat(a, vals)
}

/// An empty Hash.
pub fn hash(ruby: &Ruby) -> Result<RHash, Error> {
    raw::hash_new(ruby)
}

/// `h[k] = v`, for a String or Symbol `k` (any other is a `TypeError`: see
/// `raw::hash_aset`).
pub fn aset(h: RHash, k: impl ReprValue, v: impl ReprValue) -> Result<(), Error> {
    raw::hash_aset(h, k.as_value(), v.as_value())
}

/// A Hash filled from Rust and shown to Ruby once whole ([`finish`]): until
/// then it is hidden, so no Ruby code - one a value being parsed runs, or
/// `ObjectSpace` - can freeze it, walk it or write into it, and a batch of
/// pairs goes in with one protected call ([`insert_pairs`]) rather than one
/// a pair. Dropped unfinished, it is left hidden, for the GC.
///
/// The Hash is made by the first batch, in the same protected call, and a
/// Hash filled by one batch alone ([`finish_with`]) is made whole in one
/// call and never hidden: a fill costs one protected call a batch.
///
/// [`finish`]: HashFill::finish
/// [`finish_with`]: HashFill::finish_with
/// [`insert_pairs`]: HashFill::insert_pairs
pub struct HashFill<'r> {
    ruby: &'r Ruby,
    hash: Option<raw::HiddenHash>,
}

impl<'r> HashFill<'r> {
    /// A fill with nothing in it yet: no Hash is made until a pair is.
    pub fn new(ruby: &'r Ruby) -> HashFill<'r> {
        HashFill { ruby, hash: None }
    }

    /// `pairs` - key, value, key, value - in one protected call, a later
    /// key's value replacing an earlier one's (and one already held). A key
    /// must be a String or a Symbol, as for [`aset`]; an odd count is an
    /// `ArgumentError`.
    pub fn insert_pairs(&mut self, pairs: &[Value]) -> Result<(), Error> {
        match &self.hash {
            Some(h) => h.bulk_insert(pairs),
            None => {
                self.hash = Some(raw::HiddenHash::of_pairs(self.ruby, pairs)?);
                Ok(())
            }
        }
    }

    /// `h[k] = v`, as [`aset`]: a batch of one pair.
    pub fn aset(&mut self, k: impl ReprValue, v: impl ReprValue) -> Result<(), Error> {
        self.insert_pairs(&[k.as_value(), v.as_value()])
    }

    /// How many keys it holds: fewer than the pairs put in where a key
    /// repeated.
    pub fn len(&self) -> usize {
        self.hash.as_ref().map_or(0, raw::HiddenHash::len)
    }

    /// Whether it holds no key.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The Hash, shown: Ruby code may find it from here on.
    pub fn finish(self) -> Result<RHash, Error> {
        self.finish_with(&[])
    }

    /// [`insert_pairs`](Self::insert_pairs) of a last batch, then
    /// [`finish`](Self::finish), in one protected call.
    pub fn finish_with(self, pairs: &[Value]) -> Result<RHash, Error> {
        match self.hash {
            Some(h) => h.show_with(self.ruby, pairs),
            None => raw::hash_of_pairs(self.ruby, pairs),
        }
    }
}

/// An Integer. Inlined, so a Fixnum is its bits at the call, with no call
/// (`raw::int_from_i64`).
#[inline]
pub fn int(ruby: &Ruby, n: i64) -> Result<Integer, Error> {
    raw::int_from_i64(ruby, n)
}

/// The Integer `digits` spell in decimal - an optional `-`, then one or
/// more ASCII digits, nothing else - which may be past an `i64` (a Bignum).
/// Anything else is `ArgumentError`, decided here before Ruby reads them.
/// A value an `i64` holds is made without a String.
pub fn int_from_decimal(ruby: &Ruby, digits: &[u8]) -> Result<Integer, Error> {
    let body = digits.strip_prefix(b"-").unwrap_or(digits);
    if body.is_empty() || !body.iter().all(u8::is_ascii_digit) {
        return Err(crate::rb::error::arg_error("not a decimal integer"));
    }
    /* All ASCII, checked above. */
    if let Some(n) = core::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
    {
        return int(ruby, n);
    }
    raw::str_to_inum(crate::string::binary_str(ruby, digits)?)
}

/// An Integer from an unsigned value, inlined as [`int`].
#[inline]
pub(crate) fn uint(ruby: &Ruby, n: u64) -> Result<Integer, Error> {
    raw::int_from_u64(ruby, n)
}

/// A Float, inlined as [`int`]: a flonum is its bits at the call
/// (`raw::float_new`).
#[inline]
pub fn float(ruby: &Ruby, f: f64) -> Result<Float, Error> {
    raw::float_new(ruby, f)
}

/// `obj.enum_for(meth)`: an Enumerator over `obj`'s method `meth`.
pub fn enumerator(ruby: &Ruby, obj: Value, meth: &str) -> Result<Value, Error> {
    raw::enumeratorize(obj, raw::sym(ruby, meth)?)
}

/// The Symbol named by the UTF-8 `name`.
pub fn symbol(ruby: &Ruby, name: &str) -> Result<Symbol, Error> {
    raw::sym(ruby, name)
}

/// One step of a [`Machine`]'s program.
#[derive(Clone, Copy)]
pub enum Op<'a> {
    /// Push `v`. A value pushed as it is costs less added to the program
    /// as one ([`Program::value`]), which is no step.
    Value(Value),
    /// Push a UTF-8 String of the bytes, held UTF-8 by the caller and not
    /// checked, as [`string::utf8_str_trusting`](crate::string::utf8_str_trusting).
    Str(&'a [u8]),
    /// Push the frozen, deduplicated UTF-8 String of the bytes (unchecked
    /// as `Str`), as [`string::interned_utf8_trusting`](crate::string::interned_utf8_trusting).
    Interned(&'a [u8]),
    /// Push the Symbol of the UTF-8 bytes (unchecked as `Str`).
    Symbol(&'a [u8]),
    /// Push the Integer (a Fixnum needs no call: push it as a `Value`).
    Int(i64),
    /// Push the Float (a flonum needs no call: push it as a `Value`).
    Float(f64),
    /// Pop `n` values, push an Array of them.
    Array(u32),
    /// Pop `n` values and append them to the Array beneath them.
    ArrayExtend(u32),
    /// Pop `pairs` keys and values (key, value, key, ...), push a Hash of
    /// them, a later key's value replacing an earlier one's. A key is a
    /// String or a Symbol, as for [`aset`]. `unique`: stop the run with the
    /// Hash pushed ([`Stopped::Duplicate`]) when a key repeated.
    Hash { pairs: u32, unique: bool },
    /// As `Hash`, the Hash pushed hidden, to be extended: no Ruby code can
    /// find it until `HashClose`, and none is handed it ([`Machine::pop`]
    /// refuses it).
    HashOpen { pairs: u32, unique: bool },
    /// Pop `pairs` keys and values into the open Hash beneath them.
    /// `unique`: stop the run when a key repeated, one held before included.
    HashExtend { pairs: u32, unique: bool },
    /// Show the open Hash on top.
    HashClose,
    /// Freeze the value on top (Ruby's C, `rb_obj_freeze`: no `#freeze` is
    /// called).
    Freeze,
}

/// A program for a [`Machine`]: up to `N` steps and up to `V` values that
/// need no making - `nil`, a Fixnum, a flonum, a key made before - gathered
/// to be run at once. A value is no step: it is kept in the program, in
/// order with the steps, and goes on the machine's stack by a copy before
/// the step that follows it, so a parser pays a store for it, not a step.
/// The program is a local of the caller's, on the stack, where the GC
/// sees the values it holds.
///
/// Like the machine's stack, its buffers are not cleared as it is made: a
/// step or a value is read only once written.
pub struct Program<'a, const N: usize, const V: usize> {
    ops: raw::Slots<Op<'a>, N>,
    /// For each step, how many of `values` go on the stack before it.
    takes: raw::Slots<u32, N>,
    values: raw::Slots<Value, V>,
    /// The steps held.
    len: usize,
    /// The values held, and how many of them a step's take counts already.
    held: usize,
    taken: usize,
}

impl<'a, const N: usize, const V: usize> Program<'a, N, V> {
    #[inline(always)]
    pub const fn new() -> Program<'a, N, V> {
        Program {
            ops: raw::Slots::new(),
            takes: raw::Slots::new(),
            values: raw::Slots::new(),
            len: 0,
            held: 0,
            taken: 0,
        }
    }

    /// Add `op` at the end, after the values added so far: `false`, and
    /// nothing added, when the program holds `N` steps already.
    #[inline(always)]
    pub fn push(&mut self, op: Op<'a>) -> bool {
        let take = u32::try_from(self.held - self.taken).unwrap_or(u32::MAX);
        if self.ops.set(self.len, op) && self.takes.set(self.len, take) {
            self.len += 1;
            self.taken = self.held;
            true
        } else {
            false
        }
    }

    /// Add `v`, a value to push as it is, at the end: `false`, and nothing
    /// added, when the program holds `V` values already.
    #[inline(always)]
    pub fn value(&mut self, v: impl ReprValue) -> bool {
        if self.values.set(self.held, v.as_value()) {
            self.held += 1;
            true
        } else {
            false
        }
    }

    /// The steps, in the order they were added.
    #[inline]
    pub fn steps(&self) -> &[Op<'a>] {
        self.ops.prefix(self.len).unwrap_or_default()
    }

    /// How many steps the program holds.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether it holds no step and no value.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0 && self.held == 0
    }

    /// Whether it holds `N` steps, as many as it can.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.len >= N
    }

    /// Drop every step and value, for the next program.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.held = 0;
        self.taken = 0;
    }
}

impl<const N: usize, const V: usize> Default for Program<'_, N, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// Why [`Machine::run`] stopped before its program's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The step at this index made a Hash, `unique`, that has fewer keys
    /// than the pairs it took: one repeated. The steps after it did not run.
    Duplicate { op: usize },
}

/// The most Hashes open at once in a [`Machine`].
pub(crate) const OPEN_MAX: usize = 64;

/// A stack machine that builds Ruby values from a program of [`Op`]s,
/// running a whole program in one protected call rather than one a value:
/// for a parser, which writes its document as steps and runs them a buffer
/// at a time. Its stack of `N` values is inside it, so a `Machine` is a
/// local of the caller's, on the stack, where the GC sees every value it
/// holds (`ruby_value_on_heap` reports one anywhere else). The stack is
/// not cleared as the machine is made, so a large one costs a call that
/// uses little of it nothing: a slot is read only once a step has written
/// it.
///
/// Each step is checked against the stack as it runs: one that would take
/// values the stack does not hold, push past `N`, take an open Hash's
/// values or extend what is not the open Hash, is refused
/// (`ArgumentError`). A run that fails midway - that, or a key not a String
/// or Symbol - leaves the steps before it done; one that raises
/// (`NoMemoryError`) leaves the machine empty, its values dropped.
pub struct Machine<'r, const N: usize> {
    ruby: &'r Ruby,
    /// Below `top`, the values; above it, slots left as they were.
    stack: raw::Slots<Value, N>,
    top: usize,
    /// The slots of the Hashes open, innermost last.
    opens: [usize; OPEN_MAX],
    nopen: usize,
}

impl<'r, const N: usize> Machine<'r, N> {
    pub fn new(ruby: &'r Ruby) -> Machine<'r, N> {
        Machine {
            ruby,
            /* Not cleared: a slot is read only once written. */
            stack: raw::Slots::new(),
            top: 0,
            opens: [0; OPEN_MAX],
            nopen: 0,
        }
    }

    /// How many values the stack holds.
    pub fn len(&self) -> usize {
        self.top
    }

    /// Whether the stack is empty.
    pub fn is_empty(&self) -> bool {
        self.top == 0
    }

    /// Run `program`, in one protected call: `Ok(None)` when every step ran
    /// and every value was pushed, `Ok(Some(_))` when a step stopped the
    /// run.
    pub fn run<const P: usize, const V: usize>(
        &mut self,
        program: &Program<'_, P, V>,
    ) -> Result<Option<Stopped>, Error> {
        let code = raw::Code {
            ops: program.ops.prefix(program.len).unwrap_or_default(),
            takes: program.takes.prefix(program.len).unwrap_or_default(),
            values: program.values.prefix(program.held).unwrap_or_default(),
        };
        let hash_class = self.ruby.class_hash().as_value();
        let shape = raw::Shape {
            top: self.top,
            nopen: self.nopen,
        };
        let ran = match raw::run_ops(
            self.ruby,
            hash_class,
            code,
            &mut self.stack,
            &mut self.opens,
            shape,
        ) {
            Ok(ran) => ran,
            Err(e) => {
                /* Raised partway, with the open Hashes' slots as they stood
                 * then: the machine drops every value, as `truncate(0)`. */
                self.top = 0;
                self.nopen = 0;
                return Err(e);
            }
        };
        self.top = ran.shape.top;
        self.nopen = ran.shape.nopen;
        match ran.halted {
            None => Ok(None),
            Some((op, raw::Halt::Duplicate)) => Ok(Some(Stopped::Duplicate { op })),
            Some((_, raw::Halt::NotPlainKey)) => Err(crate::rb::error::type_error(
                "a Hash key must be a Symbol or a String (not a subclass's)",
            )),
            Some((_, raw::Halt::NotArray)) => Err(crate::rb::error::type_error(
                "ArrayExtend onto what is not an Array",
            )),
            Some((_, raw::Halt::Refused(what))) => Err(crate::rb::error::arg_error(format_args!(
                "a machine step that {what}"
            ))),
        }
    }

    /// The value on top, popped: an open Hash is refused (`ArgumentError`),
    /// as is an empty stack.
    pub fn pop(&mut self) -> Result<Value, Error> {
        let Some(at) = self.top.checked_sub(1) else {
            return Err(crate::rb::error::arg_error("pop from an empty machine"));
        };
        if self.nopen > 0 && self.opens.get(self.nopen - 1) == Some(&at) {
            return Err(crate::rb::error::arg_error("pop of a Hash still open"));
        }
        let v = self.stack.get(at).unwrap_or_else(|| self.ruby.qnil());
        self.top = at;
        Ok(v)
    }

    /// Drop the values from `len` on, open Hashes among them (left hidden,
    /// for the GC).
    pub fn truncate(&mut self, len: usize) {
        if len < self.top {
            self.top = len;
        }
        while self.nopen > 0
            && self
                .opens
                .get(self.nopen - 1)
                .is_some_and(|&o| o >= self.top)
        {
            self.nopen -= 1;
        }
    }
}
