# Changelog

## Unreleased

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
- `TypedType::known` is `unsafe`: it asserts nothing in a release build, so
  `is` then `known` pays the type test once. Its caller states what it
  established, as `from_known` does.
- `nupur::typed`: `TypedType::known` is gone (`check` or `is`).
  `Typed::external` answers an `External<'_>` by value, and
  `wrap_hidden`'s `fill` takes `(&T, External<'_>)`.
- `Opaque<T>` and `RbConst<T>` take only a `Shareable` `T` (a class or a
  module), as `set` always did; `Opaque` is `Send` and `Sync` as
  `nupur_sys::rooted::Rooted`, which roots the value, is.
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
  extension that defines in `Init_` allows the lint once, on its `init`
  function, with that reason.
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
- `rb::call::IdConst` gains `symbol` and `name`.
- A hidden ivar is written under an `rb::OwnedId` (`OwnedId::intern(ruby,
  name)`), not a `HiddenId`: `ivar_set` and `wrap_hidden`'s `ivars` take
  one. It spells the name behind a prefix no name Ruby keeps its own state
  under has, so writing one cannot overwrite an object's encoding or an
  exception's message, which `HiddenId::intern` (still how a name of Ruby's
  own is read - `mesg`, `__members__`) would let a safe call do.
  `ivar_get` takes either.
- `table::IntTable::from_value` is the layer's: a table is read back with
  `Typed::table`, and a Hash of the caller's is no table.

Breaking - `nupur_sys`, which an extension does not name (its own use of the
layer's internals, and a copy of the layer under another crate, are what
move):

- `nupur_sys::state::Refused` has `AlreadyDefined`: `typed::DataCls::define`
  refuses a name bound already, as `rb_define_class_under` would otherwise
  answer the class there (`String` under `Object`) for wrapped objects.
- `nupur_sys::raising`: `rb_funcallv`, `rb_funcallv_public`,
  `rb_ractor_make_shareable`, `rb_check_typeddata` and `rb_define_module`
  answer `Result<_, Refused>` (a hidden object, a frozen `Object`);
  `rb_hash_foreach` takes a `Hsh`, `rb_data_typed_object_zalloc` a `Cls`.
- `nupur_sys`: the calls that make one kind of object answer it as that
  kind (`rb_hash_new` a `Hsh`, `rb_str_dup` a `Str`, `rb_id2sym` a `Sym`, ...),
  and the class globals (`rb_cString`, ...) answer `Cls`.
- `nupur_sys`: the exception-class globals (`rb_eRuntimeError`, ...) answer
  `Exc`, a class proved to derive from `Exception`, and `rb_exc_new_str` is
  safe over `Exc` and `Str`.
- `nupur_sys`: `Ruby::qundef` and `Value::is_undef` are gone, so a safe `Value`
  is never `Qundef`; `raising::rb_hash_lookup2` takes no default and answers
  `Option<Value>`.
- `nupur_sys::hidden::Hidden` keeps the class it took and gives it back:
  `reveal(gvl)` and `bulk_insert_then_reveal(gvl, pairs)` take no class, so
  a hidden object is shown only as what it was. `raising::rb_obj_reveal` is
  no longer public: `Hidden` is the one way to show an object.
- `nupur_sys::raising`: four contracts are closed.
  `rb_obj_classname` and `rb_ractor_shareable_p_continue` are `guarded`:
  safe, `Refused::NoClass` for a hidden object. `rb_obj_classname` answers
  a `ClassName`, the name copied out at once and cut at 128 bytes.
  `rb_hash_bulk_insert` is no longer public: use `rb_hash_new_of_pairs` or
  a `Hidden` Hash. `rb_utf8_str_new_unwritten` is no longer public either:
  `nupur_sys::unfilled::UnfilledStr` makes the String hidden, is written by
  `push` and is shown by `finish` only once every byte is written.
- `nupur_sys::raising::rb_hash_foreach` is safe: it takes a
  `&mut dyn HashVisit` (any `FnMut(Value, Value) -> bool` is one) and an
  `&mut Option<Panic>`, and calls its own callback, which catches a panic
  of the visit and puts it there. `HashEach`, `CallbackData` and
  `callback_data` are gone. `protect::call_with` lends the closure a
  `&mut` of the caller's state.
- `nupur_sys::c_args::MethodFn::new` is gone: `MethodFn::fixed0` to
  `fixed4` and `MethodFn::argv` take the trampoline by its type, over any
  `ValueWord` (a type `repr(transparent)` over `Value`, an `unsafe trait`
  implemented once) and, for `argv`, an `ArgvWord`.
- `nupur_sys::raising::rb_utf8_str_new_text` makes a String of a `CText`
  (a `&str`'s bytes) and marks its coderange as it is made;
  `non_raising::str_mark_coderange`, `rb_obj_hide` and
  `str_empty_unfrozen` are no longer public.
- `nupur_sys::data_type`: a type's GC callbacks are `nupur_sys`'s own,
  over a `GcHooks` (an `unsafe trait`, implemented once for a type's data):
  `Callbacks::of::<H>(embeddable)` in place of a `Callbacks` of three
  function pointers. The hooks are lent a `Marking` or a `Freeing`, whose
  `mark` and `give_back` are safe; a non-embeddable type's data is freed by
  the callback. `non_raising::gc_mark_in_dmark`, `gc_give_back_in_dfree`
  and `xfree_in_dfree` are gone.
- `nupur_sys::ivar` holds the hidden ivar names, checked as they are
  interned: `HiddenIvar::intern` refuses a name that starts with `@`,
  `OwnedIvar::intern` puts the extension's prefix in front (`BadName`).
  `non_raising::attr_get_hidden` takes a `HiddenIvar` and is safe;
  `kind::OwnedIvar` moved to `ivar::OwnedIvar`, and its `new_unchecked`
  is gone.
- `nupur_sys::non_raising::rb_thread_call_without_gvl2` is safe: it takes
  the body (`FnOnce() -> R + Send`) and an optional `&AtomicBool` that Ruby's
  unblock request sets, runs the body under its own function, and answers a
  `Released` (`Ran`, `Panicked` with the payload, or `NotRun` with the body
  back). The `GvlBody` and `GvlUnblock` sites are `nupur_sys`'s.
- `nupur_sys::kind`: a kind's `new_unchecked` is no longer public. `tagged`
  reads a value's tag once and answers a `Tagged` whose arms are the kinds
  it proves; `Ruby::fixnum` and `posfixnum` answer an `Int`, `flonum` a
  `Flo`. A `Root` is typed by what it keeps (`Root<Hsh>`), read back as
  that, and `erase`d to a plain one for the mark.
- `nupur_sys::hidden::Hidden::into_kept` is no longer public: a table that
  is never shown is a `hidden::Table`, made hidden, read and written by its
  own `get` and `set` (Fixnum keys; `KeyPastFixnum` past one) and kept as
  a `Root<Table>`.
- `nupur_sys::typed` holds TypedData objects whole: the envelope (slots,
  `External`, payload), the GC callbacks, and the one way an object is made
  (`TypedKind::make`, `EmbeddedKind::make`, of a `DataCls`, a class
  `DataCls::define` made without an allocator). Its data is read through
  `Obj` (found by `TypedKind::obj`, or made), and an object just made is a
  `Fresh`, which alone can be hidden (`HiddenObj`) and is frozen and
  marked shareable as it is published. `Payload`, `Access`, `Shared`,
  `Exclusive`, `EMBED_MAX` and `EMBED_ALIGN` moved there (`nupur::typed`
  re-exports them). `raising::rb_data_typed_object_zalloc`,
  `non_raising::rtypeddata_get_data`, `data_type::GcHooks`, `Callbacks`,
  `Marking`, `Freeing`, `DataFlags`, `DataType::new` and `Hidden::hide`
  are no longer public; `contract` has no public function left.
- `nupur_sys::bytes` lends a String's bytes, the one place a slice of one
  is made: to a `Send` closure, of a frozen String, or of a locked one
  (`LockedStr::lend`, which unlocks it after, a panic included).
  `non_raising::str_unlocktmp` and `string_parts` are no longer public.
- `nupur_sys::value::Root` and `Kept` are crate-private: a slot is read
  only through `typed::Obj`, and `Root::value`, a public `unsafe fn`, is
  gone.
- `nupur_sys::entry::land` runs a method's body, catches its panic and
  clears the memory its result landed in (`Landed`): the trampoline's half
  that nupur kept is `nupur_sys`'s.
- `nupur_sys::value_stack::Stack<N>` is a machine's whole stack - its
  small buffer, then its Array - and `Frame` a run over it, which lends the
  values on top only as a slice. `ValueStack` and `CValues` /
  `CPairs::from_raw_parts` are no longer public.
- `nupur_sys::entry` owns the functions Ruby calls in: a method's
  trampoline is its own, generic over the body (`Fixed<K>`, `Argv`), made
  by `MethodFn::fixed0`..`fixed4` / `argv::<M>()`, and `run_init` runs the
  `Init_` body; each makes the token and raises the `Leave` the body
  answers. `MethodFn`'s makers no longer take a function pointer;
  `ValueWord`, `ArgvWord`, `Ruby::assume_gvl`, `protect::resume`,
  `exc_raise`, `reset_pending_exit` and `raising::rb_exc_raise` are no
  longer public (`protect::raise_round_trips` is the load-time raise
  check).
- `nupur_sys`: `rb_range_values`
  and `rb_range_beg_len` take an `Rng` (a Range, proved) and answer their
  results, with no out-parameter. `Range` is proved by it, as the other
  handles are.
- `nupur_sys::protect::call` and `call_with` take the GVL's token
  (`&Ruby`): `call(&ruby, |p| ...)`, and `keeping_errinfo` is safe. `call`
  stays `unsafe` for the one contract no type holds: its closure owns
  nothing a raise would `longjmp` over undropped. The new lint
  `drop_in_protected_call` holds the closures Nupur passes it and the
  functions that take `&Protected`.
- `nupur_sys::protect`: a non-local exit is a `PendingExit` (never 0), in
  `Caught::Jump` and `pending_exit`, in place of a `c_int`. A
  protected call may answer with any `Plain` type: a `Copy` one, or a
  `LockedStr`. `Plain` is sealed.
- `nupur_sys`: `rb_str_locktmp` answers a `LockedStr`, which `str_unlocktmp`
  takes - safe, and once - in place of `str_unlocktmp_of_locked`.
  `rb_class_new_instance_kw` takes a `Cls`, a positional value and a `Hsh`
  of keywords; `rb_enumeratorize_with_size` takes a `Sym`, and no arguments
  or size function.
- `nupur_sys::raising`, from an audit of the safe wrappers against CRuby's
  C: `rb_ary_push`, `rb_ary_cat`, `rb_hash_aset`, `rb_enc_associate` and
  `rb_enumeratorize_with_size` answer an `Option` (`None` for a frozen or
  hidden argument, which the C words by calling its `inspect`, or
  crashes on); `rb_respond_to` answers a `bool`, `false` for a hidden
  object; `rb_define_singleton_method` answers `false` for one;
  `rb_str_encode` takes an `Enc` and no options (`ecopts` took any value,
  and aborted on most); `rb_hash_new_capa` holds its capacity to 2^24;
  `rb_range_beg_len` is gone (`Range::beg_len` works it out in Rust: the C's
  arithmetic overflows for an end of `LONG_MAX`). `rb_ivar_set` and `rb_ractor_shareable_p_continue` state that no argument
  is hidden.
- `nupur_sys`: `non_raising` is a directory of modules by what each call is
  about (every item re-exported, so no path changes); `rb_block_given_p`,
  `rb_keyword_given_p`, `rb_ext_ractor_safe` and `rb_gc_adjust_memory_usage`
  are safe fns over the GVL's token, and `protect::forget_errinfo` is safe
  and takes it (`forget_errinfo(&ruby)`).
- `nupur_sys::raising::rb_ivar_set` is a safe fn: it takes an `OwnedIvar` (a
  name without `@`, behind the extension's prefix, which `OwnedId` makes) and
  answers `Refused::NotShareable` for a value not marked shareable set on an
  object Ractors share; the walk that marks it stays Nupur's
  (`rb::object::ivar_set`).

Added:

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
