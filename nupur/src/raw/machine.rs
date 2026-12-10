//! A [`Machine`](crate::machine::Machine)'s program run: every step in one
//! protected call, each checked against the stack as it runs.

use super::*;
use crate::machine::{Op, OPEN_MAX};
use crate::slots::Slots;

/// Why a run stopped before its last step.
#[derive(Clone, Copy)]
pub(crate) enum Halt {
    /// A unique Hash came out with fewer keys than pairs: a key repeated.
    Duplicate,
    /// A Hash's key was not one Ruby hashes in C ([`crate::rb::value::plain_key`]).
    NotPlainKey,
    /// `ArrayExtend` found no Array beneath its values.
    NotArray,
    /// A step the stack does not allow: `"a machine step that {_}"`.
    Refused(&'static str),
}

/// The machine's stack: its height and how many Hashes are open. A run
/// takes it and answers it as the steps left it. The open Hashes' slots,
/// innermost last, are the machine's, lent to the run and changed in
/// place: a run that raises partway leaves them as they stood then.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    pub(crate) top: usize,
    pub(crate) nopen: usize,
}

/// What a run runs: the steps; for each, how many of `values` - taken in
/// order - go on the stack before it; and those values, the ones a program
/// holds that need no making, pushed by a copy, not a step each. Those no
/// step takes are pushed after the last.
#[derive(Clone, Copy)]
pub(crate) struct Code<'a, 'o> {
    pub(crate) ops: &'a [Op<'o>],
    pub(crate) takes: &'a [u32],
    pub(crate) values: &'a [Value],
}

/// Where a run left the stack, and the step it stopped at, if it stopped.
#[derive(Clone, Copy)]
pub(crate) struct Ran {
    pub(crate) shape: Shape,
    pub(crate) halted: Option<(usize, Halt)>,
}

/// Run `ops` over `stack`, shaped as `shape` says, in one protected call:
/// each step pushes a value it makes or makes one of values it pops, as
/// [`Op`] says. Each is checked before it is taken - its values are on the
/// stack above the innermost open Hash, it pushes no value past the stack,
/// an open Hash is only extended or closed, a text's length fits a `long` -
/// and one that fails stops the run there, the steps before it done.
///
/// No Ruby code runs: every step is a C call that allocates and calls no
/// method (a key that would have its `#hash` called stops the run first).
/// `stack` is the caller's, on its stack, where the GC sees every value it
/// holds, those made by the run included.
pub(crate) fn run_ops<const N: usize>(
    ruby: &Ruby,
    hash_class: RClass,
    code: Code<'_, '_>,
    stack: &mut Slots<Value, N>,
    opens: &mut [usize; OPEN_MAX],
    shape: Shape,
) -> Result<Ran, Error> {
    let (buf, init) = stack.parts_mut();
    /* A stack shaped past what was written: refused, never read. */
    if shape.top > init {
        return Ok(Ran {
            shape,
            halted: Some((0, Halt::Refused("takes values the stack does not hold"))),
        });
    }
    let ran = run_in(ruby, hash_class, code, buf, opens, shape)?;
    // SAFETY: every slot below the top a run leaves is written: those below
    // the top it started from were, and it writes each slot it pushes to.
    unsafe { stack.set_init(ran.shape.top) };
    Ok(ran)
}

/// [`run_ops`] over the stack's slots, every one below `shape.top` written.
fn run_in(
    ruby: &Ruby,
    hash_class: RClass,
    code: Code<'_, '_>,
    stack: &mut [core::mem::MaybeUninit<Value>],
    opens: &mut [usize; OPEN_MAX],
    shape: Shape,
) -> Result<Ran, Error> {
    let gvl = ruby.sys();
    use nupur_sys::int::capacity;
    use nupur_sys::raising as c;
    use nupur_sys::value::Value as Sys;
    let Code { ops, takes, values } = code;
    let (code, n_ops) = (ops.as_ptr(), ops.len());
    /* A `MaybeUninit<Value>` is laid out as a `Value`; only the slots below
     * the top, every one written, are read. */
    let (base, cap) = (stack.as_mut_ptr().cast::<Value>(), stack.len());
    let hash_class = hash_class.proof();
    /* A pointer, as the closure must be `Copy`. */
    let opens = core::ptr::from_mut(opens);
    call_allocating(gvl, |inside| {
        // SAFETY: under the GVL (`inside`); Ruby's UTF-8 lives for the process.
        let utf8 = nupur_sys::non_raising::utf8_encoding(inside.ruby());
        // SAFETY: the machine's, lent for the call; nothing else reaches it
        // while the run goes.
        let opens = unsafe { &mut *opens };
        let Shape { mut top, mut nopen } = shape;
        const NOT_HELD: Halt = Halt::Refused("takes values the stack does not hold");
        /* The next of `values` to go on the stack. */
        let mut next = 0usize;
        /* `k` more of `values`, pushed: a copy, checked against both. */
        let give = |top: &mut usize, next: &mut usize, k: usize| -> Result<(), Halt> {
            let Some(src) = next.checked_add(k).and_then(|end| values.get(*next..end)) else {
                return Err(Halt::Refused("takes values the program does not hold"));
            };
            if top.checked_add(k).is_none_or(|end| end > cap) {
                return Err(Halt::Refused("pushes past the stack"));
            }
            /* Copied four values, then two, then one at a time: each of a
             * size the compiler knows, so none is a call to `memcpy`, which
             * a step's few values would each pay. */
            // SAFETY: `top + k <= cap`, inside `stack`, which `values` -
            // the program's - is no part of; `src` is `k` values. Each copy
            // below is within the `left` values not yet copied.
            unsafe {
                let (mut from, mut to, mut left) = (src.as_ptr(), base.add(*top), k);
                while left >= 4 {
                    core::ptr::copy_nonoverlapping(from, to, 4);
                    (from, to, left) = (from.add(4), to.add(4), left - 4);
                }
                if left >= 2 {
                    core::ptr::copy_nonoverlapping(from, to, 2);
                    (from, to, left) = (from.add(2), to.add(2), left - 2);
                }
                if left == 1 {
                    to.write(*from);
                }
            }
            *top += k;
            *next += k;
            Ok(())
        };
        /* The stack's value at `i`: bounds checked, never past. */
        let at = |top: usize, i: usize| -> Result<Sys, Halt> {
            if i >= cap || i >= top {
                return Err(NOT_HELD);
            }
            // SAFETY: `i < cap`, inside `stack`, lent for the call.
            Ok(unsafe { (*base.add(i)).as_sys() })
        };
        /* The values a step may take start above the innermost open Hash. */
        let floor = |opens: &[usize; OPEN_MAX], nopen: usize| {
            nopen
                .checked_sub(1)
                .and_then(|i| opens.get(i))
                .map_or(0, |&o| o + 1)
        };
        /* The first of the `n` values on top, above `floor`. */
        let take = |top: usize, n: u32, floor: usize| -> Result<(usize, usize), Halt> {
            let n = usize::try_from(n).map_err(|_| NOT_HELD)?;
            match top.checked_sub(n) {
                Some(from) if from >= floor => Ok((from, n)),
                _ => Err(NOT_HELD),
            }
        };
        let pairs_at = |top: usize, pairs: u32, floor: usize| -> Result<(usize, usize), Halt> {
            let (from, n) = take(top, pairs.checked_mul(2).ok_or(NOT_HELD)?, floor)?;
            for k in (from..top).step_by(2) {
                if !crate::rb::value::plain_key(Value::from_sys(at(top, k)?)) {
                    return Err(Halt::NotPlainKey);
                }
            }
            Ok((from, n))
        };
        /* The text, refused unless its length is a `long`. */
        let fits = |t: &[u8]| -> Result<(), Halt> {
            if fits_long(t.len()) {
                Ok(())
            } else {
                Err(Halt::Refused("makes a string too large"))
            }
        };
        /* The values from `from` on, as the C array the calls take. */
        // SAFETY (each use): `from <= top <= cap`, inside `stack`.
        let ptr = |from: usize| unsafe { base.add(from).cast::<Sys>().cast_const() };
        for i in 0..n_ops {
            // SAFETY: `i < n_ops`, the length of `ops`, lent for the call.
            let op = unsafe { *code.add(i) };
            let k = takes
                .get(i)
                .map_or(0, |&k| usize::try_from(k).unwrap_or(usize::MAX));
            if k > 0 {
                if let Err(halt) = give(&mut top, &mut next, k) {
                    return Ran {
                        shape: Shape { top, nopen },
                        halted: Some((i, halt)),
                    };
                }
            }
            let fl = floor(opens, nopen);
            /* What the step makes to push, or `None`, having changed the
             * stack in place. */
            // SAFETY: each call is one of the C API's, inside the protection,
            // on values the stack holds, texts whose lengths fit a `long`,
            // and pointers to `n` values below `top`.
            let stepped: Result<Option<Sys>, Halt> = (|| unsafe {
                Ok(match op {
                    Op::Value(v) => Some(v.as_sys()),
                    Op::Str(t) => {
                        let b = nupur_sys::c_args::CBytes::new(t)
                            .ok_or(Halt::Refused("makes a string too large"))?;
                        Some(c::rb_utf8_str_new(inside, b).as_value())
                    }
                    Op::Interned(t) => {
                        fits(t)?;
                        let b = nupur_sys::c_args::CBytes::new(t)
                            .ok_or(Halt::Refused("makes a string too large"))?;
                        Some(c::rb_enc_interned_str(inside, b, utf8).as_value())
                    }
                    Op::Symbol(t) => {
                        fits(t)?;
                        let b = nupur_sys::c_args::CBytes::new(t)
                            .ok_or(Halt::Refused("makes a string too large"))?;
                        let id = c::rb_intern3(inside, b, utf8);
                        Some(c::rb_id2sym(inside, id).as_value())
                    }
                    Op::Int(n) => Some(c::rb_ll2inum(inside, n).as_value()),
                    Op::Float(f) => Some(c::rb_float_new(inside, f).as_value()),
                    Op::Array(n) => {
                        let (from, n) = take(top, n, fl)?;
                        let vals = nupur_sys::c_args::CValues::from_raw_parts(ptr(from), n)
                            .ok_or(Halt::Refused("makes an Array too large"))?;
                        let a = c::rb_ary_new_from_values(inside, vals);
                        top = from;
                        Some(a.as_value())
                    }
                    Op::ArrayExtend(n) => {
                        let (from, n) = take(top, n, fl + 1)?;
                        let a = at(top, from - 1)?;
                        let Some(arr) = crate::rb::RArray::from_value(Value::from_sys(a)) else {
                            return Err(Halt::NotArray);
                        };
                        let vals = nupur_sys::c_args::CValues::from_raw_parts(ptr(from), n)
                            .ok_or(Halt::Refused("makes an Array too large"))?;
                        if c::rb_ary_cat(inside, arr.proof(), vals).is_none() {
                            return Err(Halt::Refused("extends a frozen Array"));
                        }
                        top = from;
                        None
                    }
                    Op::Hash { pairs, unique } | Op::HashOpen { pairs, unique } => {
                        let open = matches!(op, Op::HashOpen { .. });
                        if open && nopen >= OPEN_MAX {
                            return Err(Halt::Refused("opens more Hashes than a machine keeps"));
                        }
                        let (from, n) = pairs_at(top, pairs, fl)?;
                        let hs = c::rb_hash_new_capa(inside, capacity(n / 2));
                        let h = hs.as_value();
                        // `n` is twice the pairs: even.
                        let pairs = nupur_sys::c_args::CPairs::from_raw_parts(ptr(from), n)
                            .ok_or(Halt::Refused("makes a Hash too large"))?;
                        c::rb_hash_bulk_insert(inside, pairs, hs);
                        // SAFETY: `from < cap`: the slot of a value it held.
                        base.add(from).write(Value::from_sys(h));
                        top = from + 1;
                        if open {
                            nupur_sys::non_raising::rb_obj_hide(h);
                            if let Some(slot) = opens.get_mut(nopen) {
                                *slot = from;
                                nopen += 1;
                            }
                        }
                        if unique && nupur_sys::non_raising::hash_len(hs) != n / 2 {
                            return Err(Halt::Duplicate);
                        }
                        None
                    }
                    Op::HashExtend { pairs, unique } => {
                        if nopen == 0 || top < fl {
                            return Err(Halt::Refused("extends no open Hash"));
                        }
                        let (from, n) = pairs_at(top, pairs, fl)?;
                        if from != fl {
                            return Err(Halt::Refused("extends no open Hash"));
                        }
                        let h = at(top, fl - 1)?;
                        /* Found a Hash once, for the sizes before and after. */
                        let Some(hs) = nupur_sys::non_raising::Hsh::new(h) else {
                            return Err(Halt::Refused("extends no open Hash"));
                        };
                        let before = nupur_sys::non_raising::hash_len(hs);
                        let pairs = nupur_sys::c_args::CPairs::from_raw_parts(ptr(from), n)
                            .ok_or(Halt::Refused("makes a Hash too large"))?;
                        c::rb_hash_bulk_insert(inside, pairs, hs);
                        top = from;
                        if unique && nupur_sys::non_raising::hash_len(hs) != before + n / 2 {
                            return Err(Halt::Duplicate);
                        }
                        None
                    }
                    Op::HashClose => {
                        if nopen == 0 || top != fl {
                            return Err(Halt::Refused("closes no open Hash"));
                        }
                        c::rb_obj_reveal(inside, at(top, fl - 1)?, hash_class);
                        nopen -= 1;
                        None
                    }
                    Op::Freeze => {
                        if top <= fl {
                            return Err(Halt::Refused("freezes no value"));
                        }
                        c::rb_obj_freeze(inside, at(top, top - 1)?);
                        None
                    }
                })
            })();
            let halt = match stepped {
                Ok(None) => continue,
                Ok(Some(v)) if top < cap => {
                    // SAFETY: `top < cap`, inside `stack`.
                    unsafe { base.add(top).write(Value::from_sys(v)) };
                    top += 1;
                    continue;
                }
                Ok(Some(_)) => Halt::Refused("pushes past the stack"),
                Err(h) => h,
            };
            return Ran {
                shape: Shape { top, nopen },
                halted: Some((i, halt)),
            };
        }
        /* The values after the last step. */
        let rest = values.len().saturating_sub(next);
        if let Err(halt) = give(&mut top, &mut next, rest) {
            return Ran {
                shape: Shape { top, nopen },
                halted: Some((n_ops, halt)),
            };
        }
        Ran {
            shape: Shape { top, nopen },
            halted: None,
        }
    })
}
