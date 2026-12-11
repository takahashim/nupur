# frozen_string_literal: true

# The OOM sweep (`rake oom`): what the layer does when memory runs out.
#
# With the test extension built under NUPUR_ALLOC_INJECT=1, the layer asks the
# extension before each allocating C call (the raise hook) and each fallible
# heap copy (the allocation hook) whether this one should fail. For each
# scenario - a few calls over the layer - we count the calls of a disarmed run
# and record its result, then run it once per call with that call failing, and
# verify after each run:
#
#   - it raised `NoMemoryError` (or gave the scenario's stated degraded answer,
#     `DEGRADES`): a failure is raised, never answered with less (a truncated
#     String, a short Array), and never swallowed (the baseline answered as
#     if nothing had failed);
#   - every object it made that Ruby can reach still works - one made half-way
#     is never reachable (a hidden object is shown only once whole);
#   - after a collection, which frees what was made half-way, the scenario run
#     again disarmed answers the baseline: nothing was left in a wrong state.
#
# Each run counts its calls after one warm-up run, so what it injects into is the
# steady state; a call that only a first run makes (filling a cache) is not swept.
#
# The raise sweep fails every raising call of `nupur::raw` in turn, each coming
# back as `Err` (one scenario may answer a stated degraded value instead); the
# allocation sweep fails every heap copy of a String the layer reads. A scenario that cannot reach a hook fails the sweep, so a hook
# that stopped being consulted shows here and not as a quiet pass.
#
#   bundle exec rake oom                                    # build + sweep
#   ruby -I tmp/nupur_test_oom/<ruby> script/check_oom.rb   # the sweep, a build

require "nupur_test"

unless NupurTest.__alloc_inject?
  abort "check_oom: the extension was built without the injection hooks - " \
        "rebuild with NUPUR_ALLOC_INJECT=1 (`rake oom` does this)"
end

LONG = ("a long run of text, longer than the 64 bytes lifted to the stack; " * 3).freeze
LATIN1 = ("caf\xE9 " * 30).dup.force_encoding("ISO-8859-1").freeze

# Each scenario runs and returns something to compare with the baseline; the
# wrapped objects it makes go into `made` as soon as they exist, so a run that
# raised midway is still checked.
SCENARIOS = {
  # Arrays, a Hash, numbers, Symbols and the booleans, built.
  "build" => lambda do |_|
    [NupurTest.ary_bulk(1, 2, 3, 4, 5), NupurTest.yield_hash_last { |*a| a },
     NupurTest.hash_filled(["a", 1, :b, 2, "c", 3], 2) { |_| nil },
     NupurTest.hash_whole(["a", 1, :b, 2]),
     NupurTest.strs_made(["x", "yz", "w"]),
     NupurTest.machine_run([[["str", "a"], ["value", 2**62], ["value", 1.0e300], ["array", 3],
                             ["interned", "k"], ["symbol", "s"], ["str", "v"], ["put", 1]],
                            [["put", :b], ["put", 2], ["str", "c"], ["value", 3], ["hash", 4, true], ["freeze"]]] +
                           # Past the native buffer: the stack's Array made, then grown.
                           Array.new(10) { |r| Array.new(16) { |i| ["str", "s#{r}-#{i}"] } } + [[["array", 160]]]),
     NupurTest.int_of(7), NupurTest.int_of(2**62), NupurTest.decimal_of(2**100),
     NupurTest.int_from_decimal("9" * 30), NupurTest.float_of_bits(0x3ff0000000000000),
     NupurTest.float_of_bits(0x7fefffffffffffff), NupurTest.symbol_name(:abc), NupurTest.booleans,
     NupurTest.kind_of(1), NupurTest.kind_of("s")]
  end,
  # Strings read, transcoded and made: short ones stay on the stack, long ones
  # take a heap copy.
  "strings" => lambda do |_|
    [NupurTest.read_text("short"), NupurTest.read_text(LONG), NupurTest.trusting_str(LONG),
     NupurTest.binary_copy(LONG), NupurTest.read_capped(LONG, 1000), NupurTest.transcode_kind(LATIN1),
     NupurTest.filled(10), NupurTest.filled(300), NupurTest.slices(false)]
  end,
  # Wrapped objects: made whole through `wrap`, half-made through `wrap_hidden`
  # and with a hidden table, embedded in their own slot.
  "objects" => lambda do |made|
    v = Object.new
    made << (holder = NupurTest::Holder.new(v))
    made << (point = NupurTest::Point.new(1, 2, v))
    made << (revealed = NupurTest::Revealed.new(3, v, "extra"))
    made << (derived = NupurTest::RevealedDerived.new(4, v))
    made << (tabled = NupurTest::Tabled.new)
    made << (shared = NupurTest::Shared.new(5, [1, "s".freeze].freeze))
    made << (shared_hidden = NupurTest::Shared.hidden_new(6, :h, "x".freeze))
    made << (shared_point = NupurTest::SharedPoint.new(7, 8, 2**100))
    tabled[1] = 10
    [holder.bump, holder.held.equal?(v), point.to_a[0, 2], revealed.n, revealed.extra,
     derived.n, tabled[1], tabled[2], shared.held, shared_hidden.extra, shared_point.to_a]
  end,
  # A Hash walked and copied into Arrays.
  "hash_walk" => lambda do |_|
    NupurTest.pairs({ 1 => 2, "k" => "v", k: [3] })
  end,
  # Values built to be yielded.
  "yield" => lambda do |_|
    seen = []
    NupurTest.yield_each(3) { |i| seen << i }
    NupurTest.yield_strings(2) { |*a| seen << a }
    seen
  end,
  # An exception's message worded into another error's.
  "wording" => ->(_) { NupurTest.wording_of { raise "boom" } },
  # Errors whose messages are formatted, and so held on the heap: an
  # argument refused, with the value worded into the message, and a frozen
  # value (its `FrozenError` worded without a call). A message that finds
  # no memory is `NoMemoryError` in its place.
  "refused" => lambda do |_|
    NupurTest.raise_formatted(:a_value)
  rescue ArgumentError => e
    e.message
  end,
  "frozen" => lambda do |_|
    NupurTest.frozen_check("frozen".freeze)
  rescue FrozenError => e
    [e.message, e.receiver]
  end,
  # An exception raised by name, and a public method called.
  "calls" => lambda do |_|
    err = begin
      NupurTest.raise_builtin(0)
    rescue KeyError => e
      e.message
    end
    [err, NupurTest.send_public("abc", "upcase"), NupurTest.responds_to_s("x")]
  end
}.freeze

# The scenarios with a fallible allocation of Rust's: a String read through
# a heap copy, and an error's formatted message kept on the heap.
HEAP = %w[strings refused frozen].freeze

# The one answer besides the baseline a scenario may give when a call fails,
# instead of raising: wording an error into another runs on an error path, so
# it must not raise itself (`describe::ExceptionText`), and answers "error"
# for a message it cannot read - here, one whose attribute name cannot be made.
# Likewise a value worded into a message: its name is asked for with a call
# that may fail, and it is then named by its class alone, or as an Object.
DEGRADES = {
  "wording" => "error",
  "refused" => "nupur: refused an instance of Symbol",
  "frozen" => ["can't modify frozen Object: \"frozen\"", "frozen"]
}.freeze

# Every reachable wrapped object works. An injected failure mid-construction
# leaves the half-made object unreferenced, but alive until the next
# collection - and `ObjectSpace` would hand it out. So each is hidden until it
# is whole, and this finds one that is not. No GC first: that would collect
# exactly what is looked for.
def check_reachable_whole(made)
  bad = []
  each = lambda do |klass, &probe|
    ObjectSpace.each_object(klass) do |o|
      probe.call(o)
    rescue Exception => e # rubocop:disable Lint/RescueException
      bad << "a reachable #{klass} is not whole: #{e.class}: #{e.message}"
    end
  end
  each.call(NupurTest::Holder) { |o| o.held && o.bump }
  each.call(NupurTest::Point) { |o| o.to_a }
  each.call(NupurTest::Revealed) { |o| [o.n, o.held, o.extra] }
  each.call(NupurTest::Tabled) { |o| o[1] }
  made.each do |o|
    case o
    when NupurTest::Holder then o.bump
    when NupurTest::Point then o.to_a
    when NupurTest::Revealed then o.n
    when NupurTest::Tabled then o[0]
    end
  rescue Exception => e # rubocop:disable Lint/RescueException
    bad << "an object a failed run made is unusable: #{e.class}: #{e.message}"
  end
  bad
end

# One sweep: `arm`/`calls` are the hook's two methods.
def sweep(title, names, arm, calls, failures)
  names.each do |name|
    run = SCENARIOS.fetch(name)
    NupurTest.public_send(arm, 0)
    # Once before counting: a first call fills caches (an interned ID, a
    # class lookup) that no later call asks the hook about, and those calls
    # would be counted but never reached again.
    run.call([])
    NupurTest.public_send(arm, 0)
    baseline = run.call([])
    total = NupurTest.public_send(calls)
    raised = 0
    (1..total).each do |n|
      made = []
      outcome = nil
      NupurTest.public_send(arm, n)
      begin
        result = run.call(made)
        outcome = if result == baseline then :same
                  elsif DEGRADES[name] == result then :degraded
                  else :differs
                  end
        raised += 1 if outcome == :degraded
      rescue NoMemoryError
        outcome = :raised
        raised += 1
      rescue Exception => e # rubocop:disable Lint/RescueException
        outcome = e
      ensure
        NupurTest.public_send(arm, 0)
      end
      failures << "#{title} #{name} ##{n}: the result differs from the baseline" if outcome == :differs
      failures << "#{title} #{name} ##{n}: raised #{outcome.class}: #{outcome.message}" if outcome.is_a?(Exception)
      check_reachable_whole(made).each { |b| failures << "#{title} #{name} ##{n}: #{b}" }
      GC.start
      again = begin
        run.call([])
      rescue Exception => e # rubocop:disable Lint/RescueException
        e
      end
      failures << "#{title} #{name} ##{n}: not the baseline after it: #{again.inspect[0, 80]}" unless again == baseline
    end
    printf("%-6s %-10s calls=%-5d surfaced=%d\n", title, name, total, raised)
    failures << "#{title} #{name}: no call to inject into" if total.zero?
    # Every call the hook was asked about must have failed the run: one whose
    # failure was swallowed answers as if nothing had happened.
    failures << "#{title} #{name}: #{total - raised} of #{total} injected failures did not surface" if raised != total
  end
end

failures = []
sweep("raise", SCENARIOS.keys, :__raise_inject, :__raise_inject_calls, failures)
sweep("alloc", HEAP, :__alloc_inject, :__alloc_inject_calls, failures)

if failures.empty?
  puts "check_oom: OK - every injected failure was raised as NoMemoryError or gave its stated degraded answer, " \
       "every reachable object works, and nothing half-made stayed reachable"
else
  puts failures.first(40)
  abort "check_oom: #{failures.size} failure(s)"
end
