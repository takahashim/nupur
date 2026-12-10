//! The calls that take only the GVL's token and nothing a pointer or a
//! value could get wrong: the ones with plain arguments are safe fns, so the
//! token is the whole of their precondition.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use super::*;

/// The calls whose arguments are plain values: safe, the token being the
/// whole of what they need.
macro_rules! with_gvl_safe {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        #[doc = concat!("`", stringify!($name), "`, with the GVL; raises nothing.")]
        #[inline(always)]
        pub fn $name(_: &Ruby, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: every argument is a plain value (a flag, a count), and
            // the token is the GVL.
            unsafe { rb_sys::$name($($arg),*) }
        }
    )*};
}

/// The calls that take a pointer: `unsafe`, for what it may read or write.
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

with_gvl_safe! {
    fn rb_block_given_p() -> c_int;
    fn rb_ext_ractor_safe(flag: bool);
    fn rb_gc_adjust_memory_usage(diff: ssize_t);
    fn rb_keyword_given_p() -> c_int;
}

with_gvl! {
    fn rb_thread_call_without_gvl2(
        func: Option<unsafe extern "C" fn(arg1: *mut c_void) -> *mut c_void>,
        data1: *mut c_void,
        ubf: rb_unblock_function_t,
        data2: *mut c_void
    ) -> *mut c_void;
}
