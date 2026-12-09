//! A Rust function as a Ruby method: the `extern "C"` trampoline Ruby calls,
//! and the one place a method's error is raised.
//!
//! `method!(f, n)` / `function!(f, n)` expand to a trampoline of arity `n`
//! (-1: Ruby passes `argc`/`argv`) that calls `f` through [`finish`]. `finish`
//! catches a panic - which becomes the internal error (`rb::error::INTERNAL_ERROR`) - and, once `f`
//! and everything it owned have returned and dropped, raises the `Err` it
//! answered: the raise is a `longjmp` with nothing left to skip. The
//! expansion's one `unsafe` block is its call of [`finish`] (or
//! [`finish_cary`]), the token's entry, which an external macro's expansion
//! may hold where the extension forbids `unsafe_code`; the caller's `f` is
//! bound outside that block, so an unsafe operation written in it needs an
//! `unsafe` of the caller's own. The C argument array is a [`CArgv`], which
//! only Ruby makes.
//!
//! `f` takes `&Ruby` first or not, then for a method its receiver, then its
//! arguments - each read by [`TryConvert`], which is a `Value`
//! as it is or a receiver type checking its class, never a conversion that
//! runs Ruby - and returns anything [`ReturnValue`].

#![allow(unsafe_code)]

use core::ffi::c_int;
use core::mem::MaybeUninit;
use core::panic::AssertUnwindSafe;
use core::sync::atomic::{AtomicBool, Ordering};

use super::convert::{ReturnValue, TryConvert};
use super::error::Error;
use super::ruby::Ruby;
use super::value::Value;

// What a method asks of the call it is running: its block, its keywords.
mod frame;
pub use frame::{
    block_given, keyword_given, yield_dropping_error_for_test, yield_value, yield_values,
};

/// The token, made where Ruby has called in with the GVL held: private to
/// this module, so only its two entries, [`finish`] and [`run_init`], can make
/// one - the compiler's rule, not a lint's.
///
/// # Safety
/// On a Ruby thread holding the GVL.
#[inline(always)]
unsafe fn entry_token() -> Ruby {
    // SAFETY: the caller's.
    Ruby(unsafe { nupur_sys::value::Ruby::assume_gvl() })
}

/// A trampoline and its arity, for `define_method` and its kin.
#[derive(Clone, Copy)]
pub struct Func {
    pub(crate) ptr: unsafe extern "C" fn() -> nupur_sys::value::Value,
    pub(crate) arity: c_int,
}

/// Ruby's argument array for an arity -1 method: made only by Ruby, as the
/// second parameter of a trampoline, and good for that call.
#[repr(transparent)]
pub struct CArgv(*const Value);

/// Run a method's body: its `Ok` value is the method's result, its `Err` is
/// raised, a panic is the internal error (`rb::error::INTERNAL_ERROR`). The raise happens here, after
/// `f` has returned - every destructor of the method's frames has run - and
/// the error's own message has been released ([`raise`]).
///
/// # Safety
/// Called only from a trampoline Ruby itself calls - the expansion of
/// `method!` / `function!` - so on a Ruby thread holding the GVL: this makes
/// the method's `Ruby` token, and a call from anywhere else (a thread
/// without the GVL) would make one that proves nothing. `unsafe` so that
/// nothing but the macros, whose expansion carries the `unsafe` block, can
/// call it: the extension's own code is `forbid(unsafe_code)`.
#[doc(hidden)]
#[inline]
pub unsafe fn finish(f: impl FnOnce(&Ruby) -> Result<Value, Error>) -> Value {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::Method, _>(|| {
        // SAFETY: only a trampoline Ruby calls runs this: its thread, the GVL
        // held. The one token a method's body sees is this one.
        let ruby = unsafe { entry_token() };
        /* A method starts with no exit pending: every trampoline resumes its
         * own before it returns (below, and `raise`), so this only
         * makes sure. */
        // SAFETY: a method starts here, so no exit of its is pending.
        unsafe { crate::raw::reset_pending_exit() };
        if unfinished() {
            // SAFETY: the trampoline's last act; nothing is owned on the way.
            unsafe { raise(crate::rb::error::internal_error(UNFINISHED_MSG), &ruby) }
        }
        /* The body's result is taken apart where it lands: the value it
         * answers leaves in a register, its error in `err`, and the memory
         * it landed in is cleared. Ruby's GC scans the machine stack word
         * by word, and the next call made from where this one was has this
         * frame's memory for its own: a result left in it - one the caller
         * has dropped since - would stay marked, all it holds with it,
         * through every GC of that next call, until its own result is
         * written over it. */
        let mut err = MaybeUninit::<Error>::uninit();
        let ran = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut landed = MaybeUninit::new(f(&ruby));
            // SAFETY: written on the line above, and read this once: what
            // it held is `v`'s or `err`'s from here.
            let v = match unsafe { landed.assume_init_read() } {
                Ok(v) => Some(v),
                Err(e) => {
                    err.write(e);
                    None
                }
            };
            // SAFETY: read out above.
            unsafe { clear_landed(&mut landed) };
            v
        }));
        let e = match ran {
            /* An exit the method caught and dropped is resumed, not lost:
             * a `throw`'s catcher is waiting, a killed thread must end. */
            Ok(Some(v)) => match crate::raw::pending_exit() {
                None => return v,
                Some(exit) => exit,
            },
            // SAFETY: the body answered an error, which the closure wrote
            // to `err`; read once.
            Ok(None) => unsafe { err.assume_init_read() },
            Err(payload) => panicked(payload),
        };
        // SAFETY: the trampoline's last act; nothing is owned on the way.
        unsafe { raise(e, &ruby) }
    })
}

/// The internal error a panic becomes, its payload worded and dropped:
/// what a method's body and each phase of `Init_` answer when one unwinds.
/// Inlined into the trampolines, as `panic_message` is, or `rake no_unwind`
/// cannot see that the call does not unwind.
#[inline(always)]
fn panicked(payload: Box<dyn core::any::Any + Send>) -> Error {
    crate::rb::error::internal_error(crate::caught::panic_message(payload))
}

/// Raise `e`: its exception made and raised, or its exit resumed
/// ([`Error::into_exit`]) - a `longjmp` to Ruby's frame.
///
/// # Safety
///
/// The last act of a trampoline or `Init_`, which Ruby called: the `longjmp`
/// runs no destructor of the frames it leaves, so nothing may be owned on
/// the way.
#[inline]
unsafe fn raise(e: Error, ruby: &Ruby) -> ! {
    match e.into_exit(ruby) {
        // SAFETY: the contract.
        crate::rb::error::Exit::Exception(v) => unsafe { crate::raw::exc_raise(v) },
        // SAFETY: the contract; the state is one a protected call caught.
        crate::rb::error::Exit::Jump(state) => unsafe { crate::raw::resume(state) },
    }
}

/// [`finish`] for an arity -1 method: `f` is handed the arguments as a slice
/// of Ruby's array.
///
/// # Safety
/// As [`finish`]; and `argc` / `argv` are the arguments Ruby passed.
#[doc(hidden)]
#[inline]
pub unsafe fn finish_cary(
    argc: c_int,
    argv: CArgv,
    f: impl FnOnce(&Ruby, &[Value]) -> Result<Value, Error>,
) -> Value {
    let args: &[Value] = if argc <= 0 || argv.0.is_null() {
        &[]
    } else {
        // SAFETY: Ruby passes `argc` live values at `argv` for the duration of
        // the call, and the slice does not outlive it (`f` borrows it). A
        // `CArgv` exists only as the parameter Ruby filled.
        unsafe { core::slice::from_raw_parts(argv.0, usize::try_from(argc).unwrap_or(0)) }
    };
    // SAFETY: the caller's contract, which is `finish`'s.
    unsafe { finish(|ruby| f(ruby, args)) }
}

impl Func {
    /// # Safety
    /// `f` is a trampoline Ruby may call with `arity` arguments as that
    /// arity's C signature.
    unsafe fn of<F: Copy>(f: F, arity: c_int) -> Func {
        const { assert!(core::mem::size_of::<F>() == core::mem::size_of::<fn()>()) };
        // SAFETY: a function pointer, cast to the generic type Ruby's
        // `rb_define_method` takes, which calls it with `arity`'s signature.
        Func {
            ptr: unsafe { core::mem::transmute_copy(&f) },
            arity,
        }
    }

    #[doc(hidden)]
    pub fn cary(f: extern "C" fn(c_int, CArgv, Value) -> Value) -> Func {
        // SAFETY: arity -1's signature: `(int argc, VALUE *argv, VALUE self)`.
        unsafe { Func::of(f, -1) }
    }
}

macro_rules! arity {
    ($n:literal, $new:ident, $method:ident, $ruby_method:ident, $function:ident, $ruby_function:ident;
     $($a:ident : $t:ident),*) => {
        impl Func {
            #[doc(hidden)]
            pub fn $new(f: extern "C" fn(Value $(, arity!(@v $a))*) -> Value) -> Func {
                // SAFETY: the signature of arity `$n`: the receiver, then `$n`
                // arguments, each a `VALUE` (`Value` is transparent over one).
                unsafe { Func::of(f, $n) }
            }
        }

        #[doc(hidden)]
        pub trait $method<S, $($t,)* R> {
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error>;
        }

        impl<F, S, $($t,)* R> $method<S, $($t,)* R> for F
        where
            F: Fn(S $(, $t)*) -> R,
            S: TryConvert,
            $($t: TryConvert,)*
            R: ReturnValue,
        {
            #[inline]
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error> {
                (self)(S::try_convert(ruby, s)? $(, $t::try_convert(ruby, $a)?)*).into_return(ruby)
            }
        }

        #[doc(hidden)]
        pub trait $ruby_method<S, $($t,)* R> {
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error>;
        }

        impl<F, S, $($t,)* R> $ruby_method<S, $($t,)* R> for F
        where
            F: for<'r> Fn(&'r Ruby, S $(, $t)*) -> R,
            S: TryConvert,
            $($t: TryConvert,)*
            R: ReturnValue,
        {
            #[inline]
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error> {
                (self)(ruby, S::try_convert(ruby, s)? $(, $t::try_convert(ruby, $a)?)*).into_return(ruby)
            }
        }

        #[doc(hidden)]
        pub trait $function<$($t,)* R> {
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error>;
        }

        impl<F, $($t,)* R> $function<$($t,)* R> for F
        where
            F: Fn($($t),*) -> R,
            $($t: TryConvert,)*
            R: ReturnValue,
        {
            #[inline]
            fn invoke(self, ruby: &Ruby, _: Value $(, $a: Value)*) -> Result<Value, Error> {
                (self)($($t::try_convert(ruby, $a)?),*).into_return(ruby)
            }
        }

        #[doc(hidden)]
        pub trait $ruby_function<$($t,)* R> {
            fn invoke(self, ruby: &Ruby, s: Value $(, $a: Value)*) -> Result<Value, Error>;
        }

        impl<F, $($t,)* R> $ruby_function<$($t,)* R> for F
        where
            F: for<'r> Fn(&'r Ruby $(, $t)*) -> R,
            $($t: TryConvert,)*
            R: ReturnValue,
        {
            #[inline]
            fn invoke(self, ruby: &Ruby, _: Value $(, $a: Value)*) -> Result<Value, Error> {
                (self)(ruby $(, $t::try_convert(ruby, $a)?)*).into_return(ruby)
            }
        }
    };
    (@v $a:ident) => { Value };
}

arity!(0, new0, Method0, RubyMethod0, Function0, RubyFunction0;);
arity!(1, new1, Method1, RubyMethod1, Function1, RubyFunction1; a0: A0);
arity!(2, new2, Method2, RubyMethod2, Function2, RubyFunction2; a0: A0, a1: A1);
arity!(3, new3, Method3, RubyMethod3, Function3, RubyFunction3; a0: A0, a1: A1, a2: A2);
arity!(4, new4, Method4, RubyMethod4, Function4, RubyFunction4; a0: A0, a1: A1, a2: A2, a3: A3);

/// Arity -1, with a receiver: `f(S, &[Value])`.
#[doc(hidden)]
pub trait MethodCAry<S, R> {
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error>;
}

impl<F, S, R> MethodCAry<S, R> for F
where
    F: for<'a> Fn(S, &'a [Value]) -> R,
    S: TryConvert,
    R: ReturnValue,
{
    #[inline]
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error> {
        (self)(S::try_convert(ruby, s)?, args).into_return(ruby)
    }
}

/// Arity -1, with `&Ruby` and a receiver: `f(&Ruby, S, &[Value])`.
#[doc(hidden)]
pub trait RubyMethodCAry<S, R> {
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error>;
}

impl<F, S, R> RubyMethodCAry<S, R> for F
where
    F: for<'r, 'a> Fn(&'r Ruby, S, &'a [Value]) -> R,
    S: TryConvert,
    R: ReturnValue,
{
    #[inline]
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error> {
        (self)(ruby, S::try_convert(ruby, s)?, args).into_return(ruby)
    }
}

/// Arity -1, no receiver: `f(&[Value])`.
#[doc(hidden)]
pub trait FunctionCAry<R> {
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error>;
}

impl<F, R> FunctionCAry<R> for F
where
    F: for<'a> Fn(&'a [Value]) -> R,
    R: ReturnValue,
{
    #[inline]
    fn invoke(self, ruby: &Ruby, _: Value, args: &[Value]) -> Result<Value, Error> {
        (self)(args).into_return(ruby)
    }
}

/// Arity -1, with `&Ruby` and no receiver: `f(&Ruby, &[Value])`.
#[doc(hidden)]
pub trait RubyFunctionCAry<R> {
    fn invoke(self, ruby: &Ruby, s: Value, args: &[Value]) -> Result<Value, Error>;
}

impl<F, R> RubyFunctionCAry<R> for F
where
    F: for<'r, 'a> Fn(&'r Ruby, &'a [Value]) -> R,
    R: ReturnValue,
{
    #[inline]
    fn invoke(self, ruby: &Ruby, _: Value, args: &[Value]) -> Result<Value, Error> {
        (self)(ruby, args).into_return(ruby)
    }
}

/// `method!(f, n)`: `f` as a Ruby method of arity `n` (-1 for `argc`/`argv`),
/// for `define_method`.
#[macro_export]
macro_rules! method {
    ($f:expr, -1) => { $crate::__trampoline!(cary $f, MethodCAry, RubyMethodCAry) };
    ($f:expr, 0) => { $crate::__trampoline!(method $f, new0, Method0, RubyMethod0;) };
    ($f:expr, 1) => { $crate::__trampoline!(method $f, new1, Method1, RubyMethod1; a0) };
    ($f:expr, 2) => { $crate::__trampoline!(method $f, new2, Method2, RubyMethod2; a0, a1) };
    ($f:expr, 3) => { $crate::__trampoline!(method $f, new3, Method3, RubyMethod3; a0, a1, a2) };
    ($f:expr, 4) => { $crate::__trampoline!(method $f, new4, Method4, RubyMethod4; a0, a1, a2, a3) };
}

/// `function!(f, n)`: `f`, which takes no receiver, as a Ruby method of
/// arity `n` - a singleton method, say.
#[macro_export]
macro_rules! function {
    ($f:expr, -1) => { $crate::__trampoline!(cary $f, FunctionCAry, RubyFunctionCAry) };
    ($f:expr, 0) => { $crate::__trampoline!(function $f, new0, Function0, RubyFunction0;) };
    ($f:expr, 1) => { $crate::__trampoline!(function $f, new1, Function1, RubyFunction1; a0) };
    ($f:expr, 2) => { $crate::__trampoline!(function $f, new2, Function2, RubyFunction2; a0, a1) };
    ($f:expr, 3) => { $crate::__trampoline!(function $f, new3, Function3, RubyFunction3; a0, a1, a2) };
    ($f:expr, 4) => { $crate::__trampoline!(function $f, new4, Function4, RubyFunction4; a0, a1, a2, a3) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __trampoline {
    (cary $f:expr, $plain:ident, $ruby:ident) => {{
        extern "C" fn anon(
            argc: ::core::ffi::c_int,
            argv: $crate::rb::method::CArgv,
            rb_self: $crate::rb::Value,
        ) -> $crate::rb::Value {
            #[allow(unused_imports)]
            use $crate::rb::method::{$plain as _, $ruby as _};
            /* Bound OUTSIDE the `unsafe` block: inside it, an unsafe
             * operation written in `$f` would need no `unsafe` of its own,
             * and the caller's `forbid(unsafe_code)` sees none in an
             * external macro's expansion. */
            let f = $f;
            // SAFETY: Ruby is calling this trampoline, with the arguments it
            // passed.
            unsafe {
                $crate::rb::method::finish_cary(argc, argv, |ruby, args| f.invoke(ruby, rb_self, args))
            }
        }
        $crate::rb::method::Func::cary(anon)
    }};
    ($kind:ident $f:expr, $new:ident, $plain:ident, $ruby:ident; $($a:ident),*) => {{
        extern "C" fn anon(
            rb_self: $crate::rb::Value
            $(, $a: $crate::rb::Value)*
        ) -> $crate::rb::Value {
            #[allow(unused_imports)]
            use $crate::rb::method::{$plain as _, $ruby as _};
            /* Bound outside the `unsafe` block, as the `cary` arm's. */
            let f = $f;
            // SAFETY: Ruby is calling this trampoline.
            unsafe { $crate::rb::method::finish(|ruby| f.invoke(ruby, rb_self $(, $a)*)) }
        }
        $crate::rb::method::Func::$new(anon)
    }};
}

/// Clear what a method's result left where it landed, by stores the
/// compiler must make though nothing reads them after: the value's word,
/// or every word of an error (which may hold an exception).
///
/// Never inlined: handed to a call, the result's memory stays one piece of
/// the frame, the one the body wrote its result to. Inlined, the compiler
/// takes it apart into words of its own, and what is cleared is those -
/// not where the result landed.
///
/// # Safety
///
/// `landed` holds a result that has been read out of it (so it is not
/// dropped here, nor used after).
#[inline(never)]
unsafe fn clear_landed(landed: &mut MaybeUninit<Result<Value, Error>>) {
    const _: () = assert!(size_of::<Value>() == size_of::<usize>());
    const _: () = assert!(align_of::<Result<Value, Error>>() >= align_of::<usize>());
    // SAFETY: the caller's: `landed` still holds the result's bits, read
    // here only for which variant it is and where.
    if let Ok(v) = unsafe { landed.assume_init_mut() } {
        // SAFETY: the value's own word, which is `Copy`: nothing to drop.
        unsafe { core::ptr::write_volatile(core::ptr::from_mut(v).cast::<usize>(), 0) };
        return;
    }
    let words = landed.as_mut_ptr().cast::<MaybeUninit<usize>>();
    for i in 0..size_of::<Result<Value, Error>>() / size_of::<usize>() {
        // SAFETY: the `i`th whole word of `landed`'s memory, aligned for it
        // (the assertion above); it is `MaybeUninit`, and what it held was
        // read out, so nothing in it is dropped or read after.
        unsafe { core::ptr::write_volatile(words.add(i), MaybeUninit::zeroed()) };
    }
}

/// `rb_ext_ractor_safe(true)`: every method the running `Init_` defines from
/// here on may be called from any Ractor, where Ruby would refuse it outside
/// the main one (`Ractor::UnsafeError`). Ruby keeps the declaration for the
/// `require` that runs this `Init_` alone. Raises nothing and runs no Ruby.
///
/// The layer's part holds already: what it keeps for the process is
/// [`Shareable`](super::Shareable), a non-local exit is pending per thread,
/// and a wrapped object leaves its Ractor only when its type is shareable
/// (`TypedType::shareable`: frozen, its payload `Sync`); any other is never
/// shareable and, its class having no allocator, cannot be copied or moved
/// to another. The extension's part is its own: its statics, what its
/// methods assume the GVL serialises (only one Ractor's threads now - and a
/// shareable payload is read by several Ractors at once), and no Marshal
/// hook on a class of wrapped objects, through which a Ractor would copy
/// one.
pub fn declare_ractor_safe(ruby: &Ruby) {
    // SAFETY: under the GVL (`&Ruby`); sets the running thread's extension
    // config.
    unsafe { nupur_sys::non_raising::rb_ext_ractor_safe(ruby.sys(), true) }
}

/// Set when `init` stopped half-way ([`run_init`]): the extension's own,
/// as the layer is built into each extension. Read by every method, which
/// then refuses; written once, by the thread that ran `Init_`. A flag of
/// failure rather than of completion, so a method `init` calls on the way
/// (through the extension's own Ruby) runs.
static UNFINISHED: AtomicBool = AtomicBool::new(false);

const UNFINISHED_MSG: &str = "the extension stopped while defining itself and cannot be used; \
     restart the process to load it";

/// Whether `Init_` stopped half-way, leaving the extension unusable.
#[inline]
pub fn unfinished() -> bool {
    UNFINISHED.load(Ordering::Relaxed)
}

/// `init!(Init_name, check, init)`: the extension's `Init_name`, the
/// function Ruby calls as it loads the extension - `no_mangle`, `extern
/// "C"` - running `check` and then `init` ([`run_init`]). Its `unsafe` is
/// the layer's, in the expansion, so an extension may
/// `forbid(unsafe_code)`: that Ruby calls the function holding the GVL is
/// true of the one Ruby looks up, which is this, and no other function may
/// make the token (`nupur_lints`'s `gvl_token_outside_entry`).
///
/// The function is written inside an anonymous `const`, as a trampoline is
/// inside a block: exported by its symbol for Ruby to look up, but with no
/// name the extension's Rust can call it by - a safe call from a thread
/// without the GVL would otherwise make the token there. `check` and `init`
/// are bound to constants outside that `const`, so neither can name the
/// function either, and are evaluated when the extension compiles: nothing
/// of theirs runs in the function before `run_init` catches what it does.
///
/// ```ignore
/// nupur::init!(Init_my_ext, check, init);
/// ```
///
/// The name is held to what Ruby looks up as it loads an extension -
/// `Init_` and the feature's name, an ASCII identifier - when it compiles,
/// so the function exports no symbol another caller could reach it by:
///
/// ```compile_fail,E0080
/// fn check(_: &nupur::rb::Ruby) -> Result<(), nupur::rb::Error> {
///     Ok(())
/// }
/// nupur::init!(malloc, check, check);
/// ```
///
/// Neither callback can name the function it is run from:
///
/// ```compile_fail,E0425
/// fn check(_: &nupur::rb::Ruby) -> Result<(), nupur::rb::Error> {
///     Ok(())
/// }
/// nupur::init!(Init_leaked, check, |_| {
///     let _: extern "C" fn() = Init_leaked;
///     Ok(())
/// });
/// ```
#[macro_export]
macro_rules! init {
    ($name:ident, $check:expr, $init:expr $(,)?) => {
        const _: () = {
            const _: () = ::core::assert!(
                $crate::rb::method::is_init_name(::core::stringify!($name)),
                "init!: the name is Init_ and the feature's name, an ASCII identifier"
            );
            const CHECK: fn(&$crate::rb::Ruby) -> ::core::result::Result<(), $crate::rb::Error> =
                $check;
            const INIT: fn(&$crate::rb::Ruby) -> ::core::result::Result<(), $crate::rb::Error> =
                $init;
            /* A block of its own, whose items the constants above cannot
             * name. */
            const _: () = {
                #[unsafe(no_mangle)]
                #[allow(non_snake_case)]
                pub extern "C" fn $name() {
                    // SAFETY: this is the `Init_` function Ruby calls as it
                    // loads the extension, on its thread with the GVL held;
                    // nothing else can name it.
                    unsafe { $crate::rb::method::run_init(CHECK, INIT) }
                }
            };
        };
    };
}

/// Whether `name` is one Ruby looks up as it loads an extension: `Init_`
/// and the feature's name, ASCII letters, digits and `_`. For
/// [`init!`](crate::init), which checks its name when it compiles.
#[doc(hidden)]
pub const fn is_init_name(name: &str) -> bool {
    let name = name.as_bytes();
    let prefix = b"Init_";
    if name.len() <= prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < name.len() {
        let b = name[i];
        let fits = if i < prefix.len() {
            b == prefix[i]
        } else {
            b.is_ascii_alphanumeric() || b == b'_'
        };
        if !fits {
            return false;
        }
        i += 1;
    }
    true
}

/// What the extension's `Init_` runs its two phases through, in the
/// expansion of [`init!`](crate::init) alone.
///
/// `check` runs first and defines nothing - a check that the binary suits
/// the running Ruby, say - so its `Err` is raised as it is: a `LoadError`
/// a caller may rescue, with nothing of the extension left behind.
///
/// Once `init` has begun to define the extension, whatever stops it - an
/// exception (a `Timeout`, a hook of the program's that raised), a
/// non-local exit (a `throw`, a thread kill), a panic - leaves an extension
/// half-defined: classes without their methods, a registered constant not
/// yet set. That is the thread's to see, not the process's end: the
/// exception is raised and the exit resumed, as a method's are, and the
/// extension is marked unfinished ([`unfinished`]), so every method of its
/// refuses to run from then on. A second `require` runs `Init_` again, which
/// the extension's `check` refuses ([`crate::abi::check_undefined`]).
///
/// # Safety
/// Called only from the extension's `Init_` function, which Ruby calls on its
/// thread with the GVL held: as [`finish`], this makes the token. Only
/// [`init!`](crate::init)'s expansion calls it (`nupur_lints`).
#[doc(hidden)]
pub unsafe fn run_init(
    check: fn(&Ruby) -> Result<(), Error>,
    init: fn(&Ruby) -> Result<(), Error>,
) {
    crate::no_unwind::must_not_unwind::<crate::no_unwind::Init, _>(|| {
        // SAFETY: Ruby calls an extension's `Init_` on its thread, with the GVL.
        let ruby = unsafe { entry_token() };
        if let Err(e) = phase(|| check(&ruby), || ()) {
            /* Nothing is defined yet: raised as it is, as a method's. */
            // SAFETY: `Init_`'s last act; nothing is owned on the way.
            unsafe { raise(e, &ruby) }
        }
        let defined = phase(
            || {
                /* What the layer asks Ruby once, before any of the extension
                 * runs - and after `check`, which is the first thing to touch
                 * the interpreter. */
                crate::encoding::init(&ruby);
                init(&ruby)
            },
            /* A panic is marked before its payload is dropped. */
            mark_unfinished,
        );
        match defined {
            /* Complete. An exit `init` dropped is still resumed, as
             * `finish` resumes a method's: a `throw`'s catcher waits, a
             * killed thread must end. */
            Ok(()) => match crate::raw::pending_exit() {
                None => (),
                // SAFETY: `Init_`'s last act; nothing is owned on the way.
                Some(exit) => unsafe { raise(exit, &ruby) },
            },
            /* Stopped half-way: marked, then raised (an exit pending goes
             * first, `raise`). */
            Err(e) => {
                mark_unfinished();
                // SAFETY: `Init_`'s last act; nothing is owned on the way.
                unsafe { raise(e, &ruby) }
            }
        }
    })
}

/// Run one phase of `Init_`: its answer, or the internal error for a panic
/// ([`panicked`]) - so whatever stops a phase is an `Err` to raise.
/// `caught` runs as soon as a panic is caught, before its payload is
/// dropped: the drop is the extension's code, which must find the state
/// the panic left already recorded.
#[inline(always)]
fn phase(f: impl FnOnce() -> Result<(), Error>, caught: impl FnOnce()) -> Result<(), Error> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        caught();
        Err(panicked(payload))
    })
}

/// Mark the extension unfinished ([`unfinished`]): `init` stopped half-way.
#[inline(always)]
fn mark_unfinished() {
    UNFINISHED.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicBool;

    static CAUGHT: AtomicBool = AtomicBool::new(false);
    static CAUGHT_WHEN_DROPPED: AtomicBool = AtomicBool::new(false);

    /// A panic's payload whose drop records whether the catch ran first.
    struct Payload;

    impl Drop for Payload {
        fn drop(&mut self) {
            CAUGHT_WHEN_DROPPED.store(CAUGHT.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }

    #[test]
    fn an_init_name_is_init_and_an_ascii_identifier() {
        assert!(is_init_name("Init_nupur_json"));
        assert!(is_init_name("Init_x2"));
        for name in [
            "Init_",
            "Init",
            "malloc",
            "init_x",
            "Init_caf\u{e9}",
            "r#Init_x",
        ] {
            assert!(!is_init_name(name), "{name}");
        }
    }

    #[test]
    fn a_phase_records_a_panic_before_its_payload_is_dropped() {
        let stopped = phase(
            || std::panic::panic_any(Payload),
            || CAUGHT.store(true, Ordering::SeqCst),
        );
        assert!(stopped.is_err());
        assert!(CAUGHT_WHEN_DROPPED.load(Ordering::SeqCst));
    }
}
