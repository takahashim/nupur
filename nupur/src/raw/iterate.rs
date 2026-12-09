//! Calling a block and walking a Hash.

use super::*;

/// `rb_yield`: runs the caller's block - Ruby code, which can raise, `break`,
/// `throw` or `return`. Every one of those comes back as `Err` (the
/// non-exception exits as the jump `rb_protect` caught), and is raised again
/// at the method's return, so it reaches the block's caller as it left.
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "rb_yield: the wrapper `rb::method::yield_value` is, and its callers allow it"
    )
)]
pub(crate) fn yield_value(_: &Ruby, v: Value) -> Result<Value, Error> {
    let v = v.as_sys();
    let out = call(|inside| unsafe { nupur_sys::raising::rb_yield(inside, v) })?;
    Ok(Value::from_sys(out))
}

/// `rb_yield_values2`: [`yield_value`] with `vals` as the block's separate
/// arguments - what `yield a, b, c` passes, where one Array would be a single
/// argument the block destructures (and a lambda would refuse). Every value
/// is positional: a trailing Hash is never keywords. The block's exits come
/// back as `Err`, as [`yield_value`]'s.
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "rb_yield_values2: the wrapper `rb::method::yield_values` is, and its callers allow it"
    )
)]
pub(crate) fn yield_values<const N: usize>(_: &Ruby, vals: [Value; N]) -> Result<Value, Error> {
    /* `N` is a constant, so this folds away; the check stays for the rule
     * that a C integer is made only through a checked conversion. */
    let argc = c_len(N, "too many values to yield")?;
    /* `Value` is transparent over `VALUE`, so the array is the C array. It is
     * this frame's own, taken by value, so it is on the stack, where the GC's
     * scan sees the values, until `rb_yield_values2` returns: wherever the
     * caller kept them, the C call never reads them from a heap buffer. */
    let argv = vals.as_ptr().cast::<nupur_sys::value::Value>();
    let out = call(|inside| unsafe { nupur_sys::raising::rb_yield_values2(inside, argc, argv) })?;
    Ok(Value::from_sys(out))
}

/// [`yield_value`], and what the block's exit or exception came back as
/// DROPPED (`rb::method::yield_dropping_error_for_test`).
#[doc(hidden)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "the test hook's block, which is the point of it"
    )
)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        discarded_ruby_error,
        reason = "dropping the block's exit is what the test hook is for"
    )
)]
pub(crate) fn yield_dropping_error_for_test(ruby: &Ruby) {
    let _ = yield_value(ruby, ruby.qnil());
}

/// `rb_hash_foreach` over `h`, `visit` answering after each pair whether to
/// go on. Raises `RuntimeError` when the Hash is changed in a way the walk
/// cannot survive (a key added or the table rehashed).
///
/// `visit` is Rust called from C, inside `rb_hash_foreach`'s frames, so a
/// panic in it must not unwind into them: it is latched here - the walk
/// stops - and resumed once the C frames are gone. It never raises either:
/// it answers `false` and the caller keeps its own error.
pub(crate) fn hash_foreach(
    h: RHash,
    visit: &mut dyn FnMut(Value, Value) -> bool,
) -> Result<(), Error> {
    struct Walk<'a> {
        visit: &'a mut dyn FnMut(Value, Value) -> bool,
        latch: crate::caught::PanicLatch,
    }
    unsafe extern "C" fn each(
        k: nupur_sys::value::Value,
        v: nupur_sys::value::Value,
        arg: *mut c_void,
    ) -> c_int {
        const CONTINUE: c_int = nupur_sys::st_retval::ST_CONTINUE as c_int;
        const STOP: c_int = nupur_sys::st_retval::ST_STOP as c_int;
        crate::no_unwind::must_not_unwind::<crate::no_unwind::HashEach, _>(|| {
            // SAFETY: `arg` is the `Walk` `hash_foreach` passed, live for the
            // walk; `k` and `v` are the Hash's, live while it is walked.
            let walk = unsafe { &mut *(arg as *mut Walk<'_>) };
            let (k, v) = (Value::from_sys(k), Value::from_sys(v));
            let visit = &mut walk.visit;
            if walk.latch.guard(false, || visit(k, v)) {
                CONTINUE
            } else {
                STOP
            }
        })
    }
    let mut walk = Walk {
        visit,
        latch: crate::caught::PanicLatch::new(),
    };
    let (h, arg) = (h.as_sys(), (&mut walk as *mut Walk<'_>).cast::<c_void>());
    let walked = call(|inside| unsafe {
        nupur_sys::raising::rb_hash_foreach(inside, h, each, arg);
    });
    /* Out of the C frames: safe to unwind from here. */
    walk.latch.resume();
    walked.map(|_| ())
}

/// `rb_hash_foreach` over each of `hashes` in turn, in one protected call:
/// `visit` is told where each begins and ends (`Step::Begin`, `Step::End`)
/// and given its pairs, and answers whether to go on - `false` at a
/// `Begin` stops before that Hash. The Hashes walked whole, in order.
///
/// The begins and ends are visited from the walk's own loop, between the
/// `rb_hash_foreach` calls, never inside one; a raise (as `hash_foreach`'s:
/// the Hash changed under the walk, the walk nested past what Ruby counts)
/// comes from inside a call, after the pair callback returned, so it leaves
/// over the C frames and that loop's frame alone, which holds nothing to
/// drop. A panic in `visit` is latched, as `hash_foreach` latches one, and
/// resumed once the C frames are gone.
///
/// Generic in `visit`, so a begin and an end have it in place: each runs
/// what `visit` does for one, not through the frame of what it does for a
/// pair. The callback Ruby calls is not generic - it is one function,
/// proved not to unwind once (`no_unwind`) - and reaches `visit` for a pair
/// through a function made for it ([`pair_of`]).
pub(crate) fn hashes_foreach<F: FnMut(crate::hash::Step) -> bool>(
    _: &Ruby,
    hashes: &[RHash],
    visit: &mut F,
) -> Result<usize, Error> {
    use crate::hash::Step;
    struct Walk {
        /// The `&mut F` lent for the walk.
        visit: *mut c_void,
        /// [`pair_of`], for that `F`.
        pair: unsafe fn(*mut c_void, Value, Value) -> bool,
        latch: crate::caught::PanicLatch,
        stopped: bool,
    }
    /// `visit`, an `F`, given a pair.
    ///
    /// # Safety
    ///
    /// `visit` is the `&mut F` a walk was lent, with no other reference to
    /// it live.
    unsafe fn pair_of<F: FnMut(Step) -> bool>(visit: *mut c_void, k: Value, v: Value) -> bool {
        // SAFETY: the caller's.
        let visit = unsafe { &mut *visit.cast::<F>() };
        visit(Step::Pair(k, v))
    }
    unsafe extern "C" fn each(
        k: nupur_sys::value::Value,
        v: nupur_sys::value::Value,
        arg: *mut c_void,
    ) -> c_int {
        const CONTINUE: c_int = nupur_sys::st_retval::ST_CONTINUE as c_int;
        const STOP: c_int = nupur_sys::st_retval::ST_STOP as c_int;
        crate::no_unwind::must_not_unwind::<crate::no_unwind::HashEach, _>(|| {
            // SAFETY: `arg` is the `Walk` the loop passed, live for the walk,
            // which the loop does not touch until `rb_hash_foreach` returns;
            // `k` and `v` are the Hash's, live while it is walked.
            let walk = unsafe { &mut *arg.cast::<Walk>() };
            let (k, v) = (Value::from_sys(k), Value::from_sys(v));
            let (visit, pair) = (walk.visit, walk.pair);
            // SAFETY: `pair` is `pair_of` for the type `visit` points to,
            // and the loop holds no reference to it during the callback.
            if walk.latch.guard(false, || unsafe { pair(visit, k, v) }) {
                CONTINUE
            } else {
                walk.stopped = true;
                STOP
            }
        })
    }
    let mut walk = Walk {
        visit: core::ptr::from_mut(visit).cast::<c_void>(),
        pair: pair_of::<F>,
        latch: crate::caught::PanicLatch::new(),
        stopped: false,
    };
    let w = &mut walk as *mut Walk;
    let (base, n) = (hashes.as_ptr(), hashes.len());
    let walked = call(|inside| {
        let mut done = 0;
        for i in 0..n {
            /* Each step derives the walk afresh: none is held across a
             * `rb_hash_foreach`, whose callback derives its own. */
            let go = {
                // SAFETY: the `Walk` above, live for the call, and the `F`
                // it was lent; no other reference to either is live here.
                let (walk, visit) = unsafe { (&mut *w, &mut *(*w).visit.cast::<F>()) };
                walk.latch.guard(false, || visit(Step::Begin(i)))
            };
            if !go {
                break;
            }
            // SAFETY: `i < n`, the length of `hashes`, lent for the call.
            let h = unsafe { *base.add(i) };
            // SAFETY: a live Hash; `each` is given the `Walk`, as above.
            unsafe { nupur_sys::raising::rb_hash_foreach(inside, h.as_sys(), each, w.cast()) };
            // SAFETY: as above; the walk is over.
            let (walk, visit) = unsafe { (&mut *w, &mut *(*w).visit.cast::<F>()) };
            if walk.stopped || !walk.latch.guard(false, || visit(Step::End(i))) {
                break;
            }
            done = i + 1;
        }
        done
    });
    /* Out of the C frames: safe to unwind from here. */
    walk.latch.resume();
    walked
}
