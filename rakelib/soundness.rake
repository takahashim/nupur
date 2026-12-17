# frozen_string_literal: true

require "rbconfig"
require "shellwords"

# The places that must not unwind (`nupur/src/no_unwind.rs`, and `nupur_sys`'s
# for the protect thunk): every `extern "C"` function of the layer, and the
# `Drop`s the GC's free callback runs. An unwind out of one aborts the
# process. Each body runs under a guard whose `Drop` - which only an unwind
# runs - calls `nupur_unwinds_<site>`, a symbol nobody defines; built with
# `--cfg nupur_no_unwind` in the release profile, the optimizer removes that
# call exactly when it can prove the body never unwinds. So the symbols left
# undefined are the sites that can. The control site, `self_test`, can unwind
# by design: it must be the only one left, which also shows the check is live.
#
# The build is the test extension (`test/ext`), the one cdylib here: a site is
# checked only when the extension links it. So a dev build of it comes first,
# where nothing is optimized away and every site it links leaves its symbol:
# those must be every site the layer declares (`no_unwind_sites!`), or a site
# no method reaches would pass unproved.
NO_UNWIND_CONTROL = "nupur_unwinds_self_test"
NO_UNWIND_DECLARED = %w[nupur/src/no_unwind.rs nupur/sys/src/no_unwind.rs].freeze

# The `nupur_unwinds_*` symbols the test extension, built with `--cfg
# nupur_no_unwind` in `profile`, leaves undefined. `overflow_checks`, when
# given, overrides the profile's: each setting leaves panic paths the other
# does not (a checked add's own, or a wrapped one's slice index), and an
# extension ships either.
def no_unwind_left(profile, overflow_checks: nil)
  macos = RbConfig::CONFIG["target_os"] =~ /darwin/
  dir = File.join(ROOT, "test/ext")
  target = File.join(dir, "target", overflow_checks.nil? ? "no_unwind" : "no_unwind_overflow_#{overflow_checks}")
  # The check build is the extension alone, linked as cargo would; macOS's
  # linker refuses undefined symbols unless told otherwise, Linux's does not.
  link = macos ? %w[-C link-arg=-undefined -C link-arg=dynamic_lookup] : []
  env = { "RUSTFLAGS" => [ENV.fetch("RUSTFLAGS", nil), "--cfg nupur_no_unwind"].compact.join(" ") }
  unless overflow_checks.nil?
    env["CARGO_PROFILE_#{profile.upcase.tr('-', '_')}_OVERFLOW_CHECKS"] = overflow_checks.to_s
  end
  Dir.chdir(dir) do
    sh env, "cargo", "rustc", "--profile", profile, "--lib", "--crate-type", "cdylib",
       "--target-dir", target, "--", *link
  end
  out = profile == "dev" ? "debug" : profile
  lib = Dir[File.join(target, out, "libnupur_test.{dylib,so}")].first or abort "no_unwind: no library built"
  `nm -u #{lib.shellescape}`.lines.map(&:strip)
                            .filter_map { |l| l[/(?:\A|\s)_?(nupur_unwinds_\w+)\z/, 1] }.uniq.sort
end

desc "Prove no extern \"C\" function or GC-run Drop can unwind (release build)"
task :no_unwind do
  declared = NO_UNWIND_DECLARED.flat_map { |f| File.read(File.join(ROOT, f)).scan(/=> "(nupur_unwinds_\w+)"/).flatten }
                               .uniq.sort
  abort "no_unwind: no sites declared in #{NO_UNWIND_DECLARED.join(', ')}" unless declared.include?(NO_UNWIND_CONTROL)
  unlinked = declared - no_unwind_left("dev")
  abort "no_unwind: the test extension links no #{unlinked.join(', ')}, so nothing proves them" unless unlinked.empty?
  [true, false].each do |checks|
    build = "release, overflow checks #{checks ? 'on' : 'off'}"
    left = no_unwind_left("release", overflow_checks: checks)
    abort "no_unwind (#{build}): the control site was optimized away - the check is not live" unless left.include?(NO_UNWIND_CONTROL)
    sites = left - [NO_UNWIND_CONTROL]
    abort "no_unwind (#{build}): these sites can unwind (see nupur/src/no_unwind.rs): #{sites.join(', ')}" unless sites.empty?
  end
  puts "no_unwind: all #{declared.size - 1} sites are linked and unwind-free, with overflow checks and without; the control is live"
end

# `nupur_sys`'s compile-fail doctests show that its tokens and values cannot be
# made outside it. Only nightly's rustdoc checks the error each names, so
# stable's `cargo test` skips that part and this task runs them there - on the
# nightly the lints pin (`lints/rust-toolchain.toml`), so a new nightly cannot
# fail it unseen. NIGHTLY names another.
namespace :rust do
  desc "Run the compile-fail doctests, which only nightly's rustdoc checks (the lints' nightly)"
  task :compile_fail do
    nightly = ENV.fetch("NIGHTLY") do
      File.read(File.join(ROOT, "lints/rust-toolchain.toml"))[/^channel = "([^"]+)"/, 1] or
        abort "rust:compile_fail: no channel in lints/rust-toolchain.toml"
    end
    sh "cargo", "+#{nightly}", "test", "--doc", "-p", "nupur_sys", "-p", "nupur"
  end
end

# The layer's code with `unsafe` that runs without a Ruby, under Miri's
# interpreter, which reports undefined behaviour a run on hardware passes
# over: the checked copy (`utf8_copy`), and a machine's stack
# (`nupur_sys::value_stack`), whose tests put a heap buffer in the Array's
# place. Needs nightly with the `miri` component; a few seconds once built.
MIRI_TESTS = [%w[nupur utf8_copy], %w[nupur_sys value_stack]].freeze

desc "Run the Ruby-free code that holds unsafe under Miri (nightly)"
task :miri do
  env = { "MIRIFLAGS" => [ENV.fetch("MIRIFLAGS", nil), "-Zmiri-strict-provenance"].compact.join(" ") }
  Dir.chdir(ROOT) do
    MIRI_TESTS.each do |krate, filter|
      sh env, "cargo", "+nightly", "miri", "test", "-p", krate, "--lib", filter
    end
  end
end
