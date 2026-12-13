# Nupur

A Ruby binding layer for extensions written in Rust, with the lints
(`lints/nupur_lints`) that hold an extension to the layer's rules. It came out
of [Makiri](https://github.com/takahashim/makiri), which uses it.

- `nupur/` is the layer: see [nupur/README.md](nupur/README.md)
  (Japanese: [nupur/README.ja.md](nupur/README.ja.md)).
- `lints/nupur_lints` is the dylint library.
- `notes/` holds the design notes (Japanese).

## Using it

Nupur is not on crates.io. Take a copy of a tagged release into your tree and
build it as a path crate. Tags are `vMAJOR.MINOR.PATCH`; while the major
version is 0, a minor release may break the API and a patch release does not.
Read [CHANGELOG.md](CHANGELOG.md) before moving to a newer tag.
[RELEASING.md](RELEASING.md) is how a release is made.

`tools/vendor.rake` is the task that does the copying: put it in the
extension as `rakelib/nupur.rake`, set the pin and the extension's name at its
top, and `rake nupur:vendor` copies the tagged release into `vendor/nupur`
with a sha256 record. `nupur:check` finds an edited copy, `nupur:upstream`
compares it with a checkout of this repository, and `nupur:lint` runs
`nupur_lints` over the extension. The lints are not copied: cargo-dylint
fetches them at the pinned commit, as [tools/dylint/README.md](tools/dylint/README.md)
describes. `REV=<commit> rake nupur:try` puts an untagged commit's copy in
place, to try a release before it is tagged, and `nupur:try:lint` runs that
commit's lints from the checkout; `nupur:check` refuses the tried copy until
`nupur:vendor` puts the pinned one back. Name the copy as a path
dependency with no `version` (`nupur = { path = "vendor/nupur" }`): a
version requirement refuses the copy of any other release, a tried one or
the next pin.

## Checks

```bash
bundle install
bundle exec rake nupur:spec   # the test extension and its specs
bundle exec rake lint         # clippy, rustfmt, rustdoc
bundle exec rake dylint       # nupur_lints over the layer, and their self-test
bundle exec rake verus        # the proofs of the C-integer conversions (needs Verus, VERUS=path)
cargo test --workspace --all-features
```

`rake dylint` needs cargo-dylint, dylint-link and the nightly pinned in
`lints/rust-toolchain.toml`.
