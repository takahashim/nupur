# Releasing

Nupur is not published to crates.io (every crate is `publish = false`). A
release is a tag `vMAJOR.MINOR.PATCH` on a commit of `main`, and the GitHub
release that `.github/workflows/release.yml` makes from it. An extension pins
the tag and its commit in `rakelib/nupur.rake` (see the README).

Versions go on from Makiri's tags: v0.1.0 to v0.17.1 were Makiri's releases,
and Nupur's own start at v0.18.0. Those old tags are not in this repository's
remote, so push a release's tag by name, never with `git push --tags`.

While the major version is 0, a minor release may break the API and a patch
release does not.

## Steps

1. On a branch, set the version in all three manifests (they move together):
   `nupur/Cargo.toml` (and its `nupur_sys` dependency), `nupur/sys/Cargo.toml`,
   `lints/nupur_lints/Cargo.toml`. Refresh the lockfiles:
   `cargo update -w`, and the same in `lints/` and `test/ext/`.
2. In `CHANGELOG.md`, turn `## Unreleased` into `## vX.Y.Z (YYYY-MM-DD)` and
   open a new empty `## Unreleased` above it. Say what breaks an extension,
   and mark each breaking change that fixes soundness, so an extension
   still on an older release knows what it lacks. Name any change to what
   an extension reads by path or name rather than through the API: the
   functions Verus's sync reads (`copy_small`), `inject::install` and
   `Injectors`, `--cfg nupur_no_unwind` and the `nupur_unwinds_` symbols.
3. `bundle exec rake release:check`: the versions agree and the CHANGELOG
   has the section.
4. For a minor release, try the branch's commit in each extension that
   uses Nupur before it is tagged: there, `NUPUR=<this checkout>
   REV=<commit> rake nupur:try` puts its copy in place; build the extension
   and run its specs, and, with the commit checked out here,
   `NUPUR=<this checkout> rake nupur:try:lint`; then `rake nupur:vendor` puts the pinned copy
   back. Nupur's own specs see only `test/ext` and the examples, so an
   extension's use they lack shows up here first.
5. Merge to `main` and wait for CI (and Verify, if it ran) to pass.
6. Tag the merged commit and push the tag alone:

   ```bash
   git switch main && git pull
   git tag -a vX.Y.Z -m "Nupur vX.Y.Z"
   git push origin vX.Y.Z
   ```

7. The Release workflow checks that the tag is on `main`, runs
   `rake release:check[vX.Y.Z]`, and creates the GitHub release with the
   CHANGELOG section as its notes (`rake release:notes[vX.Y.Z]` prints them).

A tag is never moved once pushed: an extension's pin records its commit. To
fix a release, make a new one.
