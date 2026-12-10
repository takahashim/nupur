//! Ruby's C that raises nothing, outside the protection, each call taking a
//! proof of the GVL - the value it is about ([`Value`]), or the token
//! ([`Ruby`]) when it takes none. Not all of it reads: some C here writes
//! (`rb_obj_hide`, `rb_gc_adjust_memory_usage`, `ruby_xfree`) or releases the
//! GVL (`rb_thread_call_without_gvl2`); what they share is that none can
//! raise. Here are the C functions the lints' table finds no raise in
//! (`nupur_lints`' `NON_RAISING`, and the one `REVIEWED` for any caller),
//! the inline reads of rb-sys's stable API, and the C globals that hold a
//! class.
//!
//! A function that can raise, but raises nothing under a precondition
//! (`rb_enc_get` of a String, `rb_gc_mark` in a mark callback), is here
//! named for that precondition, which its `unsafe` contract states: a
//! caller inherits no reason it has not shown in its own SAFETY.
//!
//! The stable API's lengths come back in Rust's widths (`usize`, `i64`),
//! through [`crate::int`]. The C functions keep their C signatures.
//!
//! # Safety
//!
//! A function is an `unsafe fn` for what its types cannot show: a value of
//! the kind the C function names (a String, a Bignum), a pointer to memory
//! it may read (or write, or free) for the call. A value being live, and the
//! GVL held, are the [`Value`]'s and the [`Ruby`]'s.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use core::ffi::{c_int, c_void};

use rb_sys::stable_api::{get_default, StableApiDefinition};

use crate::data_type::DataType;
use crate::value::{Root, Ruby, Value, QTRUE};
use crate::{rb_encoding, ruby_value_type, size_t, ssize_t};
use rb_sys::rb_unblock_function_t;
use rb_sys::VALUE;

macro_rules! with_gvl {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, with the GVL; raises nothing.")]
        #[inline(always)]
        pub unsafe fn $name(_: &Ruby, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: the caller's (the module's contract); the token is the
            // GVL.
            unsafe { rb_sys::$name($($arg),*) }
        }
    )*};
}

with_gvl! {
    fn rb_block_given_p() -> c_int;
    fn rb_ext_ractor_safe(flag: bool);
    fn rb_gc_adjust_memory_usage(diff: ssize_t);
    fn rb_keyword_given_p() -> c_int;
    fn rb_thread_call_without_gvl2(
        func: Option<unsafe extern "C" fn(arg1: *mut c_void) -> *mut c_void>,
        data1: *mut c_void,
        ubf: rb_unblock_function_t,
        data2: *mut c_void
    ) -> *mut c_void;
}

/// `rb_ascii8bit_encindex`: the index of the binary encoding, a constant.
#[inline(always)]
pub fn rb_ascii8bit_encindex(_: &Ruby) -> c_int {
    // SAFETY: a constant read; the token is the GVL.
    unsafe { rb_sys::rb_ascii8bit_encindex() }
}

/// `rb_usascii_encindex`: the index of US-ASCII, a constant.
#[inline(always)]
pub fn rb_usascii_encindex(_: &Ruby) -> c_int {
    // SAFETY: a constant read; the token is the GVL.
    unsafe { rb_sys::rb_usascii_encindex() }
}

/// `rb_utf8_encindex`: the index of UTF-8, a constant.
#[inline(always)]
pub fn rb_utf8_encindex(_: &Ruby) -> c_int {
    // SAFETY: a constant read; the token is the GVL.
    unsafe { rb_sys::rb_utf8_encindex() }
}

/// `rb_obj_hide`: take `obj`'s class away.
///
/// # Safety
///
/// `obj` is an object no Ruby code holds, and none will be handed while it
/// is hidden. An immediate has no header to take the class from: it is left
/// as it is.
#[inline(always)]
pub unsafe fn rb_obj_hide(obj: Value) {
    if special_const_p(obj) {
        return;
    }
    // SAFETY: a heap object, as checked, and the rest the contract.
    unsafe { rb_sys::rb_obj_hide(obj.as_raw()) };
}

/// `rb_typeddata_is_kind_of`: is `obj` a TypedData object of `data_type`?
#[inline(always)]
pub fn rb_typeddata_is_kind_of(obj: Value, data_type: &DataType) -> bool {
    // SAFETY: `obj` is live, and `data_type` a type's own table.
    unsafe { rb_sys::rb_typeddata_is_kind_of(obj.as_raw(), data_type.as_ptr()) != 0 }
}

/* ---- a heap object's header ---- */

/// The header every heap object starts with (`RBasic`), at the address a
/// non-immediate's word is.
#[inline(always)]
fn rbasic(v: Value) -> *mut rb_sys::RBasic {
    v.as_raw() as *mut rb_sys::RBasic
}

/// A heap object's header flags word (`RBasic::flags`), as bits.
///
/// # Safety
///
/// `v` is a heap object (not an immediate), whose header is `RBasic`.
#[inline(always)]
unsafe fn rbasic_flags(v: Value) -> usize {
    // SAFETY: the contract.
    crate::int::word(unsafe { (*rbasic(v)).flags })
}

/// A heap object's `RBasic::klass` word, raw: `None` for an immediate,
/// which has no header; 0 for a hidden object, which has no class.
#[inline(always)]
fn header_klass_word(v: Value) -> Option<VALUE> {
    // SAFETY: a heap object, as `special_const_p` has just found.
    (!special_const_p(v)).then(|| unsafe { (*rbasic(v)).klass })
}

/// A heap object's class as its header holds it (`RBasic::klass`): no
/// method call, no singleton class made. `None` for an immediate, which
/// has no header, and for a hidden object, which has no class - a zero
/// word is no `Value` of Ruby's (it is `false`).
#[inline(always)]
pub fn header_klass(v: Value) -> Option<Value> {
    // SAFETY: a heap object with a class, which lives as long as its
    // instance.
    header_klass_word(v)
        .filter(|&k| k != 0)
        .map(|k| unsafe { Value::from_raw(k) })
}

/// Whether a heap object's header holds `class` as its class: no method
/// call, no singleton class made. `false` for an immediate, and for a hidden
/// object (a class is never the zero word).
#[inline(always)]
pub fn header_klass_is(v: Value, class: Value) -> bool {
    /* A zero word is a hidden object's, and Ruby's `false`: no class. */
    class.as_raw() != 0 && header_klass_word(v) == Some(class.as_raw())
}

/// Whether `v` is a hidden object: a heap object whose header holds no
/// class (`rb_obj_hide`'s), which Ruby code given would crash on. An
/// immediate is not.
#[inline(always)]
pub fn hidden_p(v: Value) -> bool {
    header_klass_word(v) == Some(0)
}

/// Whether `v` is marked shareable between Ractors: an immediate, or a heap
/// object with `RUBY_FL_SHAREABLE`. A flag read, so `false` is not "not
/// shareable": Ruby marks a frozen object only when it is first asked, and
/// `rb_ractor_shareable_p_continue` (which walks it, allocating) answers
/// one not marked yet.
#[inline(always)]
pub fn marked_shareable_p(v: Value) -> bool {
    const SHAREABLE: usize = rb_sys::ruby_fl_type::RUBY_FL_SHAREABLE as usize;
    // SAFETY: a live value; a non-immediate has a header to read.
    special_const_p(v) || unsafe { rbasic_flags(v) } & SHAREABLE != 0
}

/// Marks a String's bytes known valid in its encoding - all ASCII
/// (`7BIT`) when `ascii`, else `VALID` - so Ruby never scans them for it:
/// `RB_ENC_CODERANGE_SET`, an inline function of Ruby's headers, which
/// replaces the bits under `RUBY_ENC_CODERANGE_MASK` in the header flags.
///
/// # Safety
///
/// `v` is a String that no other thread can see yet, and its bytes are
/// valid in its encoding (and all ASCII when `ascii`). Ruby's string
/// functions take the mark on trust: a wrong one breaks an invariant they
/// rely on.
#[inline]
pub unsafe fn str_mark_coderange(v: Str, ascii: bool) {
    let v = v.as_value();
    use rb_sys::ruby_coderange_type as cr;
    let mark = if ascii {
        cr::RUBY_ENC_CODERANGE_7BIT
    } else {
        cr::RUBY_ENC_CODERANGE_VALID
    } as VALUE;
    let mask = cr::RUBY_ENC_CODERANGE_MASK as VALUE;
    // SAFETY: the contract: a heap object (a String), seen by this thread
    // alone, whose header is `RBasic`.
    unsafe {
        let basic = rbasic(v);
        (*basic).flags = ((*basic).flags & !mask) | mark;
    }
}

/* ---- the stable API's inline reads ---- */

/// `RB_TEST`: Ruby's truthiness.
#[inline(always)]
pub fn rb_test(v: Value) -> bool {
    get_default().rb_test(v.as_raw())
}

/// `RB_SPECIAL_CONST_P`: an immediate.
#[inline(always)]
pub fn special_const_p(v: Value) -> bool {
    get_default().special_const_p(v.as_raw())
}

/// `RB_FIXNUM_P`.
#[inline(always)]
pub fn fixnum_p(v: Value) -> bool {
    get_default().fixnum_p(v.as_raw())
}

/// `RB_OBJ_FROZEN`: an immediate (a Fixnum, a Symbol, `nil`) is always
/// frozen, and only a heap object has a header to read.
#[inline(always)]
pub fn frozen_value_p(v: Value) -> bool {
    // SAFETY: a heap object, as `special_const_p` has just found.
    special_const_p(v) || unsafe { get_default().frozen_p(v.as_raw()) }
}

/// `rb_type`.
#[inline(always)]
pub fn rb_type(v: Value) -> ruby_value_type {
    // SAFETY: a live value, by type.
    unsafe { get_default().rb_type(v.as_raw()) }
}

/// `RB_SYMBOL_P`.
#[inline(always)]
pub fn symbol_p(v: Value) -> bool {
    // SAFETY: a live value, by type.
    unsafe { get_default().symbol_p(v.as_raw()) }
}

/// `RB_INTEGER_TYPE_P`.
#[inline(always)]
pub fn integer_type_p(v: Value) -> bool {
    // SAFETY: a live value, by type.
    unsafe { get_default().integer_type_p(v.as_raw()) }
}

/// `RB_FLOAT_TYPE_P`.
#[inline(always)]
pub fn float_type_p(v: Value) -> bool {
    // SAFETY: a live value, by type.
    unsafe { get_default().float_type_p(v.as_raw()) }
}

#[inline(always)]
unsafe fn rstring_len(v: Value) -> usize {
    // SAFETY: the caller's: a live String.
    crate::int::len(unsafe { get_default().rstring_len(v.as_raw()) })
}

#[inline(always)]
unsafe fn rstring_ptr(v: Value) -> *const core::ffi::c_char {
    // SAFETY: the caller's: a live String.
    unsafe { get_default().rstring_ptr(v.as_raw()) }
}

#[inline(always)]
unsafe fn rarray_len(v: Value) -> usize {
    // SAFETY: the caller's: a live Array.
    crate::int::len(unsafe { get_default().rarray_len(v.as_raw()) })
}

/// `RTYPEDDATA_GET_DATA`.
#[inline(always)]
pub unsafe fn rtypeddata_get_data(v: Value) -> *mut c_void {
    // SAFETY: the caller's: a live TypedData object.
    unsafe { get_default().rtypeddata_get_data(v.as_raw()) }
}

/* ---- the C globals that hold a class ---- */

macro_rules! globals {
    ($($name:ident,)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, a C global Ruby sets once at boot.")]
        #[inline(always)]
        #[allow(non_snake_case)]
        pub fn $name(_: &Ruby) -> Cls {
            // SAFETY: set at boot and never again, to a class that lives as
            // long as the process; a Ruby thread (the token) runs after boot.
            unsafe { Cls::new_unchecked(Value::from_raw(rb_sys::$name)) }
        }
    )*};
}

globals! {
    rb_cArray,
    rb_cEncoding,
    rb_cFloat,
    rb_cHash,
    rb_cInteger,
    rb_cObject,
    rb_cRange,
    rb_cString,
    rb_cSymbol,
}

macro_rules! exception_globals {
    ($($name:ident,)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, an exception class Ruby sets once at boot.")]
        #[inline(always)]
        #[allow(non_snake_case)]
        pub fn $name(_: &Ruby) -> Exc {
            // SAFETY: set at boot and never again, to a class deriving from
            // `Exception` that lives as long as the process; a Ruby thread
            // (the token) runs after boot.
            unsafe { Exc::new_unchecked(Value::from_raw(rb_sys::$name)) }
        }
    )*};
}

exception_globals! {
    rb_eArgError,
    rb_eEncodingError,
    rb_eException,
    rb_eFrozenError,
    rb_eIndexError,
    rb_eKeyError,
    rb_eLoadError,
    rb_eNoMemError,
    rb_eNotImpError,
    rb_eRangeError,
    rb_eRuntimeError,
    rb_eStandardError,
    rb_eStopIteration,
    rb_eThreadError,
    rb_eTypeError,
    rb_eZeroDivError,
}

/* ---- the C calls that raise, but not under their precondition ---- */
/*
 * Each of these C functions can raise, and raises nothing under one
 * precondition, which the wrapper's name and contract state: the reason is
 * the precondition's, so a caller that upholds it (its `unsafe` block's
 * SAFETY says how) inherits nothing it has not shown. The `allow` is at the
 * one call of the C function, here.
 */

/// A String locked by `rb_str_locktmp` (`raising::rb_str_locktmp` makes it),
/// whose lock is still held. It is not `Copy`: [`str_unlocktmp`] takes it,
/// so a lock is released once, and only a String that is locked is.
pub struct LockedStr(pub(crate) Str);

impl LockedStr {
    /// The String it locks.
    #[inline(always)]
    pub fn as_str(&self) -> Str {
        self.0
    }
}

/// `rb_str_unlocktmp` of a String locked with `rb_str_locktmp`: clears the
/// lock flag, and allocates nothing.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_str_unlocktmp raises only for a String that is not locked; a LockedStr is one"
    )
)]
pub fn str_unlocktmp(locked: LockedStr) {
    // SAFETY: the String is locked (`locked` is made only by a successful
    // `rb_str_locktmp` and is consumed here), so the one raise, for an
    // unlocked String, cannot happen.
    unsafe {
        rb_sys::rb_str_unlocktmp(locked.0.as_value().as_raw());
    }
}

/// `rb_attr_get` of a hidden ivar: one whose name has no `@`. A hidden
/// object is answered as `nil`, as an ivar never set is: Ruby keeps objects
/// of its own under such names (a Struct class's `__members__`, an Array
/// with no class), and one handed on would crash whoever reads its class.
///
/// # Safety
///
/// `id` is a name without `@` (`rb_is_instance_id` is false for it).
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_attr_get raises only RactorIsolationError, and only for an @ name (rb_is_instance_id) of a class, a module or a shareable object read from another Ractor; the contract is a name without @"
    )
)]
pub unsafe fn attr_get_hidden(obj: Value, id: crate::value::Id) -> Value {
    // SAFETY: the contract; the ivar's value, live while `obj` is, or `nil`.
    let v = unsafe { Value::from_raw(rb_sys::rb_attr_get(obj.as_raw(), id.as_raw())) };
    if hidden_p(v) {
        return obj.ruby().qnil();
    }
    v
}

/// `rb_obj_is_kind_of` of a class or module: an instance of `module` or of
/// one deriving from it? Runs no Ruby code. `false` for `Qundef` and for a
/// hidden object, which have no class for the C to read: `CLASS_OF` assumes
/// every special constant is one of its classes, and a hidden object's
/// class word is zero. Special constants with a class (a Fixnum, `true`)
/// are asked as they are.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "its one raise, a non-class, is ruled out by the kind `module` carries"
    )
)]
pub fn obj_is_kind_of_module(v: Value, module: Nsp) -> bool {
    if hidden_p(v) {
        return false;
    }
    // SAFETY: `module` is a Class or a Module, by its kind, so the C's one
    // raise (a non-class) cannot happen; and `v` has a class to read.
    unsafe { rb_sys::rb_obj_is_kind_of(v.as_raw(), module.as_value().as_raw()) == QTRUE }
}

/// `rb_class_inherited_p` of two classes or modules: is `sub` `sup` or a
/// descendant of it? Runs no Ruby code.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "its one raise, a non-class, is ruled out by the kinds `sub` and `sup` carry"
    )
)]
pub fn class_inherited_p_of_modules(sub: Nsp, sup: Nsp) -> bool {
    // SAFETY: both are Classes or Modules, by their kinds, so the C's one
    // raise (a non-class) cannot happen.
    unsafe {
        rb_sys::rb_class_inherited_p(sub.as_value().as_raw(), sup.as_value().as_raw()) == QTRUE
    }
}

/// `rb_str_set_len(str, 0)` of a String just made: empty it.
///
/// # Safety
///
/// `str` is an unfrozen String that nothing else holds - so it is not
/// locked (`rb_str_locktmp`) and its buffer is not shared with another
/// String, for which `rb_str_set_len` raises too.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_str_set_len raises for a frozen, locked or buffer-sharing String or a length past its room; the contract is a String just made, unfrozen, unlocked and unshared, and 0 is within any room"
    )
)]
pub unsafe fn str_empty_unfrozen(str: Str) {
    // SAFETY: the contract.
    unsafe { rb_sys::rb_str_set_len(str.as_value().as_raw(), 0) }
}

/* ---- from a TypedData type's GC callbacks, whose contract is the proof ---- */

/// `rb_gc_mark`, from a TypedData type's mark callback.
///
/// # Safety
///
/// Called from a `dmark` callback in Ruby's mark phase, on one of the
/// object's slots (a live value, or `Qfalse`, which a mark ignores), with
/// nothing on the frames above it that a `longjmp` would leak.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_gc_mark raises NoMemoryError only when the mark stack cannot grow, a longjmp the contract's frame loses nothing to and every C extension's dmark is exposed to alike"
    )
)]
pub unsafe fn gc_mark_in_dmark(root: Root) {
    // SAFETY: the contract.
    unsafe { rb_sys::rb_gc_mark(root.as_raw()) }
}

/// `rb_gc_adjust_memory_usage(-n)`, from a TypedData type's free callback:
/// give back the `n` bytes the object had reported, as Ruby's own `xfree`
/// does from there. Takes no token: the callback is an entry Ruby calls,
/// and its contract is what proves the GVL.
///
/// # Safety
///
/// Called from a `dfree` callback, which the GC runs on a Ruby thread
/// holding the GVL.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(ffi_without_gvl_proof, reason = "the dfree contract is the proof")
)]
pub unsafe fn gc_give_back_in_dfree(n: ssize_t) {
    // SAFETY: the contract; a counter adjustment that only subtracts.
    unsafe { rb_sys::rb_gc_adjust_memory_usage(n.saturating_neg()) }
}

/// `ruby_xfree`, from a TypedData type's free callback: free the data
/// `rb_data_typed_object_zalloc`'s `xcalloc` made.
///
/// # Safety
///
/// Called from a `dfree` callback (as [`gc_give_back_in_dfree`]), on that
/// object's data, once.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(ffi_without_gvl_proof, reason = "the dfree contract is the proof")
)]
pub unsafe fn xfree_in_dfree(ptr: *mut c_void) {
    // SAFETY: the contract.
    unsafe { rb_sys::ruby_xfree(ptr) }
}

/* ---- what needs no proof of the GVL ---- */

/// `ruby_native_thread_p`: whether this thread is one Ruby made. The one
/// read that needs no proof - it is the question of whether there is one -
/// and is safe from any thread.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        ffi_without_gvl_proof,
        reason = "asks whether this is a Ruby thread at all, which any thread may ask"
    )
)]
pub fn ruby_native_thread_p() -> bool {
    // SAFETY: reads the thread-local Ruby keeps for its own threads, and
    // answers 0 on any other.
    unsafe { rb_sys::ruby_native_thread_p() != 0 }
}

/// Whether the stack is nearly spent (`ruby_stack_check`), on a thread Ruby
/// runs - with the GVL or without it, as each reads its own stack's bounds.
/// A thread Ruby does not run has no execution context to read, and is
/// answered "room left", as a build with no probe answers. Safe from any
/// thread, so it takes no proof.
#[inline]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        ffi_without_gvl_proof,
        reason = "reads the stack only on a thread Ruby made, with the GVL or without it, as `ruby_native_thread_p` answers first"
    )
)]
pub fn ruby_stack_low() -> bool {
    // SAFETY: `ruby_stack_check` runs only on a thread Ruby made, where it
    // takes no argument, raises nothing, and reads that thread's bounds.
    ruby_native_thread_p() && unsafe { rb_sys::ruby_stack_check() != 0 }
}

/// The running Ruby's API `MAJOR.MINOR`, read from the `ruby_api_version`
/// it exports (three ints, whose layout no Ruby changes). Needs no proof:
/// libruby is loaded before any of this runs.
#[inline]
pub fn running_api_version() -> (i64, i64) {
    // SAFETY: an immutable `const int[3]` libruby exports, read by value.
    let (major, minor) = unsafe { (rb_sys::ruby_api_version[0], rb_sys::ruby_api_version[1]) };
    (i64::from(major), i64::from(minor))
}

/* ---- a value proved to be of a kind, read with no check of its own ---- */

macro_rules! kind {
    ($(#[$doc:meta])* $name:ident, $test:expr) => {
        $(#[$doc])*
        #[derive(Clone, Copy)]
        #[repr(transparent)]
        pub struct $name(Value);

        impl $name {
            /// `v` as this kind, found by testing it: the one test, whose
            /// answer every read of the kind then rests on.
            #[inline(always)]
            pub fn new(v: Value) -> Option<$name> {
                let test: fn(Value) -> bool = $test;
                test(v).then_some($name(v))
            }

            /// `v`, which the caller knows to be one.
            ///
            /// # Safety
            ///
            /// `v` is of this kind, and stays so: an object's type never
            /// changes after it is made.
            #[inline(always)]
            pub const unsafe fn new_unchecked(v: Value) -> $name {
                $name(v)
            }

            /// The value, as the plain one.
            #[inline(always)]
            pub const fn as_value(self) -> Value {
                self.0
            }
        }
    };
}

kind!(
    /// A String.
    Str,
    |v| rb_type(v) == ruby_value_type::RUBY_T_STRING
);
kind!(
    /// An Array.
    Ary,
    |v| rb_type(v) == ruby_value_type::RUBY_T_ARRAY
);
kind!(
    /// A Float: a flonum or a heap Float.
    Flo,
    float_type_p
);

/// A String's header flags word, as bits.
#[inline(always)]
pub fn string_flags(s: Str) -> usize {
    // SAFETY: a String is a heap object, whose header is `RBasic`.
    unsafe { rbasic_flags(s.0) }
}

/// `RSTRING_LEN`, as a `usize`.
#[inline(always)]
pub fn string_len(s: Str) -> usize {
    // SAFETY: a String, by its kind.
    unsafe { rstring_len(s.0) }
}

/// A String's buffer and length in bytes (`RSTRING_PTR`, `RSTRING_LEN`).
/// The pointer is good only while nothing can move, grow or free the buffer.
#[inline(always)]
pub fn string_parts(s: Str) -> (*const core::ffi::c_char, usize) {
    // SAFETY: a String, by its kind.
    unsafe { (rstring_ptr(s.0), rstring_len(s.0)) }
}

/// `RARRAY_LEN`, as a `usize`.
#[inline(always)]
pub fn array_len(a: Ary) -> usize {
    // SAFETY: an Array, by its kind.
    unsafe { rarray_len(a.0) }
}

/// `RARRAY_AREF` after a length check: element `i`, or `None` past the end.
/// Inline, where `rb_ary_entry` would be a call into Ruby for each element;
/// the pointer is read and used at once, with nothing between that could
/// move the elements or change the length.
#[inline(always)]
pub fn array_get(a: Ary, i: usize) -> Option<Value> {
    if i >= array_len(a) {
        return None;
    }
    // SAFETY: `i` is below the length just read, so the element at it is
    // inside the Array's buffer, and live while the Array is.
    Some(unsafe { Value::from_raw(*get_default().rarray_const_ptr(a.0.as_raw()).add(i)) })
}

/// `NUM2DBL` of a Float.
#[inline(always)]
pub fn float_value(f: Flo) -> f64 {
    // SAFETY: a Float (flonum or heap), by its kind.
    unsafe { get_default().num2dbl(f.0.as_raw()) }
}

kind!(
    /// A Symbol, static or dynamic.
    Sym,
    symbol_p
);
kind!(
    /// A Class.
    Cls,
    |v| rb_type(v) == ruby_value_type::RUBY_T_CLASS
);
kind!(
    /// A Module that is not a Class.
    Mdl,
    |v| rb_type(v) == ruby_value_type::RUBY_T_MODULE
);
kind!(
    /// A Class or a Module: what holds constants and methods.
    Nsp,
    |v| matches!(
        rb_type(v),
        ruby_value_type::RUBY_T_CLASS | ruby_value_type::RUBY_T_MODULE
    )
);

kind!(
    /// A Class deriving from `Exception`: what `rb_exc_new_str` makes an
    /// exception of.
    Exc,
    exception_class_p
);

kind!(
    /// A Range, or an instance of a subclass of it: what `rb_range_values`
    /// reads the fields of, with no method called.
    Rng,
    range_p
);

/// Is `v` a Range (or an instance of a subclass)?
fn range_p(v: Value) -> bool {
    obj_is_kind_of_module(v, rb_cRange(v.ruby()).namespace())
}

/// Is `v` a Class that is `Exception` or derives from it?
fn exception_class_p(v: Value) -> bool {
    let Some(class) = Cls::new(v) else {
        return false;
    };
    let exception = rb_eException(v.ruby()).as_cls().namespace();
    class_inherited_p_of_modules(class.namespace(), exception)
}

impl Exc {
    /// The Class it is: an exception class is a Class by its test.
    #[inline(always)]
    pub const fn as_cls(self) -> Cls {
        Cls(self.0)
    }
}

/// A static Symbol, kept as its bits: the immediate Ruby makes of an
/// interned name (`rb_intern`'s ID). It is no heap object, so the GC neither
/// moves nor frees it, and it is one value in every Ractor for the life of
/// the process; so, unlike a [`Sym`], it may be kept in a `static`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticSym(VALUE);

impl Sym {
    /// This Symbol as a [`StaticSym`], or `None` for a dynamic one (a heap
    /// object, which the GC may move or free).
    #[inline(always)]
    pub fn pin_static(self) -> Option<StaticSym> {
        let bits = self.0.as_raw();
        get_default().static_sym_p(bits).then_some(StaticSym(bits))
    }
}

impl StaticSym {
    /// The Symbol it was made from.
    #[inline(always)]
    pub fn get(self, _: &Ruby) -> Sym {
        // SAFETY: the bits are a static Symbol's (`pin_static` is the only
        // way to a `StaticSym`): an immediate, which no collection moves or
        // frees, and its ID is never collected. The GVL is held (`&Ruby`),
        // as every `Value` is.
        unsafe { Sym::new_unchecked(Value::from_raw(self.0)) }
    }
}

impl Cls {
    /// The Class as a namespace.
    #[inline(always)]
    pub const fn namespace(self) -> Nsp {
        Nsp(self.0)
    }
}

impl Mdl {
    /// The Module as a namespace.
    #[inline(always)]
    pub const fn namespace(self) -> Nsp {
        Nsp(self.0)
    }
}

kind!(
    /// A Hash.
    Hsh,
    |v| rb_type(v) == ruby_value_type::RUBY_T_HASH
);
kind!(
    /// An Integer: a Fixnum or a Bignum.
    Int,
    integer_type_p
);

/// `RHASH_SIZE`.
#[inline(always)]
pub fn hash_len(h: Hsh) -> usize {
    // SAFETY: a Hash, by its kind.
    unsafe { get_default().rhash_size(h.0.as_raw()) }
}

/// An Integer found to be a Bignum: a heap object whose header the `big*`
/// calls read. Made only by [`Int::split`].
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Big(Value);

impl Big {
    /// The value, as the plain one.
    #[inline(always)]
    pub const fn as_value(self) -> Value {
        self.0
    }
}

/// What an [`Int`] is, found by the one test of its tag.
#[derive(Clone, Copy)]
pub enum IntKind {
    /// A Fixnum, with its value.
    Fixnum(i64),
    /// A Bignum.
    Bignum(Big),
}

impl Int {
    /// A Fixnum with its value, or a Bignum: the Integer's one branch, which
    /// the reads that follow rest on.
    #[inline(always)]
    pub fn split(self) -> IntKind {
        let api = get_default();
        if api.fixnum_p(self.0.as_raw()) {
            IntKind::Fixnum(i64::from(api.fix2long(self.0.as_raw())))
        } else {
            /* An Integer that is no Fixnum is a Bignum. */
            IntKind::Bignum(Big(self.0))
        }
    }
}

/// `RBIGNUM_NEGATIVE_P`.
#[inline(always)]
pub fn bignum_negative_p(b: Big) -> bool {
    // SAFETY: a Bignum, by its kind.
    unsafe { get_default().bignum_negative_p(b.0.as_raw()) }
}

/// `rb_absint_size` of a Bignum: the bytes its magnitude takes. Reads its
/// digits, converts nothing.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "its raise is for a non-Integer, converted by `#to_int`; a Big is one"
    )
)]
pub fn bignum_absint_size(b: Big) -> size_t {
    // SAFETY: a Bignum, by its kind.
    unsafe { rb_sys::rb_absint_size(b.0.as_raw(), core::ptr::null_mut()) }
}

/* ---- encodings ---- */

/// One of Ruby's encodings: a `rb_encoding` that lives for the process and
/// is complete - an encoding not yet loaded is rewritten when it loads, so
/// none is made of one. Made only of what a call of Ruby's answered with
/// that is loaded: the UTF-8 encoding, a String's (which names one in use),
/// one `rb_enc_find_index` found (it loads), `rb_to_encoding`'s - so it is no
/// pointer of anyone's making, and no field of it is written again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Enc(core::ptr::NonNull<rb_encoding>);

impl Enc {
    /// The encoding at `p`, which a C call answered with.
    #[inline(always)]
    pub(crate) fn from_c(p: *const rb_encoding) -> Option<Enc> {
        core::ptr::NonNull::new(p.cast_mut()).map(Enc)
    }

    #[inline(always)]
    pub(crate) fn as_ptr(self) -> *const rb_encoding {
        self.0.as_ptr()
    }

    /// `rb_enc_to_index`: its index, as a String's flags carry it.
    #[inline(always)]
    #[cfg_attr(
        dylint_lib = "nupur_lints",
        allow(
            ffi_without_gvl_proof,
            reason = "reads a field of an encoding, which lives for the process and is never written"
        )
    )]
    pub fn index(self) -> c_int {
        // SAFETY: one of Ruby's encodings, which live for the process; the
        // read of its index field raises nothing and needs no GVL, for the
        // field is never written.
        unsafe { rb_sys::rb_enc_to_index(self.as_ptr()) }
    }

    /// The encoding's name, as Ruby spells it.
    #[inline]
    pub fn name(self) -> &'static core::ffi::CStr {
        // SAFETY: a live encoding's name is a NUL-terminated C string that
        // lives as long as the encoding, which is the process.
        unsafe { core::ffi::CStr::from_ptr((*self.as_ptr()).name) }
    }
}

/// `rb_utf8_encoding`: Ruby's UTF-8, an immutable global.
#[inline(always)]
pub fn utf8_encoding(_: &Ruby) -> Enc {
    // SAFETY: an immutable global, answered with the GVL held (`&Ruby`); a
    // pointer to a static, never null.
    unsafe { Enc(core::ptr::NonNull::new_unchecked(rb_sys::rb_utf8_encoding())) }
}

/// `rb_enc_from_index`: the encoding at `idx`, `None` for none.
///
/// # Safety
/// `idx` is an index `rb_enc_find_index` answered (which loads the encoding),
/// or one a String's tag holds: its encoding is loaded.
#[inline(always)]
pub(crate) unsafe fn enc_loaded_at(idx: c_int) -> Option<Enc> {
    // SAFETY: a table read; the contract says what it finds is complete.
    Enc::from_c(unsafe { rb_sys::rb_enc_from_index(idx) })
}

/// `rb_enc_get` of a String: the encoding it is tagged with.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_enc_get raises for a File (a method call) or a Symbol (a String made); a Str is a String, whose tag it reads"
    )
)]
pub fn string_encoding(s: Str) -> Enc {
    // SAFETY: a String, by its kind; Ruby answers the encoding its tag names,
    // one of its table's, never null.
    unsafe {
        Enc(core::ptr::NonNull::new_unchecked(rb_sys::rb_enc_get(
            s.0.as_raw(),
        )))
    }
}

/// `rb_enc_get_index` of a String: its encoding's index, looked up past the
/// ones its flags hold inline.
#[inline(always)]
#[cfg_attr(
    dylint_lib = "nupur_lints",
    allow(
        raising_call_outside_protect,
        reason = "rb_enc_get_index raises for a File or a Symbol, as rb_enc_get; a Str is a String, whose index is an ivar read when it is not inline"
    )
)]
pub fn string_encoding_index(s: Str) -> c_int {
    // SAFETY: a String, by its kind.
    unsafe { rb_sys::rb_enc_get_index(s.0.as_raw()) }
}
