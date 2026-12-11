//! The functions Ruby calls into the extension: a method's trampoline, and
//! the extension's `Init_` body - each the one place the GVL's token is made
//! from nothing, and the one place a failure is raised.
//!
//! A trampoline is this module's own `extern "C"` function, generic over the
//! method's body ([`Fixed`], [`Argv`]) and handed to Ruby as a [`MethodFn`]:
//! no Rust code can call it, so the token it makes proves that Ruby called
//! in. The body answers its result or how to [`Leave`]; the raise (a
//! `longjmp`) or the resumed exit comes after the body has returned, with
//! nothing owned on the frames it leaves.
//!
//! [`MethodFn`]: crate::c_args::MethodFn

#![allow(unsafe_code)]

use core::ffi::c_int;

use rb_sys::VALUE;

use crate::protect::PendingExit;
use crate::value::{Ruby, Value};

/// How an entry leaves when it fails.
pub enum Leave {
    /// Raise this exception (`rb_exc_raise`). A value that is not an
    /// exception object is raised as a `TypeError` in its place.
    Raise(Value),
    /// Resume this non-local exit (`rb_jump_tag`).
    Resume(PendingExit),
}

/// A method of fixed arity `K`: its body, run by this module's trampoline
/// with the GVL's token, the receiver and the `K` arguments Ruby passed.
///
/// The body must not unwind: the trampoline is a C frame's callee, so a
/// panic out of it aborts the process. It catches its own.
pub trait Fixed<const K: usize> {
    fn call(ruby: &Ruby, recv: Value, args: [Value; K]) -> Result<Value, Leave>;
}

/// A method of arity -1: its body, handed the arguments as a slice of the
/// array Ruby passed, for the call. As [`Fixed`], it must not unwind.
pub trait Argv {
    fn call(ruby: &Ruby, recv: Value, args: &[Value]) -> Result<Value, Leave>;
}

/// The trampoline's last act: the result handed back, or the failure raised
/// - a `longjmp` over nothing that owns anything.
#[inline(always)]
fn leave(ruby: &Ruby, out: Result<Value, Leave>) -> VALUE {
    match out {
        Ok(v) => v.as_raw(),
        Err(how) => fail(ruby, how),
    }
}

/// Raise `how`'s exception, or resume its exit.
#[inline(always)]
fn fail(_: &Ruby, how: Leave) -> ! {
    match how {
        Leave::Raise(exc) => {
            let exception = crate::non_raising::rb_eException(Ruby::lent())
                .as_cls()
                .namespace();
            if crate::non_raising::obj_is_kind_of_module(exc, exception) {
                // SAFETY: an exception object, under the GVL (the token),
                // at an entry's last act: nothing is owned on the frames the
                // `longjmp` leaves.
                unsafe { crate::protect::exc_raise(exc) }
            }
            // SAFETY: as above.
            unsafe { crate::protect::raise_not_exception() }
        }
        // SAFETY: an exit a protected call caught, resumed as an entry's
        // last act.
        Leave::Resume(exit) => unsafe { crate::protect::resume(exit) },
    }
}

/// The token, for an entry Ruby called: private to this module, whose
/// functions Ruby alone calls.
///
/// # Safety
/// On a Ruby thread holding the GVL.
#[inline(always)]
unsafe fn entry_token() -> Ruby {
    // SAFETY: the caller's.
    unsafe { Ruby::assume_gvl() }
}

macro_rules! fixed {
    ($($name:ident $n:literal ($($a:ident),*);)*) => {$(
        /// The trampoline of a method of this arity: Ruby's alone to call.
        extern "C" fn $name<M: Fixed<$n>>(recv: VALUE $(, $a: VALUE)*) -> VALUE {
            crate::no_unwind::must_not_unwind::<crate::no_unwind::Method, _>(|| {
                // SAFETY: Ruby calls a method's function on its thread, with
                // the GVL; no Rust code can name this one.
                let ruby = unsafe { entry_token() };
                // SAFETY: a method starts here: no exit of its is pending.
                unsafe { crate::protect::reset_pending_exit() };
                // SAFETY: the receiver and arguments Ruby passed, live for
                // the call.
                let (recv, args) = unsafe { (Value::from_raw(recv), [$(Value::from_raw($a)),*]) };
                let out = M::call(&ruby, recv, args);
                leave(&ruby, out)
            })
        }
    )*};
}

fixed! {
    fixed0 0 ();
    fixed1 1 (a0);
    fixed2 2 (a0, a1);
    fixed3 3 (a0, a1, a2);
    fixed4 4 (a0, a1, a2, a3);
}

/// The trampoline of an arity -1 method: Ruby's alone to call.
extern "C" fn argv<M: Argv>(argc: c_int, argv: *const VALUE, recv: VALUE) -> VALUE {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::Method, _>(|| {
        // SAFETY: as the fixed arities'.
        let ruby = unsafe { entry_token() };
        // SAFETY: as the fixed arities'.
        unsafe { crate::protect::reset_pending_exit() };
        // SAFETY: the receiver Ruby passed.
        let recv = unsafe { Value::from_raw(recv) };
        let args: &[Value] = match usize::try_from(argc).ok() {
            Some(n) if n > 0 && !argv.is_null() => {
                // SAFETY: Ruby passes `argc` live values at `argv` for the
                // call, which the slice does not outlive (`M::call` borrows
                // it); `Value` is `repr(transparent)` over `VALUE`.
                unsafe { core::slice::from_raw_parts(argv.cast::<Value>(), n) }
            }
            _ => &[],
        };
        let out = M::call(&ruby, recv, args);
        leave(&ruby, out)
    })
}

/// A [`MethodFn`](crate::c_args::MethodFn) constructor for each arity: the
/// trampoline of `M`, cast to the generic type Ruby takes.
macro_rules! makers {
    ($($maker:ident $tramp:ident ($($trait:tt)*), $n:literal, ($($p:ty),*);)*) => {
        impl crate::c_args::MethodFn {
            $(
                #[doc = concat!("The trampoline of `M`, a method of arity ", stringify!($n), ".")]
                #[inline(always)]
                pub fn $maker<M: $($trait)*>() -> Self {
                    let f: extern "C" fn($($p),*) -> VALUE = $tramp::<M>;
                    // SAFETY: a function pointer of one width, cast to the
                    // generic type Ruby takes, and called by Ruby with this
                    // arity's C signature, which `f` has.
                    let ptr = unsafe {
                        core::mem::transmute::<
                            extern "C" fn($($p),*) -> VALUE,
                            unsafe extern "C" fn() -> VALUE,
                        >(f)
                    };
                    Self::of(ptr, $n)
                }
            )*
        }
    };
}

makers! {
    fixed0 fixed0 (Fixed<0>), 0, (VALUE);
    fixed1 fixed1 (Fixed<1>), 1, (VALUE, VALUE);
    fixed2 fixed2 (Fixed<2>), 2, (VALUE, VALUE, VALUE);
    fixed3 fixed3 (Fixed<3>), 3, (VALUE, VALUE, VALUE, VALUE);
    fixed4 fixed4 (Fixed<4>), 4, (VALUE, VALUE, VALUE, VALUE, VALUE);
    argv argv (Argv), -1, (c_int, *const VALUE, VALUE);
}

/// Run the extension's `Init_` body: `body` handed the token, and its
/// failure raised once it has returned.
///
/// # Safety
/// Called only from the extension's `Init_` function, which Ruby calls on
/// its thread with the GVL held, as it loads the extension: this makes the
/// token from nothing.
pub unsafe fn run_init(body: impl FnOnce(&Ruby) -> Result<(), Leave>) {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::Init, _>(|| {
        // SAFETY: the caller's.
        let ruby = unsafe { entry_token() };
        if let Err(how) = body(&ruby) {
            fail(&ruby, how)
        }
    })
}
