//! The TypedData objects, and the GC callbacks Ruby drives.
//!
//! A wrapped value is a Rust struct behind a `rb_data_type_t`. Ruby calls the
//! function pointers in that struct directly, so they have the C calling
//! convention and receive a raw data pointer - the raw Ruby ABI, and therefore
//! this layer's job. A struct says what it is through [`Payload`], and the
//! callbacks (`callbacks`) are the one monomorphised bridge from Ruby's GC to it, so
//! no other module writes an `extern "C"` GC function.
//!
//! What an object holds is an `Envelope`: `N` slots for the Ruby values
//! the object keeps alive, `M` slots for the hidden tables it keeps
//! ([`IntTable`]), and its body - the payload `T`, and for a type whose data
//! is apart from the object the [`External`] it reports memory through. The
//! slots are this module's, written once - in the same step as the payload,
//! right after the object's allocation - and never again, and the mark
//! callback marks every one of them pinned. So a payload holds no Ruby value
//! at all (`rake dylint`'s `ruby_value_on_heap` refuses one in a `Payload`
//! type), and there is no trace for a payload to forget: the
//! `DocData.errors` crash - a value stored before the object that marks it
//! existed - and its mirror, a value stored where no mark reaches it, have
//! no code to happen in. A table and a value are slots of their own kinds,
//! so neither is read as the other: a hidden table handed to Ruby code as a
//! value would crash it.
//!
//! The envelope is the object's data, made with the object by
//! `rb_data_typed_object_zalloc` (`wrap_built`) - in the object's own slot
//! for an embedded type, from `xcalloc` otherwise - and the free callback
//! runs the body's `Drop` in place before the memory goes back: freeing alone
//! would skip the destructor, and with it everything the payload owns. What
//! the object reported through its `External` is given back after.

#![allow(unsafe_code)]

mod body;
mod callbacks;
mod data_type;
mod embedded;
mod external;
// An object kept hidden while its data is completed (`TypedType::wrap_hidden`).
mod hidden;

pub use embedded::{EmbeddedType, EMBED_ALIGN, EMBED_MAX};
pub use external::External;

use body::{Body, Counted};
use callbacks::{free_cb, free_embedded_cb, mark_cb, memsize_cb};
use data_type::{data_pointer, is_whole, typed_data, typed_data_known, wrap_built, DataType};
use nupur_sys::data_type::{Callbacks, DataFlags};

use core::ffi::CStr;
use core::marker::PhantomData;

use crate::rb::value::AsSys;
use crate::rb::{Error, RHash, ReprValue, Value};
use crate::table::IntTable;
use nupur_sys::value::Root as Slot;

/// A Rust value owned by a Ruby object: what [`TypedType`] wraps.
///
/// It holds no Ruby value - those are the object's slots (`roots` in
/// [`Birth::new`]). What it owns is released by its ordinary `Drop`, which
/// the free callback runs - so a `Drop` here runs inside Ruby's collector,
/// and must neither panic nor call Ruby. Memory it holds outside Ruby's heap
/// is reported through its object's [`External`]
/// ([`Typed::external`]), which the layer keeps beside it and gives back
/// after the `Drop`: no payload holds one.
pub trait Payload: Sized {
    /// How the payload is read: [`Shared`], which `data()` lends as `&T`
    /// for as long as the caller likes (so `T` is `Sync`: no `Cell`, no
    /// `RefCell`, nothing that mutates through a `&`), or [`Exclusive`],
    /// which `with` and `with_mut` lend inside a closure that can run no
    /// Ruby, so nothing is borrowed when Ruby calls back in.
    type Access: Access;

    /// The bytes this object owns, reported to Ruby's GC as its size -
    /// not counting what it reported through its [`External`], which the
    /// layer adds.
    fn memsize(&self) -> usize {
        core::mem::size_of::<Self>()
    }
}

mod access {
    pub trait Sealed {}
}

/// How a [`Payload`] is read ([`Payload::Access`]): [`Shared`] or
/// [`Exclusive`], and no other.
pub trait Access: access::Sealed {}

/// A payload read through `&T` ([`Typed::data`]), which stays borrowed across
/// a call into Ruby: it must be `Sync`, so it is not changed through a `&`.
/// Only a type of this access can be shareable between Ractors
/// ([`TypedType::shareable`]).
pub struct Shared;
/// A payload read and changed only inside a closure ([`Typed::with`],
/// [`Typed::with_mut`]), which holds no Ruby value and no `&Ruby`: nothing of
/// the payload is borrowed while Ruby runs, so Ruby calling back into the
/// object finds it whole.
pub struct Exclusive;
impl access::Sealed for Shared {}
impl access::Sealed for Exclusive {}
impl Access for Shared {}
impl Access for Exclusive {}

/// What an object's data is: its `N` value slots, its `M` table slots, then
/// its body (`body::Body`).
///
/// `repr(C)`, so the slots come first at a fixed offset whatever the body is.
#[repr(C)]
struct Envelope<B, const N: usize, const M: usize> {
    /// The values the object keeps alive, marked pinned by [`mark_cb`].
    /// Written once, by [`wrap_built`], and never again.
    roots: [Slot; N],
    /// The hidden tables the object keeps, marked as the roots are.
    tables: [Slot; M],
    body: B,
}

/// What a new object is made of: its class, its payload, the values its
/// slots keep alive, and the hidden tables it keeps - one value, as they are
/// one object's, which [`TypedType::wrap`] and its kin make and write
/// together (`wrap_built`).
pub struct Birth<T, R, const N: usize, const M: usize = 0> {
    klass: crate::rb::DataClass,
    data: T,
    roots: [R; N],
    tables: [IntTable; M],
}

impl<T, R: ReprValue, const N: usize> Birth<T, R, N, 0> {
    /// An object of `klass` around `data`, whose slots keep `roots` alive.
    #[inline]
    pub fn new(klass: crate::rb::DataClass, data: T, roots: [R; N]) -> Birth<T, R, N, 0> {
        Birth {
            klass,
            data,
            roots,
            tables: [],
        }
    }

    /// The same object, keeping `tables` as well: hidden tables, read back
    /// with [`Typed::table`], never as a value.
    #[inline]
    pub fn with_tables<const M: usize>(self, tables: [IntTable; M]) -> Birth<T, R, N, M> {
        let Birth {
            klass, data, roots, ..
        } = self;
        Birth {
            klass,
            data,
            roots,
            tables,
        }
    }
}

/// What keeps a [`TypedType`] out of a `const`: a type with interior
/// mutability is never promoted to a `'static` constant, so `&CONST` lives
/// for its statement alone. It holds nothing and is never read.
struct StaticOnly(core::cell::UnsafeCell<()>);

// SAFETY: the cell is zero-sized and never read or written.
unsafe impl Sync for StaticOnly {}

/// What [`TypedType`] and [`EmbeddedType`] share: a `rb_data_type_t` whose
/// GC callbacks drive an envelope of body `B` with `N` value slots and `M`
/// table slots, and the ways to make and test an object of it.
struct DataKind<B, const N: usize, const M: usize> {
    raw: DataType,
    /// What its objects are for Ruby - embedded or not, and whether they
    /// are made shareable between Ractors at birth
    /// ([`TypedType::shareable`]).
    flags: DataFlags,
    _b: PhantomData<fn() -> B>,
    _static_only: StaticOnly,
}

impl<B: Body, const N: usize, const M: usize> DataKind<B, N, M> {
    /// A type of `flags`, deriving from `parent` (`None` for a base type):
    /// the callbacks are the ones that suit where `flags` puts the data.
    const fn of(
        name: &'static CStr,
        parent: Option<&'static DataType>,
        flags: DataFlags,
    ) -> DataKind<B, N, M> {
        let embedded = flags.is_embeddable();
        DataKind {
            flags,
            raw: DataType::new(
                name,
                parent,
                Callbacks {
                    mark: mark_cb::<B, N, M>,
                    free: if embedded {
                        free_embedded_cb::<B, N, M>
                    } else {
                        free_cb::<B, N, M>
                    },
                    size: if embedded {
                        memsize_cb::<B, N, M, true>
                    } else {
                        memsize_cb::<B, N, M, false>
                    },
                },
                flags,
            ),
            _b: PhantomData,
            _static_only: StaticOnly(core::cell::UnsafeCell::new(())),
        }
    }

    /// Whether `v` is an object of this type or one deriving from it, with
    /// its data. Never raises.
    #[inline]
    fn is(&'static self, v: Value) -> bool {
        is_whole(v, &self.raw)
    }

    /// The object `birth` describes, made shareable when the type's
    /// objects are.
    fn wrap_value<R: ReprValue>(
        &'static self,
        ruby: &crate::rb::Ruby,
        birth: Birth<B::Payload, R, N, M>,
    ) -> Result<Value, Error> {
        let obj = self.wrap_unshared(ruby, birth)?;
        self.share(obj)?;
        Ok(obj)
    }

    /// For a shareable type, `v` - a slot's value, a hidden ivar's - refused
    /// unless it is shareable already (`Ractor.shareable?`).
    fn shareable_or_refuse(&'static self, v: Value) -> Result<(), Error> {
        if self.flags.is_frozen_shareable() && !crate::rb::object::is_shareable(v)? {
            return Err(crate::rb::object::not_shareable());
        }
        Ok(())
    }

    /// The object `birth` describes, not yet frozen or shareable: what a
    /// shareable type's slots keep is checked first, so that
    /// [`share`](Self::share) has only the object itself to mark. (A
    /// shareable type keeps no table: its `M` is 0.)
    fn wrap_unshared<R: ReprValue>(
        &'static self,
        _: &crate::rb::Ruby,
        birth: Birth<B::Payload, R, N, M>,
    ) -> Result<Value, Error> {
        let Birth {
            klass,
            data,
            roots,
            tables,
        } = birth;
        for &r in &roots {
            self.shareable_or_refuse(r.as_value())?;
        }
        // SAFETY: under the GVL (`&Ruby`), and `raw` is this body's own type.
        let obj = unsafe {
            wrap_built::<B, N, M>(
                klass.as_class().proof(),
                &self.raw,
                B::of(data),
                roots.map(|v| Slot::of(v.as_value().as_sys())),
                tables.map(|t| Slot::of(t.as_value().as_sys())),
            )
        }?;
        Ok(Value::from_sys(obj))
    }

    /// For a shareable type, `obj` - complete, all it reaches marked
    /// shareable - frozen by Ruby's C, then marked. Nothing else.
    fn share(&'static self, obj: Value) -> Result<(), Error> {
        if self.flags.is_frozen_shareable() {
            crate::raw::obj_freeze(obj)?;
            // SAFETY: frozen just above; all it reaches was checked
            // shareable before the birth (`shareable_or_refuse`, in `make`).
            unsafe { crate::raw::mark_shareable(obj)? };
        }
        Ok(())
    }
}

/// A `rb_data_type_t` for a payload `T` with `N` value slots and `M` table
/// slots: its GC callbacks drive [`Payload`] for `T`, and every way to make
/// or read an object of this type goes through it.
///
/// The type parameters are the point. The raw API took a `*const
/// rb_data_type_t` beside a separate `T`, so wrapping a node's data under a
/// type for another struct - and reading it back as the wrong one - compiled.
/// Here the data type, the struct and the slots are one value, so the
/// pairing cannot be wrong; and a value slot and a table slot are counted
/// apart, so neither is read as the other.
///
/// Made by `const fn`s, and kept in a `static`, as the C did - only a
/// `static`: Ruby knows a type, and the types it derives from, by the
/// address of its `rb_data_type_t`, which a `const` would give anew at
/// each use, so an object made through one use would be refused by a check
/// through another. `TypedType` is never promoted to a `'static` constant,
/// so every method (which takes `&'static self`) refuses a `const`:
///
/// ```compile_fail,E0716
/// use nupur::typed::{Payload, Shared, TypedType};
/// struct P;
/// impl Payload for P { type Access = Shared; }
/// const T: TypedType<P> = TypedType::base(c"P");
/// fn is_one(v: nupur::rb::Value) -> bool {
///     T.is(v)
/// }
/// ```
pub struct TypedType<T: Payload, const N: usize = 0, const M: usize = 0>(
    DataKind<Counted<T>, N, M>,
);

impl<T: Payload, const N: usize, const M: usize> TypedType<T, N, M> {
    /// The bytes an object of this type keeps as its data - its envelope,
    /// padding and [`External`] included: what a size ratchet over a
    /// wrapper should measure, since a sum of the parts misses the padding.
    pub const ENVELOPE_SIZE: usize = core::mem::size_of::<Envelope<Counted<T>, N, M>>();

    /// A base type. `name` is what Ruby calls the type in its messages and
    /// `ObjectSpace`, read as a C string for the life of the process - so a
    /// `'static` one, NUL-terminated by type.
    pub const fn base(name: &'static CStr) -> TypedType<T, N, M> {
        TypedType(DataKind::of(name, None, DataFlags::SEPARATE))
    }

    /// A base type whose objects are shared between Ractors: each is
    /// frozen and marked shareable as it is made ([`wrap`](Self::wrap)), so
    /// any Ractor may read it at once - which the payload's `Sync` bound
    /// makes sound; nothing of the layer mutates a payload.
    ///
    /// What its slots keep must be shareable already (`Ractor.shareable?`:
    /// an immediate, a frozen String or Bignum, a frozen Array of such, a
    /// value `Ractor.make_shareable` made, an object of a shareable type),
    /// or the wrap is a `TypeError`. One Ruby has not marked yet is walked
    /// by Ruby's C, which runs no Ruby code. The layer freezes
    /// nothing of the caller's (that would call `#freeze`, the caller's
    /// Ruby). A hidden [`IntTable`], which no Ractor may share, is refused
    /// when it compiles: a shareable type has no table slot. The object
    /// itself is frozen by Ruby's C (`rb_obj_freeze`), never through a
    /// `#freeze` its class could redefine, and only then marked - so no Ruby
    /// code is handed it half-made.
    ///
    /// ```compile_fail,E0080
    /// use nupur::typed::{Payload, Shared, TypedType};
    /// struct P;
    /// impl Payload for P { type Access = Shared; }
    /// static T: TypedType<P, 0, 1> = TypedType::shareable(c"P");
    /// ```
    pub const fn shareable(name: &'static CStr) -> TypedType<T, N, M>
    where
        T: Sync + Payload<Access = Shared>,
    {
        const { assert!(M == 0, "a shareable type keeps no hidden table") };
        TypedType(DataKind::of(
            name,
            None,
            DataFlags::SEPARATE.frozen_shareable(),
        ))
    }

    /// A type deriving from `parent`, which holds the same payload and
    /// slots: an object of this type is also one of `parent`'s, and is
    /// shareable between Ractors when `parent`'s are (whose `T: Sync` was
    /// asked when `parent` was made).
    ///
    /// `parent` is `'static`: its `rb_data_type_t`'s address is kept, and
    /// Ruby follows it for the life of the process.
    pub const fn derived(
        name: &'static CStr,
        parent: &'static TypedType<T, N, M>,
    ) -> TypedType<T, N, M> {
        TypedType(DataKind::of(name, Some(&parent.0.raw), parent.0.flags))
    }

    /// Whether `v` is an object of this type or one deriving from it, with
    /// its data - what [`check`](Self::check) accepts, so [`known`](Self::known)
    /// may follow a `true`. Never raises.
    #[inline]
    pub fn is(&'static self, v: Value) -> bool {
        self.0.is(v)
    }

    /// `Ok` for an object of this type (or one deriving from it), else Ruby's
    /// own `TypeError` - a type check that borrows nothing, for a caller that
    /// only needs to refuse another kind of value.
    #[inline]
    pub fn ensure(&'static self, v: Value) -> Result<(), Error> {
        typed_data(v, &self.0.raw).map(|_| ())
    }

    /// A handle on `v`, an object of this type whose type the caller already
    /// established - a node's Document from its slot, a receiver its method's
    /// conversion checked.
    ///
    /// The fast way in for those: no check at all (a debug build asserts the
    /// type), where [`check`](Self::check) answers a `TypeError`, and
    /// [`is`](Self::is) then `known` would pay the test twice. Its data is
    /// borrowed from the handle, as any [`Typed`]'s, so the object is held
    /// for as long as the borrow - there is no way from a bare `Value` to a
    /// `&T`, whose lifetime the GC would not see.
    ///
    /// # Safety
    /// `v` is an object of this type (or one deriving from it) whose data
    /// is whole: one `check` or `is` answered for, or one this type made.
    /// Any other object would have its data read and dropped as a `T`.
    #[inline]
    pub unsafe fn known(&'static self, v: Value) -> Typed<T, N, M> {
        // SAFETY: the caller's contract.
        unsafe { typed_data_known(v, &self.0.raw) };
        Typed::new(v)
    }

    /// `v` checked once to be an object of this type (or one deriving from
    /// it), or Ruby's own `TypeError`: a [`Typed`], which holds the object and
    /// reads the data and the slots with no check of its own.
    #[inline]
    pub fn check(&'static self, v: Value) -> Result<Typed<T, N, M>, Error> {
        typed_data(v, &self.0.raw)?;
        Ok(Typed::new(v))
    }

    /// Make the object `birth` describes, of this type: its payload wrapped
    /// as an instance of its class, its roots and tables kept alive in its
    /// slots. A failed allocation is `Err`, the payload dropped.
    ///
    /// The payload is built, and the roots held, before the object exists:
    /// they are on this frame through the allocation - where the GC's stack
    /// scan keeps the roots alive and in place - and both are written into
    /// the object right after it, with nothing run between (`wrap_built`).
    ///
    /// The object comes back as a [`Typed`]: nothing but this frame refers
    /// to it yet, and the handle holds it while its data is borrowed.
    pub fn wrap<R: ReprValue>(
        &'static self,
        ruby: &crate::rb::Ruby,
        birth: Birth<T, R, N, M>,
    ) -> Result<Typed<T, N, M>, Error> {
        self.0.wrap_value(ruby, birth).map(Typed::new)
    }
}

/// An object of a [`TypedType<T, N, M>`], its type established - checked by
/// [`TypedType::check`], or made by [`TypedType::wrap`] - and the handle its
/// data is borrowed through. Whatever the object is - a receiver, a value
/// read from somewhere, one just made that nothing else refers to - the
/// handle holds it where the GC sees it until the handle is dropped, which
/// is after the last borrow of [`data`](Self::data): borrow from the handle,
/// not from a copy of its [`value`](Self::value), and do not `mem::forget`
/// it. It is the only way to a `&T`: [`TypedType::check`] makes one for a
/// value Ruby gave, [`TypedType::known`] for one whose type is established,
/// and [`TypedType::wrap`] returns one for an object just made.
///
/// A hot path that reads an object's data and slots several times - a
/// collection's elements and its owner, per element - pays for the check
/// once. Sound with no further check because an object's type never changes
/// after it is made, its data was found allocated (and is never freed
/// before the object), and a non-embedded type's data, which is all this
/// reads, is its own allocation, which compaction does not move.
pub struct Typed<T: Payload + 'static, const N: usize, const M: usize = 0> {
    obj: crate::rb::kept::Kept,
    _t: PhantomData<fn() -> T>,
}

impl<T: Payload + 'static, const N: usize, const M: usize> Typed<T, N, M> {
    /// A handle on `v`, whose type the caller established.
    #[inline]
    fn new(v: Value) -> Typed<T, N, M> {
        Typed {
            obj: crate::rb::kept::Kept::new(v),
            _t: PhantomData,
        }
    }

    /// The object, for handing to Ruby or storing where Ruby keeps it.
    #[inline]
    pub fn value(&self) -> Value {
        *self.obj.value()
    }

    /// The object's envelope, borrowed for as long as the handle is.
    #[inline]
    fn envelope(&self) -> &Envelope<Counted<T>, N, M> {
        // SAFETY: the type was established when the handle was made, which
        // is `T`'s with `N` value and `M` table slots (a derived type holds
        // the same); the data is the envelope `wrap_built` wrote, and the
        // handle holds the object until after the borrow.
        unsafe { &*(data_pointer(self.value().as_sys()) as *const Envelope<Counted<T>, N, M>) }
    }

    /// The payload, borrowed for as long as the handle is: for a payload
    /// of [`Shared`] access, which is `Sync` - Ruby calling back into the
    /// object reads it as this does, and nothing changes it.
    #[inline]
    pub fn data(&self) -> &T
    where
        T: Sync + Payload<Access = Shared>,
    {
        &self.envelope().body.data
    }

    /// The payload of an object nothing else refers to (`wrap_hidden`'s,
    /// while it is hidden): no bound on its access, as nothing can call
    /// back into it.
    #[inline]
    pub(super) fn payload_of_hidden(&self) -> &T {
        &self.envelope().body.data
    }

    /// `f` given the payload, borrowed for the call alone. `f` is `Send`, so
    /// it holds no Ruby value and no `&Ruby` (neither is), and can run no
    /// Ruby: nothing of the object is borrowed when Ruby runs.
    ///
    /// The result holds no borrow of the payload (`R` has no lifetime of it).
    ///
    /// ```compile_fail,E0277
    /// use nupur::rb::{prelude::*, Ruby, Value};
    /// use nupur::typed::{Exclusive, Payload, Typed};
    /// struct P(core::cell::Cell<u32>);
    /// impl Payload for P { type Access = Exclusive; }
    /// fn f(ruby: &Ruby, t: &Typed<P, 0>, v: Value) {
    ///     t.with(|_| v.is_nil()); // a Value is not `Send`
    /// }
    /// ```
    #[inline]
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R + Send) -> R {
        f(&self.envelope().body.data)
    }

    /// `f` given the payload to change, for the call alone: as
    /// [`with`](Self::with), `f` runs no Ruby, so nothing else holds the
    /// payload (a `&T` from `with` ended with its call) and no `&mut` is
    /// ever live twice. For a payload of [`Exclusive`] access alone: a
    /// [`Shared`] one is lent as `&T` across Ruby calls, which a `&mut`
    /// would alias.
    ///
    /// ```compile_fail,E0271
    /// use nupur::typed::{Payload, Shared, Typed};
    /// struct P;
    /// impl Payload for P { type Access = Shared; }
    /// fn f(t: &Typed<P, 0>) {
    ///     t.with_mut(|_| ()); // a Shared payload is never lent as `&mut`
    /// }
    /// ```
    #[inline]
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut T) -> R + Send) -> R
    where
        T: Payload<Access = Exclusive>,
    {
        // SAFETY: the type was established when the handle was made
        // (`envelope`'s); the payload is borrowed only inside `with` and
        // here, each for a call of a `Send` closure, which holds no handle to
        // this object (a handle is not `Send`) and runs no Ruby that could
        // reach it: so no other reference to the payload is live. Only the
        // payload field is made a reference, not the envelope, which the
        // object's `External` shares.
        let data = unsafe {
            let p = data_pointer(self.value().as_sys()) as *mut Envelope<Counted<T>, N, M>;
            &mut *core::ptr::addr_of_mut!((*p).body.data)
        };
        f(data)
    }

    /// What the object reports to the GC as held outside Ruby's heap, which
    /// its free callback gives back.
    #[inline]
    pub fn external(&self) -> &External {
        &self.envelope().body.external
    }

    /// Slot `I` (`I < N`, checked when it compiles). A table slot is not
    /// one, and does not compile:
    ///
    /// ```compile_fail,E0080
    /// use nupur::typed::{Payload, Shared, Typed};
    /// struct P;
    /// impl Payload for P { type Access = Shared; }
    /// fn slot(t: &Typed<P, 0, 1>) -> nupur::rb::Value {
    ///     t.root::<0>()
    /// }
    /// fn main() {
    ///     let _: fn(&Typed<P, 0, 1>) -> nupur::rb::Value = slot;
    /// }
    /// ```
    #[inline]
    pub fn root<const I: usize>(&self) -> Value {
        const { assert!(I < N, "no such slot") };
        // SAFETY: the slots hold live values the object marks.
        Value::from_sys(unsafe { self.envelope().roots[I].value() })
    }

    /// Table slot `I` (`I < M`, checked when it compiles): the hidden
    /// [`IntTable`] the object was made with.
    #[inline]
    pub fn table<const I: usize>(&self) -> IntTable {
        const { assert!(I < M, "no such table") };
        // SAFETY: a table slot holds the live hidden Hash the object was
        // made with and marks.
        IntTable(unsafe { RHash::from_known(Value::from_sys(self.envelope().tables[I].value())) })
    }
}
