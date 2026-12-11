# frozen_string_literal: true

# nupur checked on its own: the test extension beside it
# (test/ext) - a few methods over the layer and nothing else - built into
# tmp/nupur_test, and the specs beside that run against it: the layer
# checked through an extension that is the layer alone.
NUPUR_TEST_SRC = File.expand_path("test", ROOT)
# Per Ruby, as rake-compiler keys its own: a Makefile is written for one.
NUPUR_TEST_BUILD = File.expand_path("tmp/nupur_test/#{RUBY_VERSION}", ROOT)

# The same extension built with the layer's OOM-injection hooks
# (NUPUR_ALLOC_INJECT=1, `--features alloc-inject`), in a build directory of its
# own: `rake oom` sweeps it, and the specs never see the hooks - their build
# drops a NUPUR_ALLOC_INJECT the shell exported.
NUPUR_OOM_BUILD = File.expand_path("tmp/nupur_test_oom/#{RUBY_VERSION}", ROOT)

def nupur_build_test(dir, env = {})
  FileUtils.mkdir_p(dir)
  Dir.chdir(dir) do
    # Configured again when extconf.rb is newer than the Makefile it wrote:
    # a stale Makefile would build with the old flags and say nothing.
    extconf = File.join(NUPUR_TEST_SRC, "ext", "extconf.rb")
    sh env, FileUtils::RUBY, extconf if !File.exist?("Makefile") || File.mtime(extconf) > File.mtime("Makefile")
    sh env, "make"
  end
end

namespace :nupur do
  desc "Build nupur's test extension (tmp/nupur_test)"
  task :build do
    nupur_build_test(NUPUR_TEST_BUILD, { "NUPUR_ALLOC_INJECT" => nil })
  end

  desc "Run nupur's own specs against its test extension"
  task spec: :build do
    sh FileUtils::RUBY, "-S", "rspec", "-I", NUPUR_TEST_BUILD, File.join(NUPUR_TEST_SRC, "spec")
  end

  # The same specs with the GC made harsh (test/spec/gc_mode.rb): every
  # allocation collects, or every movable object moves around each example.
  namespace :spec do
    %w[stress compact].each do |mode|
      desc "Run nupur's specs with the GC #{mode == 'stress' ? 'stressed' : 'compacting'} (NUPUR_GC=#{mode})"
      task mode => "nupur:build" do
        sh({ "NUPUR_GC" => mode }, FileUtils::RUBY, "-S", "rspec", "-I", NUPUR_TEST_BUILD,
           "-r", File.join(NUPUR_TEST_SRC, "spec/gc_mode.rb"), File.join(NUPUR_TEST_SRC, "spec/nupur_spec.rb"))
      end
    end
  end
end

desc "Fail each allocating call and fallible heap copy of the layer in turn (the OOM sweep)"
task :oom do
  nupur_build_test(NUPUR_OOM_BUILD, { "NUPUR_ALLOC_INJECT" => "1" })
  sh FileUtils::RUBY, "-I", NUPUR_OOM_BUILD, File.join(ROOT, "script/check_oom.rb")
end

# Which lines of the layer the specs run (`-C instrument-coverage` in a build
# of the test extension of its own), least covered first. Needs the stable
# toolchain's llvm-tools (`rustup component add llvm-tools`). The sweeps of
# `rake oom` and the proofs are not counted: this is what the specs reach.
desc "Report the layer's line coverage by the specs (tmp/coverage)"
task :coverage do
  dir = File.expand_path("tmp/coverage", ROOT)
  build = File.join(dir, "build")
  FileUtils.rm_rf(dir)
  nupur_build_test(build, { "NUPUR_ALLOC_INJECT" => nil, "RUSTFLAGS" => "-C instrument-coverage" })
  prof = File.join(dir, "prof")
  FileUtils.mkdir_p(prof)
  sh({ "LLVM_PROFILE_FILE" => File.join(prof, "s-%p-%m.profraw") },
     FileUtils::RUBY, "-S", "rspec", "-I", build, File.join(NUPUR_TEST_SRC, "spec"))
  bin = Dir.glob(File.join(Dir.home, ".rustup/toolchains/stable-*/lib/rustlib/*/bin")).first or
    abort "coverage: no stable toolchain with llvm-tools (rustup component add llvm-tools)"
  data = File.join(dir, "spec.profdata")
  sh File.join(bin, "llvm-profdata"), "merge", "-sparse", *Dir.glob(File.join(prof, "*.profraw")), "-o", data
  bundle = Dir.glob(File.join(build, "nupur_test.{bundle,so}")).first
  out = IO.popen([File.join(bin, "llvm-cov"), "report", bundle, "-instr-profile=#{data}",
                  "--ignore-filename-regex=/\\.cargo/|/rustc/|/\\.rustup/"], &:read)
  rows = out.lines.filter_map do |l|
    f = l.split
    [f[0], f[-7].to_f] if f[0]&.match?(%r{\Anupur/(sys/)?src/}) # the line-cover column
  end.sort_by(&:last)
  rows.first(15).each { |name, pct| puts format("%6.2f%%  %s", pct, name) }
end
