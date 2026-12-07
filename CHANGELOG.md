# Changelog

## Unreleased

- New checks, moved here from Makiri so they run on Nupur alone:
  `rake no_unwind` (no `extern "C"` function or GC-run `Drop` can unwind,
  proved on a release build of the test extension, which must link every
  site the layer declares), `rake unsafe:boundaries`
  (each file's count of `unsafe`, and its `forbid`, held to the tables in
  `script/check_unsafe_boundaries.rb`) and `rake rust:compile_fail`
  (`nupur_sys`'s compile-fail doctests, which only nightly checks).
  An extension that has its own such gates no longer needs to carry Nupur's
  files in them.

Breaking - what an extension must change:

- A slot that keeps a hidden `IntTable` is read with `Typed::table::<I>()`;
  `Typed::root::<I>()` panics on one (the internal error), where it used to
  hand out a classless Hash that Ruby code crashed on. In place of
  `IntTable::from_value(t.root::<0>())`, write `t.table::<0>()`.
- `EmbeddedType::wrap`'s slots keep Ruby values only, never an `IntTable`:
  `read` hands every slot out as a value.
- `without_gvl_cancellable`'s body is `FnMut`, and is run again from the
  start when Ruby asked for the thread back but delivering the request
  raised nothing (a `Thread#wakeup`, a `Thread#raise` held back by
  `Thread.handle_interrupt`, a trap handler that returned). Its "stopped"
  answer is no longer returned as the result.
- A `TypedType` / `EmbeddedType` kept in a `const` no longer compiles: Ruby
  knows a type by its address, which a `const` gives anew at each use, so
  objects made through one use were refused by another. Keep it in a
  `static`.
- `gvl_token_outside_entry` refuses `Func::new0`..`new4` and `Func::cary`
  outside `method!` / `function!`: a function the extension wrote, handed to
  Ruby that way, ran with no trampoline.

Fixed:

- A shareable type's object is frozen by Ruby's C and only then marked
  shareable, never through a `#freeze` its class could redefine: Ruby code
  could be handed a `wrap_hidden` object half-made, and a shareable
  `wrap_hidden` with ivars always failed with `FrozenError`. Its slots'
  values (and `wrap_hidden`'s ivars) are made shareable first, before the
  object exists; a hidden `IntTable` is refused as a slot of one.
- A Float is made a flonum only for a Ruby built with them (`USE_FLONUM`).
- An exception's message worded into another is cut at a character
  boundary, and the cut marked with `...`.

## v0.18.0 (2026-12-07)

Nupur moves out of the Makiri repository, with its history, into this one.
Until now its versions were Makiri's tags (v0.1.0 to v0.17.1). From here it
has its own tags, numbered on from Makiri's last, and an extension takes a
copy of a tagged release.

- Compatibility: while the version is 0.x, a minor release may break the API
  and a patch release does not.
- The lint self-test now has a probe in the test extension
  (`test/ext/src/lint_probe.rs`) for the rules an extension is held to,
  which Makiri's probe used to cover.
- `nupur_lints`: `Cancel::requested` is known Ruby-free, so a cancellable
  GVL-released body may call it.
