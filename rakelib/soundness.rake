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
# checked when the extension links it, so it is the sites the extension reaches
# that are proved - a method's trampoline, the GC callbacks, the GVL bodies,
# the hash walk, `Init_`.
NO_UNWIND_CONTROL = "nupur_unwinds_self_test"

desc "Prove no extern \"C\" function or GC-run Drop can unwind (release build)"
task :no_unwind do
  macos = RbConfig::CONFIG["target_os"] =~ /darwin/
  dir = File.join(ROOT, "test/ext")
  target = File.join(dir, "target", "no_unwind")
  # The check build is the extension alone, linked as cargo would; macOS's
  # linker refuses undefined symbols unless told otherwise, Linux's does not.
  link = macos ? %w[-C link-arg=-undefined -C link-arg=dynamic_lookup] : []
  env = { "RUSTFLAGS" => [ENV.fetch("RUSTFLAGS", nil), "--cfg nupur_no_unwind"].compact.join(" ") }
  Dir.chdir(dir) do
    sh env, "cargo", "rustc", "--release", "--lib", "--crate-type", "cdylib", "--target-dir", target,
       "--", *link
  end
  lib = Dir[File.join(target, "release", "libnupur_test.{dylib,so}")].first or abort "no_unwind: no library built"
  left = `nm -u #{lib.shellescape}`.lines.map(&:strip)
                                   .filter_map { |l| l[/(?:\A|\s)_?(nupur_unwinds_\w+)\z/, 1] }.uniq.sort
  abort "no_unwind: the control site was optimized away - the check is not live" unless left.include?(NO_UNWIND_CONTROL)
  sites = left - [NO_UNWIND_CONTROL]
  abort "no_unwind: these sites can unwind (see nupur/src/no_unwind.rs): #{sites.join(', ')}" unless sites.empty?
  puts "no_unwind: every site is unwind-free; the control is live"
end

# `nupur_sys`'s compile-fail doctests show that its tokens and values cannot be
# made outside it. Only nightly's rustdoc checks the error each names, so
# stable's `cargo test` skips that part and this task runs them there.
namespace :rust do
  desc "Run the compile-fail doctests, which only nightly's rustdoc checks (nightly)"
  task :compile_fail do
    sh "cargo", "+nightly", "test", "--doc", "-p", "nupur_sys", "-p", "nupur"
  end
end
