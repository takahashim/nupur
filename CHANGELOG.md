# Changelog

## Unreleased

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
