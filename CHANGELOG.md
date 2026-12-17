# Changelog

## Unreleased

## v0.22.0 (2026-12-17)

Breaking - what an extension must change:

- Soundness: `Payload` requires `Send`. A payload is read on whichever of its
  Ractor's threads calls in, each an OS thread, and dropped by the GC's
  free on whichever runs it: one tied to its thread (a `MutexGuard`)
  could be released on another, and nothing refused it. A type the GVL's
  turns made harmless is refused as well: keep a raw pointer as an
  address (`usize`), an `Rc` as an `Arc` or not at all. A payload that
  held a Ruby value no longer compiles; `ruby_value_on_heap` no longer
  looks for one.
- `guard_across_ruby` reports a guard held across `gvl::without_gvl` and
  `without_gvl_cancellable` as well: the GVL's release lets the Ractor's
  other threads call into the same object, and take the guard again (a
  `RefCell`'s panics, a `Mutex`'s deadlocks). End the guard before the
  release, or `allow` the lint with the reason.

Fixed:

- Soundness: in an extension built with `overflow-checks = true`, a
  protected call could unwind, which aborts the process: an add whose
  overflow check stayed as a panic path, in `OwnedIvar::intern`, the
  machine's stack and its run, and rb-sys's inline read of a Hash's size
  (`RHASH_SIZE`), which the layer now reads by `rb_hash_size_num`.
  `rake no_unwind` checks the test extension's release build both with
  and without overflow checks now.

Changed:

- `nupur/clippy.toml` holds the layer to its allocation rule: every way
  of making, growing or reallocating a container is a disallowed method
  outside `heap` and an `allow` stating why. clippy reads the nearest
  clippy.toml, so the copy an extension keeps is linted by this one, not
  the extension's.
- `nupur:lint` and `nupur:try:lint` run `cargo dylint` in the workspace
  of `NUPUR_LINT_MANIFEST`, which need not be at the extension's root.
  Each takes a crate with a build script, which cargo reports as
  "Compiling" on a first run, as checked.
- `Typed::data()` lends a `Shared` payload that is not `Sync`: one whose
  state is in a `Cell` or a `RefCell`, borrowed for as long as the handle.
  v0.21.0 added the bound (its entry's "as before" was wrong: v0.20.0's
  `data()` had none), which kept no memory safe once the payload is
  `Send`: an object of a type not shareable never leaves its Ractor,
  whose threads the GVL takes in turn, and a body run without the GVL is
  `Send`, which such a `&T` is not.
  `shareable` still takes a `Sync` payload. A guard of such a cell is not
  held across the caller's Ruby: a `RefCell`'s is reported by
  `guard_across_ruby`, and a guard type of the extension's own is named in
  `dylint.toml`'s `guard_types`.
- `tools/vendor.rake` has `nupur:try` (`REV=<commit>`), which puts an
  untagged commit's copy in place to try it, and `nupur:try:lint`, which
  runs that commit's lints from the checkout. Copy the file into the
  extension's `rakelib/nupur.rake` again, keeping the settings.

## v0.21.0 (2026-12-13)

Breaking - what an extension must change:

- `nupur_lints` fails the build on a name in `dylint.toml`'s
  `no_unwind_guards` or `guard_types` that the extension's crate defines
  nothing at (`stale_lint_name`): such a name matched nothing, and what it
  named went unchecked. Name each item where it is now.
- `Payload` names how it is read: `type Access = Shared;` (`data()` lends
  `&T`, which must be `Sync`, as before; the only access a shareable type
  may have) or `type Access = Exclusive;` (read and changed through
  `with` / `with_mut`, whose closure is `Send` and so can run no Ruby: no
  `Cell`, no `RefCell`, nothing borrowed when Ruby calls back in). `with` is
  there for both. Add the line to each `impl Payload`.
- A method takes `&Ruby` first, always: the `f(S, ...)` and `f(S, &[Value])`
  forms of `method!` / `function!` are gone, with the traits behind them
  (`_: &Ruby` where it is unused).
- `nupur::typed`: `TypedType::known` is gone (`check` or `is`).
  `Typed::external` answers an `External<'_>` by value, and
  `wrap_hidden`'s `fill` takes `(&T, External<'_>)`.
- `Opaque<T>` and `RbConst<T>` take only a `Shareable` `T` (a class or a
  module), as `set` always did; `Opaque` is `Send` and `Sync`.
- `nupur::rb::method`: `method!` / `function!` expand to a type
  implementing `Method<K>` / `MethodArgv`; `finish`, `finish_cary`,
  `CArgv` and `Func::new0`..`new4` / `cary` are gone (`Func::fixed0`..
  `fixed4` / `argv::<M>()`).
- New lint `guard_across_ruby` (deny): a `RefCell` borrow, a `Mutex` or
  `RwLock` guard - or a type named in `dylint.toml`'s `guard_types` - live at a
  call that runs the caller's Ruby: bound by a `let` and not `drop`ped, a
  temporary of the same statement, or one in the `match` / `if let`
  scrutinee. Take what is needed out of the guard and drop it before the
  call, or `allow` it with the reason it cannot be re-entered.
- Definitions run the caller's Ruby (`runs_callers_ruby`): `Module::define_class`,
  `define_data_class`, `define_error`, `define_module`, `const_set`,
  `define_method`, `define_private_method`, `define_module_function`,
  `Object::define_singleton_method` and `Ruby::define_module` run the
  `inherited`, `method_added` and `const_added` hooks already defined. An
  extension that defines in `Init_` allows the lint, with that reason, on
  its `init` function - or on the module holding the functions it splits
  its definitions into, once.
- `encoding::Encoding::find` and `encoding::to_encoding` run the caller's
  Ruby (`runs_callers_ruby`): a name not loaded yet is `require`d.
- `raw::thread_check_ints` runs the caller's Ruby (`runs_callers_ruby`):
  a `trap` handler, a finalizer, another thread.
- `build::HashFill` keeps the `&Ruby` it is made with: `HashFill::new(ruby)`
  answers the fill itself (no `?`), and `finish()` takes no argument.
- `ReprValue::write_classname` is gone: a class name for a message is
  `describe::ClassName(v)`, which was the one thing it wrote.
- `rb::class::freeze` is `rb::object::freeze`. `rb::freeze` names it as
  before.
- `rb::object::ivar_set` refuses (`TypeError`) a value that is not
  shareable when the object is one Ractors share - a class, a module:
  Ruby checks `@` names alone, and a hidden ivar handed the value to every
  Ractor. Make the value shareable first (`Ractor.make_shareable`).
- `Init_` is made by `nupur::init!(Init_name, check, init)`, in place of
  a hand-written `#[no_mangle] extern "C" fn` calling
  `rb::method::run_init`: `gvl_token_outside_entry` now reports
  `run_init` outside `init!`'s expansion. The extension's last `unsafe`
  goes with it, so it may `forbid(unsafe_code)`. `check` and `init` are
  constants (a function's path, or a closure that captures nothing), and
  the name must be `Init_` and an ASCII identifier, or it does not compile.
- A wrapped object's `External` is the layer's, kept beside the payload:
  `Payload::reported_external` is gone, and a payload cannot hold one
  (`External::new` is private) - so what an object reported is always
  given back. Report through `Typed::external()`; `wrap_hidden`'s `fill`
  is handed `(&T, External<'_>)`, as `Typed::external()` answers. The object's size counts what it reported,
  so a `Payload::memsize` that added it must stop.
- Hidden tables have slots of their own: `TypedType<T, N, M>` and
  `Typed<T, N, M>` keep `N` values and `M` tables. `Typed::table::<I>()`
  answers the `IntTable` (no `Option`); `root::<I>()` reads a value slot,
  and no longer panics on a table, which it cannot name. A shareable type
  with a table does not compile. `typed::Root` is gone: roots are values.
- `typed::Birth` is made by `Birth::new(klass, data, roots)`, and
  `.with_tables(tables)` for the tables; its fields are private.
- `typed::envelope_size::<T, N>()` is `TypedType::<T, N, M>::ENVELOPE_SIZE`
  or `EmbeddedType::<T, N>::ENVELOPE_SIZE`: a `TypedType`'s envelope holds
  its `External`, an `EmbeddedType`'s does not.
- A keyword is named by a static, `args::Keyword` (`IdConst`), interned
  once: `static GVL: Keyword = Keyword::new(c"gvl");`. `Kwargs::only`
  takes them by value (`only(ruby, [&GVL])`) and answers a `Known<K>`,
  which keeps each value it found, so `Known::value(&GVL)` and `flag` take
  no `&Ruby` and look nothing up; `split_off` takes a `&Keyword`. A call
  with three keywords ran in about a third of the time.
- A hidden ivar is written under an `rb::OwnedId` (`OwnedId::intern(ruby,
  name)`), not a `HiddenId`: `ivar_set` and `wrap_hidden`'s `ivars` take
  one. It spells the name behind a prefix no name Ruby keeps its own state
  under has, so writing one cannot overwrite an object's encoding or an
  exception's message, which `HiddenId::intern` (still how a name of Ruby's
  own is read - `mesg`, `__members__`) would let a safe call do.
  `ivar_get` takes either.
- `table::IntTable::from_value` is the layer's: a table is read back with
  `Typed::table`, and a Hash of the caller's is no table.

Added:

- `rb::call::IdConst::symbol` and `name`.
- `rb::call::call_method_id` and `Module::const_get_id`: the call and the
  constant read by a name interned once (`IdConst`), with no intern on each
  call. `IdConst::symbol` keeps the Symbol after its first read, so a
  keyword read makes none.
- `ReprValue::is` (Ruby's `equal?`) and `ReprValue::identity_hash`: a
  cache keyed by which object a value is, whose keys it keeps on the stack.
- `string::utf8_strs_trusting`: UTF-8 Strings of several texts in one
  protected call, into the caller's array on the stack - for a parser that
  makes its strings a container at a time.
- The `machine` feature, and under it `machine::Machine`: a program of
  `machine::Op`s - Strings, Symbols, Arrays and Hashes made of the values
  beneath them - run in one protected call, each step checked against the
  stack as it runs. The stack is a small buffer on the caller's stack, then
  a hidden Ruby Array of the machine's, grown as needed (to
  `machine::STACK_MAX`), so a container's values are all on it before the
  step that makes it, and an Array or a Hash is made at once; a unique
  Hash whose key repeats stops the run there (`Stopped::Duplicate`).
  `machine::Program` gathers a run's steps, and the values that need no
  making (`nil`, a Fixnum, a key made before), which are no step: the
  machine pushes them by a copy. Neither the program's buffers nor the
  machine's small buffer is cleared as it is made.
  **Unstable**: one extension uses it, so it may change in any release, or
  be removed. It is off unless the extension turns the feature on.
- `hash::foreach_seq`: several Hashes walked in turn, each as
  `hash_foreach` walks one, in one protected call - for a writer of an
  Array of small Hashes, which pays that call for each. Its callback is
  told where each Hash begins and ends (`hash::Step`), between the walks,
  where it may run Ruby code and stop before the next Hash.
- `stack::StackGuard`: `stack_probe`'s check for a recursion that asks it
  at every level, asking Ruby only as the stack goes deeper than it has
  been - a document's many containers at one depth ask nothing.
- `stack::Table`: a table of slots on the caller's stack, each empty until
  written, made without clearing its slots - a cache of the values a call
  makes, which a large one costs a small call little.
- `stack::clear_below`: the machine stack below the caller zeroed, down to
  Ruby's margin at most - for a method that builds a large graph, called
  first, so its GCs do not find the last call's graph there and keep it.

Changed:

- `rb::Error` is 48 bytes, not 280: a formatted message's bytes are kept on
  Rust's heap, not in the error. Their allocation may fail, and the error
  is then a `NoMemoryError` in the other's place; an error with a fixed
  message allocates nothing, as before. An extension can drop
  `large-error-threshold` from its `clippy.toml`, and a recursive reader's
  frames are a fraction of what they were - a JSON parser in a Fiber read
  a nesting of 150, and reads 700.
- `build::HashFill` makes its Hash with the first batch, in the same
  protected call, and `finish_with(pairs)` puts a last batch in as the Hash
  is shown: a Hash filled by one batch costs one protected call, not three.

## v0.20.0 (2026-12-08)

Breaking - what an extension must change:

- `rb::class::Module` is sealed: only the layer's class and module handles
  are one. An extension's own type wrapping any value could hand a String
  to Ruby's C as a class.
- `build::hash_insert_pairs` is removed. Its C call (`rb_hash_bulk_insert`)
  checks neither a frozen Hash nor one under iteration, so it wrote into
  both. Fill a Hash being built with `build::HashFill`, and insert into
  one that exists with `build::aset`.
- `runs_callers_ruby` reports `Module::const_get`, which runs an autoload or
  a `const_missing`: allow each call where it is made, with its reason.
- A class, module or method is defined only by an ASCII name
  (`ArgumentError` for another): Ruby's C interns it as US-ASCII, so no Ruby
  source could name it.

Added:

- `TypedType::shareable` / `EmbeddedType::shareable` are back, narrowed:
  what a slot or a hidden ivar keeps must be shareable already
  (`Ractor.shareable?`; `Ractor.make_shareable` it first), or the wrap is a
  `TypeError` - the layer freezes nothing of the caller's. The object is
  frozen and marked shareable as it is made, as before.
- `build::HashFill`: a Hash filled hidden from Ruby, with a batch of pairs
  in one protected call (`insert_pairs`), and shown once whole (`finish`).
  It replaces `build::hash_insert_pairs` for a Hash being built.

Fixed:

- A frozen value is refused without calling its `#inspect`: the
  `FrozenError` (`check_frozen`, and every mutator of the layer's) names the
  value without a call, and its `#receiver` is set.
- `rb::object::ivar_get` answers `nil` for an object of Ruby's own hidden
  under the name (a Struct class's `__members__`), which crashed whoever
  read its class.
- `Id::intern`, `HiddenId::intern` and `Module::const_get` intern a name
  past ASCII as UTF-8, the name Ruby source spells.
- A wrapped object's payload is dropped where it lived, not as a copy on
  the collector's stack.
- `TypedType::is` / `EmbeddedType::is` answer `false` for an object whose
  data was never allocated, as `check` refuses it, so `known` may follow a
  `true`.
- A payload aligned past two words (16 bytes on a 64-bit target, 8 on a
  32-bit one) no longer compiles: malloc gives no more.
- `ObjectSpace.memsize_of` counts a wrapped object's padding.

## v0.19.0 (2026-12-08)

Breaking - what an extension must change:

- A slot that keeps a hidden `IntTable` is read with `Typed::table::<I>()`;
  `Typed::root::<I>()` now panics on one. Write `t.table::<0>()` in place of
  `IntTable::from_value(t.root::<0>())`.
- `EmbeddedType::wrap`'s slots take Ruby values only, not an `IntTable`.
- `TypedType::shareable` and `EmbeddedType::shareable` are removed.
- `without_gvl_cancellable`'s body is `FnMut`: when Ruby asked for the thread
  back but nothing was raised (a `Thread#wakeup`, say), the body is run again
  from the start, rather than its "stopped" answer returned.
- A `TypedType` / `EmbeddedType` must be a `static`; one in a `const` no
  longer compiles.
- `gvl_token_outside_entry` refuses `Func::new0`..`new4` and `Func::cary`
  outside `method!` / `function!`.

Fixed:

- A Float is made a flonum only for a Ruby built with them (`USE_FLONUM`).
- An exception's message worded into another is cut at a character
  boundary, and marked `...`.

## v0.18.0 (2026-12-07)

Nupur moves out of the Makiri repository into this one, with tags of its
own, numbered on from Makiri's last (v0.17.1). While the version is 0.x, a
minor release may break the API and a patch release does not.

- `nupur_lints`: `Cancel::requested` is known Ruby-free, so a cancellable
  GVL-released body may call it.
