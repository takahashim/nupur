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
end

desc "Fail each allocating call and fallible heap copy of the layer in turn (the OOM sweep)"
task :oom do
  nupur_build_test(NUPUR_OOM_BUILD, { "NUPUR_ALLOC_INJECT" => "1" })
  sh FileUtils::RUBY, "-I", NUPUR_OOM_BUILD, File.join(ROOT, "script/check_oom.rb")
end
