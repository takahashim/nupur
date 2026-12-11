//! What a C call takes as a pointer and a length - values, or bytes - as one
//! argument whose length is one its C type holds, so a wrapper that takes
//! one needs no `unsafe` for the pair: the pointer is a slice's, valid for
//! the length, and the length fits the `long` (or the `int`) the call
//! declares. Made of a slice, which the caller keeps for the call - on its
//! stack, where the GC sees the values.

#![allow(unsafe_code)]

use core::ffi::c_int;
use core::marker::PhantomData;

use crate::int::Length;
use crate::value::Value;

/// A slice of values and its length as a C `long`, for a call that takes
/// `(long len, const VALUE *ptr)`.
#[derive(Clone, Copy)]
pub struct CValues<'a> {
    ptr: *const Value,
    len: Length,
    _slice: PhantomData<&'a [Value]>,
}

impl<'a> CValues<'a> {
    /// `vals` as the C array a call takes - `Value` is `repr(transparent)`
    /// over `VALUE` - or `None` for a length a `long` cannot hold.
    #[inline(always)]
    pub fn new(vals: &'a [Value]) -> Option<CValues<'a>> {
        Some(CValues {
            ptr: vals.as_ptr(),
            len: Length::new(vals.len())?,
            _slice: PhantomData,
        })
    }

    /// `len` values at `ptr`, or `None` for a length a `long` cannot
    /// hold: never cut short.
    ///
    /// # Safety
    /// `ptr` is valid for reads of `len` values for as long as the result
    /// is used, and those values are kept where the GC sees them.
    #[inline(always)]
    pub unsafe fn from_raw_parts(ptr: *const Value, len: usize) -> Option<CValues<'a>> {
        Some(CValues {
            ptr,
            len: Length::new(len)?,
            _slice: PhantomData,
        })
    }

    #[inline(always)]
    pub(crate) fn len(self) -> Length {
        self.len
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> *const Value {
        self.ptr
    }
}

/// A slice of keys and values, alternating, and its length as a `long`: an
/// even one, for a call that reads them two at a time
/// (`rb_hash_bulk_insert`'s).
#[derive(Clone, Copy)]
pub struct CPairs<'a>(CValues<'a>);

impl<'a> CPairs<'a> {
    /// `pairs` as the C array the call takes, or `None` for an odd length -
    /// a key without its value - or one a `long` cannot hold.
    #[inline(always)]
    pub fn new(pairs: &'a [Value]) -> Option<CPairs<'a>> {
        if !pairs.len().is_multiple_of(2) {
            return None;
        }
        CValues::new(pairs).map(CPairs)
    }

    /// `len` values at `ptr`, or `None` for an odd length or one a `long`
    /// cannot hold: the length is checked as converted, never rounded.
    ///
    /// # Safety
    /// As [`CValues::from_raw_parts`].
    #[inline(always)]
    pub unsafe fn from_raw_parts(ptr: *const Value, len: usize) -> Option<CPairs<'a>> {
        if !len.is_multiple_of(2) {
            return None;
        }
        // SAFETY: the caller's.
        unsafe { CValues::from_raw_parts(ptr, len) }.map(CPairs)
    }

    /// The keys: every other value, from the first.
    #[inline(always)]
    pub(crate) fn keys(self) -> impl Iterator<Item = Value> {
        // SAFETY: `ptr` is valid for `len` values for `'a` (the constructors'
        // contract), which `Value` is `repr(transparent)` over.
        let all = unsafe {
            core::slice::from_raw_parts(self.0.ptr(), crate::int::len(self.0.len().get()))
        };
        all.iter().step_by(2).copied()
    }

    #[inline(always)]
    pub(crate) fn len(self) -> Length {
        self.0.len()
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> *const Value {
        self.0.ptr()
    }
}

/// A slice of values and its length as an `int`, for a call that takes
/// `(int argc, const VALUE *argv)`.
#[derive(Clone, Copy)]
pub struct CArgs<'a> {
    ptr: *const Value,
    len: c_int,
    _slice: PhantomData<&'a [Value]>,
}

impl<'a> CArgs<'a> {
    /// `vals` as the C array a call takes, or `None` for a count an `int`
    /// cannot hold.
    #[inline(always)]
    pub fn new(vals: &'a [Value]) -> Option<CArgs<'a>> {
        Some(CArgs {
            ptr: vals.as_ptr(),
            len: crate::int::exact_int(vals.len())?,
            _slice: PhantomData,
        })
    }

    #[inline(always)]
    pub(crate) fn len(self) -> c_int {
        self.len
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> *const Value {
        self.ptr
    }
}

/// Text and its length as a `long`: the bytes of a `&str`, so UTF-8 by
/// their type, and whether they are all ASCII - what a String made of them
/// is marked ([`rb_utf8_str_new_text`](crate::raising::rb_utf8_str_new_text)).
#[derive(Clone, Copy)]
pub struct CText<'a> {
    bytes: CBytes<'a>,
    ascii: bool,
}

impl<'a> CText<'a> {
    /// `text` as a call takes it, or `None` for a length a `long` cannot
    /// hold.
    #[inline(always)]
    pub fn new(text: &'a str) -> Option<CText<'a>> {
        Some(CText {
            bytes: CBytes::new(text.as_bytes())?,
            ascii: text.is_ascii(),
        })
    }

    #[inline(always)]
    pub(crate) fn bytes(self) -> CBytes<'a> {
        self.bytes
    }

    #[inline(always)]
    pub(crate) fn ascii(self) -> bool {
        self.ascii
    }
}

/// Bytes and their length as a `long`, for a call that takes
/// `(const char *ptr, long len)`.
#[derive(Clone, Copy)]
pub struct CBytes<'a> {
    ptr: *const core::ffi::c_char,
    len: Length,
    _slice: PhantomData<&'a [u8]>,
}

impl<'a> CBytes<'a> {
    /// `bytes` as the pointer and length a call takes, or `None` for a
    /// length a `long` cannot hold.
    #[inline(always)]
    pub fn new(bytes: &'a [u8]) -> Option<CBytes<'a>> {
        Some(CBytes {
            ptr: bytes.as_ptr().cast(),
            len: Length::new(bytes.len())?,
            _slice: PhantomData,
        })
    }

    #[inline(always)]
    pub(crate) fn len(self) -> Length {
        self.len
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> *const core::ffi::c_char {
        self.ptr
    }
}

/// A name `rb_define_*` takes: those intern it with `rb_intern`, as
/// US-ASCII, so a name past ASCII would define a method or constant no Ruby
/// source can name. Made only of an ASCII C string.
#[derive(Clone, Copy)]
pub struct AsciiName<'a>(&'a core::ffi::CStr);

impl<'a> AsciiName<'a> {
    /// `name`, or `None` for one past ASCII.
    #[inline(always)]
    pub fn new(name: &'a core::ffi::CStr) -> Option<AsciiName<'a>> {
        name.to_bytes().is_ascii().then_some(AsciiName(name))
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> *const core::ffi::c_char {
        self.0.as_ptr()
    }
}

/// A type C sees as one `VALUE`: a method's receiver, arguments and result
/// in a trampoline's signature ([`MethodFn`]).
///
/// # Safety
///
/// The type is `repr(transparent)` over [`Value`] (or is it), so a function
/// of it is called as one of `VALUE`.
pub unsafe trait ValueWord: Copy {}

// SAFETY: itself.
unsafe impl ValueWord for Value {}

/// A type C sees as one `VALUE *`: an arity -1 method's argument array.
///
/// # Safety
///
/// The type is `repr(transparent)` over `*const` a [`ValueWord`].
pub unsafe trait ArgvWord {}

/// A constructor of [`MethodFn`] for each fixed arity: `f` takes the
/// receiver and that many arguments, each a [`ValueWord`].
macro_rules! fixed {
    ($($name:ident $n:literal ($($a:ident),*);)*) => {$(
        #[doc = concat!("`f`, a method of arity ", stringify!($n), ": the receiver and ", stringify!($n), " arguments.")]
        #[inline(always)]
        pub fn $name<V: ValueWord>(f: extern "C" fn(V $(, fixed!(@v $a V))*) -> V) -> MethodFn {
            // SAFETY: `V` is one `VALUE` to C (`ValueWord`'s contract), so
            // `f` has this arity's C signature; a function pointer of one
            // width, cast to the generic type Ruby takes.
            let ptr = unsafe {
                core::mem::transmute::<
                    extern "C" fn(V $(, fixed!(@v $a V))*) -> V,
                    unsafe extern "C" fn() -> rb_sys::VALUE,
                >(f)
            };
            MethodFn { ptr, arity: $n }
        }
    )*};
    (@v $a:ident $v:ident) => { $v };
}

/// A method's function and its arity, as `rb_define_method` takes them: a
/// function Ruby calls with `arity` arguments, in the C signature that
/// arity has (`-1`: `(int argc, VALUE *argv, VALUE self)`).
#[derive(Clone, Copy)]
pub struct MethodFn {
    ptr: unsafe extern "C" fn() -> rb_sys::VALUE,
    arity: c_int,
}

impl MethodFn {
    fixed! {
        fixed0 0 ();
        fixed1 1 (a0);
        fixed2 2 (a0, a1);
        fixed3 3 (a0, a1, a2);
        fixed4 4 (a0, a1, a2, a3);
    }

    /// `f`, a method of arity -1: `(int argc, VALUE *argv, VALUE self)`.
    #[inline(always)]
    pub fn argv<V: ValueWord, A: ArgvWord>(f: extern "C" fn(c_int, A, V) -> V) -> MethodFn {
        // SAFETY: `V` is one `VALUE` to C and `A` one `VALUE *` (their
        // traits' contracts), so `f` has arity -1's C signature; a function
        // pointer of one width, cast to the generic type Ruby takes.
        let ptr = unsafe {
            core::mem::transmute::<
                extern "C" fn(c_int, A, V) -> V,
                unsafe extern "C" fn() -> rb_sys::VALUE,
            >(f)
        };
        MethodFn { ptr, arity: -1 }
    }

    #[inline(always)]
    pub(crate) fn ptr(self) -> unsafe extern "C" fn() -> rb_sys::VALUE {
        self.ptr
    }

    #[inline(always)]
    pub(crate) fn arity(self) -> c_int {
        self.arity
    }
}
