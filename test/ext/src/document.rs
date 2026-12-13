//! A document and a set of its positions, as a parser's binding keeps them:
//! payloads of [`Shared`] access whose state is in cells, lent as `&T` and
//! borrowed across the layer's allocations and GC reports, never across the
//! caller's Ruby. What this module does is what the layer must keep
//! writable:
//!
//! - a String made while a read guard of the payload is held (`Doc#slice`);
//! - two payloads read at once, one filled from the other (`Positions#fill`,
//!   `Doc#append`, which refuses the document appended to itself by value);
//! - a GC report made while a write guard is held (`Doc#append`), and a
//!   `memsize` that reads a busy cell as empty (`Positions`);
//! - each guard dropped before the caller's Ruby runs (`Positions#each`),
//!   which `guard_across_ruby` holds through `guard_types` in `dylint.toml`
//!   (the probe holds one across a call, to be reported).

use core::cell::{Cell, Ref, RefCell, RefMut};

use nupur::args::{integer_arg, string_arg};
use nupur::rb::{prelude::*, Builtin, DataClass, Error, RModule, RbConst, Ruby, Value};
use nupur::typed::{Birth, Payload, Shared, Typed, TypedType};
use nupur::{function, method};

/* ---- a cell lent as guards ---- */

/// A document's text, lent as a [`Read`] or a [`Write`] guard. A borrow
/// that conflicts with one live is refused as a value, never a panic.
pub(crate) struct DocCell(RefCell<Vec<u8>>);

/// The text, read: any number at once, and no [`Write`].
pub(crate) struct Read<'a>(Ref<'a, Vec<u8>>);

/// The text, edited: no other guard at once.
pub(crate) struct Write<'a>(RefMut<'a, Vec<u8>>);

/// A guard refused: the cell is lent the other way.
pub(crate) struct Conflict;

impl DocCell {
    pub(crate) fn read(&self) -> Result<Read<'_>, Conflict> {
        self.0.try_borrow().map(Read).map_err(|_| Conflict)
    }

    pub(crate) fn write(&self) -> Result<Write<'_>, Conflict> {
        self.0.try_borrow_mut().map(Write).map_err(|_| Conflict)
    }
}

impl Read<'_> {
    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Write<'_> {
    fn append(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

fn conflict(_: Conflict) -> Error {
    Error::new(Builtin::RuntimeError, "the document is being edited")
}

/* ---- the document ---- */

/// A document: its text, which it reports to the GC as held outside the
/// heap, and how many edits it has had.
struct Doc {
    text: DocCell,
    edits: Cell<u32>,
}

impl Payload for Doc {
    type Access = Shared;
}

static DOC: TypedType<Doc> = TypedType::base(c"NupurTest::Doc");
static DOC_CLASS: RbConst<DataClass> = RbConst::new();

/// `Doc.new(str)`: a document of `str`'s bytes.
fn doc_new(ruby: &Ruby, s: Value) -> Result<Value, Error> {
    let bytes = nupur::string::read_bytes(string_arg(s)?)?;
    let len = bytes.len();
    let doc = DOC.wrap::<Value>(
        ruby,
        Birth::new(
            DOC_CLASS.defined(ruby)?,
            Doc {
                text: DocCell(RefCell::new(bytes)),
                edits: Cell::new(0),
            },
            [],
        ),
    )?;
    doc.external().report(ruby, len);
    Ok(doc.value())
}

/// `#slice(from, len)`: the bytes `from...from + len`, a String made while
/// the read guard lends them - one copy, not one into Rust and another
/// into Ruby. Out of range is nil.
fn doc_slice(ruby: &Ruby, this: Value, from: Value, len: Value) -> Result<Value, Error> {
    let doc = DOC.check(this)?;
    let from = usize::try_from(integer_arg(from)?.to_u64()?).unwrap_or(usize::MAX);
    let len = usize::try_from(integer_arg(len)?.to_u64()?).unwrap_or(usize::MAX);
    let text = doc.data().text.read().map_err(conflict)?;
    let Some(piece) = from
        .checked_add(len)
        .and_then(|end| text.bytes().get(from..end))
    else {
        return Ok(ruby.qnil());
    };
    Ok(nupur::string::binary_str(ruby, piece)?.as_value())
}

/// `#to_s`: the whole text, made while the read guard lends it.
fn doc_to_s(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let doc = DOC.check(this)?;
    let text = doc.data().text.read().map_err(conflict)?;
    Ok(nupur::string::binary_str(ruby, text.bytes())?.as_value())
}

/// `#append(other)`: `other`'s text added to this one's, both lent at
/// once (this one to write, `other` to read), and the new size reported to
/// the GC with the write guard still held. The document appended to itself is
/// refused: its read is a [`Conflict`] with its write, a `RuntimeError`.
fn doc_append(ruby: &Ruby, this: Value, other: Value) -> Result<Value, Error> {
    let doc = DOC.check(this)?;
    let from = DOC.check(other)?;
    let d = doc.data();
    let mut text = d.text.write().map_err(conflict)?;
    let more = from.data().text.read().map_err(conflict)?;
    text.append(more.bytes());
    drop(more);
    doc.external().report(ruby, text.len());
    drop(text);
    d.edits.set(d.edits.get().saturating_add(1));
    Ok(this)
}

/// `#edits`: how many appends the document has had.
fn doc_edits(_: &Ruby, this: Value) -> Result<u32, Error> {
    Ok(DOC.check(this)?.data().edits.get())
}

/* ---- positions in a document ---- */

/// Positions in a document, which its slot keeps.
struct Positions {
    at: RefCell<Vec<usize>>,
}

impl Payload for Positions {
    type Access = Shared;

    /// The positions it holds - none while they are being changed, whose
    /// borrow this cannot share.
    fn memsize(&self) -> usize {
        let held = self
            .at
            .try_borrow()
            .map_or(0, |at| at.capacity().saturating_mul(size_of::<usize>()));
        size_of::<Self>().saturating_add(held)
    }
}

static POSITIONS: TypedType<Positions, 1> = TypedType::base(c"NupurTest::Positions");
static POSITIONS_CLASS: RbConst<DataClass> = RbConst::new();

fn doc_of(p: &Typed<Positions, 1>) -> Result<Typed<Doc, 0>, Error> {
    DOC.check(p.root::<0>())
}

/// `Positions.new(doc)`: no positions yet, in `doc`, which it keeps.
fn positions_new(ruby: &Ruby, doc: Value) -> Result<Value, Error> {
    DOC.ensure(doc)?;
    let made = POSITIONS.wrap(
        ruby,
        Birth::new(
            POSITIONS_CLASS.defined(ruby)?,
            Positions {
                at: RefCell::new(Vec::new()),
            },
            [doc],
        ),
    )?;
    Ok(made.value())
}

/// `#fill(byte)`: each position of `byte` in the document added, read from
/// the document's guard while this one's positions are borrowed to change;
/// the count added.
fn positions_fill(_: &Ruby, this: Value, byte: Value) -> Result<usize, Error> {
    let p = POSITIONS.check(this)?;
    let byte = u8::try_from(integer_arg(byte)?.to_u64()?)
        .map_err(|_| nupur::rb::error::arg_error("not a byte"))?;
    let doc = doc_of(&p)?;
    let text = doc.data().text.read().map_err(conflict)?;
    let mut at: RefMut<'_, Vec<usize>> = p.data().at.borrow_mut();
    let before = at.len();
    at.extend(
        text.bytes()
            .iter()
            .enumerate()
            .filter(|&(_, &b)| b == byte)
            .map(|(i, _)| i),
    );
    Ok(at.len() - before)
}

/// `#size`: how many positions.
fn positions_size(_: &Ruby, this: Value) -> Result<usize, Error> {
    Ok(POSITIONS.check(this)?.data().at.borrow().len())
}

/// `#each { |s| }`: the byte at each position, a String made while the
/// document is read, yielded with nothing borrowed - so the block may fill
/// more, or append to the document, and is yielded those too.
fn positions_each(ruby: &Ruby, this: Value) -> Result<Value, Error> {
    let p = POSITIONS.check(this)?;
    let doc = doc_of(&p)?;
    let mut i = 0;
    loop {
        let piece = {
            let Some(&at) = p.data().at.borrow().get(i) else {
                break;
            };
            let text = doc.data().text.read().map_err(conflict)?;
            match text.bytes().get(at..=at) {
                Some(b) => nupur::string::binary_str(ruby, b)?.as_value(),
                None => ruby.qnil(),
            }
        };
        nupur::rb::method::yield_value(ruby, piece)?;
        i += 1;
    }
    Ok(this)
}

pub(crate) fn define(ruby: &Ruby, m: RModule) -> Result<(), Error> {
    let doc = m.define_data_class(ruby, "Doc", None)?;
    DOC_CLASS.set(doc)?;
    doc.define_singleton_method("new", function!(doc_new, 1))?;
    doc.define_method("slice", method!(doc_slice, 2))?;
    doc.define_method("to_s", method!(doc_to_s, 0))?;
    doc.define_method("append", method!(doc_append, 1))?;
    doc.define_method("edits", method!(doc_edits, 0))?;

    let positions = m.define_data_class(ruby, "Positions", None)?;
    POSITIONS_CLASS.set(positions)?;
    positions.define_singleton_method("new", function!(positions_new, 1))?;
    positions.define_method("fill", method!(positions_fill, 1))?;
    positions.define_method("size", method!(positions_size, 0))?;
    positions.define_method("each", method!(positions_each, 0))?;
    Ok(())
}
