//! `NupurTest`: a few methods over nupur, each one a guarantee of the layer
//! put where a spec can reach it (`../spec/nupur_spec.rb`). Nothing but
//! the layer: this is what an extension written on the layer alone sees.

// Written on the layer alone, it needs no `unsafe`: `init!` holds the one
// its entry would. Only the lint probe writes one, to be reported.
#![deny(unsafe_code)]
// This extension exists to check that the layer yields to and calls the
// caller's Ruby correctly, so it does what an extension otherwise may not.
#![cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        runs_callers_ruby,
        reason = "the specs exercise the layer's calls into the caller's Ruby"
    )
)]

// The probe is the one place the rule must stay live.
#[cfg(nupur_test_lint_probe)]
#[cfg_attr(dylint_lib = "nupur_lints", deny(runs_callers_ruby))]
#[allow(unsafe_code)]
mod lint_probe;

mod document;
mod oom;

use nupur::args::{integer_arg, string_arg, Kwargs, Shape};
use nupur::encoding::Unconvertible;
use nupur::rb::{
    prelude::*, Builtin, DataClass, Error, ExceptionClass, Float, RArray, RHash, RbConst, Ruby,
    Symbol, Value,
};
use nupur::string::{ReadError, Transcode};
use nupur::typed::{Birth, EmbeddedType, Exclusive, Payload, Shared, TypedType};
use nupur::{function, method};

/* ---- a wrapped object with a slot ---- */

/// A payload with a counter, and one slot: the value it was made with.
struct Holder {
    bumps: i64,
}

/* Changed through `with_mut`: Exclusive access, so no `Cell` is needed. */
impl Payload for Holder {
    type Access = Exclusive;
}

static HOLDER: TypedType<Holder, 1> = TypedType::base(c"NupurTest::Holder");
static HOLDER_CLASS: RbConst<DataClass> = RbConst::new();

/// `Holder.new(v)`: an object keeping `v` in its slot.
fn holder_new(ruby: &Ruby, v: Value) -> Result<Value, Error> {
    let class = HOLDER_CLASS.defined(ruby)?;
    let made = HOLDER.wrap(ruby, Birth::new(class, Holder { bumps: 0 }, [v]))?;
    Ok(made.value())
}

/// `#held`: the value in the slot.
fn holder_held(_: &Ruby, this: Value) -> Result<Value, Error> {
    Ok(HOLDER.check(this)?.root::<0>())
}

/// `#bump`: one more on the counter, read through the handle; the count.
fn holder_bump(_: &Ruby, this: Value) -> Result<i64, Error> {
    let h = HOLDER.check(this)?;
    Ok(h.with_mut(|d| {
        d.bumps += 1;
        d.bumps
    }))
}

/// `NupurTest.empty_array(capa)`: an empty Array asked to hold `capa`
/// elements up front - a hint, which a count from untrusted input must not
/// turn into an allocation of that size.
fn empty_array(ruby: &Ruby, capa: Value) -> Result<Value, Error> {
    let capa = usize::try_from(integer_arg(capa)?.to_u64()?).unwrap_or(usize::MAX);
    Ok(nupur::build::ary(ruby, capa)?.as_value())
}

/// `#report(bytes)`: report `bytes` held outside Ruby's heap, through the
/// object's `External`.
fn holder_report(ruby: &Ruby, this: Value, bytes: Value) -> Result<Value, Error> {
    let h = HOLDER.check(this)?;
    let bytes = usize::try_from(integer_arg(bytes)?.to_u64()?).unwrap_or(usize::MAX);
    h.external().report(ruby, bytes);
    Ok(this)
}

/* ---- a payload whose drop records where it ran ---- */

/// A payload that records its own address when dropped, so a spec can hold
/// the free callback to dropping it where it lived.
struct Placed {
    _word: u64,
}

impl Payload for Placed {
    type Access = Shared;
}

/// The addresses the last drops of a `Placed` ran at, a ring: written in the
/// collector, so atomics, which neither allocate nor panic.
static PLACED_DROPS: [core::sync::atomic::AtomicUsize; 256] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; 256];
static PLACED_NEXT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

impl Drop for Placed {
    /* Run by the layer's free callback, so under its site. */
    fn drop(&mut self) {
        let at = core::ptr::from_ref(self).addr();
        nupur::no_unwind::must_not_unwind::<nupur::no_unwind::GcFree, _>(|| {
            use core::sync::atomic::Ordering::Relaxed;
            let i = PLACED_NEXT.fetch_add(1, Relaxed) % PLACED_DROPS.len();
            if let Some(slot) = PLACED_DROPS.get(i) {
                slot.store(at, Relaxed);
            }
        });
    }
}

static PLACED: TypedType<Placed> = TypedType::base(c"NupurTest::Placed");
static PLACED_CLASS: RbConst<DataClass> = RbConst::new();

fn placed_new(ruby: &Ruby) -> Result<Value, Error> {
    let made = PLACED.wrap::<Value>(
        ruby,
        Birth::new(PLACED_CLASS.defined(ruby)?, Placed { _word: 0 }, []),
    )?;
    Ok(made.value())
}

/// `#addr`: where the payload lives.
fn placed_addr(_: &Ruby, this: Value) -> Result<u64, Error> {
    let p = PLACED.check(this)?;
    Ok(u64::try_from(core::ptr::from_ref(p.data()).addr()).unwrap_or(u64::MAX))
}

/// `Placed.dropped_at?(addr)`: whether a drop ran at `addr`.
fn placed_dropped_at(_: &Ruby, addr: Value) -> Result<bool, Error> {
    let addr = integer_arg(addr)?.to_u64()?;
    Ok(PLACED_DROPS
        .iter()
        .any(|a| u64::try_from(a.load(core::sync::atomic::Ordering::Relaxed)) == Ok(addr)))
}

/* ---- a wrapped object keeping a hidden table ---- */

/// A payload with nothing of its own, keeping one hidden table.
struct Tabled;

impl Payload for Tabled {
    type Access = Shared;
}

static TABLED: TypedType<Tabled, 0, 1> = TypedType::base(c"NupurTest::Tabled");
static TABLED_CLASS: RbConst<DataClass> = RbConst::new();

/// `Tabled.new`: an object keeping an empty hidden table in its slot.
fn tabled_new(ruby: &Ruby) -> Result<Value, Error> {
    let made = TABLED.wrap::<Value>(
        ruby,
        Birth::new(TABLED_CLASS.defined(ruby)?, Tabled, [])
            .with_tables([nupur::table::IntTable::new_hidden(ruby)?]),
    )?;
    Ok(made.value())
}

/// `#[]=(n, v)`: set entry `n` of the table, read back through `table`.
fn tabled_set(_: &Ruby, this: Value, n: Value, v: Value) -> Result<Value, Error> {
    let t = TABLED.check(this)?;
    let table = t.table::<0>();
    table.set(
        u32::try_from(integer_arg(n)?.to_u64()?).unwrap_or(u32::MAX),
        v,
    )?;
    Ok(v)
}

/// `#[](n)`: entry `n` of the table, or nil.
fn tabled_get(ruby: &Ruby, this: Value, n: Value) -> Result<Value, Error> {
    let t = TABLED.check(this)?;
    let table = t.table::<0>();
    let n = u32::try_from(integer_arg(n)?.to_u64()?).unwrap_or(u32::MAX);
    Ok(table.get(n)?.unwrap_or_else(|| ruby.qnil()))
}

/* ---- a wrapped object embedded in its slot ---- */

/// A small `Copy` payload kept in the object's own slot, with one slot of
/// its own: the embedded type's free callback is a `no_unwind` site that
/// only such a type reaches (`rake no_unwind`).
#[derive(Clone, Copy)]
struct Point {
    x: i64,
    y: i64,
}

impl Payload for Point {
    type Access = Shared;
}

static POINT: EmbeddedType<Point, 1> = EmbeddedType::base(c"NupurTest::Point");
static POINT_CLASS: RbConst<DataClass> = RbConst::new();

/// `Point.new(x, y, v)`: an embedded object holding `x` and `y`, keeping `v`
/// in its slot.
fn point_new(ruby: &Ruby, x: Value, y: Value, v: Value) -> Result<Value, Error> {
    POINT.wrap(
        ruby,
        Birth::new(
            POINT_CLASS.defined(ruby)?,
            Point {
                x: integer_arg(x)?.to_i64()?,
                y: integer_arg(y)?.to_i64()?,
            },
            [v],
        ),
    )
}

/// `#to_a`: `[x, y, held]`, read by copy.
fn point_to_a(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let (p, [held]) = POINT.read(this)?;
    let out: RArray = nupur::build::ary(ruby, 3)?;
    nupur::build::push(out, nupur::build::int(ruby, p.x)?)?;
    nupur::build::push(out, nupur::build::int(ruby, p.y)?)?;
    nupur::build::push(out, held)?;
    Ok(out.as_value())
}

static SHARED_POINT: EmbeddedType<Point, 1> = EmbeddedType::shareable(c"NupurTest::SharedPoint");
static SHARED_POINT_CLASS: RbConst<DataClass> = RbConst::new();

/// `SharedPoint.new(x, y, v)`: as `Point.new`, of an embedded shareable type.
fn shared_point_new(ruby: &Ruby, x: Value, y: Value, v: Value) -> Result<Value, Error> {
    SHARED_POINT.wrap(
        ruby,
        Birth::new(
            SHARED_POINT_CLASS.defined(ruby)?,
            Point {
                x: integer_arg(x)?.to_i64()?,
                y: integer_arg(y)?.to_i64()?,
            },
            [v],
        ),
    )
}

/// `#to_a`: `[x, y, held]`, read by copy.
fn shared_point_to_a(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let (p, [held]) = SHARED_POINT.read(this)?;
    let out: RArray = nupur::build::ary(ruby, 3)?;
    nupur::build::push(out, nupur::build::int(ruby, p.x)?)?;
    nupur::build::push(out, nupur::build::int(ruby, p.y)?)?;
    nupur::build::push(out, held)?;
    Ok(out.as_value())
}

/* ---- errors, panics, exits ---- */

/// `wording_of { raise ... }`: the block's `RuntimeError`, rescued, as the
/// layer words it into another message (`Error::wording`) - its message cut
/// at a character boundary and marked when long; `nil` if the block raised
/// nothing.
fn wording_of(ruby: &Ruby) -> Result<Value, Error> {
    let Err(e) = nupur::rb::method::yield_value(ruby, ruby.qnil()) else {
        return Ok(ruby.qnil());
    };
    let text = e.wording(ruby).to_string();
    e.rescue(ruby, &[Builtin::RuntimeError])?;
    Ok(nupur::string::utf8_str(ruby, &text)?.as_value())
}

fn echo(_: &Ruby, v: Value) -> Value {
    v
}

fn arg_error(_: &Ruby) -> Result<(), Error> {
    Err(Error::new(
        Builtin::ArgumentError,
        "nupur: a refused argument",
    ))
}

/// A panic in the method's body (0), in a GVL-released body (1), in a
/// Hash walk's callback (2, over `h`), or at the end of a several-Hash
/// walk's second Hash (3, `h` twice) - outside any `rb_hash_foreach`.
#[allow(clippy::panic)]
fn panic_in(ruby: &Ruby, kind: Value, h: Value) -> Result<(), Error> {
    match integer_arg(kind)?.to_i64()? {
        0 => panic!("nupur_test: panic in a method"),
        1 => nupur::gvl::without_gvl(ruby, || panic!("nupur_test: panic without the GVL")),
        2 => {
            let h = RHash::from_value(h).ok_or_else(|| nupur::rb::error::type_error("a Hash"))?;
            nupur::hash::hash_foreach(h, |_, _| panic!("nupur_test: panic in a Hash walk"))
        }
        _ => {
            let h = RHash::from_value(h).ok_or_else(|| nupur::rb::error::type_error("a Hash"))?;
            nupur::hash::foreach_seq(ruby, &[h, h], |step| match step {
                nupur::hash::Step::End(1) => panic!("nupur_test: panic at a walk's end"),
                _ => Ok(true),
            })
            .map(|_| ())
        }
    }
}

/// Yield `0..n` to the block; `n`.
fn yield_each(ruby: &Ruby, n: Value) -> Result<i64, Error> {
    let n = integer_arg(n)?.to_i64()?;
    for i in 0..n {
        nupur::rb::method::yield_value(ruby, nupur::build::int(ruby, i)?.as_value())?;
    }
    Ok(n)
}

/// Yield `(i, 10 * i, 100 * i)` for `i` in `0..n`, as three arguments; `n`.
fn yield_triples(ruby: &Ruby, n: Value) -> Result<i64, Error> {
    let n = integer_arg(n)?.to_i64()?;
    for i in 0..n {
        let vals = [
            nupur::build::int(ruby, i)?.as_value(),
            nupur::build::int(ruby, 10 * i)?.as_value(),
            nupur::build::int(ruby, 100 * i)?.as_value(),
        ];
        nupur::rb::method::yield_values(ruby, vals)?;
    }
    Ok(n)
}

/// Yield three fresh Strings, `n` times, as three arguments; `n`. Each is
/// made after the one before it, so under `GC.stress` a value the GC could
/// not see would be gone by the time it is yielded.
fn yield_strings(ruby: &Ruby, n: Value) -> Result<i64, Error> {
    let n = integer_arg(n)?.to_i64()?;
    for _ in 0..n {
        let vals = [
            nupur::string::utf8_str(ruby, "first")?.as_value(),
            nupur::string::utf8_str(ruby, "second")?.as_value(),
            nupur::string::utf8_str(ruby, "third")?.as_value(),
        ];
        nupur::rb::method::yield_values(ruby, vals)?;
    }
    Ok(n)
}

/// Yield `1, {k: 2}`: a trailing Hash, which goes as a positional argument.
fn yield_hash_last(ruby: &Ruby) -> Result<Value, Error> {
    let h = nupur::build::hash(ruby)?;
    nupur::build::aset(
        h,
        nupur::build::symbol(ruby, "k")?,
        nupur::build::int(ruby, 2)?,
    )?;
    let vals = [nupur::build::int(ruby, 1)?.as_value(), h.as_value()];
    nupur::rb::method::yield_values(ruby, vals)
}

/// Yield no values at all; what the block answered.
fn yield_nothing(ruby: &Ruby) -> Result<Value, Error> {
    nupur::rb::method::yield_values(ruby, [])
}

/// Yield once and drop what came back: the trampoline must still resume an
/// exit.
fn drop_exit(ruby: &Ruby) {
    nupur::rb::method::yield_dropping_error_for_test(ruby);
}

/* ---- Strings ---- */

fn read_error<P>(e: ReadError<P>) -> Error {
    match e {
        ReadError::Refused(_) => Error::new(Builtin::ArgumentError, "nupur: holds a NUL"),
        ReadError::TooLong => Error::new(Builtin::RangeError, "nupur: too long"),
        ReadError::NotUtf8 => Error::new(Builtin::ArgumentError, "nupur: not UTF-8"),
        ReadError::NoUtf8Form => Error::new(Builtin::ArgumentError, "nupur: no UTF-8 form"),
        ReadError::Oom => Error::new(Builtin::NoMemoryError, "nupur: out of memory"),
        ReadError::Raised(e) => e,
    }
}

/// Raises Ruby's own class `n` of the builtins past the first ten.
fn raise_builtin(_: &Ruby, n: Value) -> Result<Value, Error> {
    let class = match integer_arg(n)?.to_u64()? {
        0 => Builtin::KeyError,
        1 => Builtin::IndexError,
        2 => Builtin::FrozenError,
        3 => Builtin::ThreadError,
        4 => Builtin::StopIteration,
        _ => Builtin::ZeroDivisionError,
    };
    Err(Error::new(class, "nupur: raised by name"))
}

/// `s` read as checked UTF-8 with no NUL, and made a new String.
fn read_text(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let s = string_arg(s)?;
    let copy =
        nupur::string::read_utf8(ruby, s, |b| b.contains(&0).then_some(())).map_err(read_error)?;
    Ok(nupur::string::utf8_str(ruby, copy.as_str())?.as_value())
}

/// `s`'s bytes, whatever they are, made a UTF-8 String unchecked.
fn trusting_str(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let bytes = nupur::string::read_bytes(string_arg(s)?)?;
    Ok(nupur::string::utf8_str_trusting(ruby, &bytes)?.as_value())
}

/// `s` read under a cap of `max` bytes of UTF-8.
fn read_capped(ruby: &Ruby, s: Value, max: Value) -> Result<i64, Error> {
    let s = string_arg(s)?;
    let max = integer_arg(max)?.to_u64()?;
    let max = usize::try_from(max).unwrap_or(usize::MAX);
    let copy = nupur::string::read_utf8_within(ruby, s, max, |_| None::<()>).map_err(read_error)?;
    Ok(i64::try_from(copy.as_str().len()).unwrap_or(i64::MAX))
}

/// What `to_utf8` made of `s`, strictly: `:as_is`, `:transcoded` or
/// `:fault`.
fn transcode_kind(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let s = string_arg(s)?;
    let kind = match nupur::string::to_utf8(ruby, s, None, Unconvertible::Raise)? {
        Transcode::AsIs(_) => "as_is",
        Transcode::Transcoded(_) => "transcoded",
        Transcode::Fault(_) => "fault",
    };
    Ok(nupur::build::symbol(ruby, kind)?.as_value())
}

/// A String of `n` bytes written in place.
fn filled(ruby: &Ruby, n: Value) -> Result<Value, Error> {
    let n = usize::try_from(integer_arg(n)?.to_u64()?).unwrap_or(0);
    let s = nupur::string::utf8_str_filled(ruby, n, |out| {
        for _ in 0..n {
            out.push(b"a");
        }
        Ok(())
    })?;
    Ok(s.as_value())
}

/// `s`'s bytes as they are, in a new ASCII-8BIT String: `read_bytes` into
/// `binary_str`, whatever `s`'s encoding.
fn binary_copy(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let bytes = nupur::string::read_bytes(string_arg(s)?)?;
    Ok(nupur::string::binary_str(ruby, &bytes)?.as_value())
}

/// `"abcd"` from two slices, or (`short`) a total the slices fall short of,
/// which is an internal error.
fn slices(ruby: &Ruby, short: bool) -> Result<Value, Error> {
    let parts: [&[u8]; 2] = [b"ab", b"cd"];
    let total = if short { 5 } else { 4 };
    Ok(nupur::string::utf8_str_from_slices(ruby, parts.into_iter(), total)?.as_value())
}

/* ---- arguments, Hashes, the GVL ---- */

static KW_A: nupur::args::Keyword = nupur::args::Keyword::new(c"a");
static KW_B: nupur::args::Keyword = nupur::args::Keyword::new(c"b");

/// `kw(a: x)`: keyword `a`, or nil.
fn kw(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    Ok(Kwargs::scan(ruby, args)?
        .only(ruby, [&KW_A])?
        .value(&KW_A)?
        .unwrap_or_else(|| ruby.qnil()))
}

/// `kw_only(a:, b:)`: refuses any other keyword, then answers `a`.
fn kw_only(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let kw = Kwargs::scan(ruby, args)?;
    let kw = kw.only(ruby, [&KW_A, &KW_B])?;
    Ok(kw.value(&KW_A)?.unwrap_or_else(|| ruby.qnil()))
}

static KW_A_AGAIN: nupur::args::Keyword = nupur::args::Keyword::new(c"a");

/// `kw_twice(a:)`: `a` declared by two statics, read through the second.
fn kw_twice(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let kw = Kwargs::scan(ruby, args)?.only(ruby, [&KW_A, &KW_A_AGAIN])?;
    Ok(kw.value(&KW_A_AGAIN)?.unwrap_or_else(|| ruby.qnil()))
}

/// `kw_undeclared(a:)`: declares `a`, then reads `b` - the method's own
/// mistake, which Nupur answers with an internal error.
fn kw_undeclared(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let kw = Kwargs::scan(ruby, args)?.only(ruby, [&KW_A])?;
    Ok(kw.value(&KW_B)?.unwrap_or_else(|| ruby.qnil()))
}

/// One required argument and one optional: how many were given.
fn shape(ruby: &Ruby, args: &[Value]) -> Result<i64, Error> {
    let a = nupur::args::scan(ruby, args, Shape::positional(1, 1))?;
    Ok(if a.optional(0).is_some() { 2 } else { 1 })
}

/// The Hashes of `hashes` (at most 8) walked in one `foreach_seq`, each
/// step yielded as `(0, i, nil)` at a Hash's begin, `(1, k, v)` for a pair
/// and `(2, i, nil)` at its end; a falsy answer stops the walk. How many
/// Hashes it walked whole.
fn walk_seq(ruby: &Ruby, hashes: Value) -> Result<usize, Error> {
    let a = RArray::from_value(hashes).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    /* On the stack, where the GC sees them. */
    let mut run = [nupur::build::hash(ruby)?; 8];
    let n = a.len().min(run.len());
    for (i, slot) in run.iter_mut().enumerate().take(n) {
        *slot =
            RHash::from_value(a.entry(i)).ok_or_else(|| nupur::rb::error::type_error("a Hash"))?;
    }
    let int = |i: usize| -> Result<Value, Error> {
        let i = i64::try_from(i).map_err(|_| nupur::rb::error::type_error("an index"))?;
        Ok(nupur::build::int(ruby, i)?.as_value())
    };
    nupur::hash::foreach_seq(ruby, &run[..n], |step| {
        let vals = match step {
            nupur::hash::Step::Begin(i) => [int(0)?, int(i)?, ruby.qnil()],
            nupur::hash::Step::Pair(k, v) => [int(1)?, k, v],
            nupur::hash::Step::End(i) => [int(2)?, int(i)?, ruby.qnil()],
        };
        Ok(nupur::rb::method::yield_values(ruby, vals)?.to_bool())
    })
}

/// `h`'s pairs, as an Array of `[k, v]`.
fn pairs(ruby: &Ruby, h: Value) -> Result<Value, Error> {
    let h = RHash::from_value(h).ok_or_else(|| nupur::rb::error::type_error("a Hash"))?;
    let out: RArray = nupur::build::ary(ruby, h.len())?;
    nupur::hash::each_pair(ruby, h, |k, v| {
        let pair = nupur::build::ary(ruby, 2)?;
        nupur::build::push(pair, k)?;
        nupur::build::push(pair, v)?;
        nupur::build::push(out, pair)
    })?;
    Ok(out.as_value())
}

/// `0 + 1 + ... + (n - 1)`, summed with the GVL released.
/// Spins with the GVL released for `ms` milliseconds, asking its `Cancel`
/// as it goes and giving up when asked: how many runs it took to spin the
/// whole time - more than one when a request delivered nothing (a
/// `Thread#wakeup`, a held-back `Thread#raise`) and the layer ran it again.
fn spin_cancellable(ruby: &Ruby, ms: Value) -> Result<u64, Error> {
    let ms = integer_arg(ms)?.to_u64()?;
    let mut runs = 0_u64;
    let whole = nupur::gvl::without_gvl_cancellable(ruby, |cancel| {
        runs += 1;
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            if cancel.requested() {
                return false;
            }
            std::hint::spin_loop();
        }
        true
    })?;
    Ok(if whole { runs } else { 0 })
}

fn sum_without_gvl(ruby: &Ruby, n: Value) -> Result<u64, Error> {
    let n = integer_arg(n)?.to_u64()?;
    nupur::gvl::without_gvl(ruby, move || (0..n).sum::<u64>())
}

/// `Ok` unfrozen, Ruby's `FrozenError` frozen.
fn frozen_check(_: &Ruby, v: Value) -> Result<(), Error> {
    v.check_frozen()
}

/// Raises an `ArgumentError` whose message is formatted - `v` worded into
/// it - so its bytes are held on the heap: the one allocation an `Error`
/// makes, which the OOM sweep fails.
fn raise_formatted(_: &Ruby, v: Value) -> Result<Value, Error> {
    Err(nupur::rb::error::arg_error(format_args!(
        "nupur: refused {}",
        nupur::describe::Describe(v)
    )))
}

/// `ary << v`, through `build::push`: a frozen Array is refused.
fn push_onto(_: &Ruby, ary: Value, v: Value) -> Result<(), Error> {
    let a = RArray::from_value(ary).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    nupur::build::push(a, v)
}

/// The hidden ivar `__members__` of `obj`: a Struct class's is Ruby's own
/// hidden Array, which `ivar_get` answers as nil.
fn struct_members_ivar(ruby: &Ruby, obj: Value) -> Result<Value, Error> {
    static MEMBERS: nupur::rb::HiddenIdConst = nupur::rb::HiddenIdConst::new(c"__members__");
    let id = MEMBERS.get(ruby)?;
    Ok(nupur::rb::object::ivar_get(obj, id))
}

static EXTRA: nupur::rb::OwnedIdConst = nupur::rb::OwnedIdConst::new(c"extra");

/// Set the hidden ivar `kept` of `obj` to `v`, and read it back.
fn set_kept_ivar(ruby: &Ruby, obj: Value, v: Value) -> Result<Value, Error> {
    static KEPT: nupur::rb::OwnedIdConst = nupur::rb::OwnedIdConst::new(c"kept");
    let id = KEPT.get(ruby)?;
    nupur::rb::object::ivar_set(obj, id, v)?;
    Ok(nupur::rb::object::ivar_get(obj, id))
}

/// The hidden ivar `kept` of `obj` read by its bare spelling - a
/// `HiddenId`, which is not the `OwnedId` of that spelling `set_kept_ivar`
/// writes under.
fn bare_kept_ivar(ruby: &Ruby, obj: Value) -> Result<Value, Error> {
    static KEPT: nupur::rb::HiddenIdConst = nupur::rb::HiddenIdConst::new(c"kept");
    let id = KEPT.get(ruby)?;
    Ok(nupur::rb::object::ivar_get(obj, id))
}

/// `m::name`, by `Module::const_get`, for a name past ASCII.
fn const_of(ruby: &Ruby, m: Value, name: Value) -> Result<Value, Error> {
    let m = nupur::rb::RModule::from_value(m)
        .ok_or_else(|| nupur::rb::error::type_error("a Module"))?;
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    #[cfg_attr(
        dylint_lib = "nupur_lints",
        expect(runs_callers_ruby, reason = "the spec's own module, its constant set")
    )]
    m.const_get(ruby, name.as_str())
}

/// A Range's ends and whether it excludes its end, and what it selects of
/// `count` elements (`[beg, end, excl, [start, len] | nil]`).
fn range_parts(ruby: &Ruby, r: Value, count: Value) -> Result<Value, Error> {
    let r =
        nupur::rb::Range::from_value(r).ok_or_else(|| nupur::rb::error::type_error("a Range"))?;
    let count = nupur::rb::Integer::from_value(count)
        .ok_or_else(|| nupur::rb::error::type_error("a count"))?
        .to_i64()?;
    let count = usize::try_from(count).map_err(|_| nupur::rb::error::type_error("a count"))?;
    let (beg, end, excl) = r.values()?;
    let slice = match r.beg_len(count)? {
        Some((start, len)) => {
            let start = nupur::build::int(ruby, i64::try_from(start).unwrap_or(0))?;
            let len = nupur::build::int(ruby, i64::try_from(len).unwrap_or(0))?;
            nupur::build::ary_from(ruby, &[start.as_value(), len.as_value()])?.as_value()
        }
        None => ruby.qnil(),
    };
    Ok(nupur::build::ary_from(ruby, &[beg, end, ruby.boolean(excl), slice])?.as_value())
}

/// `m::name`, a class under `sup`, by `Module::define_class`.
fn class_under(ruby: &Ruby, m: Value, name: Value, sup: Value) -> Result<Value, Error> {
    use nupur::rb::class::Module;
    let m = nupur::rb::RModule::from_value(m)
        .ok_or_else(|| nupur::rb::error::type_error("a Module"))?;
    let sup = nupur::rb::RClass::from_value(sup)
        .ok_or_else(|| nupur::rb::error::type_error("a Class"))?;
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    Ok(m.define_class(name.as_str(), sup)?.as_value())
}

/// `recv.size` and `m::Name`, each by an ID interned once: `call_method_id`
/// and `const_get_id`, read twice, and the second read's Symbol kept.
fn by_id(ruby: &Ruby, recv: Value, m: Value) -> Result<Value, Error> {
    static SIZE: nupur::rb::call::IdConst = nupur::rb::call::IdConst::new(c"size");
    static NAME: nupur::rb::call::IdConst = nupur::rb::call::IdConst::new(c"Name");
    let m = nupur::rb::RModule::from_value(m)
        .ok_or_else(|| nupur::rb::error::type_error("a Module"))?;
    let size = SIZE.get(ruby)?;
    let name = NAME.get(ruby)?;
    /* Read twice: the first makes the Symbol, the second reads it kept. */
    let (first, second) = (SIZE.symbol(ruby)?, SIZE.symbol(ruby)?);
    #[cfg_attr(
        dylint_lib = "nupur_lints",
        expect(runs_callers_ruby, reason = "the spec's own receiver, and its module")
    )]
    let (n, c) = (
        nupur::rb::call::call_method_id(recv, size, &[])?,
        nupur::rb::class::Module::const_get_id(m, name)?,
    );
    nupur::build::ary_from(
        ruby,
        &[n, c, ruby.boolean(first.as_value().is(second.as_value()))],
    )
    .map(|a| a.as_value())
}

/// Define a module function `name` on `m`: a name past ASCII is refused.
fn define_named(ruby: &Ruby, m: Value, name: Value) -> Result<(), Error> {
    let m = nupur::rb::RModule::from_value(m)
        .ok_or_else(|| nupur::rb::error::type_error("a Module"))?;
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    m.define_module_function(name.as_str(), function!(booleans, 0))
}

/* ---- immediates and numbers ---- */

/// `[true, false]`, from `Ruby::qtrue` and `Ruby::qfalse`.
fn booleans(ruby: &Ruby) -> Result<Value, Error> {
    let out: RArray = nupur::build::ary(ruby, 2)?;
    nupur::build::push(out, ruby.qtrue())?;
    nupur::build::push(out, ruby.qfalse())?;
    Ok(out.as_value())
}

/// `n` through `Integer::to_usize`: a negative `n`, or one past a `usize`,
/// is `RangeError`.
fn usize_of(_: &Ruby, n: Value) -> Result<usize, Error> {
    integer_arg(n)?.to_usize()
}

/// The bits of `x` through `Float::to_f64`, so the spec compares them
/// exactly (a NaN, a -0.0).
fn f64_bits_of(_: &Ruby, x: Value) -> Result<u64, Error> {
    let x = Float::from_value(x).ok_or_else(|| nupur::rb::error::type_error("a Float"))?;
    Ok(x.to_f64().to_bits())
}

/* ---- classes, Integers, Symbols ---- */

/// The name of the builtin class `v` is an instance of exactly - its header's
/// class, so a subclass's instance and one with a singleton class are
/// neither - or nil.
fn exact_class(ruby: &Ruby, v: Value) -> Result<Value, Error> {
    let classes = [
        ("Array", ruby.class_array()),
        ("Float", ruby.class_float()),
        ("Hash", ruby.class_hash()),
        ("Integer", ruby.class_integer()),
        ("String", ruby.class_string()),
        ("Symbol", ruby.class_symbol()),
    ];
    for (name, class) in classes {
        if v.has_class(class) {
            return Ok(nupur::build::symbol(ruby, name)?.as_value());
        }
    }
    Ok(ruby.qnil())
}

/// `n`'s decimal digits, through `Integer::to_decimal`.
fn decimal_of(ruby: &Ruby, n: Value) -> Result<Value, Error> {
    Ok(integer_arg(n)?.to_decimal(ruby)?.as_value())
}

/// The Integer the bytes of `s` spell, through `build::int_from_decimal`.
fn int_from_decimal(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let bytes = nupur::string::read_bytes(string_arg(s)?)?;
    Ok(nupur::build::int_from_decimal(ruby, &bytes)?.as_value())
}

/// A Symbol's name, through `Symbol::name`.
fn symbol_name(_: &Ruby, s: Value) -> Result<Value, Error> {
    let sym = Symbol::from_value(s).ok_or_else(|| nupur::rb::error::type_error("a Symbol"))?;
    Ok(sym.name()?.as_value())
}

/* ---- calling a method ---- */

static TO_S: nupur::rb::call::IdConst = nupur::rb::call::IdConst::new(c"to_s");

/// `recv.public_send(name, *rest)`, through `rb::call::public_method`.
fn send_public(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let a = nupur::args::scan(
        ruby,
        args,
        Shape {
            rest: true,
            ..Shape::positional(2, 0)
        },
    )?;
    let name = nupur::string::read_utf8(ruby, string_arg(a.required(1))?, |_| None::<()>)
        .map_err(read_error)?;
    let cname = std::ffi::CString::new(name.as_str())
        .map_err(|_| nupur::rb::error::arg_error("a name with a NUL"))?;
    let id = nupur::rb::Id::intern(ruby, &cname)?;
    nupur::rb::call::public_method(a.required(0), id, a.rest())
}

/// Whether `recv` responds to `to_s` publicly, through `IdConst` and
/// `rb::call::responds_to`.
fn responds_to_s(ruby: &Ruby, recv: Value) -> Result<bool, Error> {
    let id = TO_S.get(ruby)?;
    nupur::rb::call::responds_to(recv, id)
}

/// Whether `Object` holds the constant `name`, through `Module::const_defined`.
fn object_const_defined(ruby: &Ruby, name: Value) -> Result<bool, Error> {
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    ruby.class_object().const_defined(ruby, name.as_str())
}

/// A wrapped objects' class `name` under `Object`, through
/// `Module::define_data_class`: refused for a name already defined.
fn object_data_class(ruby: &Ruby, name: Value) -> Result<Value, Error> {
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    let class = ruby
        .class_object()
        .define_data_class(ruby, name.as_str(), None)?;
    Ok(class.as_value())
}

/// `abi::check_undefined` over the path `outer::name`.
fn check_undefined(ruby: &Ruby, outer: Value, name: Value) -> Result<Value, Error> {
    let outer =
        nupur::string::read_utf8(ruby, string_arg(outer)?, |_| None::<()>).map_err(read_error)?;
    let name =
        nupur::string::read_utf8(ruby, string_arg(name)?, |_| None::<()>).map_err(read_error)?;
    nupur::abi::check_undefined(ruby, &[outer.as_str(), name.as_str()])?;
    Ok(ruby.qnil())
}

/* ---- numbers and collections built without a call each ---- */

/// The Float of the bits `bits`, through `build::float` - a flonum built
/// from its bits, a heap Float otherwise.
fn float_of_bits(ruby: &Ruby, bits: Value) -> Result<Value, Error> {
    let bits = integer_arg(bits)?.to_u64()?;
    Ok(nupur::build::float(ruby, f64::from_bits(bits))?.as_value())
}

/// `n` read as an `i64` and made again through `build::int` - a Fixnum
/// built from its bits, a Bignum otherwise.
fn int_of(ruby: &Ruby, n: Value) -> Result<Value, Error> {
    let n = integer_arg(n)?.to_i64()?;
    Ok(nupur::build::int(ruby, n)?.as_value())
}

/// `n` read as a `u64` and made again through `build::uint` (a `u64`'s
/// `IntoValue`, as `build::uint` is crate-private), as `int_of`.
fn uint_of(_: &Ruby, n: Value) -> Result<u64, Error> {
    integer_arg(n)?.to_u64()
}

/// `[a, b, c]` through `build::ary_from`, then `d, e` through `ary_cat`.
fn ary_bulk(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let a = nupur::build::ary_from(ruby, args.get(..3).unwrap_or_default())?;
    nupur::build::ary_cat(a, args.get(3..).unwrap_or_default())?;
    Ok(a.as_value())
}

/* ---- reading a String in place, and a value's kind ---- */

/// The byte sum of `s`, read through `with_bytes`.
fn lent_sum(_: &Ruby, s: Value) -> Result<u64, Error> {
    let s = string_arg(s)?;
    Ok(s.with_bytes(|b| b.iter().map(|&x| u64::from(x)).sum()))
}

/// `[length, appended]`: the length read under `with_locked_bytes`, and
/// whether `block`, run with the lock held, could append to `s` - it must
/// not, so the spec's block raises and this answers the error.
fn locked_len(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let s = string_arg(s)?;
    let n = s.with_locked_bytes(|b| b.len())?;
    let inner = s.with_locked_bytes(|_| nupur::rb::method::yield_value(ruby, s.as_value()))?;
    let out = nupur::build::ary(ruby, 2)?;
    nupur::build::push(out, nupur::build::int(ruby, i64::try_from(n).unwrap_or(0))?)?;
    nupur::build::push(out, inner?)?;
    Ok(out.as_value())
}

/// Whether Ruby holds `s` to be UTF-8, through `scanned_utf8`.
fn knows_utf8(_: &Ruby, s: Value) -> Result<bool, Error> {
    string_arg(s)?.scanned_utf8()
}

/// `s`'s encoding's name, through `Encoding::of` and `name`.
fn encoding_of(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let name = nupur::encoding::Encoding::of(string_arg(s)?).name();
    Ok(nupur::string::utf8_str(ruby, &String::from_utf8_lossy(name))?.as_value())
}

/// The name of the encoding Ruby knows by `name` (`Encoding::find`), or nil.
fn find_encoding(ruby: &Ruby, name: Value) -> Result<Value, Error> {
    let bytes = nupur::string::read_bytes(string_arg(name)?)?;
    match nupur::encoding::Encoding::find(ruby, &bytes)? {
        Some(e) => {
            Ok(nupur::string::utf8_str(ruby, &String::from_utf8_lossy(e.name()))?.as_value())
        }
        None => Ok(ruby.qnil()),
    }
}

/// The name of `v` taken as an encoding (`encoding::to_encoding`): an
/// Encoding or a name.
fn encoding_named(ruby: &Ruby, v: Value) -> Result<Value, Error> {
    let e = nupur::encoding::to_encoding(ruby, v)?;
    Ok(nupur::string::utf8_str(ruby, &String::from_utf8_lossy(e.name()))?.as_value())
}

/// `v`'s kind, through `Value::kind`, as a Symbol.
fn kind_of(ruby: &Ruby, v: Value) -> Result<Value, Error> {
    use nupur::rb::Kind;
    let k = match v.kind() {
        Kind::Nil => "nil",
        Kind::True => "true",
        Kind::False => "false",
        Kind::Fixnum(_) => "fixnum",
        Kind::Bignum(_) => "bignum",
        Kind::Float(_) => "float",
        Kind::String(_) => "string",
        Kind::Symbol(_) => "symbol",
        Kind::Array(_) => "array",
        Kind::Hash(_) => "hash",
        Kind::Other => "other",
    };
    Ok(nupur::build::symbol(ruby, k)?.as_value())
}

/* ---- a wrapped object made hidden, and a derived type ---- */

struct Revealed {
    n: i64,
}

impl Payload for Revealed {
    type Access = Shared;
}

static REVEALED: TypedType<Revealed, 1> = TypedType::base(c"NupurTest::Revealed");
static REVEALED_CLASS: RbConst<DataClass> = RbConst::new();

/* Its objects are `REVEALED`'s too. */
static REVEALED_DERIVED: TypedType<Revealed, 1> =
    TypedType::derived(c"NupurTest::RevealedDerived", &REVEALED);
static REVEALED_DERIVED_CLASS: RbConst<DataClass> = RbConst::new();

/// `Revealed.new(n, v, extra)`: an object holding `n`, keeping `v` in its
/// slot, made through `wrap_hidden` with `extra` in a hidden ivar.
fn revealed_new(ruby: &Ruby, n: Value, v: Value, extra: Value) -> Result<Value, Error> {
    let id = EXTRA.get(ruby)?;
    let made = REVEALED.wrap_hidden(
        ruby,
        Birth::new(
            REVEALED_CLASS.defined(ruby)?,
            Revealed {
                n: integer_arg(n)?.to_i64()?,
            },
            [v],
        ),
        &[(id, extra)],
        |_, _| Ok(()),
    )?;
    Ok(made.value())
}

/// `RevealedDerived.new(n, v)`: an object of the derived type.
fn revealed_derived_new(ruby: &Ruby, n: Value, v: Value) -> Result<Value, Error> {
    let made = REVEALED_DERIVED.wrap(
        ruby,
        Birth::new(
            REVEALED_DERIVED_CLASS.defined(ruby)?,
            Revealed {
                n: integer_arg(n)?.to_i64()?,
            },
            [v],
        ),
    )?;
    Ok(made.value())
}

/// `#extra`: the hidden ivar `new` wrote.
fn revealed_extra(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let id = EXTRA.get(ruby)?;
    Ok(nupur::rb::object::ivar_get(
        REVEALED.check(this)?.value(),
        id,
    ))
}

fn revealed_n(_: &Ruby, this: Value) -> Result<i64, Error> {
    Ok(REVEALED.check(this)?.data().n)
}

fn revealed_held(_: &Ruby, this: Value) -> Result<Value, Error> {
    Ok(REVEALED.check(this)?.root::<0>())
}

/* ---- a wrapped object shared between Ractors ---- */

static SHARED: TypedType<Revealed, 1> = TypedType::shareable(c"NupurTest::Shared");
static SHARED_CLASS: RbConst<DataClass> = RbConst::new();
static SHARED_DERIVED: TypedType<Revealed, 1> =
    TypedType::derived(c"NupurTest::SharedDerived", &SHARED);
static SHARED_DERIVED_CLASS: RbConst<DataClass> = RbConst::new();

/// `Shared.new(n, v)`: a shareable object keeping `v`, which must be
/// shareable already.
fn shared_new(ruby: &Ruby, n: Value, v: Value) -> Result<Value, Error> {
    let made = SHARED.wrap(
        ruby,
        Birth::new(
            SHARED_CLASS.defined(ruby)?,
            Revealed {
                n: integer_arg(n)?.to_i64()?,
            },
            [v],
        ),
    )?;
    Ok(made.value())
}

/// `Shared.hidden_new(n, v, extra)`: as `new`, through `wrap_hidden`, with
/// `extra` in a hidden ivar.
fn shared_hidden_new(ruby: &Ruby, n: Value, v: Value, extra: Value) -> Result<Value, Error> {
    let id = EXTRA.get(ruby)?;
    let made = SHARED.wrap_hidden(
        ruby,
        Birth::new(
            SHARED_CLASS.defined(ruby)?,
            Revealed {
                n: integer_arg(n)?.to_i64()?,
            },
            [v],
        ),
        &[(id, extra)],
        |_, _| Ok(()),
    )?;
    Ok(made.value())
}

/// `SharedDerived.new(n, v)`: an object of a type deriving from `Shared`.
fn shared_derived_new(ruby: &Ruby, n: Value, v: Value) -> Result<Value, Error> {
    let made = SHARED_DERIVED.wrap(
        ruby,
        Birth::new(
            SHARED_DERIVED_CLASS.defined(ruby)?,
            Revealed {
                n: integer_arg(n)?.to_i64()?,
            },
            [v],
        ),
    )?;
    Ok(made.value())
}

fn shared_n(_: &Ruby, this: Value) -> Result<i64, Error> {
    Ok(SHARED.check(this)?.data().n)
}

fn shared_held(_: &Ruby, this: Value) -> Result<Value, Error> {
    Ok(SHARED.check(this)?.root::<0>())
}

fn shared_extra(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let id = EXTRA.get(ruby)?;
    Ok(nupur::rb::object::ivar_get(SHARED.check(this)?.value(), id))
}

/// A Hash filled through `build::HashFill`: `pairs` (a flat Array of keys
/// and values) in batches of `batch` pairs, then `[k, v]` alone, yielding
/// the count held before it is shown - with nothing able to reach it.
fn hash_filled(ruby: &Ruby, pairs: Value, batch: Value) -> Result<Value, Error> {
    let pairs =
        RArray::from_value(pairs).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    let batch = usize::try_from(integer_arg(batch)?.to_u64()?)
        .unwrap_or(1)
        .clamp(1, 16)
        * 2;
    /* On the stack, where the GC sees it: a batch at a time. */
    let mut buf = [ruby.qnil(); 32];
    let mut fill = nupur::build::HashFill::new(ruby);
    let mut i = 0;
    while i < pairs.len() {
        let n = batch.min(pairs.len() - i);
        for (j, slot) in buf.iter_mut().take(n).enumerate() {
            *slot = pairs.entry(i + j);
        }
        fill.insert_pairs(buf.get(..n).unwrap_or_default())?;
        i += n;
    }
    fill.aset(nupur::build::symbol(ruby, "last")?, ruby.qtrue())?;
    let held = nupur::build::int(ruby, i64::try_from(fill.len()).unwrap_or(-1))?;
    nupur::rb::method::yield_value(ruby, held.as_value())?;
    Ok(fill.finish()?.as_value())
}

/// `texts` (an Array of at most 8 Strings) made again, as UTF-8 Strings,
/// by `string::utf8_strs_trusting`: one protected call for all of them.
fn strs_made(ruby: &Ruby, texts: Value) -> Result<Value, Error> {
    let texts =
        RArray::from_value(texts).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    let n = texts.len().min(8);
    /* Each String's bytes, copied out first: a borrow of a String's bytes
     * cannot be held across the call that makes the others. */
    let mut bufs = [[0u8; 16]; 8];
    let mut lens = [0usize; 8];
    for i in 0..n {
        let s = nupur::rb::RString::from_value(texts.entry(i))
            .ok_or_else(|| nupur::rb::error::type_error("a String"))?;
        let bytes = nupur::string::read_bytes(s)?;
        let k = bytes.len().min(16);
        if let (Some(buf), Some(len)) = (bufs.get_mut(i), lens.get_mut(i)) {
            buf.get_mut(..k)
                .unwrap_or_default()
                .copy_from_slice(bytes.get(..k).unwrap_or_default());
            *len = k;
        }
    }
    let mut views: [&[u8]; 8] = [&[]; 8];
    for ((v, buf), &len) in views.iter_mut().zip(&bufs).zip(&lens) {
        *v = buf.get(..len).unwrap_or_default();
    }
    /* On the stack, where the GC sees them. */
    let mut made = [ruby.qnil(); 8];
    nupur::string::utf8_strs_trusting(
        ruby,
        views.get(..n).unwrap_or_default(),
        made.get_mut(..n).unwrap_or_default(),
    )?;
    Ok(nupur::build::ary_from(ruby, made.get(..n).unwrap_or_default())?.as_value())
}

/// `[a.is(b), a.identity_hash == b.identity_hash]`: Ruby's `equal?`, and
/// whether the identity hashes agree.
fn same_object(ruby: &Ruby, a: Value, b: Value) -> Result<Value, Error> {
    let pair = [
        ruby.boolean(a.is(b)),
        ruby.boolean(a.identity_hash() == b.identity_hash()),
    ];
    Ok(nupur::build::ary_from(ruby, &pair)?.as_value())
}

/// How deep a Rust recursion of `frame`-byte frames goes before a
/// `stack::StackGuard` answers "low": it stops there, rather than overflow.
fn stack_guard_depth(ruby: &Ruby, frame: Value) -> Result<Value, Error> {
    fn down<const B: usize>(g: &mut nupur::stack::StackGuard, depth: u64) -> u64 {
        let pad = core::hint::black_box([0u8; B]);
        if g.low() || depth >= 10_000_000 {
            return depth;
        }
        let d = down::<B>(g, depth + 1);
        core::hint::black_box(&pad);
        d
    }
    let mut g = nupur::stack::StackGuard::new(ruby);
    let depth = match integer_arg(frame)?.to_i64()? {
        64 => down::<64>(&mut g, 0),
        1024 => down::<1024>(&mut g, 0),
        _ => down::<8192>(&mut g, 0),
    };
    Ok(nupur::build::int(ruby, i64::try_from(depth).unwrap_or(-1))?.as_value())
}

/// `stack::clear_below` asked for `bytes` near the end of the stack: 40
/// frames of 1KB above the depth where a `StackGuard` answers "low", so
/// the clearing goes down to Ruby's margin and must stop there, rather than
/// run the stack out. Answers the depth it was asked at.
fn stack_clear_deep(ruby: &Ruby, bytes: Value) -> Result<Value, Error> {
    fn down(g: &mut nupur::stack::StackGuard, depth: u64) -> u64 {
        let pad = core::hint::black_box([0u8; 1024]);
        if g.low() || depth >= 10_000_000 {
            return depth;
        }
        let d = down(g, depth + 1);
        core::hint::black_box(&pad);
        d
    }
    fn to(ruby: &Ruby, at: u64, bytes: usize, depth: u64) {
        let pad = core::hint::black_box([0u8; 1024]);
        if depth >= at {
            nupur::stack::clear_below(ruby, bytes);
            return;
        }
        to(ruby, at, bytes, depth + 1);
        core::hint::black_box(&pad);
    }
    let bytes = usize::try_from(integer_arg(bytes)?.to_u64()?).unwrap_or(usize::MAX);
    let low = down(&mut nupur::stack::StackGuard::new(ruby), 0);
    let at = low.saturating_sub(40);
    to(ruby, at, bytes, 0);
    Ok(nupur::build::int(ruby, i64::try_from(at).unwrap_or(-1))?.as_value())
}

/// `programs` (an Array of programs, each an Array of steps such as
/// `["str", "a"]`, `["array", 2]` or `["hash", 1, true]`) run in turn on one
/// `machine::Machine`: `[values, stops]`, the values left on its stack, bottom
/// first, and each run's stop (`nil`, or the step a duplicate stopped at).
fn machine_run(ruby: &Ruby, programs: Value) -> Result<Value, Error> {
    let programs =
        RArray::from_value(programs).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    let mut m = nupur::machine::Machine::new(ruby);
    let stops = nupur::build::ary(ruby, 0)?;
    for p in 0..programs.len() {
        let prog = RArray::from_value(programs.entry(p))
            .ok_or_else(|| nupur::rb::error::type_error("a program"))?;
        let n = prog.len();
        /* Each step's name and text, read first: owned bytes, no values. */
        let mut names: Vec<Vec<u8>> = Vec::new();
        let mut texts: Vec<Vec<u8>> = Vec::new();
        for i in 0..n {
            let step = RArray::from_value(prog.entry(i))
                .ok_or_else(|| nupur::rb::error::type_error("a step"))?;
            let name = nupur::rb::RString::from_value(step.entry(0))
                .ok_or_else(|| nupur::rb::error::type_error("a step name"))?;
            names.push(nupur::string::read_bytes(name)?);
            let text = match nupur::rb::RString::from_value(step.entry(1)) {
                Some(t) => nupur::string::read_bytes(t)?,
                None => Vec::new(),
            };
            texts.push(text);
        }
        /* A program of at most 16 steps, its buffer not cleared. */
        let mut ops: nupur::machine::Program<'_, 16, 16> = nupur::machine::Program::new();
        for (i, (name, text)) in names.iter().zip(&texts).enumerate() {
            let step = RArray::from_value(prog.entry(i))
                .ok_or_else(|| nupur::rb::error::type_error("a step"))?;
            let arg = step.entry(1);
            let count = || -> Result<u32, Error> {
                u32::try_from(integer_arg(arg)?.to_u64()?)
                    .map_err(|_| nupur::rb::error::arg_error("a count past u32"))
            };
            let unique = step.entry(2).to_bool();
            use nupur::machine::Op;
            let op = match name.as_slice() {
                b"value" => Op::Value(arg),
                /* A value that is no step: kept by the program, in order. */
                b"put" => {
                    if !ops.value(arg) {
                        return Err(nupur::rb::error::arg_error("a program past 16 values"));
                    }
                    continue;
                }
                b"str" => Op::Str(text),
                b"interned" => Op::Interned(text),
                b"symbol" => Op::Symbol(text),
                b"array" => Op::Array(count()?),
                b"hash" => Op::Hash {
                    pairs: count()?,
                    unique,
                },
                b"freeze" => Op::Freeze,
                _ => return Err(nupur::rb::error::arg_error("an unknown step")),
            };
            if !ops.push(op) {
                return Err(nupur::rb::error::arg_error("a program past 16 steps"));
            }
        }
        let stopped = m.run(&ops)?;
        let stop = match stopped {
            None => ruby.qnil(),
            Some(nupur::machine::Stopped::Duplicate { op }) => {
                nupur::build::int(ruby, i64::try_from(op).unwrap_or(-1))?.as_value()
            }
        };
        nupur::build::push(stops, stop)?;
    }
    /* Popped top first, then put bottom first. */
    let popped = nupur::build::ary(ruby, m.len())?;
    while !m.is_empty() {
        nupur::build::push(popped, m.pop()?)?;
    }
    let values = nupur::build::ary(ruby, popped.len())?;
    for i in (0..popped.len()).rev() {
        nupur::build::push(values, popped.entry(i))?;
    }
    Ok(nupur::build::ary_from(ruby, &[values.as_value(), stops.as_value()])?.as_value())
}

/// A Hash of `pairs` (a flat Array of at most 16 pairs) made whole by
/// `HashFill::finish_with`, with no batch before it.
fn hash_whole(ruby: &Ruby, pairs: Value) -> Result<Value, Error> {
    let pairs =
        RArray::from_value(pairs).ok_or_else(|| nupur::rb::error::type_error("an Array"))?;
    /* On the stack, where the GC sees it. */
    let mut buf = [ruby.qnil(); 32];
    let n = pairs.len().min(buf.len());
    for (j, slot) in buf.iter_mut().take(n).enumerate() {
        *slot = pairs.entry(j);
    }
    let fill = nupur::build::HashFill::new(ruby);
    Ok(fill
        .finish_with(buf.get(..n).unwrap_or_default())?
        .as_value())
}

/* ---- Init ---- */

static INTERNAL: RbConst<ExceptionClass> = RbConst::new();

fn check(ruby: &Ruby) -> Result<(), Error> {
    nupur::abi::check_running_api("nupur_test", "rake nupur:spec")?;
    nupur::abi::check_raise_state(ruby)
}

fn init(ruby: &Ruby) -> Result<(), Error> {
    // The no-unwind check's control (`rake no_unwind`): the check build only.
    #[cfg(nupur_no_unwind)]
    nupur::no_unwind::self_test();
    /* Every method below may be called from any Ractor: the specs run some
     * in several at once. */
    nupur::rb::method::declare_ractor_safe(ruby);
    // The OOM sweep's answers (`rake oom`): the injection build only.
    #[cfg(feature = "alloc-inject")]
    oom::install();
    let m = ruby.define_module("NupurTest")?;
    oom::define(m)?;
    let internal = m.define_error("InternalError", ruby.exception_exception())?;
    INTERNAL.set(internal)?;
    nupur::rb::error::INTERNAL_ERROR.set(internal)?;

    let revealed = m.define_data_class(ruby, "Revealed", None)?;
    REVEALED_CLASS.set(revealed)?;
    revealed.define_singleton_method("new", function!(revealed_new, 3))?;
    revealed.define_method("n", method!(revealed_n, 0))?;
    revealed.define_method("held", method!(revealed_held, 0))?;
    revealed.define_method("extra", method!(revealed_extra, 0))?;
    let revealed_derived = m.define_data_class(ruby, "RevealedDerived", Some(revealed))?;
    REVEALED_DERIVED_CLASS.set(revealed_derived)?;
    revealed_derived.define_singleton_method("new", function!(revealed_derived_new, 2))?;

    let shared = m.define_data_class(ruby, "Shared", None)?;
    SHARED_CLASS.set(shared)?;
    shared.define_singleton_method("new", function!(shared_new, 2))?;
    shared.define_singleton_method("hidden_new", function!(shared_hidden_new, 3))?;
    shared.define_method("n", method!(shared_n, 0))?;
    shared.define_method("held", method!(shared_held, 0))?;
    shared.define_method("extra", method!(shared_extra, 0))?;
    let shared_derived = m.define_data_class(ruby, "SharedDerived", Some(shared))?;
    SHARED_DERIVED_CLASS.set(shared_derived)?;
    shared_derived.define_singleton_method("new", function!(shared_derived_new, 2))?;

    let tabled = m.define_data_class(ruby, "Tabled", None)?;
    TABLED_CLASS.set(tabled)?;
    tabled.define_singleton_method("new", function!(tabled_new, 0))?;
    tabled.define_method("[]=", method!(tabled_set, 2))?;
    tabled.define_method("[]", method!(tabled_get, 1))?;

    let point = m.define_data_class(ruby, "Point", None)?;
    POINT_CLASS.set(point)?;
    point.define_singleton_method("new", function!(point_new, 3))?;
    point.define_method("to_a", method!(point_to_a, 0))?;
    let shared_point = m.define_data_class(ruby, "SharedPoint", None)?;
    SHARED_POINT_CLASS.set(shared_point)?;
    shared_point.define_singleton_method("new", function!(shared_point_new, 3))?;
    shared_point.define_method("to_a", method!(shared_point_to_a, 0))?;

    let holder = m.define_data_class(ruby, "Holder", None)?;
    HOLDER_CLASS.set(holder)?;
    holder.define_singleton_method("new", function!(holder_new, 1))?;
    holder.define_method("held", method!(holder_held, 0))?;
    holder.define_method("bump", method!(holder_bump, 0))?;
    holder.define_method("report", method!(holder_report, 1))?;

    document::define(ruby, m)?;

    let placed = m.define_data_class(ruby, "Placed", None)?;
    PLACED_CLASS.set(placed)?;
    placed.define_singleton_method("new", function!(placed_new, 0))?;
    placed.define_singleton_method("dropped_at?", function!(placed_dropped_at, 1))?;
    placed.define_method("addr", method!(placed_addr, 0))?;

    m.define_module_function("echo", function!(echo, 1))?;
    m.define_module_function("wording_of", function!(wording_of, 0))?;
    m.define_module_function("arg_error", function!(arg_error, 0))?;
    m.define_module_function("panic_in", function!(panic_in, 2))?;
    m.define_module_function("yield_each", function!(yield_each, 1))?;
    m.define_module_function("yield_triples", function!(yield_triples, 1))?;
    m.define_module_function("yield_strings", function!(yield_strings, 1))?;
    m.define_module_function("yield_nothing", function!(yield_nothing, 0))?;
    m.define_module_function("yield_hash_last", function!(yield_hash_last, 0))?;
    m.define_module_function("drop_exit", function!(drop_exit, 0))?;
    m.define_module_function("read_text", function!(read_text, 1))?;
    m.define_module_function("raise_builtin", function!(raise_builtin, 1))?;
    m.define_module_function("trusting_str", function!(trusting_str, 1))?;
    m.define_module_function("read_capped", function!(read_capped, 2))?;
    m.define_module_function("transcode_kind", function!(transcode_kind, 1))?;
    m.define_module_function("filled", function!(filled, 1))?;
    m.define_module_function("slices", function!(slices, 1))?;
    m.define_module_function("binary_copy", function!(binary_copy, 1))?;
    m.define_module_function("kw", function!(kw, -1))?;
    m.define_module_function("kw_only", function!(kw_only, -1))?;
    m.define_module_function("kw_twice", function!(kw_twice, -1))?;
    m.define_module_function("kw_undeclared", function!(kw_undeclared, -1))?;
    m.define_module_function("shape", function!(shape, -1))?;
    m.define_module_function("pairs", function!(pairs, 1))?;
    m.define_module_function("spin_cancellable", function!(spin_cancellable, 1))?;
    m.define_module_function("sum_without_gvl", function!(sum_without_gvl, 1))?;
    m.define_module_function("frozen_check", function!(frozen_check, 1))?;
    m.define_module_function("raise_formatted", function!(raise_formatted, 1))?;
    m.define_module_function("push_onto", function!(push_onto, 2))?;
    m.define_module_function("hash_filled", function!(hash_filled, 2))?;
    m.define_module_function("hash_whole", function!(hash_whole, 1))?;
    m.define_module_function("strs_made", function!(strs_made, 1))?;
    m.define_module_function("same_object", function!(same_object, 2))?;
    m.define_module_function("machine_run", function!(machine_run, 1))?;
    m.define_module_function("walk_seq", function!(walk_seq, 1))?;
    m.define_module_function("stack_guard_depth", function!(stack_guard_depth, 1))?;
    m.define_module_function("stack_clear_deep", function!(stack_clear_deep, 1))?;
    m.define_module_function("struct_members_ivar", function!(struct_members_ivar, 1))?;
    m.define_module_function("set_kept_ivar", function!(set_kept_ivar, 2))?;
    m.define_module_function("bare_kept_ivar", function!(bare_kept_ivar, 1))?;
    m.define_module_function("const_of", function!(const_of, 2))?;
    m.define_module_function("range_parts", function!(range_parts, 2))?;
    m.define_module_function("class_under", function!(class_under, 3))?;
    m.define_module_function("by_id", function!(by_id, 2))?;
    m.define_module_function("define_named", function!(define_named, 2))?;
    m.define_module_function("booleans", function!(booleans, 0))?;
    m.define_module_function("usize_of", function!(usize_of, 1))?;
    m.define_module_function("f64_bits_of", function!(f64_bits_of, 1))?;
    m.define_module_function("exact_class", function!(exact_class, 1))?;
    m.define_module_function("decimal_of", function!(decimal_of, 1))?;
    m.define_module_function("int_from_decimal", function!(int_from_decimal, 1))?;
    m.define_module_function("symbol_name", function!(symbol_name, 1))?;
    m.define_module_function("send_public", function!(send_public, -1))?;
    m.define_module_function("float_of_bits", function!(float_of_bits, 1))?;
    m.define_module_function("int_of", function!(int_of, 1))?;
    m.define_module_function("uint_of", function!(uint_of, 1))?;
    m.define_module_function("lent_sum", function!(lent_sum, 1))?;
    m.define_module_function("locked_len", function!(locked_len, 1))?;
    m.define_module_function("empty_array", function!(empty_array, 1))?;
    m.define_module_function("knows_utf8", function!(knows_utf8, 1))?;
    m.define_module_function("kind_of", function!(kind_of, 1))?;
    m.define_module_function("encoding_of", function!(encoding_of, 1))?;
    m.define_module_function("find_encoding", function!(find_encoding, 1))?;
    m.define_module_function("encoding_named", function!(encoding_named, 1))?;
    m.define_module_function("ary_bulk", function!(ary_bulk, -1))?;
    m.define_module_function("responds_to_s", function!(responds_to_s, 1))?;
    m.define_module_function("object_const_defined", function!(object_const_defined, 1))?;
    m.define_module_function("object_data_class", function!(object_data_class, 1))?;
    m.define_module_function("check_undefined", function!(check_undefined, 2))?;
    Ok(())
}

nupur::init!(Init_nupur_test, check, init);
