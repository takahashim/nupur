# Running nupur_lints in an extension

The lints are not copied into the extension. cargo-dylint fetches them from
this repository, at the commit that `rakelib/nupur.rake` pins.

1. In the workspace `Cargo.toml` of the extension:

   ```toml
   [workspace.metadata.dylint]
   libraries = [{ git = "https://github.com/takahashim/nupur", rev = "<the pinned commit>", pattern = "lints/nupur_lints" }]

   [workspace.lints.rust]
   # `allow(...)` of a Nupur lint is written under cfg_attr(dylint_lib = ...).
   unexpected_cfgs = { level = "warn", check-cfg = ['cfg(dylint_lib, values(any()))'] }
   ```

   `rake nupur:lint` fails when `rev` is not the pin.
2. `dylint.toml` beside it: start from [dylint.toml](dylint.toml).
3. Install `cargo install --locked cargo-dylint@6.3.0 dylint-link@6.3.0` and the
   nightly named in `lints/rust-toolchain.toml` at the pinned commit
   (`rustup toolchain install <it> --profile minimal --component rustc-dev,llvm-tools-preview,rustfmt`).
4. `bundle exec rake nupur:lint`, which is `cargo dylint --all -- -p <crate>`.
   In CI it is its own job, apart from the build, as in this repository's
   `.github/workflows/ci.yml` (`dylint`).

The extension's own policy is its own lints: Nupur's say nothing about it
(Makiri's are `makiri_lints`, in the Makiri repository).

When a pin moves, move `NUPUR_TAG` and `NUPUR_COMMIT` in `rakelib/nupur.rake`,
`rev` here, run `rake nupur:vendor`, and fix what the lints now report.
