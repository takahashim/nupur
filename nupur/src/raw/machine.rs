//! A [`Machine`](crate::machine::Machine)'s program run: every step in one
//! protected call, each checked against the stack as it runs.

use super::*;
use crate::machine::Op;
use crate::machine::SMALL;
use nupur_sys::value_stack::ValueStack;

/// Why a run stopped before its last step.
#[derive(Clone, Copy)]
pub(crate) enum Halt {
    /// A unique Hash came out with fewer keys than pairs: a key repeated.
    Duplicate,
    /// A Hash's key was not one Ruby hashes in C ([`crate::rb::value::plain_key`]).
    NotPlainKey,
    /// A step the stack does not allow: `"a machine step that {_}"`.
    Refused(&'static str),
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

/// Where a run left the stack's top, and the step it stopped at, if it
/// stopped.
#[derive(Clone, Copy)]
pub(crate) struct Ran {
    pub(crate) top: usize,
    pub(crate) halted: Option<(usize, Halt)>,
}

const NOT_HELD: Halt = Halt::Refused("takes values the stack does not hold");
const PAST: Halt = Halt::Refused("pushes past the stack");

/// The stack as a run holds it: its buffer and slots as last read, and the
/// values on it.
struct On<'s> {
    st: &'s mut Option<ValueStack>,
    base: *mut nupur_sys::value::Value,
    cap: usize,
    top: usize,
}

impl On<'_> {
    /// Room for `k` more on top, the buffer read again if it moved.
    #[inline(always)]
    fn room(&mut self, inside: &nupur_sys::protect::Protected, k: usize) -> Result<(), Halt> {
        let need = self.top.checked_add(k).ok_or(PAST)?;
        if need > self.cap {
            self.spill(inside, need)?;
        }
        Ok(())
    }

    /// Room for `need` values: the Array grown, or made - twice the small
    /// buffer at the least - and the values on top copied into it.
    #[inline(never)]
    fn spill(&mut self, inside: &nupur_sys::protect::Protected, need: usize) -> Result<(), Halt> {
        match self.st {
            Some(st) => {
                if !st.grow(inside, need) {
                    return Err(PAST);
                }
                (self.base, self.cap) = st.parts();
            }
            None => {
                if need > nupur_sys::value_stack::MAX {
                    return Err(PAST);
                }
                let st = self.st.insert(ValueStack::new(
                    inside,
                    need.max(self.cap.saturating_mul(2)),
                ));
                let (base, cap) = st.parts();
                // SAFETY: `top <= cap` of either: the values on the small
                // buffer, every one written, into the Array's, unprotected
                // (plain stores); the two are apart.
                unsafe { core::ptr::copy_nonoverlapping(self.base.cast_const(), base, self.top) };
                (self.base, self.cap) = (base, cap);
            }
        }
        Ok(())
    }

    /// The first of the `n` values on top.
    #[inline(always)]
    fn take(&self, n: usize) -> Result<usize, Halt> {
        self.top.checked_sub(n).ok_or(NOT_HELD)
    }

    /// Push `v`.
    #[inline(always)]
    fn push(
        &mut self,
        inside: &nupur_sys::protect::Protected,
        v: nupur_sys::value::Value,
    ) -> Result<(), Halt> {
        self.room(inside, 1)?;
        // SAFETY: `top < cap`, inside the buffer.
        unsafe { self.base.add(self.top).write(v) };
        self.top += 1;
        Ok(())
    }

    /// Push `src`, by a copy.
    #[inline(always)]
    fn give(&mut self, inside: &nupur_sys::protect::Protected, src: &[Value]) -> Result<(), Halt> {
        let k = src.len();
        self.room(inside, k)?;
        // SAFETY: `top + k <= cap`, inside the buffer, which `src` - the
        // program's - is no part of; a `Value` is laid out as the `Value`
        // of `nupur_sys`. Copied four, then two, then one at a time: sizes
        // the compiler knows, no call to `memcpy`.
        unsafe {
            let (mut from, mut to, mut left) = (
                src.as_ptr().cast::<nupur_sys::value::Value>(),
                self.base.add(self.top),
                k,
            );
            while left >= 4 {
                core::ptr::copy_nonoverlapping(from, to, 4);
                (from, to, left) = (from.add(4), to.add(4), left - 4);
            }
            if left >= 2 {
                core::ptr::copy_nonoverlapping(from, to, 2);
                (from, to, left) = (from.add(2), to.add(2), left - 2);
            }
            if left == 1 {
                to.write(from.read());
            }
        }
        self.top += k;
        Ok(())
    }
}

/// Run `code` over `stack`, holding `top` values, in one protected call:
/// each step pushes a value it makes or makes one of values it pops, as
/// [`Op`] says. Each is checked before it is taken - its values are on the
/// stack, the stack grows no further than [`MAX`](nupur_sys::value_stack::MAX),
/// a text's length fits a `long` - and one that fails stops the run there,
/// the steps before it done. The stack is made by the first run.
///
/// No Ruby code runs: every step is a C call that allocates and calls no
/// method (a key that would have its `#hash` called stops the run first).
pub(crate) fn run_ops(
    ruby: &Ruby,
    code: Code<'_, '_>,
    small: &mut crate::slots::Slots<Value, SMALL>,
    stack: &mut Option<ValueStack>,
    top: usize,
) -> Result<Ran, Error> {
    let gvl = ruby.sys();
    use nupur_sys::raising as c;
    let Code { ops, takes, values } = code;
    /* A pointer, as the closure must be `Copy`. */
    let on_small = stack.is_none();
    let stack = core::ptr::from_mut(stack);
    /* A `MaybeUninit<Value>` is laid out as `nupur_sys`'s `Value`; only
     * the slots below the top, every one written, are read. */
    let small_slots = core::ptr::from_mut(small);
    let (buf, init) = small.parts_mut();
    /* A stack shaped past what was written: refused, never read. */
    if on_small && top > init {
        return Ok(Ran {
            top: 0,
            halted: Some((0, NOT_HELD)),
        });
    }
    let (small, small_cap) = (
        buf.as_mut_ptr().cast::<nupur_sys::value::Value>(),
        buf.len(),
    );
    let ran: Ran = call_allocating(gvl, |inside| {
        // SAFETY: under the GVL (`inside`); Ruby's UTF-8 lives for the process.
        let utf8 = nupur_sys::non_raising::utf8_encoding(inside.ruby());
        // SAFETY: the machine's, lent for the call; nothing else reaches it
        // while the run goes.
        let stack = unsafe { &mut *stack };
        /* The values on the small buffer until they outgrow it, then on
         * the Array. */
        let (base, cap) = match stack {
            Some(st) => st.parts(),
            None => (small, small_cap),
        };
        if top > cap {
            return Ran {
                top: 0,
                halted: Some((0, NOT_HELD)),
            };
        }
        let mut on = On {
            st: stack,
            base,
            cap,
            top,
        };
        /* The next of `values` to go on the stack. */
        let mut next = 0usize;
        for i in 0..=ops.len() {
            let stepped = (|| -> Result<(), Halt> {
                let k = match takes.get(i) {
                    Some(&k) => usize::try_from(k).unwrap_or(usize::MAX),
                    /* After the last step: the values left. */
                    None => values.len().saturating_sub(next),
                };
                if k > 0 {
                    let Some(src) = next.checked_add(k).and_then(|end| values.get(next..end))
                    else {
                        return Err(Halt::Refused("takes values the program does not hold"));
                    };
                    on.give(inside, src)?;
                    next += k;
                }
                let Some(&op) = ops.get(i) else {
                    return Ok(());
                };
                /* The values from `from` on, as the C array the calls take. */
                // SAFETY (each use): `from <= top <= cap`, inside the buffer.
                let ptr = |on: &On<'_>, from: usize| unsafe { on.base.add(from).cast_const() };
                // SAFETY: each call is one of the C API's, inside the
                // protection, on values the stack holds, texts whose lengths
                // fit a `long`, and pointers to `n` values below `top`, read
                // before the call; the buffer moves only by `room`.
                let made = unsafe {
                    match op {
                        Op::Value(v) => v.as_sys(),
                        Op::Str(t) => {
                            let b = nupur_sys::c_args::CBytes::new(t)
                                .ok_or(Halt::Refused("makes a string too large"))?;
                            c::rb_utf8_str_new(inside, b).as_value()
                        }
                        Op::Interned(t) => {
                            let b = nupur_sys::c_args::CBytes::new(t)
                                .ok_or(Halt::Refused("makes a string too large"))?;
                            c::rb_enc_interned_str(inside, b, utf8).as_value()
                        }
                        Op::Symbol(t) => {
                            let b = nupur_sys::c_args::CBytes::new(t)
                                .ok_or(Halt::Refused("makes a string too large"))?;
                            let id = c::rb_intern3(inside, b, utf8);
                            c::rb_id2sym(inside, id).as_value()
                        }
                        Op::Array(n) => {
                            let n = usize::try_from(n).map_err(|_| NOT_HELD)?;
                            let from = on.take(n)?;
                            let vals =
                                nupur_sys::c_args::CValues::from_raw_parts(ptr(&on, from), n)
                                    .ok_or(Halt::Refused("makes an Array too large"))?;
                            let a = c::rb_ary_new_from_values(inside, vals);
                            on.top = from;
                            a.as_value()
                        }
                        Op::Hash { pairs, unique } => {
                            let n = usize::try_from(pairs)
                                .ok()
                                .and_then(|p| p.checked_mul(2))
                                .ok_or(NOT_HELD)?;
                            let from = on.take(n)?;
                            let pairs =
                                nupur_sys::c_args::CPairs::from_raw_parts(ptr(&on, from), n)
                                    .ok_or(Halt::Refused("makes a Hash too large"))?;
                            let hs = c::rb_hash_new_of_pairs(
                                inside,
                                nupur_sys::int::capacity(n / 2),
                                pairs,
                            )
                            .map_err(|_| Halt::NotPlainKey)?;
                            on.top = from;
                            if unique && nupur_sys::non_raising::hash_len(hs) != n / 2 {
                                /* Pushed, as the run stops. */
                                on.push(inside, hs.as_value())?;
                                return Err(Halt::Duplicate);
                            }
                            hs.as_value()
                        }
                        Op::Freeze => {
                            let Some(at) = on.top.checked_sub(1) else {
                                return Err(Halt::Refused("freezes no value"));
                            };
                            c::rb_obj_freeze(inside, on.base.add(at).read());
                            return Ok(());
                        }
                    }
                };
                on.push(inside, made)
            })();
            if let Err(halt) = stepped {
                return Ran {
                    top: on.top,
                    halted: Some((i, halt)),
                };
            }
        }
        Ran {
            top: on.top,
            halted: None,
        }
    })?;
    // SAFETY: while the values are on the small buffer, every slot below
    // the top a run leaves is written: those below the top it started from
    // were, and it writes each slot it pushes to. Once on the Array, the
    // small buffer is not read again.
    if stack_is_small(stack) {
        unsafe { (*small_slots).set_init(ran.top) };
    }
    Ok(ran)
}

/// Whether the machine's values are still on its small buffer.
fn stack_is_small(stack: *mut Option<ValueStack>) -> bool {
    // SAFETY: the machine's, lent for the run, which is over.
    unsafe { (*stack).is_none() }
}
