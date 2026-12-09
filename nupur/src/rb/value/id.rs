//! Interned names: an [`Id`] as `rb_intern` makes one, and the [`HiddenId`]
//! of an instance variable no Ruby code can reach.

use std::sync::OnceLock;

use crate::rb::error::Error;
use crate::rb::ruby::Ruby;

/// An interned name - a method's, an ivar's, a constant's - as `rb_intern`
/// makes it (`raw::intern`). Only the layer turns one into the raw `ID` it
/// hands C, so a caller can keep and compare one but never forge one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Id(nupur_sys::value::Id);

impl Id {
    /// The interned name `name` (`rb_intern`); a new name grows the symbol
    /// table, so it can raise `NoMemoryError`.
    pub fn intern(ruby: &Ruby, name: &core::ffi::CStr) -> Result<Id, Error> {
        crate::raw::intern_cstr(ruby, name)
    }

    #[inline]
    pub(crate) const fn from_raw(id: nupur_sys::value::Id) -> Id {
        Id(id)
    }

    #[inline]
    pub(crate) const fn as_raw(self) -> nupur_sys::value::Id {
        self.0
    }
}

/// The name of a hidden instance variable: an [`Id`] interned from a name
/// that does not start with `@`, so no Ruby code can read or write it.
///
/// What the ivar reads and writes take ([`crate::rb::object::ivar_get`],
/// [`crate::rb::object::ivar_set`]): Ruby's Ractor checks on an ivar - of a
/// class or module, or of a shareable object, from another Ractor - apply to
/// an `@` name alone (`rb_is_instance_id`, in every release from 3.3), so
/// with one of these the read raises nothing in any Ractor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct HiddenId(Id);

impl HiddenId {
    /// The hidden name `name` (`rb_intern`): `ArgumentError` for one that
    /// starts with `@`, and `NoMemoryError` as [`Id::intern`].
    pub fn intern(ruby: &Ruby, name: &core::ffi::CStr) -> Result<HiddenId, Error> {
        if name.to_bytes().first() == Some(&b'@') {
            return Err(Error::new(
                crate::rb::Builtin::ArgumentError,
                "a hidden ivar's name does not start with @",
            ));
        }
        Id::intern(ruby, name).map(HiddenId)
    }

    #[inline]
    pub(crate) const fn as_raw(self) -> nupur_sys::value::Id {
        self.0.as_raw()
    }
}

/// What an ivar read takes: a [`HiddenId`] - a name Ruby's own objects may be
/// kept under (`mesg`, `__members__`), read and never written - or an
/// [`OwnedId`], the extension's own.
pub trait HiddenName: sealed::Sealed {
    /// The name, as the read takes it.
    fn hidden(self) -> HiddenId;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::HiddenId {}
    impl Sealed for super::OwnedId {}
}

impl HiddenName for HiddenId {
    #[inline]
    fn hidden(self) -> HiddenId {
        self
    }
}

impl HiddenName for OwnedId {
    #[inline]
    fn hidden(self) -> HiddenId {
        self.0
    }
}

/// What every [`OwnedId`] starts with, so none is a name Ruby keeps its own
/// state under (`encoding`, `mesg`, `bt`, `__members__`: plain identifiers).
const OWNED_PREFIX: &[u8] = b"nupur: ";

/// The longest name [`OwnedId::intern`] takes.
const OWNED_MAX: usize = 64;

/// The name of a hidden instance variable the extension owns: the name it
/// is given, behind a prefix no name Ruby keeps its own state under has, so
/// writing one can never overwrite - or be read as - Ruby's own metadata
/// (an object's encoding, an exception's message). What an ivar is written
/// with ([`crate::rb::object::ivar_set`]); read back with it, or with a
/// [`HiddenId`] of the same spelling it was given with the prefix.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct OwnedId(HiddenId);

impl OwnedId {
    /// The extension's own hidden name `name`: `ArgumentError` for one past
    /// 64 bytes or not UTF-8, and `NoMemoryError` as [`Id::intern`].
    pub fn intern(ruby: &Ruby, name: &core::ffi::CStr) -> Result<OwnedId, Error> {
        let name = name.to_bytes();
        let mut buf = [0u8; OWNED_PREFIX.len() + OWNED_MAX + 1];
        let end = OWNED_PREFIX.len() + name.len();
        let spelled = buf.get_mut(..end).filter(|_| name.len() <= OWNED_MAX);
        let Some(spelled) = spelled else {
            return Err(Error::new(
                crate::rb::Builtin::ArgumentError,
                "a hidden ivar's own name is at most 64 bytes",
            ));
        };
        let (prefix, rest) = spelled.split_at_mut(OWNED_PREFIX.len());
        prefix.copy_from_slice(OWNED_PREFIX);
        rest.copy_from_slice(name);
        /* The buffer is zeroed past `end`: the NUL that ends the name. */
        let spelled = buf
            .get(..=end)
            .and_then(|b| core::ffi::CStr::from_bytes_with_nul(b).ok());
        let Some(spelled) = spelled else {
            return Err(Error::new(
                crate::rb::Builtin::ArgumentError,
                "a hidden ivar's name holds a NUL byte",
            ));
        };
        HiddenId::intern(ruby, spelled).map(OwnedId)
    }

    #[inline]
    pub(crate) const fn as_raw(self) -> nupur_sys::value::Id {
        self.0.as_raw()
    }
}

/// A [`HiddenId`] interned once and kept, as [`IdConst`](crate::rb::call::IdConst)
/// keeps an [`Id`]: `HiddenIdConst::new(c"mesg")` in a static, read with
/// [`get`](HiddenIdConst::get). Only the ID is kept - an interned name is
/// never collected and is the same integer in every Ractor - so the static
/// is shared freely. A name that [`HiddenId::intern`] refuses, or a failed
/// intern, is `Err` at the read, and the next read tries again.
pub struct HiddenIdConst {
    name: &'static core::ffi::CStr,
    id: OnceLock<HiddenId>,
}

impl HiddenIdConst {
    pub const fn new(name: &'static core::ffi::CStr) -> HiddenIdConst {
        HiddenIdConst {
            name,
            id: OnceLock::new(),
        }
    }

    /// The interned name.
    #[inline]
    pub fn get(&self, ruby: &Ruby) -> Result<HiddenId, Error> {
        if let Some(id) = self.id.get() {
            return Ok(*id);
        }
        let id = HiddenId::intern(ruby, self.name)?;
        Ok(*self.id.get_or_init(|| id))
    }
}

/// An [`OwnedId`] interned once and kept, as [`HiddenIdConst`] keeps a
/// [`HiddenId`]: `OwnedIdConst::new(c"kept")` in a static, read with
/// [`get`](OwnedIdConst::get).
pub struct OwnedIdConst {
    name: &'static core::ffi::CStr,
    id: OnceLock<OwnedId>,
}

impl OwnedIdConst {
    pub const fn new(name: &'static core::ffi::CStr) -> OwnedIdConst {
        OwnedIdConst {
            name,
            id: OnceLock::new(),
        }
    }

    /// The interned name.
    #[inline]
    pub fn get(&self, ruby: &Ruby) -> Result<OwnedId, Error> {
        if let Some(id) = self.id.get() {
            return Ok(*id);
        }
        let id = OwnedId::intern(ruby, self.name)?;
        Ok(*self.id.get_or_init(|| id))
    }
}
