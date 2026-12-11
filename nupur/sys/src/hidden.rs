//! An object hidden from Ruby while it is made whole, and shown once.
//!
//! `rb_obj_hide` takes an object's class away, so `ObjectSpace` does not
//! list it and no Ruby code can find it; `rb_obj_reveal` gives a class back.
//! A hidden object has no class, so Ruby code handed one would crash, and
//! one shown twice, or one that Ruby code already holds, has its class
//! overwritten. [`Hidden`] makes that order a type: it is made by hiding an
//! object nothing else holds, lends only what a hidden object may be asked,
//! and is consumed by [`reveal`](Hidden::reveal), which answers the object
//! as its kind again. It is not `Copy`, and its object cannot be had in the
//! meantime.
//!
//! A hidden Hash is also what `rb_hash_bulk_insert` needs: one no Ruby code
//! can have frozen or be walking ([`Hidden::bulk_insert`]).

#![allow(unsafe_code)]

use crate::c_args::CPairs;
use crate::kind::{Cls, Hsh, Str};
use crate::protect::{self, Caught, Plain, Protected};
use crate::raising;
use crate::state::Refused;
use crate::value::{Ruby, Value};

/// A kind of object that may be hidden.
pub trait Hideable: Copy + sealed::Sealed {
    #[doc(hidden)]
    fn value(self) -> Value;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Hsh {}
    impl Sealed for super::Str {}
    impl Sealed for super::Value {}
}

impl Hideable for Hsh {
    #[inline(always)]
    fn value(self) -> Value {
        self.as_value()
    }
}

impl Hideable for Str {
    #[inline(always)]
    fn value(self) -> Value {
        self.as_value()
    }
}

impl Hideable for Value {
    #[inline(always)]
    fn value(self) -> Value {
        self
    }
}

/// An object `rb_obj_hide` has taken the class of: held only here, until
/// [`reveal`](Self::reveal) shows it. Dropped unrevealed it stays hidden, for
/// the GC to free. It owns nothing a `longjmp` would skip, so a protected
/// call may answer one.
pub struct Hidden<K: Hideable>(K);

impl<K: Hideable> Plain for Hidden<K> {}

/// What a protected call that fills a hidden Hash answers: the Hash, or why
/// a pair was refused.
pub enum Filled {
    /// Every pair went in.
    Whole(Hidden<Hsh>),
    /// A pair was refused, and nothing was inserted.
    Refused(Refused),
}

impl Plain for Filled {}

impl Filled {
    /// As a `Result`.
    #[inline(always)]
    pub fn into_result(self) -> Result<Hidden<Hsh>, Refused> {
        match self {
            Filled::Whole(h) => Ok(h),
            Filled::Refused(why) => Err(why),
        }
    }
}

impl<K: Hideable> Hidden<K> {
    /// Hide `object`.
    ///
    /// # Safety
    ///
    /// `object` is one nothing else refers to - no Ruby code holds it, and
    /// none will be handed it while it is hidden. (An immediate has no class
    /// to take and is left as it is.)
    #[inline(always)]
    pub unsafe fn hide(object: K) -> Hidden<K> {
        // SAFETY: the caller's contract.
        unsafe { crate::non_raising::rb_obj_hide(object.value()) };
        Hidden(object)
    }

    /// The object, for a table that is never shown: kept where only its
    /// owner reads it.
    ///
    /// # Safety
    ///
    /// The object is handed to no Ruby code, ever: it has no class.
    #[inline(always)]
    pub unsafe fn into_kept(self) -> K {
        self.0
    }

    /// Show the object as an instance of `class`, and answer it as its kind.
    /// A failure (out of memory: the class is written with a write barrier)
    /// leaves it hidden, for the GC.
    #[inline]
    pub fn reveal(self, gvl: &Ruby, class: Cls) -> Result<K, Caught> {
        let (object, kind) = (self.0.value(), self.0);
        protect::call(gvl, move |inside| {
            protect::injected_raise(inside);
            /* Hidden by `hide`, and shown once (`reveal` takes `self`): were
             * it shown already, the wrapper leaves it as it is, which is
             * what showing it asks. */
            let _ = raising::rb_obj_reveal(inside, object, class);
        })?;
        Ok(kind)
    }
}

impl Hidden<Hsh> {
    /// A hidden Hash with room for about `capa` entries, made and hidden
    /// with nothing between.
    #[inline(always)]
    pub fn new_capa(inside: &Protected, capa: usize) -> Hidden<Hsh> {
        let hash = raising::rb_hash_new_capa(inside, crate::int::capacity(capa));
        // SAFETY: the Hash made just now, which nothing else holds.
        unsafe { Hidden::hide(hash) }
    }

    /// `rb_hash_bulk_insert` of `pairs`: a key that is not one Ruby hashes
    /// in C is refused before anything is inserted. The Hash is one no Ruby
    /// code can have frozen or be walking - it is hidden.
    #[inline(always)]
    pub fn bulk_insert(&self, inside: &Protected, pairs: CPairs<'_>) -> Result<(), Refused> {
        // SAFETY: a hidden Hash: nothing can have frozen it or be walking it.
        unsafe { raising::rb_hash_bulk_insert(inside, pairs, self.0) }
    }

    /// A hidden Hash holding `pairs`, made in one protected call: made,
    /// hidden, and filled with nothing between.
    #[inline(always)]
    pub fn new_filled(inside: &Protected, capa: usize, pairs: CPairs<'_>) -> Filled {
        let hash = Hidden::new_capa(inside, capa);
        match hash.bulk_insert(inside, pairs) {
            Ok(()) => Filled::Whole(hash),
            Err(why) => Filled::Refused(why),
        }
    }

    /// [`bulk_insert`](Self::bulk_insert) of `pairs`, then
    /// [`reveal`](Hidden::reveal), in one protected call: the Hash is shown
    /// only if every pair went in.
    #[inline]
    pub fn bulk_insert_then_reveal(
        self,
        gvl: &Ruby,
        pairs: CPairs<'_>,
        class: Cls,
    ) -> Result<Result<Hsh, Refused>, Caught> {
        let hash = self.0;
        protect::call(gvl, move |inside| {
            protect::injected_raise(inside);
            // SAFETY: hidden by `Hidden`, and shown once: this takes `self`.
            unsafe {
                let filled = raising::rb_hash_bulk_insert(inside, pairs, hash);
                if filled.is_ok() {
                    let _ = raising::rb_obj_reveal(inside, hash.as_value(), class);
                }
                filled
            }
        })
        .map(|filled| filled.map(|()| hash))
    }

    /// How many keys it holds.
    #[inline(always)]
    pub fn len(&self) -> usize {
        crate::non_raising::hash_len(self.0)
    }

    /// Whether it holds no key.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
