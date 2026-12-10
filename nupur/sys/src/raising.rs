//! The C calls of Ruby's that can RAISE, each a wrapper that takes the proof
//! it runs inside [`crate::protect::call`]'s `rb_protect`: a `&Protected`,
//! which only that call's thunk lends. So a raise from one of them comes back
//! to `call`'s caller as [`crate::protect::Caught`] instead of `longjmp`ing
//! over Rust frames, by the type rather than by a lint.
//!
//! Each is the C function's own signature with the token first. What a call's
//! types cannot show of the C - that the object is not frozen, that a key is
//! one Ruby hashes in C, that an object has a class - is checked here, inside
//! the protection, and answered as [`crate::state::Refused`]: a wrapper that
//! has such a precondition is the one that holds it, so no caller, and no
//! other path to the call (the machine's), can omit it. What makes the answer
//! a value of Nupur's types, and the `Error` of a refusal, is Nupur's
//! (`nupur::raw`). Which functions raise is the lints' table (`nupur_lints`'
//! `NON_RAISING`; every function not in it is taken to raise), and each one
//! Nupur calls is here.
//!
//! # Safety
//!
//! The wrappers made by `raising!` are `unsafe fn`s for what a raw `VALUE`
//! cannot show: each argument is what the C function takes - a live value of
//! the kind it names, a pointer to memory it may read (or write) for the
//! call. Being inside the protection, and so holding the GVL, is the
//! token's.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]
/* The ones that run the caller's Ruby (those `runs_callers_ruby` names: a
 * call of a method, `respond_to?`, a yield) only pass the call on: the lint
 * names each wrapper by the function it wraps, and the sanctioned call of it
 * is an `allow` where Nupur makes it. */
#![cfg_attr(
    dylint_lib = "nupur_lints",
    expect(
        runs_callers_ruby,
        reason = "the wrappers pass each call on; its caller is checked"
    )
)]

use core::ffi::{c_int, c_void};

use crate::c_args::{AsciiName, CArgs, CBytes, CPairs, CValues, MethodFn};
use crate::data_type::DataType;
use crate::non_raising::{
    Ary, Big, Cls, Enc, Exc, Flo, Hsh, Int, LockedStr, Mdl, Nsp, Rng, Str, Sym,
};
use crate::protect::Protected;
use crate::size_t;
use crate::state::{classed, plain_key, unfrozen, Refused};
use crate::value::{Id, Value};
use rb_sys::VALUE;
use rb_sys::{rb_data_type_t, rb_enumerator_size_func};

/// What a wrapper's argument is to C: a [`Value`] its `VALUE`, a pointer to
/// values a pointer to `VALUE`s (`Value` is `repr(transparent)`), and
/// anything else itself.
trait IntoC<C> {
    fn into_c(self) -> C;
}

impl<T> IntoC<T> for T {
    #[inline(always)]
    fn into_c(self) -> T {
        self
    }
}

/// A Bignum, which the `big*` calls read unchecked: its `VALUE`.
impl IntoC<VALUE> for Big {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<rb_sys::ID> for Id {
    #[inline(always)]
    fn into_c(self) -> rb_sys::ID {
        self.as_raw()
    }
}

impl FromC<rb_sys::ID> for Id {
    #[inline(always)]
    unsafe fn from_c(c: rb_sys::ID) -> Id {
        Id::from_raw(c)
    }
}

impl IntoC<VALUE> for Str {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Sym {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Exc {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Rng {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Cls {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Mdl {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Nsp {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<*const core::ffi::c_char> for AsciiName<'_> {
    #[inline(always)]
    fn into_c(self) -> *const core::ffi::c_char {
        self.ptr()
    }
}

impl IntoC<*const crate::rb_encoding> for Enc {
    #[inline(always)]
    fn into_c(self) -> *const crate::rb_encoding {
        self.as_ptr()
    }
}

impl IntoC<*const core::ffi::c_char> for &core::ffi::CStr {
    #[inline(always)]
    fn into_c(self) -> *const core::ffi::c_char {
        self.as_ptr()
    }
}

impl IntoC<VALUE> for Ary {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Hsh {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_value().as_raw()
    }
}

impl IntoC<VALUE> for Value {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        self.as_raw()
    }
}

impl IntoC<*const VALUE> for *const Value {
    #[inline(always)]
    fn into_c(self) -> *const VALUE {
        self.cast()
    }
}

impl IntoC<*mut VALUE> for *mut Value {
    #[inline(always)]
    fn into_c(self) -> *mut VALUE {
        self.cast()
    }
}

/// A TypedData type, as the C API takes it: its `rb_data_type_t`.
impl IntoC<*const rb_data_type_t> for &DataType {
    #[inline(always)]
    fn into_c(self) -> *const rb_data_type_t {
        self.as_ptr()
    }
}

/// An enumerator's size function (`rb_enumeratorize_with_size`'s
/// `size_fn`), in values: `Value` is `repr(transparent)`, so it is the
/// function C calls.
pub type EnumeratorSize =
    Option<unsafe extern "C" fn(recv: Value, argv: Value, eobj: Value) -> Value>;

impl IntoC<rb_enumerator_size_func> for EnumeratorSize {
    #[inline(always)]
    fn into_c(self) -> rb_enumerator_size_func {
        // SAFETY: the same function pointer; its arguments and answer are
        // `VALUE`s to C.
        self.map(|f| unsafe {
            core::mem::transmute::<
                unsafe extern "C" fn(Value, Value, Value) -> Value,
                unsafe extern "C" fn(VALUE, VALUE, VALUE) -> VALUE,
            >(f)
        })
    }
}

/// `rb_hash_foreach`'s callback: a pair of the Hash's, and the walk's own
/// data, which C declares a `VALUE` (an integer, not a pointer: the two are
/// not call-compatible by their width alone). `Value` is
/// `repr(transparent)` over `VALUE`, so this is the function C calls; the
/// callback makes its pointer of `arg` with [`callback_data`].
pub type HashEach = unsafe extern "C" fn(key: Value, val: Value, arg: CallbackData) -> c_int;

/// A callback's own data as C passes it back, the integer a pointer was
/// made into by the wrapper that took it (a `*mut c_void`, exposed).
pub type CallbackData = VALUE;

/// The pointer a callback's own data was made of.
///
/// # Safety
/// `arg` is what `rb_hash_foreach` passed back: the pointer given to the
/// wrapper, whose provenance that pointer exposed.
#[inline(always)]
pub unsafe fn callback_data<T>(arg: CallbackData) -> *mut T {
    /* `VALUE` is a pointer's width (`uintptr_t`), so this never falls back. */
    core::ptr::with_exposed_provenance_mut(usize::try_from(arg).unwrap_or(usize::MAX))
}

impl IntoC<Option<unsafe extern "C" fn(VALUE, VALUE, VALUE) -> c_int>> for HashEach {
    #[inline(always)]
    fn into_c(self) -> Option<unsafe extern "C" fn(VALUE, VALUE, VALUE) -> c_int> {
        // SAFETY: the same function pointer, as C declares it (see `HashEach`).
        Some(unsafe {
            core::mem::transmute::<HashEach, unsafe extern "C" fn(VALUE, VALUE, VALUE) -> c_int>(
                self,
            )
        })
    }
}

/// A callback's own data, as C's `VALUE`-wide argument carries it
/// (`rb_hash_foreach`'s `arg`).
impl IntoC<VALUE> for *mut c_void {
    #[inline(always)]
    fn into_c(self) -> VALUE {
        VALUE::try_from(self.expose_provenance()).unwrap_or(VALUE::MAX)
    }
}

/// What C's answer is to a wrapper's caller: a `VALUE` a [`Value`], anything
/// else itself.
trait FromC<C> {
    /// # Safety
    ///
    /// `c` is what a C call of Ruby's just returned, on its thread.
    unsafe fn from_c(c: C) -> Self;
}

impl<T> FromC<T> for T {
    #[inline(always)]
    unsafe fn from_c(c: T) -> T {
        c
    }
}

impl FromC<VALUE> for Value {
    #[inline(always)]
    unsafe fn from_c(c: VALUE) -> Value {
        // SAFETY: what a C call of Ruby's returned, under the protection: a
        // live value on this frame, or an immediate. Never `Qundef`: a
        // function that answers it as "no value" (as `rb_hash_lookup2` does)
        // is wrapped by hand, which turns it into `None` before a `Value`
        // is made.
        unsafe { Value::from_raw(c) }
    }
}

/// What a C function that always answers one kind of object - `rb_hash_new`
/// a Hash, `rb_str_dup` a String - hands back, as the kind. The macros'
/// declared return type is the claim, which each function's documentation in
/// Ruby's headers backs; a debug build tests it.
macro_rules! from_c_kind {
    ($($kind:ident),*) => {$(
        impl FromC<VALUE> for $kind {
            #[inline(always)]
            unsafe fn from_c(c: VALUE) -> $kind {
                // SAFETY: the C call answered an object of this kind, which
                // the wrapper's declared return type says, and a type never
                // changes; it is no `Qundef`.
                let kind = unsafe { $kind::new_unchecked(Value::from_raw(c)) };
                debug_assert!($kind::new(kind.as_value()).is_some());
                kind
            }
        }
    )*};
}

from_c_kind!(Str, Ary, Hsh, Flo, Int, Sym, Cls, Mdl);

macro_rules! raising {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, inside the protection.")]
        #[inline(always)]
        pub unsafe fn $name(_: &Protected, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: the caller's (the module's contract); the token is the
            // protection and the GVL.
            unsafe { FromC::from_c(rb_sys::$name($(IntoC::into_c($arg)),*)) }
        }
    )*};
}

macro_rules! safe_raising {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, inside the protection.")]
        #[inline(always)]
        pub fn $name(_: &Protected, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: every argument is a typed value (a kind, a name, a
            // number) the C function takes as it is, and the token is the
            // protection and the GVL.
            unsafe { FromC::from_c(rb_sys::$name($(IntoC::into_c($arg)),*)) }
        }
    )*};
}

raising! {
    fn rb_data_typed_object_zalloc(klass: Value, size: size_t, type_: &'static DataType) -> Value;
    fn rb_hash_foreach(hash: Value, each: HashEach, arg: *mut c_void);
    fn rb_obj_classname(obj: Value) -> *const core::ffi::c_char;
    fn rb_obj_reveal(obj: Value, klass: Cls) -> Value;
}

safe_raising! {
    fn rb_exc_new_str(etype: Exc, str_: Str) -> Value;
    fn rb_big2ll(arg1: Big) -> core::ffi::c_longlong;
    fn rb_big2ull(arg1: Big) -> core::ffi::c_ulonglong;
    fn rb_ary_new_capa(capa: core::ffi::c_long) -> Ary;
    fn rb_enc_from_encoding(enc: Enc) -> Value;
    fn rb_autoload_p(space: Nsp, name: Id) -> Value;
    fn rb_const_defined_at(space: Nsp, name: Id) -> core::ffi::c_int;
    fn rb_const_get(space: Nsp, name: Id) -> Value;
    fn rb_define_module(name: AsciiName) -> Mdl;
    fn rb_undef_alloc_func(klass: Cls);
    fn rb_enc_str_coderange(str_: Str) -> core::ffi::c_int;
    fn rb_float_new(d: f64) -> Flo;
    fn rb_gc_register_mark_object(object: Value);
    fn rb_hash_new() -> Hsh;
    fn rb_id2sym(id: Id) -> Sym;
    fn rb_ll2inum(num: core::ffi::c_longlong) -> Int;
    fn rb_module_new() -> Mdl;
    fn rb_obj_freeze(obj: Value) -> Value;
    fn rb_ractor_make_shareable(obj: Value) -> Value;
    fn rb_str_dup(str_: Str) -> Str;
    fn rb_sym2str(symbol: Sym) -> Str;
    fn rb_thread_check_ints();
    fn rb_ull2inum(num: core::ffi::c_ulonglong) -> Int;
    fn rb_yield(val: Value) -> Value;
}

/// `rb_exc_raise`, inside the protection: raise `exc`. Raises, by design.
///
/// The C calls `exc`'s `exception` and `backtrace` and runs `TracePoint`'s
/// `:raise` hooks: the caller's Ruby.
///
/// # Safety
///
/// `exc` is an exception object, not hidden (it is sent methods).
#[inline(always)]
pub unsafe fn rb_exc_raise(_: &Protected, exc: Value) -> ! {
    // SAFETY: the contract; the token is the protection.
    unsafe { rb_sys::rb_exc_raise(exc.as_raw()) }
}

unsafe extern "C" {
    /* Ruby's `rb_ractor_shareable_p` is inline in its header, and this, the
     * walk it falls back on, is declared only inside it: rb-sys binds
     * neither. C's `bool` is Rust's. */
    #[link_name = "rb_ractor_shareable_p_continue"]
    fn ractor_shareable_p_continue(obj: VALUE) -> bool;
}

/// `rb_ractor_shareable_p_continue`, inside the protection: the walk of an
/// object not marked shareable, which marks what it finds shareable.
///
/// # Safety
/// `obj` and everything it reaches is not hidden; the walk reads their
/// classes. It runs no Ruby: an unfrozen object ends it.
#[inline(always)]
pub unsafe fn rb_ractor_shareable_p_continue(_: &Protected, obj: Value) -> bool {
    // SAFETY: the caller's (the module's contract); the token is the
    // protection and the GVL.
    unsafe { ractor_shareable_p_continue(obj.into_c()) }
}

/* ---- the calls that take an array or bytes, and a length ---- */

/// `rb_ary_push`, inside the protection: [`Refused::Frozen`], and nothing
/// pushed, for a frozen Array - the C would raise `FrozenError` worded by
/// calling the Array's `inspect`, the caller's Ruby (and a crash for a hidden
/// Array).
#[inline(always)]
pub fn rb_ary_push(_: &Protected, ary: Ary, elem: Value) -> Result<Value, Refused> {
    unfrozen(ary.as_value())?;
    // SAFETY: an Array, unfrozen (above), and a value, by their types; the
    // token is the protection and the GVL.
    Ok(unsafe { Value::from_raw(rb_sys::rb_ary_push(ary.into_c(), elem.into_c())) })
}

/// `rb_ary_cat`, inside the protection: refused for a frozen Array, as
/// [`rb_ary_push`].
#[inline(always)]
pub fn rb_ary_cat(_: &Protected, ary: Ary, vals: CValues<'_>) -> Result<Value, Refused> {
    unfrozen(ary.as_value())?;
    // SAFETY: an Array, unfrozen (above), `vals` valid for its length, by
    // their types; the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_ary_cat(
            ary.into_c(),
            vals.ptr().cast(),
            vals.len().get(),
        ))
    })
}

/// `rb_hash_aset`, inside the protection: refused, and nothing stored, for a
/// frozen Hash (as [`rb_ary_push`]) or a key that is not one Ruby hashes in C
/// ([`crate::non_raising::plain_key_p`]): any other has its `#hash` and
/// `#eql?` called, the caller's Ruby.
#[inline(always)]
pub fn rb_hash_aset(_: &Protected, hash: Hsh, key: Value, val: Value) -> Result<Value, Refused> {
    unfrozen(hash.as_value())?;
    plain_key(key)?;
    // SAFETY: a Hash, unfrozen (above), a key Ruby hashes in C (above), and a
    // value; the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_hash_aset(
            hash.into_c(),
            key.into_c(),
            val.into_c(),
        ))
    })
}

/// The most room `rb_hash_new_capa` is asked for: a capacity is a hint, and
/// a count past this makes the table's size arithmetic wrap in some Rubies
/// (3.3's `st.c`) or the process run out of memory.
const HASH_CAPA_MAX: core::ffi::c_long = 1 << 24;

/// `rb_hash_new_capa`, inside the protection: a Hash with room for about
/// `capa` entries, `capa` held to 2^24 (and 0 from below).
#[inline(always)]
pub fn rb_hash_new_capa(_: &Protected, capa: core::ffi::c_long) -> Hsh {
    // SAFETY: a count within what the C sizes a table for; the token is the
    // protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_hash_new_capa(capa.clamp(0, HASH_CAPA_MAX))) }
}

/// `rb_enc_associate`, inside the protection: `s` tagged `enc`; refused for
/// a frozen String (as [`rb_ary_push`]).
#[inline(always)]
pub fn rb_enc_associate(_: &Protected, s: Str, enc: Enc) -> Result<Str, Refused> {
    unfrozen(s.as_value())?;
    // SAFETY: a String, unfrozen (above), and an encoding, by their types;
    // the token is the protection and the GVL.
    Ok(unsafe { FromC::from_c(rb_sys::rb_enc_associate(s.into_c(), enc.into_c())) })
}

/// `rb_str_encode` to the encoding `to`, inside the protection, with
/// `ecflags` and no options (`ecopts` is nil: any other value is not an
/// options Hash the C would crash on). Runs Ruby's converters.
#[inline(always)]
pub fn rb_str_encode(_: &Protected, s: Str, to: Enc, ecflags: core::ffi::c_int) -> Str {
    // SAFETY: a String, an Encoding object made of `to`, and nil for the
    // options, which the C accepts; the token is the protection and the GVL.
    unsafe {
        let to = rb_sys::rb_enc_from_encoding(to.into_c());
        FromC::from_c(rb_sys::rb_str_encode(
            s.into_c(),
            to,
            ecflags,
            crate::value::QNIL,
        ))
    }
}

/// `rb_respond_to`, inside the protection: whether `obj` responds to `mid`
/// (`respond_to?`, which a class may redefine: the caller's Ruby). A hidden
/// object, which has no class to ask, answers `false`.
#[inline(always)]
pub fn rb_respond_to(_: &Protected, obj: Value, mid: Id) -> bool {
    if crate::non_raising::hidden_p(obj) {
        return false;
    }
    // SAFETY: a value with a class, and a name; the token is the protection
    // and the GVL.
    unsafe { rb_sys::rb_respond_to(obj.into_c(), mid.into_c()) != 0 }
}

/// `rb_ary_new_from_values`, inside the protection.
#[inline(always)]
pub fn rb_ary_new_from_values(_: &Protected, vals: CValues<'_>) -> Ary {
    // SAFETY: `vals` valid for its length, by its type; the token is the
    // protection and the GVL.
    unsafe {
        FromC::from_c(rb_sys::rb_ary_new_from_values(
            vals.len().get(),
            vals.ptr().cast(),
        ))
    }
}

/// `rb_str_locktmp`, inside the protection: Ruby refuses every change to
/// `s` until the [`LockedStr`] is unlocked ([`str_unlocktmp`]). A String
/// already locked raises `RuntimeError`.
///
/// [`str_unlocktmp`]: crate::non_raising::str_unlocktmp
#[inline(always)]
pub fn rb_str_locktmp(_: &Protected, s: Str) -> LockedStr {
    // SAFETY: a String, by its kind; the token is the protection and the GVL.
    unsafe { rb_sys::rb_str_locktmp(s.into_c()) };
    LockedStr(s)
}

/// `rb_class_new_instance_kw` of two arguments, the second the keywords:
/// `klass.new(positional, **keywords)`, inside the protection. Runs the
/// class's `initialize`.
#[inline(always)]
pub fn rb_class_new_instance_kw(
    _: &Protected,
    klass: Cls,
    positional: Value,
    keywords: Hsh,
) -> Value {
    let argv = [positional.as_raw(), keywords.as_value().as_raw()];
    // SAFETY: a Class and two values, by their types; the last of the two
    // is a Hash, as `kw_splat` (`RB_PASS_KEYWORDS`) asks; `argv` is valid for
    // the call; the token is the protection and the GVL.
    unsafe {
        Value::from_raw(rb_sys::rb_class_new_instance_kw(
            2,
            argv.as_ptr(),
            klass.into_c(),
            1,
        ))
    }
}

/// `rb_enumeratorize_with_size` of `recv.meth` with no arguments and no size
/// function, inside the protection: the Enumerator that calls `meth` on
/// `recv` when it is iterated; [`Refused::NoClass`] for a hidden `recv`.
#[inline(always)]
pub fn rb_enumeratorize_with_size(_: &Protected, recv: Value, meth: Sym) -> Result<Value, Refused> {
    classed(recv)?;
    // SAFETY: a value with a class and a Symbol, by their types; no
    // arguments (a null `argv` of count 0) and no size function; the token
    // is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_enumeratorize_with_size(
            recv.into_c(),
            meth.into_c(),
            0,
            core::ptr::null(),
            None,
        ))
    })
}

/// `rb_funcallv`, inside the protection.
#[inline(always)]
pub fn rb_funcallv(_: &Protected, recv: Value, mid: Id, args: CArgs<'_>) -> Value {
    // SAFETY: a value, a name, and `args` valid for its count, by their
    // types; the token is the protection and the GVL.
    unsafe {
        Value::from_raw(rb_sys::rb_funcallv(
            recv.into_c(),
            mid.into_c(),
            args.len(),
            args.ptr().cast(),
        ))
    }
}

/// `rb_funcallv_public`, inside the protection.
#[inline(always)]
pub fn rb_funcallv_public(_: &Protected, recv: Value, mid: Id, args: CArgs<'_>) -> Value {
    // SAFETY: as `rb_funcallv`.
    unsafe {
        Value::from_raw(rb_sys::rb_funcallv_public(
            recv.into_c(),
            mid.into_c(),
            args.len(),
            args.ptr().cast(),
        ))
    }
}

/// `rb_hash_bulk_insert`, inside the protection.
///
/// # Safety
/// `hash` is one no Ruby code can have frozen or be walking - a Hash made
/// just now, or hidden from Ruby until it is whole: the C inserts without
/// checking either, and does not stop a write to a frozen Hash. And no key
/// runs Ruby code as it is hashed or compared (`hash`, `eql?`): a Symbol, or
/// a String of the String class itself - which Ruby hashes in C - because
/// code run midway could freeze or walk the Hash, or write into it.
///
/// A key that is not one Ruby hashes in C is refused before anything is
/// inserted ([`Refused::NotPlainKey`]), which the caller's contract no
/// longer has to hold.
#[inline(always)]
pub unsafe fn rb_hash_bulk_insert(
    _: &Protected,
    pairs: CPairs<'_>,
    hash: Hsh,
) -> Result<(), Refused> {
    for key in pairs.keys() {
        plain_key(key)?;
    }
    // SAFETY: `pairs` valid for its even length, a Hash, by their types, and
    // the caller's contract for its state; the token is the protection and the
    // GVL.
    unsafe { rb_sys::rb_hash_bulk_insert(pairs.len().get(), pairs.ptr().cast(), hash.into_c()) };
    Ok(())
}

/// `rb_yield_values2`, inside the protection.
#[inline(always)]
pub fn rb_yield_values2(_: &Protected, vals: CArgs<'_>) -> Value {
    // SAFETY: `vals` valid for its count, by its type; the token is the
    // protection and the GVL.
    unsafe { Value::from_raw(rb_sys::rb_yield_values2(vals.len(), vals.ptr().cast())) }
}

/// `rb_str_new`, inside the protection.
#[inline(always)]
pub fn rb_str_new(_: &Protected, bytes: CBytes<'_>) -> Str {
    // SAFETY: `bytes` valid for its length (or none, for a String left
    // unwritten), by its type; the token is the protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_str_new(bytes.ptr(), bytes.len().get())) }
}

/// `rb_utf8_str_new(NULL, len)`, inside the protection: a UTF-8 String of
/// `len` bytes left unwritten - `None` for a length a `long` cannot hold, with
/// nothing made.
///
/// # Safety
/// Before Ruby code can see the String, every one of its `len` bytes is
/// written or its length set to 0: its buffer holds whatever the allocation
/// held, and nothing but `rb_utf8_str_new` with bytes may be given it. Nothing
/// scans the String for its coderange meanwhile (`rb_enc_str_coderange`,
/// and everything that reads it): Ruby would cache the answer for the
/// garbage, and keep it after the bytes are written.
#[inline(always)]
pub unsafe fn rb_utf8_str_new_unwritten(_: &Protected, len: usize) -> Option<Str> {
    let len = crate::int::Length::new(len)?;
    // SAFETY: a null pointer is what the C takes for an unwritten String; the
    // caller's contract for what follows; the token is the protection and the
    // GVL.
    Some(unsafe { FromC::from_c(rb_sys::rb_utf8_str_new(core::ptr::null(), len.get())) })
}

/// `rb_utf8_str_new`, inside the protection.
#[inline(always)]
pub fn rb_utf8_str_new(_: &Protected, bytes: CBytes<'_>) -> Str {
    // SAFETY: as `rb_str_new`.
    unsafe { FromC::from_c(rb_sys::rb_utf8_str_new(bytes.ptr(), bytes.len().get())) }
}

/* ---- the method definitions: a name, and a function with its arity ---- */

/// `rb_define_method`, inside the protection: [`Refused::Frozen`] for a
/// frozen class or module (the C would word its `FrozenError` with the
/// class's `to_s`, the caller's Ruby). Every definition below refuses so.
#[inline(always)]
pub fn rb_define_method(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: a class or module, unfrozen, an ASCII name, and a function of
    // the arity it is given with, by their types; the token is the
    // protection and the GVL.
    unsafe { rb_sys::rb_define_method(klass.into_c(), name.ptr(), Some(func.ptr()), func.arity()) };
    Ok(())
}

/// `rb_define_private_method`, inside the protection.
#[inline(always)]
pub fn rb_define_private_method(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: as `rb_define_method`.
    unsafe {
        rb_sys::rb_define_private_method(klass.into_c(), name.ptr(), Some(func.ptr()), func.arity())
    };
    Ok(())
}

/// `rb_define_module_function`, inside the protection.
#[inline(always)]
pub fn rb_define_module_function(
    _: &Protected,
    klass: Nsp,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: as `rb_define_method`.
    unsafe {
        rb_sys::rb_define_module_function(
            klass.into_c(),
            name.ptr(),
            Some(func.ptr()),
            func.arity(),
        )
    };
    Ok(())
}

/// `rb_define_singleton_method`, inside the protection: [`Refused::NoClass`],
/// and nothing defined, for a hidden object, which has no class to hang a
/// singleton class on, and [`Refused::Frozen`] for a frozen heap object (an
/// immediate is the C's own `TypeError`).
#[inline(always)]
pub fn rb_define_singleton_method(
    _: &Protected,
    obj: Value,
    name: AsciiName<'_>,
    func: MethodFn,
) -> Result<(), Refused> {
    classed(obj)?;
    if !crate::non_raising::special_const_p(obj) {
        unfrozen(obj)?;
    }
    // SAFETY: as `rb_define_method`; an object with no singleton class (an
    // immediate) is the C's `TypeError`, raised inside the protection.
    unsafe {
        rb_sys::rb_define_singleton_method(obj.into_c(), name.ptr(), Some(func.ptr()), func.arity())
    };
    Ok(())
}

/* ---- the definitions that change a class or module ---- */

/// `rb_const_set`, inside the protection: refused for a frozen namespace,
/// whose `FrozenError` the C would word with its `to_s`.
#[inline(always)]
pub fn rb_const_set(_: &Protected, space: Nsp, name: Id, val: Value) -> Result<(), Refused> {
    unfrozen(space.as_value())?;
    // SAFETY: a class or module, unfrozen, a name and a value, by their
    // types; the token is the protection and the GVL.
    unsafe { rb_sys::rb_const_set(space.into_c(), name.into_c(), val.into_c()) };
    Ok(())
}

/// `rb_define_class_under`, inside the protection: refused for a frozen
/// `outer`. `super_` is asked for its own superclass first, which raises
/// `TypeError` for a class that was never initialised (`Class.allocate`): the
/// C would take it as a superclass and define a class whose ancestry is
/// broken.
#[inline(always)]
pub fn rb_define_class_under(
    _: &Protected,
    outer: Nsp,
    name: AsciiName<'_>,
    super_: Cls,
) -> Result<Cls, Refused> {
    unfrozen(outer.as_value())?;
    // SAFETY: classes and an ASCII name, by their types; the token is the
    // protection and the GVL. The superclass read raises only in the
    // protection, for a class never initialised.
    unsafe {
        rb_sys::rb_class_superclass(super_.into_c());
        Ok(FromC::from_c(rb_sys::rb_define_class_under(
            outer.into_c(),
            name.ptr(),
            super_.into_c(),
        )))
    }
}

/// `rb_define_module_under`, inside the protection: refused for a frozen
/// `outer`.
#[inline(always)]
pub fn rb_define_module_under(
    _: &Protected,
    outer: Nsp,
    name: AsciiName<'_>,
) -> Result<Mdl, Refused> {
    unfrozen(outer.as_value())?;
    // SAFETY: a class or module and an ASCII name, by their types; the token
    // is the protection and the GVL.
    Ok(unsafe { FromC::from_c(rb_sys::rb_define_module_under(outer.into_c(), name.ptr())) })
}

/// `rb_include_module`, inside the protection: refused for a frozen `klass`.
#[inline(always)]
pub fn rb_include_module(_: &Protected, klass: Nsp, module: Mdl) -> Result<(), Refused> {
    unfrozen(klass.as_value())?;
    // SAFETY: a class or module and a module, by their types; the token is
    // the protection and the GVL.
    unsafe { rb_sys::rb_include_module(klass.into_c(), module.into_c()) };
    Ok(())
}

/* ---- the calls that take or answer an encoding ---- */

/// `rb_enc_find_index` and `rb_enc_from_index`, inside the protection: the
/// encoding named `name`, `None` for a name Ruby does not know. The lookup
/// loads an encoding not yet loaded, so the one answered is complete: only a
/// loaded encoding is an [`Enc`], whose fields no one writes again.
#[inline(always)]
pub fn rb_enc_find_index(_: &Protected, name: &core::ffi::CStr) -> Option<Enc> {
    // SAFETY: a NUL-terminated name, by its type; the token is the
    // protection and the GVL.
    let index = unsafe { rb_sys::rb_enc_find_index(name.as_ptr()) };
    if index < 0 {
        return None;
    }
    // SAFETY: an index the lookup just answered, so its encoding is loaded.
    unsafe { crate::non_raising::enc_loaded_at(index) }
}

/// `rb_enc_interned_str`, inside the protection.
#[inline(always)]
pub fn rb_enc_interned_str(_: &Protected, bytes: CBytes<'_>, enc: Enc) -> Str {
    // SAFETY: `bytes` valid for its length, a live encoding, by their types;
    // the token is the protection and the GVL.
    unsafe {
        FromC::from_c(rb_sys::rb_enc_interned_str(
            bytes.ptr(),
            bytes.len().get(),
            enc.as_ptr(),
        ))
    }
}

/// `rb_intern3`, inside the protection: the name of `bytes` in `enc`.
#[inline(always)]
pub fn rb_intern3(_: &Protected, bytes: CBytes<'_>, enc: Enc) -> Id {
    // SAFETY: as `rb_enc_interned_str`.
    Id::from_raw(unsafe { rb_sys::rb_intern3(bytes.ptr(), bytes.len().get(), enc.as_ptr()) })
}

/// `rb_check_typeddata`, inside the protection: the data pointer of `obj`,
/// a TypedData object of `data_type`; a value of another type raises
/// `TypeError`.
#[inline(always)]
pub fn rb_check_typeddata(_: &Protected, obj: Value, data_type: &DataType) -> *mut c_void {
    // SAFETY: a `Value` is an object (never `Qundef`, which only the C
    // makes), and a type's own table; the token is the protection and the
    // GVL.
    unsafe { rb_sys::rb_check_typeddata(obj.into_c(), data_type.into_c()) }
}

/// `rb_range_values`, inside the protection: a Range's first end, last end
/// and whether it excludes the last. The fields are read: for a Range, which
/// `Rng` proves, no method is called.
#[inline(always)]
pub fn rb_range_values(_: &Protected, range: Rng) -> (Value, Value, bool) {
    let nil = range.as_value().ruby().qnil();
    let (mut beg, mut end) = (nil.as_raw(), nil.as_raw());
    let mut excl: core::ffi::c_int = 0;
    // SAFETY: a Range, by its kind; the three out-pointers are locals of
    // this frame, live for the call; the token is the protection and the GVL.
    let is_range =
        unsafe { rb_sys::rb_range_values(range.into_c(), &mut beg, &mut end, &mut excl) };
    debug_assert!(is_range != 0);
    // SAFETY: the Range's own ends, or nil: values, never `Qundef`.
    unsafe { (Value::from_raw(beg), Value::from_raw(end), excl != 0) }
}

/// `rb_hash_lookup2`, inside the protection: the value `key` has in `hash`,
/// or `None` for no entry. The C's "no value" marker is kept inside. A key
/// that is not one Ruby hashes in C is refused, as [`rb_hash_aset`] refuses it.
#[inline(always)]
pub fn rb_hash_lookup2(_: &Protected, hash: Hsh, key: Value) -> Result<Option<Value>, Refused> {
    plain_key(key)?;
    // SAFETY: a Hash and a key Ruby hashes in C; the token is the protection
    // and the GVL. `Qundef` is the answer for no entry, and is not handed out.
    let v = unsafe { rb_sys::rb_hash_lookup2(hash.into_c(), key.into_c(), crate::value::QUNDEF) };
    Ok((v != crate::value::QUNDEF).then(|| unsafe { Value::from_raw(v) }))
}

/// `rb_big2str(x, 10)`, inside the protection: the decimal digits of a
/// Bignum, as a new US-ASCII String. The base is fixed at 10, as every
/// caller has it.
#[inline(always)]
pub fn rb_big2str(_: &Protected, x: Big) -> Str {
    // SAFETY: a Bignum, which `Big` proves; a valid base; the token is the
    // protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_big2str(x.into_c(), 10)) }
}

/// `rb_to_encoding`, inside the protection: the encoding `obj` (an
/// `Encoding`, or a name) names. `None` for a hidden object,
/// which the C would send a method to. A name Ruby does not know raises.
#[inline(always)]
pub fn rb_to_encoding(_: &Protected, obj: Value) -> Option<Enc> {
    if crate::non_raising::hidden_p(obj) {
        return None;
    }
    // SAFETY: a value Ruby can call, as checked; the token is the protection
    // and the GVL.
    Enc::from_c(unsafe { rb_sys::rb_to_encoding(obj.into_c()) })
}

/// `rb_str_to_inum(str, 10, 1)`, inside the protection: the Integer the
/// decimal digits of `str` spell, and `ArgumentError` for anything else. The
/// base is fixed: the C reverses a negative base's sign before it checks it,
/// which overflows for `INT_MIN`.
#[inline(always)]
pub fn rb_str_to_inum(_: &Protected, str_: Str) -> Int {
    // SAFETY: a String, by its kind; base 10 and `badcheck` are the C's own
    // values; the token is the protection and the GVL.
    unsafe { FromC::from_c(rb_sys::rb_str_to_inum(str_.into_c(), 10, 1)) }
}

/// `rb_ivar_set`, inside the protection.
///
/// # Safety
/// `name` is no `@` name - Ruby's Ractor checks on an ivar apply to those
/// alone - and one the extension owns, not one Ruby keeps its own state
/// under. When Ractors share `obj` - a class, a module, an object marked
/// shareable - `val` is shareable: the C does not check it for a name
/// without `@`, and would hand `val` to every Ractor that reads it.
///
/// A frozen `obj` (the C's `FrozenError`, worded by calling its `inspect`)
/// is [`Refused::Frozen`], and a hidden one (a new ivar's shape is read from
/// its class, which it has none of) [`Refused::NoClass`].
#[inline(always)]
pub unsafe fn rb_ivar_set(
    _: &Protected,
    obj: Value,
    name: Id,
    val: Value,
) -> Result<Value, Refused> {
    classed(obj)?;
    unfrozen(obj)?;
    // SAFETY: the caller's contract, and `obj` unfrozen with a class (above);
    // the token is the protection and the GVL.
    Ok(unsafe {
        Value::from_raw(rb_sys::rb_ivar_set(
            obj.into_c(),
            name.into_c(),
            val.into_c(),
        ))
    })
}
