# frozen_string_literal: true

require "json"
require "open3"

desc "Clippy, rustfmt and rustdoc as CI runs them (every crate, warnings are errors)"
task :lint do
  sh "cargo", "clippy", "--workspace", "--all-features", "--tests", "--", "-D", "warnings"
  sh "cargo", "fmt", "--all", "--", "--check"
  # nupur's documentation is what an extension on the layer reads first.
  sh({ "RUSTDOCFLAGS" => "-D warnings" }, "cargo", "doc", "-p", "nupur", "-p", "nupur_sys", "--no-deps", "--all-features")
  # A workspace of its own, which `--workspace` does not reach. The lints'
  # formatting is `rake dylint`'s: it needs their pinned nightly.
  Dir.chdir("test/ext") do
    sh "cargo", "fmt", "--", "--check"
    # Both builds: the specs' (no features) and the OOM sweep's
    # (`alloc-inject`), each of which compiles code the other does not.
    sh "cargo", "clippy", "--", "-D", "warnings"
    sh "cargo", "clippy", "--all-features", "--", "-D", "warnings"
  end
end

DYLINT_LIBS = %w[cargo dylint --path lints --pattern nupur_lints --no-deps --].freeze
# `alloc-inject` on, so the raise hook's armed path is linted too, and
# `machine`, so the program machine is.
DYLINT_NUPUR = [*DYLINT_LIBS, "-p", "nupur", "--features", "alloc-inject,machine"].freeze
DYLINT_NUPUR_SYS = [*DYLINT_LIBS, "-p", "nupur_sys", "--features", "alloc-inject"].freeze
# The test extension: the lints' extension-side rules, its own workspace.
DYLINT_EXT = %w[cargo dylint --path ../../lints --pattern nupur_lints --no-deps --].freeze

desc "Run nupur_lints over the layer, then their self-test (needs cargo-dylint and its nightly)"
task :dylint do
  Dir.chdir("lints") { sh "cargo", "fmt", "--all", "--", "--check" }
  # cargo keeps a crate's last check when only the lint library changed; a
  # touch makes every run check afresh.
  [["nupur/src/lib.rs", DYLINT_NUPUR], ["nupur/sys/src/lib.rs", DYLINT_NUPUR_SYS]].each do |root, cmd|
    FileUtils.touch(root)
    sh({ "RUSTFLAGS" => "-D unfulfilled_lint_expectations" }, *cmd)
  end
  Dir.chdir("test/ext") do
    # The specs' build, then the OOM sweep's (`alloc-inject`, so
    # `src/oom.rs`'s answers are linted too): each compiles code the other
    # does not.
    [[], ["--features", "alloc-inject"]].each do |features|
      FileUtils.touch("src/lib.rs")
      sh({ "RUSTFLAGS" => "-D unfulfilled_lint_expectations" }, *DYLINT_EXT, "-p", "nupur_test", *features)
    end
  end
  # The self-test: each `//~` in a probe names the lints that must report its
  # line, and the reports must be exactly those (line, lint) pairs, so a lint
  # that stopped seeing a case cannot pass by reporting nothing.
  probes = [[DYLINT_NUPUR, "nupur/src/lint_probe.rs", "nupur_lint_probe", nil],
            [DYLINT_NUPUR_SYS, "nupur/sys/src/lint_probe.rs", "nupur_sys_lint_probe", nil],
            [DYLINT_EXT, "src/lint_probe.rs", "nupur_test_lint_probe", "test/ext"]]
  # Every function the lints know by name (`paths.rs`' tables) must be
  # reported by the self-test, so an entry that stopped matching fails here.
  tables = File.read("lints/nupur_lints/src/paths.rs")
               .scan(/pub const (CALLERS_RUBY_RUNNERS|GVL_RELEASED_CALLS|BYTES_LENDING_METHODS): &\[&str\] = &\[(.*?)\];/m)
  abort "dylint self-test: paths.rs' tables not found" unless tables.size == 3
  named = tables.flat_map { |_, body| body.scan(/"([^"]+)"/).flatten }
  seen = []
  total = probes.sum do |cmd, probe, cfg, dir|
    dir ||= "."
    FileUtils.touch(File.join(dir, probe.sub("lint_probe.rs", "lib.rs")))
    expected = File.readlines(File.join(dir, probe)).each_with_index.flat_map do |line, i|
      names = line[%r{//~((?: [a-z_]+)*)\s*\z}, 1] or next []
      abort "dylint self-test: #{probe}:#{i + 1}'s //~ names no lint" if names.strip.empty?
      names.split.map { |lint| [i + 1, lint] }
    end.sort
    out, = Open3.capture2e({ "RUSTFLAGS" => "--cfg #{cfg} -D unfulfilled_lint_expectations" }, *cmd,
                           "--message-format=json", chdir: dir)
    messages = out.lines.filter_map do |l|
      m = JSON.parse(l) if l.start_with?("{")
      m["message"] if m && m["reason"] == "compiler-message"
    end
    seen.concat(messages.flat_map { |m| m["message"].scan(/`([a-z_:A-Z]+)`/).flatten })
    reported = messages.filter_map do |m|
      at = m["spans"].find { |sp| sp["is_primary"] }
      [at["line_start"], m.dig("code", "code")] if at && at["file_name"] == probe && m["code"]
    end.uniq.sort
    unless reported == expected
      messages.each { |m| puts m["rendered"] }
      abort "dylint self-test on #{probe}: missing #{(expected - reported).inspect}, " \
            "unexpected #{(reported - expected).inspect} ([line, lint])"
    end
    expected.size
  end
  unprobed = named - seen
  abort "dylint self-test: no probe reports #{unprobed.inspect} (paths.rs' tables)" unless unprobed.empty?
  puts "dylint: self-test reported all #{total} cases, and every one of the #{named.size} named functions"
  # The table the raising lints read (`NON_RAISING`) against Ruby's own headers.
  sh FileUtils::RUBY, "script/check_non_raising.rb"
end
