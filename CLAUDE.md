# Nupur - project guide for Claude Code

Nupur is a Ruby binding layer for extensions written in Rust, over rb-sys,
with the dylint library (`lints/nupur_lints`) that holds an extension to the
layer's rules.

The rules and the reasoning behind them are in `nupur/README.md` (Japanese:
`nupur/README.ja.md`). Read the README before changing what the layer
guarantees, and change it in the same commit as the rule.

## Hard constraints

The README names where each is enforced; these are the rules alone.

- **A raise never `longjmp`s over a Rust frame.** Every C call that can
  raise runs under `rb_protect`, in `nupur/src/raw/`, and a function whose
  raising is unclassified is refused.
- **No panic reaches C.** The crates build with `panic = "unwind"`; whatever
  must be released across a panic is a `Drop`, and the GC callbacks stay
  trivial.
- **A raw `VALUE` and rb-sys stay in `nupur_sys`.**
- **The GVL is a type**: a C call that needs it takes a proof that it is
  held. A GVL-released body touches no Ruby.
- **A Ruby value a wrapped object keeps is a slot**, never in the Rust data
  or anywhere the GC's stack scan cannot see it.
- **A C integer is converted only in `nupur_sys::int`**, whose conversions
  Verus proves: a `long` is 32 bits on Windows. Outside it, no integer `as`
  cast at the Ruby boundary and no C `long` named (`c_integer_outside_int`);
  a checked `try_from` that refuses what does not fit is not a conversion
  this rule counts.
- `unwrap`, `expect` and `panic!` are clippy warnings, and every lint of
  `nupur_lints` is held: a sanctioned exception is an `allow` with its
  reason at the site.

## Working conventions

- **Commit messages are short**: a subject line and one or two short
  paragraphs. The why belongs in code comments, the README.
- **Pushing is the maintainer's.** Commit locally and hand over the
  `git push` command; do not push, and do not chain `commit && push`.
- **Releases are tags, not crates.io**: `RELEASING.md`. A change an extension
  must act on goes under `## Unreleased` in `CHANGELOG.md`.

## Build / test

```bash
bundle install
bundle exec rake nupur:spec
bundle exec rake nupur:spec:compact   # the specs with every movable object moved around each example
bundle exec rake nupur:spec:stress    # GC.stress: slow (tens of minutes), by hand
bundle exec rake coverage            # which lines the specs reach (needs llvm-tools)
# weekly CI (verify.yml `gc-check`): the specs on a Ruby built with -DRGENGC_CHECK_MODE=2
bundle exec rake no_unwind
bundle exec rake oom                # build with alloc-inject, fail each allocation in turn
bundle exec rake miri               # nightly + miri: Ruby-free unsafe under Miri
bundle exec rake unsafe:boundaries
bundle exec rake rust:compile_fail   # nightly
cargo test --workspace --all-features
bundle exec rake lint
bundle exec rake dylint
bundle exec rake verus
bundle exec rake verus:sync
bundle exec rake release:check
```

`lints/` and `test/ext/` are workspaces of their own, which the root's
`cargo` commands do not reach: run them through the rake tasks above.
`lints/` builds only on the nightly its `rust-toolchain.toml` pins.
