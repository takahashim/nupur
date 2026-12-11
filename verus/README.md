# Verus proof

`int.rs` is a [Verus](https://github.com/verus-lang/verus) proof about
`nupur/sys/src/int.rs`, the one place a C integer is converted. At both widths
of a C `long` (32 bits on Windows, 64 elsewhere): `fixable_in` and
`posfixable_in` answer exactly a Fixnum's range, with the value; a Fixnum's
bits carry the flag and shift back to the `long`; `len` and `capacity` never
truncate, and `address` (a pointer's address as a `VALUE`) keeps its value; a flonum carries the flonum tag, so it is never read as a pointer,
and Ruby's decoding gives the double back bit for bit.

The proof works on a copy of the functions. A line only Verus needs ends in
`// [verus]`; `rake verus:sync` drops those and checks the rest of each body
against the source token for token, so a change to a conversion fails
`rake verus` until the proof is redone. `canaries/int.rs` and the
`// [canary]` marks are checks that must fail, which show the proof is not
vacuous. What the proof takes on trust is counted in `rakelib/verus.rake`
(`VERUS_TRUSTED`).

```bash
VERUS=/path/to/verus bundle exec rake verus
```
