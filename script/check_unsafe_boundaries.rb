# frozen_string_literal: true

# Keep the parts of the layer that are meant to be ordinary Rust that way.
#
# The compiler holds the default: both crates deny `unsafe_code` in `lib.rs`,
# so a file that wants unsafe must say `#![allow(unsafe_code)]` and that line
# shows up in review. This script pins the result - what the compiler cannot do
# is notice that an island grew.
#
# Why the count check runs over EVERY file rather than only the islands: an
# `allow` propagates to child modules, so one on a module root would cover the
# whole directory under it. A new file added there could use unsafe with the
# compiler silent AND carry no allow of its own, so a check that only looked at
# files carrying an allow would miss it. Counting everything and demanding an
# exact match does not.
#
#   ruby script/check_unsafe_boundaries.rb [--fix]
#
# `--fix` transcribes the two tables that move whenever code moves, sorted, so
# running it is idempotent. It does NOT touch STATIC_MUT_COUNTS: that records a
# boundary DECISION, and a new process-wide mutable global is exactly the thing
# a person should have to think about.

ROOT = File.expand_path("..", __dir__)
# The two crates, each read as if it were a directory under `src/`: their files
# are keyed `<crate dir>/<path under its src/>` below - the layer's `nupur/...`
# and its rb-sys crate's `nupur/sys/...`.
CRATES = { "nupur" => File.join(ROOT, "nupur/src"), "nupur/sys" => File.join(ROOT, "nupur/sys/src") }.freeze
# `lint_probe.rs` is left out: it is compiled only under a `--cfg ..._lint_probe`
# by `rake dylint`, and holds on purpose the very uses the lints there must report.
RUST_FILES = CRATES.values.flat_map { |d| Dir.glob(File.join(d, "**", "*.rs")) }.sort
                   .reject { |p| p.end_with?("/lint_probe.rs") }.freeze

# A file's key in the tables: `<crate dir>/<path under its src/>`.
def rust_rel(path)
  CRATES.sort_by { |dir, _| -dir.length }.each do |dir, src|
    return "#{dir}/#{path.delete_prefix("#{src}/")}" if path.start_with?("#{src}/")
  end
  abort "unsafe-boundaries: #{path} is in no crate"
end

# Every file's unsafe count, exact. A new file with unsafe fails here even when a
# parent module's `allow` kept the compiler quiet; a file that loses its last
# unsafe fails until the entry goes, so a reduction lands with the gate that
# records it. The count is `unsafe` followed by `{`, `fn`, `impl`, `trait` or
# `extern`, outside comment lines - the one definition, kept here.
#
# Kept SORTED (the gate fails otherwise), so `--fix` and a hand edit agree and
# two entries for one file cannot both stand: a Ruby Hash literal takes the last
# duplicate silently.
UNSAFE_ISLANDS = {
  "nupur/gvl.rs" => 9,
  "nupur/raw/data.rs" => 2,
  "nupur/raw/exception.rs" => 2,
  "nupur/raw/iterate.rs" => 13,
  "nupur/raw/machine.rs" => 8,
  "nupur/raw/mod.rs" => 1,
  "nupur/raw/object.rs" => 1,
  "nupur/raw/protect.rs" => 6,
  "nupur/raw/string.rs" => 2,
  "nupur/raw/values.rs" => 4,
  "nupur/rb/global.rs" => 2,
  "nupur/rb/method.rs" => 32,
  "nupur/rb/object.rs" => 1,
  "nupur/rb/value.rs" => 11,
  "nupur/rb/value/id.rs" => 1,
  "nupur/slots.rs" => 5,
  "nupur/string/make.rs" => 1,
  "nupur/string/read/copy.rs" => 2,
  "nupur/string/read/lend.rs" => 5,
  "nupur/sys/c_args.rs" => 11,
  "nupur/sys/data_type.rs" => 9,
  "nupur/sys/hidden.rs" => 7,
  "nupur/sys/kind.rs" => 5,
  "nupur/sys/no_unwind.rs" => 2,
  "nupur/sys/non_raising/encoding.rs" => 8,
  "nupur/sys/non_raising/gc.rs" => 6,
  "nupur/sys/non_raising/globals.rs" => 2,
  "nupur/sys/non_raising/gvl.rs" => 4,
  "nupur/sys/non_raising/header.rs" => 9,
  "nupur/sys/non_raising/inline.rs" => 8,
  "nupur/sys/non_raising/precondition.rs" => 7,
  "nupur/sys/non_raising/process.rs" => 3,
  "nupur/sys/non_raising/reads.rs" => 16,
  "nupur/sys/protect.rs" => 22,
  "nupur/sys/raising/contract.rs" => 8,
  "nupur/sys/raising/guarded.rs" => 15,
  "nupur/sys/raising/mod.rs" => 20,
  "nupur/sys/raising/runs_ruby.rs" => 19,
  "nupur/sys/raising/total.rs" => 13,
  "nupur/sys/unfilled.rs" => 5,
  "nupur/sys/value.rs" => 11,
  "nupur/sys/value_stack.rs" => 4,
  "nupur/typed/body.rs" => 8,
  "nupur/typed/callbacks.rs" => 13,
  "nupur/typed/data_type.rs" => 7,
  "nupur/typed/embedded.rs" => 2,
  "nupur/typed/hidden.rs" => 3,
  "nupur/typed/mod.rs" => 9,
  "nupur/utf8_copy.rs" => 1,
}.freeze

# Files whose safety is compiler-enforced by `#![forbid(unsafe_code)]`, which no
# inner `allow` can override. Kept SORTED, for the same reason.
FORBID_FILES = %w[
  nupur/abi.rs nupur/args.rs nupur/build.rs
  nupur/cname.rs nupur/describe.rs nupur/encoding.rs
  nupur/hash.rs nupur/heap.rs nupur/machine.rs
  nupur/msg.rs nupur/raw/check.rs nupur/raw/define.rs
  nupur/rb/call.rs nupur/rb/class.rs nupur/rb/convert.rs
  nupur/rb/error.rs nupur/rb/kept.rs nupur/rb/value/ancestry.rs
  nupur/rb/value/hash_key.rs nupur/rb/value/range.rs nupur/stack.rs
  nupur/string/read/transcode.rs nupur/sys/int.rs nupur/table.rs
].freeze

UNSAFE_USE = /\bunsafe\s*(?:\{|fn\b|impl\b|trait\b|extern\b)/

# Each entry is deliberately exact: adding a `static mut` must come with a
# dedicated boundary type or an explicit review of its synchronisation proof.
STATIC_MUT_COUNTS = {}.freeze

def rust_code(path)
  File.binread(path).lines.reject { |line| line.match?(%r{\A\s*//}) }.join
end

FIX = ARGV.delete("--fix")
abort "usage: check_unsafe_boundaries.rb [--fix]" unless ARGV.empty?

# Only the entries that moved: a pinned table has dozens of rows, and printing
# both copies of it buries the one line that changed.
def table_diff(recorded, actual)
  keys = (recorded.keys | actual.keys).select { |k| recorded[k] != actual[k] }
  keys.sort.map { |k| "#{k} #{recorded[k] || 0} -> #{actual[k] || 0}" }.join(", ")
end

# Replace `NAME = <open> ... <close>` in this script's own source.
def rewrite_table!(source, name, open_tok, close_tok, body)
  head = "#{name} = #{open_tok}\n"
  from = source.index(head) or abort "unsafe-boundaries: cannot find #{name} to rewrite"
  to = source.index("#{close_tok}\n", from) or abort "unsafe-boundaries: #{name} is unterminated"
  source[0...from] + head + body + source[to..]
end

errors = []

CRATES.each do |dir, src|
  next if File.binread(File.join(src, "lib.rs")).include?("#![deny(unsafe_code)]")

  errors << "#{dir}/lib.rs: must retain #![deny(unsafe_code)] - it is what makes the rest a ratchet"
end

unsafe_actual = Hash.new(0)
forbidding = []
RUST_FILES.each do |path|
  relative = rust_rel(path)
  forbidding << relative if File.binread(path).include?("#![forbid(unsafe_code)]")
  count = rust_code(path).scan(UNSAFE_USE).length
  unsafe_actual[relative] = count unless count.zero?
end

if FIX
  src = File.binread(__FILE__)
  before = src.dup
  src = rewrite_table!(src, "UNSAFE_ISLANDS", "{", "}.freeze",
                       unsafe_actual.sort.map { |f, n| %(  "#{f}" => #{n},\n) }.join)
  src = rewrite_table!(src, "FORBID_FILES", "%w[", "].freeze",
                       forbidding.sort.each_slice(3).map { |r| "  #{r.join(' ')}\n" }.join)
  if src != before
    File.binwrite(__FILE__, src)
    gained = unsafe_actual.reject { |k, v| UNSAFE_ISLANDS[k] == v }
    lost = UNSAFE_ISLANDS.reject { |k, v| unsafe_actual[k] == v }
    puts "unsafe-boundaries --fix: islands now #{gained.inspect} (were #{lost.inspect}); " \
         "#{forbidding.length} forbid files"
    puts "unsafe-boundaries --fix: review this file's diff - the numbers moved, and why is the commit"
  end
else
  if unsafe_actual != UNSAFE_ISLANDS
    gained = unsafe_actual.reject { |k, v| UNSAFE_ISLANDS[k] == v }
    lost = UNSAFE_ISLANDS.reject { |k, v| unsafe_actual[k] == v }
    errors << "unsafe islands changed: got #{gained.inspect}, recorded #{lost.inspect} " \
              "(`rake unsafe:fix` transcribes it)"
  end

  missing = FORBID_FILES - forbidding
  errors << "lost #![forbid(unsafe_code)]: #{missing.inspect}" unless missing.empty?
  # Two-way, like the islands: a new forbid file is recorded, so a later loss of
  # it is caught above rather than never having been known.
  unrecorded = forbidding - FORBID_FILES
  errors << "unrecorded #![forbid(unsafe_code)] (`rake unsafe:fix`): #{unrecorded.inspect}" unless unrecorded.empty?

  errors << "UNSAFE_ISLANDS must stay sorted (`rake unsafe:fix`)" if UNSAFE_ISLANDS.keys != UNSAFE_ISLANDS.keys.sort
  errors << "FORBID_FILES must stay sorted (`rake unsafe:fix`)" if FORBID_FILES != FORBID_FILES.sort
end

static_mut = Hash.new(0)
RUST_FILES.each do |path|
  count = File.binread(path).scan(/^\s*(?:pub\s+)?static\s+mut\b/).length
  static_mut[rust_rel(path)] = count unless count.zero?
end
errors << "static mut boundary changed: #{table_diff(STATIC_MUT_COUNTS, static_mut)}" if static_mut != STATIC_MUT_COUNTS

if FIX && !errors.empty?
  puts "unsafe-boundaries --fix: NOT rewritten, these record a decision rather than a count:"
  errors.each { |e| puts "  #{e}" }
end
abort "unsafe-boundaries: #{errors.join("\nunsafe-boundaries: ")}" unless errors.empty?

puts "unsafe-boundaries: #{forbidding.length} forbid files; " \
     "#{unsafe_actual.values.sum} unsafe uses in #{unsafe_actual.length} islands; " \
     "#{static_mut.values.sum} reviewed static mut declarations"
