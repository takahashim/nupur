# frozen_string_literal: true

# nupur's guarantees, checked through its test extension alone
# (`rake nupur:spec`): no raise crosses Rust, no panic reaches C, an exit is
# resumed as it left, a wrapped object keeps what its slot holds, a String is
# read as checked UTF-8.
require "nupur_test"

RSpec.describe "nupur" do
  describe "a method's result and error" do
    it "returns what the method answered" do
      obj = Object.new
      expect(NupurTest.echo(obj)).to equal(obj)
    end

    it "raises the method's Err once it has returned" do
      expect { NupurTest.arg_error }.to raise_error(ArgumentError, "nupur: a refused argument")
    end

    it "words another exception's message whole, up to a NUL" do
      expect(NupurTest.wording_of { raise "short" }).to eq("short")
      expect(NupurTest.wording_of { raise "a\0b" }).to eq("a")
      expect(NupurTest.wording_of { raise "é" * 127 }).to eq("é" * 127)
    end

    it "cuts a long message at a character boundary, and marks the cut" do
      [1, 2, 3, 4].each do |width|
        ch = { 1 => "a", 2 => "é", 3 => "あ", 4 => "😀" }.fetch(width)
        worded = NupurTest.wording_of { raise ch * 300 }
        expect(worded).to be_valid_encoding
        expect(worded).to end_with("...")
        body = worded.delete_suffix("...")
        expect(body).to eq(ch * (255 / width))
      end
    end
  end

  describe "a panic" do
    it "is the registered internal error, which a bare rescue lets through" do
      expect { NupurTest.panic_in(0, nil) }.to raise_error(NupurTest::InternalError, /panic in a method/)
      expect(NupurTest::InternalError.ancestors).not_to include(StandardError)
    end

    it "with the GVL released is caught there and raised once it is back" do
      expect { NupurTest.panic_in(1, nil) }.to raise_error(NupurTest::InternalError, /without the GVL/)
    end

    it "in a Hash walk's callback is latched, not unwound into C" do
      expect { NupurTest.panic_in(2, { a: 1 }) }.to raise_error(NupurTest::InternalError, /Hash walk/)
    end

    it "at a several-Hash walk's end is latched, not unwound into C" do
      expect { NupurTest.panic_in(3, { a: 1 }) }.to raise_error(NupurTest::InternalError, /walk's end/)
    end

    it "leaves the process usable" do
      3.times { expect { NupurTest.panic_in(0, nil) }.to raise_error(NupurTest::InternalError) }
      expect(NupurTest.echo(1)).to eq(1)
    end
  end

  describe "a block's exit" do
    it "passes a break out as it left" do
      seen = []
      result = NupurTest.yield_each(5) do |i|
        seen << i
        break :early if i == 2
      end
      expect(result).to eq(:early)
      expect(seen).to eq([0, 1, 2])
    end

    it "passes a throw and an exception out as they left" do
      expect(catch(:out) { NupurTest.yield_each(3) { throw :out, :thrown } }).to eq(:thrown)
      expect { NupurTest.yield_each(3) { raise IOError, "from the block" } }.to raise_error(IOError, "from the block")
    end

    it "passes several values as separate arguments, and their exits as they left" do
      seen = []
      expect(NupurTest.yield_triples(3) { |a, b, c| seen << [a, b, c] }).to eq(3)
      expect(seen).to eq([[0, 0, 0], [1, 10, 100], [2, 20, 200]])

      lambda_seen = []
      NupurTest.yield_triples(2, &->(a, b, c) { lambda_seen << (a + b + c) })
      expect(lambda_seen).to eq([0, 111])

      expect(NupurTest.yield_triples(5) { |a, *| break a if a == 1 }).to eq(1)
      expect(catch(:out) { NupurTest.yield_triples(3) { throw :out, :thrown } }).to eq(:thrown)
      expect { NupurTest.yield_triples(3) { raise IOError, "from the block" } }.to raise_error(IOError, "from the block")
      expect { NupurTest.yield_triples(1, &->(a) { a }) }.to raise_error(ArgumentError, /given 3, expected 1/)
    end

    it "yields no values when given none" do
      expect(NupurTest.yield_nothing { |*args| args }).to eq([])
    end

    it "keeps the values it yields alive under GC.stress" do
      seen = []
      GC.stress = true
      begin
        NupurTest.yield_strings(5, &->(a, b, c) { seen << [a, b, c].join(",") })
      ensure
        GC.stress = false
      end
      expect(seen).to eq(Array.new(5, "first,second,third"))
    end

    it "raises LocalJumpError when no block is given" do
      expect { NupurTest.yield_triples(1) }.to raise_error(LocalJumpError)
      expect { NupurTest.yield_nothing }.to raise_error(LocalJumpError)
    end

    it "passes a trailing Hash as a positional argument, never keywords" do
      got = nil
      NupurTest.yield_hash_last { |a, h = :none, k: :unset| got = [a, h, k] }
      expect(got).to eq([1, { k: 2 }, :unset])
    end

    it "is resumed even when the method dropped it" do
      expect(catch(:out) { NupurTest.drop_exit { throw :out, :kept } ; :lost }).to eq(:kept)
    end
  end

  describe "in several Ractors at once" do
    # Each Ractor runs methods under its own GVL, so a pending exit kept for
    # the whole process would be forgotten, or resumed, by another Ractor's
    # method running between its catch and its resumption.
    def in_ractors(count, code)
      previous = Warning[:experimental]
      Warning[:experimental] = false
      ractors = Array.new(count) { Ractor.new(code) { |source| eval(source) } } # rubocop:disable Security/Eval
      ractors.map { |r| r.respond_to?(:value) ? r.value : r.take }
    ensure
      Warning[:experimental] = previous
    end

    it "resumes each Ractor's exit in that Ractor" do
      results = in_ractors(4, <<~RUBY)
        kept = 0
        20_000.times do |i|
          kept += 1 if catch(:out) { NupurTest.drop_exit { throw :out, :kept }; :lost } == :kept
          NupurTest.yield_each(2) { |j| break j } if i.odd?
          NupurTest.echo(i)
        end
        kept
      RUBY
      expect(results).to eq([20_000] * 4)
    end

    it "cannot share, copy or move a wrapped object to another Ractor" do
      holder = NupurTest::Holder.new("x")
      expect { Ractor.make_shareable(holder) }.to raise_error(Ractor::Error)
      [false, true].each do |move|
        previous = Warning[:experimental]
        Warning[:experimental] = false
        ractor = Ractor.new { Ractor.receive }
        expect { ractor.send(holder, move: move) }.to raise_error(StandardError)
        ractor.send(nil)
        ractor.respond_to?(:value) ? ractor.value : ractor.take
      ensure
        Warning[:experimental] = previous
      end
      expect(holder.held).to eq("x")
    end
  end

  describe "a wrapped object" do
    it "keeps its slot's value alive and in place across collections" do
      holders = Array.new(50) { |i| NupurTest::Holder.new("held #{i}" * 3) }
      GC.start
      GC.compact if GC.respond_to?(:compact)
      expect(holders.map(&:held)).to eq(Array.new(50) { |i| "held #{i}" * 3 })
    end

    it "lends its data through its handle under GC.stress" do
      h = NupurTest::Holder.new(:x)
      GC.stress = true
      begin
        counts = Array.new(20) { h.bump }
      ensure
        GC.stress = false
      end
      expect(counts).to eq((1..20).to_a)
    end

    it "is refused as another type with Ruby's own TypeError" do
      expect { NupurTest::Holder.instance_method(:held).bind_call(Object.new) }.to raise_error(TypeError)
    end

    it "cannot be allocated without its payload" do
      expect { NupurTest::Holder.allocate }.to raise_error(TypeError)
    end

    it "counts what it reported outside Ruby's heap in its size" do
      require "objspace"
      h = NupurTest::Holder.new(nil)
      before = ObjectSpace.memsize_of(h)
      h.report(1 << 20)
      expect(ObjectSpace.memsize_of(h) - before).to eq(1 << 20)
      h.report(0)
      expect(ObjectSpace.memsize_of(h)).to eq(before)
    end
  end

  describe "a wrapped object whose state is in cells" do
    it "makes a String while its read guard lends the bytes, under GC.stress" do
      doc = NupurTest::Doc.new("hello, world")
      GC.stress = true
      begin
        pieces = Array.new(10) { doc.slice(7, 5) }
      ensure
        GC.stress = false
      end
      expect(pieces).to all(eq("world".b))
      expect(doc.slice(10, 5)).to be_nil
    end

    it "reads two documents at once, and refuses one appended to itself by value" do
      a = NupurTest::Doc.new("ab")
      a.append(NupurTest::Doc.new("cd"))
      expect(a.to_s).to eq("abcd".b)
      expect(a.edits).to eq(1)
      expect { a.append(a) }.to raise_error(RuntimeError, /being edited/)
      expect(a.to_s).to eq("abcd".b)
      expect(a.edits).to eq(1)
    end

    it "reports its new size with its write guard held" do
      require "objspace"
      a = NupurTest::Doc.new("x")
      before = ObjectSpace.memsize_of(a)
      a.append(NupurTest::Doc.new("y" * 4096))
      expect(ObjectSpace.memsize_of(a) - before).to eq(4096)
    end

    it "fills one payload from another, and counts what it holds" do
      require "objspace"
      doc = NupurTest::Doc.new("a,b,,c")
      set = NupurTest::Positions.new(doc)
      before = ObjectSpace.memsize_of(set)
      expect(set.fill(",".ord)).to eq(3)
      expect(set.size).to eq(3)
      expect(ObjectSpace.memsize_of(set)).to be > before
    end

    it "yields with nothing borrowed, so the block may change both" do
      doc = NupurTest::Doc.new("a-b")
      set = NupurTest::Positions.new(doc)
      set.fill("-".ord)
      seen = []
      set.each do |s|
        seen << s
        next unless seen.size == 1
        doc.append(NupurTest::Doc.new("-"))
        set.fill("-".ord)
      end
      expect(seen).to eq(["-".b] * 3) # 1, then 1 and 3 added by the block
      expect(doc.to_s).to eq("a-b-".b)
    end
  end

  describe "a wrapped object keeping a hidden table" do
    it "reads and writes the table through its slot, across collections" do
      t = NupurTest::Tabled.new
      t[3] = "three"
      GC.start
      GC.compact if GC.respond_to?(:compact)
      expect(t[3]).to eq("three")
      expect(t[4]).to be_nil
    end
  end

  describe "an embedded wrapped object" do
    it "keeps its payload and its slot's value across collections" do
      points = Array.new(50) { |i| NupurTest::Point.new(i, -i, "held #{i}" * 3) }
      GC.start
      GC.compact if GC.respond_to?(:compact)
      expect(points.map(&:to_a)).to eq(Array.new(50) { |i| [i, -i, "held #{i}" * 3] })
    end

    it "is freed by the collector" do
      200.times { |i| NupurTest::Point.new(i, i, i.to_s) }
      GC.start
      expect(NupurTest::Point.new(1, 2, :x).to_a).to eq([1, 2, :x])
    end

    it "is refused as another type with Ruby's own TypeError" do
      expect { NupurTest::Point.instance_method(:to_a).bind_call(NupurTest::Holder.new(1)) }.to raise_error(TypeError)
    end
  end

  describe "a String read as checked UTF-8" do
    it "marks a String made of text valid, and leaves one made of trusted bytes for Ruby to scan" do
      require "objspace"
      coderange = ->(s) { ObjectSpace.dump(s)[/"coderange":"(\w+)"/, 1] || "unknown" }
      expect(coderange.(NupurTest.read_text("abc"))).to eq("7bit")
      expect(coderange.(NupurTest.read_text("café"))).to eq("valid")
      expect(coderange.(NupurTest.trusting_str("abc".b))).to eq("unknown")
      broken = NupurTest.trusting_str("\xFF".b)
      expect(broken.encoding).to eq(Encoding::UTF_8)
      expect(broken.valid_encoding?).to be(false)
      expect(coderange.(broken)).to eq("broken")
    end

    it "copies UTF-8, and transcodes another encoding first" do
      expect(NupurTest.read_text("café")).to eq("café")
      expect(NupurTest.read_text("café".encode("Shift_JIS", fallback: { "é" => "e" }))).to eq("cafe")
      expect(NupurTest.read_text("日本".encode("Shift_JIS"))).to eq("日本")
    end

    it "refuses what the caller's check refuses, invalid UTF-8, and a String with no UTF-8 form" do
      expect { NupurTest.read_text("a\0b") }.to raise_error(ArgumentError, "nupur: holds a NUL")
      expect { NupurTest.read_text("\xff".b) }.to raise_error(ArgumentError, "nupur: not UTF-8")
      expect { NupurTest.read_text("\x82".dup.force_encoding("Shift_JIS")) }
        .to raise_error(ArgumentError, "nupur: no UTF-8 form")
    end

    it "keeps the caller's $! when the String's encoding is at fault" do
      begin
        raise "outer"
      rescue RuntimeError
        expect { NupurTest.read_text("\x82".dup.force_encoding("Shift_JIS")) }.to raise_error(ArgumentError)
        expect($!.message).to eq("outer")
      end
    end

    it "holds a capped read to the UTF-8 the String becomes" do
      expect(NupurTest.read_capped("abc", 3)).to eq(3)
      expect { NupurTest.read_capped("abcd", 3) }.to raise_error(RangeError, "nupur: too long")
      long = ("x" * 100).encode("UTF-16LE")
      expect { NupurTest.read_capped(long, 10) }.to raise_error(RangeError, "nupur: too long")
    end

    it "tells a String read as it is from one transcoded, and from the String's fault" do
      expect(NupurTest.transcode_kind("abc")).to eq(:as_is)
      expect(NupurTest.transcode_kind("abc".b)).to eq(:as_is)
      expect(NupurTest.transcode_kind("abc".encode("UTF-16LE"))).to eq(:transcoded)
      expect(NupurTest.transcode_kind("\x82".dup.force_encoding("Shift_JIS"))).to eq(:fault)
    end
  end

  describe "a String made" do
    it "is written in place to its full length" do
      expect(NupurTest.filled(5)).to eq("aaaaa")
      expect(NupurTest.filled(5).encoding).to eq(Encoding::UTF_8)
    end

    it "from slices, refusing a total they fall short of" do
      expect(NupurTest.slices(false)).to eq("abcd")
      expect { NupurTest.slices(true) }.to raise_error(NupurTest::InternalError)
    end

    it "as ASCII-8BIT, from a String's bytes read as they are, whatever its encoding" do
      bin = "\xFF\x00\xFE".b
      copy = NupurTest.binary_copy(bin)
      expect(copy).to eq(bin)
      expect(copy.encoding).to eq(Encoding::ASCII_8BIT)
      expect(copy).not_to equal(bin)

      utf16 = "ab".encode("UTF-16LE")
      expect(NupurTest.binary_copy(utf16)).to eq(utf16.b)
      expect(NupurTest.binary_copy("")).to eq("".b)
      expect(NupurTest.binary_copy("\x82".dup.force_encoding("Shift_JIS"))).to eq("\x82".b)
    end
  end

  describe "a wrapped object's free" do
    it "drops the payload where it lived, not a copy" do
      addrs = Array.new(200) { NupurTest::Placed.new.addr }
      4.times { GC.start(full_mark: true, immediate_sweep: true) }
      expect(addrs.count { |a| NupurTest::Placed.dropped_at?(a) }).to be > 0
    end
  end

  describe "a wrapped object shared between Ractors" do
    it "is frozen and shareable from birth, keeping a value already shareable" do
      held = Ractor.make_shareable(+"slot")
      o = NupurTest::Shared.new(7, held)
      expect(o).to be_frozen
      expect(Ractor.shareable?(o)).to be(true)
      expect(o.held).to equal(held)
    end

    it "refuses a slot value not already shareable, freezing nothing of the caller's" do
      held = +"slot"
      expect { NupurTest::Shared.new(1, held) }.to raise_error(TypeError, /already shareable/)
      expect(held).not_to be_frozen
      expect { NupurTest::Shared.hidden_new(1, 1, +"extra") }.to raise_error(TypeError, /already shareable/)
    end

    it "keeps a frozen value Ruby has not yet marked shareable, and refuses one reaching a mutable value" do
      big = 2**100 + rand(10)
      ary = [1, "a".freeze, big].freeze
      o = NupurTest::Shared.new(1, ary)
      expect(o.held).to equal(ary)
      expect(Ractor.shareable?(o)).to be(true)
      mutable = +"m"
      expect { NupurTest::Shared.new(1, [mutable].freeze) }.to raise_error(TypeError, /already shareable/)
      expect(mutable).not_to be_frozen
    end

    it "is frozen and shareable when its type is embedded, and read from another Ractor" do
      p = NupurTest::SharedPoint.new(1, 2, :held)
      expect(p).to be_frozen
      expect(Ractor.shareable?(p)).to be(true)
      r = Ractor.new(p) { |shared| shared.to_a }
      expect(r.respond_to?(:value) ? r.value : r.take).to eq([1, 2, :held])
      expect { NupurTest::SharedPoint.new(1, 2, +"m") }.to raise_error(TypeError, /already shareable/)
    end

    it "is frozen by Ruby's C, never through a #freeze its class redefines" do
      leaked = []
      NupurTest::Shared.class_eval { define_method(:freeze) { leaked << self; super() } }
      begin
        made = [NupurTest::Shared.new(3, 1), NupurTest::Shared.hidden_new(4, :y, "z".freeze)]
      ensure
        NupurTest::Shared.class_eval { remove_method(:freeze) }
      end
      expect(leaked).to be_empty
      expect(made).to all(be_frozen)
      expect(made.map { |o| Ractor.shareable?(o) }).to eq([true, true])
      expect(made.last.extra).to eq("z")
    end

    it "is read from other Ractors without a copy" do
      o = NupurTest::Shared.new(42, nil)
      rs = 3.times.map { Ractor.new(o) { |shared| [shared.n, shared.object_id] } }
      results = rs.map { |r| r.respond_to?(:value) ? r.value : r.take }
      expect(results).to all(eq([42, o.object_id]))
    end

    it "is shareable when its type derives from a shareable one, keeping a shareable object" do
      inner = NupurTest::Shared.new(1, nil)
      obj = NupurTest::SharedDerived.new(3, inner)
      expect(Ractor.shareable?(obj)).to be(true)
      expect(obj.n).to eq(3)
      expect(obj.held).to equal(inner)
    end
  end

  describe "a wrapped object made hidden, and one of a derived type" do
    it "is made hidden with ivars, and shown whole" do
      held = +"held"
      extra = +"extra"
      o = NupurTest::Revealed.new(5, held, extra)
      expect(o).to be_a(NupurTest::Revealed)
      expect([o.n, o.held, o.extra]).to eq([5, held, extra])
      expect(o.held).to equal(held)
      expect(o.extra).to equal(extra)
      expect(o).not_to be_frozen
      expect(extra).not_to be_frozen
    end

    it "is read through its parent's type when its type derives from it" do
      obj = NupurTest::RevealedDerived.new(3, "x")
      expect(obj).to be_a(NupurTest::Revealed)
      expect([obj.n, obj.held]).to eq([3, "x"])
    end

    it "is not shareable when its type does not ask to be" do
      expect(Ractor.shareable?(NupurTest::Holder.new(1))).to be(false)
      expect { Ractor.make_shareable(NupurTest::Holder.new(1)) }.to raise_error(Ractor::Error)
    end
  end

  describe "a String read in place" do
    it "holds an Array's capacity to a hint, not the allocation a huge count asks" do
      [0, 10, 1 << 24, 1 << 40, (1 << 63) - 1, (1 << 64) - 1].each do |n|
        expect(NupurTest.empty_array(n)).to eq([])
      end
    end

    it "lends its bytes to a closure that cannot touch Ruby" do
      expect(NupurTest.lent_sum("abc")).to eq(97 + 98 + 99)
      expect(NupurTest.lent_sum("")).to eq(0)
      expect(NupurTest.lent_sum("x" * 10_000)).to eq(120 * 10_000)
    end

    it "is locked while lent to a reader that may run Ruby, and unlocked after" do
      s = +"hello"
      expect(NupurTest.locked_len(s) { |str| str.length }.first).to eq(5)
      expect { NupurTest.locked_len(s) { |str| str << "!" } }.to raise_error(RuntimeError, /locked/)
      expect { s << "!" }.not_to raise_error
      expect(s).to eq("hello!")
    end

    it "lends a frozen String unlocked, so Ractors may read one shared String at once" do
      frozen = "shared".freeze
      expect(NupurTest.locked_len(frozen) { |str| str.length }.first).to eq(6)
      skip "no Ractor" unless defined?(Ractor)
      s = Ractor.make_shareable(("x" * 1_000).freeze)
      rs = 4.times.map { Ractor.new(s) { |str| 2_000.times.sum { NupurTest.locked_len(str) { |x| x.length }.first } } }
      expect(rs.map { |r| r.respond_to?(:value) ? r.value : r.take }).to all(eq(1_000 * 2_000))
      expect { s.dup << "y" }.not_to raise_error
    end

    it "leaves the String unlocked when the reader's Ruby raises" do
      s = +"x"
      expect { NupurTest.locked_len(s) { raise IOError, "inside" } }.to raise_error(IOError, "inside")
      expect { s << "y" }.not_to raise_error
    end

    it "answers whether Ruby holds a String to be UTF-8, scanning once and keeping it" do
      expect(NupurTest.knows_utf8(+"abc")).to be(true)
      expect(NupurTest.knows_utf8(+"é")).to be(true)
      expect(NupurTest.knows_utf8("\xFF".dup.force_encoding("UTF-8"))).to be(false)
      expect(NupurTest.knows_utf8("\xC3\xA9".b)).to be(false)
      expect(NupurTest.knows_utf8("ab".b)).to be(true)
    end
  end

  describe "a value's kind" do
    it "is read once, with the handle" do
      expect([nil, true, false, 1, 2**70, 1.5, 1e300, "s", :s, [], {}, Object.new, 1r].map { NupurTest.kind_of(_1) })
        .to eq(%i[nil true false fixnum bignum float float string symbol array hash other other])
    end
  end

  describe "values built without a call each" do
    def bits(x) = [x].pack("D").unpack1("Q")

    it "makes the same Float Ruby makes, a flonum where Ruby's is one" do
      edge = [0.0, -0.0, 1.0, -1.0, 0.1, 1.5, 1e-77, 1.72723e-77, 1e77, 1e78, 1e-78, 5e-324,
              Float::MAX, Float::MIN, Float::INFINITY, -Float::INFINITY, Float::EPSILON,
              2.0**255, 2.0**256, 2.0**-255, 2.0**-256]
      rng = Random.new(7)
      randoms = Array.new(20_000) { [rng.rand(2**64)].pack("Q").unpack1("D") }.reject(&:nan?)
      (edge + randoms).each do |x|
        made = NupurTest.float_of_bits(bits(x))
        expect(bits(made)).to eq(bits(x))
        # An immediate is the same object as Ruby's own; a heap Float never is.
        expect(made.equal?(x)).to eq(x.equal?(x + 0.0))
      end
      expect(NupurTest.float_of_bits(bits(Float::NAN))).to be_nan
    end

    it "makes the same Integer Ruby makes, a Fixnum where Ruby's is one" do
      # A Fixnum's edge: 2**62 where a long is 64 bits, 2**30 on Windows.
      edges = [2**30, 2**62].flat_map { [_1 - 1, _1, -_1, -_1 - 1] }
      signed = [0, 1, -1, 2**63 - 1, -2**63] + edges
      signed.each do |n|
        made = NupurTest.int_of(n)
        expect(made).to eq(n)
        expect(made.equal?(n)).to eq(n.equal?(n + 0))
      end
      ([0, 1, 2**63 - 1, 2**63, 2**64 - 1] + edges.select(&:positive?)).each do |n|
        made = NupurTest.uint_of(n)
        expect(made).to eq(n)
        expect(made.equal?(n)).to eq(n.equal?(n + 0))
      end
    end

    it "makes an Array of several values, and appends several, in one call each" do
      expect(NupurTest.ary_bulk(1, "b", :c, nil, 2.5)).to eq([1, "b", :c, nil, 2.5])
      expect(NupurTest.ary_bulk).to eq([])
    end
  end

  describe "a method called" do
    it "calls a public method with its arguments and answers its value" do
      expect(NupurTest.send_public([3, 1, 2], "sort")).to eq([1, 2, 3])
      expect(NupurTest.send_public(5, "+", 2)).to eq(7)
    end

    it "refuses a private method, as public_send does" do
      o = Class.new { private def secret = 1 }.new
      expect { NupurTest.send_public(o, "secret") }.to raise_error(NoMethodError, /private method/)
    end

    it "passes the method's raise, throw and break back through" do
      o = Object.new
      def o.boom = raise(IOError, "from Ruby")
      def o.toss = throw(:out, 42)
      expect { NupurTest.send_public(o, "boom") }.to raise_error(IOError, "from Ruby")
      expect(catch(:out) { NupurTest.send_public(o, "toss") }).to eq(42)
      expect([1, 2].each { |x| break x * 10 if NupurTest.send_public(x, "odd?") }).to eq(10)
    end

    it "may call back into the extension" do
      o = Object.new
      def o.again = NupurTest.send_public(self, "object_id")
      expect(NupurTest.send_public(o, "again")).to eq(o.object_id)
    end

    it "keeps the value it answers alive under GC.stress" do
      o = Object.new
      def o.fresh = Array.new(100) { |i| "s#{i}" }
      GC.stress = true
      begin
        v = NupurTest.send_public(o, "fresh")
      ensure
        GC.stress = false
      end
      GC.start
      expect(v.last).to eq("s99")
    end

    it "asks respond_to? for a public method, honouring respond_to_missing?" do
      expect(NupurTest.responds_to_s(Object.new)).to be(true)
      expect(NupurTest.responds_to_s(BasicObject.new)).to be(false)
      hidden = Class.new { private def to_s = "x" }.new
      expect(NupurTest.responds_to_s(hidden)).to be(false)
    end

    it "tells whether a constant is defined, loading nothing" do
      expect(NupurTest.object_const_defined("String")).to be(true)
      expect(NupurTest.object_const_defined("NoSuchConstantHere")).to be(false)
    end

    it "makes a class of wrapped objects of its own, with no allocator" do
      klass = NupurTest.object_data_class("NupurFreshDataClass")
      expect(klass.superclass).to be(Object)
      expect { klass.new }.to raise_error(TypeError, /allocator undefined/)
    ensure
      Object.send(:remove_const, :NupurFreshDataClass) if Object.const_defined?(:NupurFreshDataClass, false)
    end

    it "refuses to take over a class Ruby code defined first" do
      Object.const_set(:NupurPredefined, Class.new { def marshal_dump = [] })
      expect { NupurTest.object_data_class("NupurPredefined") }
        .to raise_error(TypeError, /NupurPredefined is already defined/)
      expect(NupurPredefined.instance_methods(false)).to eq([:marshal_dump])
    ensure
      Object.send(:remove_const, :NupurPredefined)
    end

    it "tells a load whether its first class is already there, as a LoadError" do
      expect(NupurTest.check_undefined("NupurNoSuchOuter", "X")).to be_nil
      expect(NupurTest.check_undefined("NupurTest", "NoSuchClassHere")).to be_nil
      expect { NupurTest.check_undefined("RUBY_VERSION", "X") }
        .to raise_error(LoadError, "RUBY_VERSION is defined, but not as a class or module")
      Object.autoload(:NupurLazyOuter, "/nonexistent/nupur_lazy_outer")
      expect(NupurTest.check_undefined("NupurLazyOuter", "X")).to be_nil
      expect(Object.autoload?(:NupurLazyOuter)).to eq("/nonexistent/nupur_lazy_outer")
      expect { NupurTest.check_undefined("NupurTest", "Holder") }
        .to raise_error(LoadError, /NupurTest::Holder is already defined/)
      NupurTest.autoload(:NupurLazy, "/nonexistent/nupur_lazy")
      expect { NupurTest.check_undefined("NupurTest", "NupurLazy") }
        .to raise_error(LoadError, /NupurTest::NupurLazy is already defined/)
      expect(NupurTest.autoload?(:NupurLazy)).to eq("/nonexistent/nupur_lazy")
    ensure
      NupurTest.send(:remove_const, :NupurLazy) if NupurTest.const_defined?(:NupurLazy, false)
      Object.send(:remove_const, :NupurLazyOuter) if Object.const_defined?(:NupurLazyOuter, false)
    end

    it "refuses an autoload under the name, loading nothing" do
      Object.autoload(:NupurAutoloaded, "/nonexistent/nupur_autoloaded")
      expect { NupurTest.object_data_class("NupurAutoloaded") }
        .to raise_error(TypeError, /NupurAutoloaded is already defined/)
      expect(Object.autoload?(:NupurAutoloaded)).to eq("/nonexistent/nupur_autoloaded")
    ensure
      Object.send(:remove_const, :NupurAutoloaded)
    end
  end

  describe "a method's arguments" do
    it "refuses an unknown keyword when asked to, as Ruby words it" do
      expect(NupurTest.kw_only(a: 1, b: 2)).to eq(1)
      expect(NupurTest.kw_only(b: 2, a: 1)).to eq(1)
      expect(NupurTest.kw_only(b: 2)).to be_nil
      expect(NupurTest.kw_only).to be_nil
      expect { NupurTest.kw_only(a: 1, c: 2) }.to raise_error(ArgumentError, "unknown keyword: :c")
      # Worded as Ruby words it: a String key is quoted, and never one of a method's keywords.
      expect { NupurTest.kw_only(**{ "a" => 1 }) }.to raise_error(ArgumentError, 'unknown keyword: "a"')
    end

    it "reads a keyword, nil when absent; a braced Hash is positional" do
      expect(NupurTest.kw(a: 1)).to eq(1)
      expect(NupurTest.kw).to be_nil
      expect { NupurTest.kw({ a: 1 }) }.to raise_error(ArgumentError, /given 1, expected 0/)
      expect { NupurTest.kw(b: 1) }.to raise_error(ArgumentError, "unknown keyword: :b")
    end

    it "reads a keyword declared twice under one name through either" do
      expect(NupurTest.kw_twice(a: 123)).to eq(123)
    end

    it "answers a read of a keyword the method did not declare with an internal error" do
      expect { NupurTest.kw_undeclared(a: 1) }.to raise_error(NupurTest::InternalError, /keyword b was read but not declared/)
    end

    it "words an arity error as Ruby does" do
      expect(NupurTest.shape(1)).to eq(1)
      expect(NupurTest.shape(1, 2)).to eq(2)
      expect { NupurTest.shape }.to raise_error(ArgumentError, "wrong number of arguments (given 0, expected 1..2)")
      expect { NupurTest.shape(1, 2, 3) }.to raise_error(ArgumentError, /given 3, expected 1\.\.2/)
    end
  end

  describe "a Hash, the GVL, and frozen values" do
    it "walks a Hash's pairs" do
      expect(NupurTest.pairs({ a: 1, "b" => 2 })).to eq([[:a, 1], ["b", 2]])
    end

    it "walks several Hashes in one call, each begun and ended around its pairs" do
      steps = []
      n = NupurTest.walk_seq([{ a: 1 }, {}, { "b" => 2, c: 3 }]) { |*st| steps << st }
      expect(n).to eq(3)
      expect(steps).to eq([[0, 0, nil], [1, :a, 1], [2, 0, nil], [0, 1, nil], [2, 1, nil],
                           [0, 2, nil], [1, "b", 2], [1, :c, 3], [2, 2, nil]])
    end

    it "stops a several-Hash walk where it is told, counting the Hashes walked whole" do
      hs = [{ a: 1 }, { b: 2, c: 3 }, { d: 4 }]
      expect(NupurTest.walk_seq(hs) { |t, i| !(t == 0 && i == 1) }).to eq(1)
      expect(NupurTest.walk_seq(hs) { |t, k| !(t == 1 && k == :b) }).to eq(1)
      expect(NupurTest.walk_seq(hs) { |t, i| !(t == 2 && i == 2) }).to eq(2)
    end

    it "lets a several-Hash walk's begin change the Hash it walks next" do
      hs = [{ a: 1 }, { b: 2 }]
      keys = []
      NupurTest.walk_seq(hs) do |t, k|
        hs[1][:z] = 0 if t == 0 && k == 1
        keys << k if t == 1
        true
      end
      expect(keys).to eq(%i[a b z])
    end

    it "raises what a several-Hash walk's step raised, and Ruby's error for a key added in a walk" do
      hs = [{ a: 1 }, { b: 2 }]
      expect { NupurTest.walk_seq(hs) { |t, k| t == 1 && k == :b ? raise("at b") : true } }
        .to raise_error(RuntimeError, "at b")
      expect { NupurTest.walk_seq(hs) { |t, k| t == 1 && k == :b ? hs[1][:new] = 1 : true } }
        .to raise_error(RuntimeError, /can't add a new key into hash during iteration/)
      expect(NupurTest.walk_seq(hs) { |t, k| break :out if t == 1 && k == :b; true }).to eq(:out)
    end

    it "stops a cancellable body that a Timeout interrupts, and raises the Timeout" do
      require "timeout"
      expect(NupurTest.spin_cancellable(10)).to eq(1)
      t0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      expect { Timeout.timeout(0.1) { NupurTest.spin_cancellable(20_000) } }.to raise_error(Timeout::Error)
      # The body spins for 20s: stopped far short of it. A GC-hostile run
      # (NUPUR_GC, test/spec/gc_mode.rb) is slow around the Timeout's thread.
      limit = ENV["NUPUR_GC"] ? 15 : 2
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0).to be < limit
    end

    it "runs a cancellable body again when a wakeup asked it to stop" do
      t = Thread.new { NupurTest.spin_cancellable(300) }
      sleep 0.05
      t.wakeup
      expect(t.value).to be >= 2
    end

    it "runs a cancellable body again when the Thread#raise that stopped it is held back" do
      runs = nil
      t = Thread.new do
        Thread.handle_interrupt(RuntimeError => :never) do
          runs = NupurTest.spin_cancellable(300)
        end
      rescue RuntimeError
        :raised_after
      end
      sleep 0.05
      t.raise("late")
      expect(t.value).to eq(:raised_after)
      expect(runs).to be >= 2
    end

    it "stops a cancellable body on Thread#kill" do
      t = Thread.new { NupurTest.spin_cancellable(20_000) }
      sleep 0.05
      t0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      t.kill
      expect(t.join(2)).to eq(t)
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0).to be < 2
    end

    it "runs a body with the GVL released and returns its answer" do
      expect(NupurTest.sum_without_gvl(1000)).to eq(499_500)
    end

    it "raises each builtin class by name, as Ruby's own" do
      [KeyError, IndexError, FrozenError, ThreadError, StopIteration, ZeroDivisionError].each_with_index do |c, i|
        expect { NupurTest.raise_builtin(i) }.to raise_error(c, "nupur: raised by name")
      end
    end

    it "answers a frozen value with a FrozenError naming it, its receiver set" do
      expect(NupurTest.frozen_check(+"x")).to be_nil
      expect { NupurTest.frozen_check("x".freeze) }
        .to raise_error(FrozenError, %(can't modify frozen String: "x")) { |e| expect(e.receiver).to eq("x") }
      expect { NupurTest.frozen_check(:sym) }.to raise_error(FrozenError, "can't modify frozen Symbol: :sym")
    end

    it "fills a Hash hidden, in batches and a pair at a time, then shows it" do
      seen = nil
      pairs = ["a", 1, :b, 2, "a", 3, :c, 4, :d, 5]
      h = NupurTest.hash_filled(pairs, 2) do |held|
        seen = held
        expect(ObjectSpace.each_object(Hash).none? { |x| x.key?(:last) && x.key?(:c) }).to be(true)
      end
      expect(h).to eq({ "a" => 3, b: 2, c: 4, d: 5, last: true })
      expect(seen).to eq(5)
      expect(h.keys.first).to be_frozen
      expect { NupurTest.hash_filled([Object.new, 1], 1) }.to raise_error(TypeError)
      expect { NupurTest.hash_filled([:odd], 1) }.to raise_error(ArgumentError)
    end

    it "builds values from a machine program, a run in one call" do
      values, stops = NupurTest.machine_run([[
        ["str", "a"], ["value", 2**62], ["value", 1.0e300], ["array", 3],
        ["interned", "k"], ["value", 1], ["symbol", "s"], ["value", nil], ["hash", 2, true],
        ["value", :x], ["freeze"]
      ]])
      expect(values).to eq([["a", 2**62, 1.0e300], { "k" => 1, s: nil }, :x])
      expect(values[1].keys.first).to be_frozen
      expect(stops).to eq([nil])
      frozen, = NupurTest.machine_run([[["value", 1], ["array", 1], ["freeze"]]])
      expect(frozen.first).to be_frozen
    end

    it "grows its stack past the native buffer, the values kept across runs" do
      runs = Array.new(5) { |r| Array.new(16) { |i| ["put", r * 16 + i] } }
      pairs = [[["str", "k"], ["put", 1], ["symbol", "s"]], [["put", 2], ["hash", 2, true]]]
      values, stops = NupurTest.machine_run(runs + [[["array", 80]]] + pairs)
      expect(values).to eq([(0...80).to_a, { "k" => 1, s: 2 }])
      expect(stops).to eq([nil] * 8)
      values, = NupurTest.machine_run(runs + [[["value", :top]]])
      expect(values.size).to eq(81)
      expect(values.last).to eq(:top)
    end

    it "keeps the values it made alive through collections, on the buffer and on the Array" do
      runs = Array.new(6) { |r| Array.new(16) { |i| ["str", "s#{r * 16 + i}"] } }
      values = begin
        GC.stress = true
        NupurTest.machine_run(runs + [[["array", 96]]]).first
      ensure
        GC.stress = false
      end
      GC.start
      expect(values).to eq([Array.new(96) { |i| "s#{i}" }])
    end

    it "stops at a duplicate key when asked, and keeps the last value otherwise" do
      values, stops = NupurTest.machine_run([
        [["str", "a"], ["value", 1], ["str", "a"], ["value", 2], ["hash", 2, false]],
        [["str", "a"], ["value", 1], ["str", "a"], ["value", 2], ["hash", 2, true], ["value", 9]]
      ])
      expect(values).to eq([{ "a" => 2 }, { "a" => 2 }])
      expect(stops).to eq([nil, 4])
    end

    it "refuses a step that takes what the stack does not hold, the steps before it done" do
      expect { NupurTest.machine_run([[["value", 1], ["array", 2]]]) }.to raise_error(ArgumentError, /does not hold/)
      expect { NupurTest.machine_run([[["value", 1], ["hash", 1, false]]]) }.to raise_error(ArgumentError, /does not hold/)
      expect { NupurTest.machine_run([[["freeze"]]]) }.to raise_error(ArgumentError, /freezes no value/)
      expect { NupurTest.machine_run([[["value", Object.new], ["value", 1], ["hash", 1, false]]]) }
        .to raise_error(TypeError, /Symbol or a String/)
    end

    it "pushes a program's values in order with its steps, each by no step of its own" do
      values, stops = NupurTest.machine_run([[
        ["put", 1], ["str", "a"], ["put", 2], ["put", 3], ["array", 4],
        ["put", :k], ["put", nil], ["hash", 1, true], ["put", :last]
      ]])
      expect(values).to eq([[1, "a", 2, 3], { k: nil }, :last])
      expect(stops).to eq([nil])
      # Values alone, with no step after them, and across runs.
      values, = NupurTest.machine_run([[["put", 1], ["put", 2]], [["put", 3], ["array", 3]]])
      expect(values).to eq([[1, 2, 3]])
      # A duplicate stops the run at its step: the values after it are not pushed.
      values, stops = NupurTest.machine_run([[
        ["put", :a], ["put", 1], ["put", :a], ["put", 2], ["hash", 2, true], ["put", 9]
      ]])
      expect(values).to eq([{ a: 2 }])
      expect(stops).to eq([0])
      values, = NupurTest.machine_run([Array.new(16) { ["put", 1] }, [["put", 1], ["array", 17]]])
      expect(values).to eq([[1] * 17])
      expect { NupurTest.machine_run([Array.new(17) { ["put", 1] }]) }
        .to raise_error(ArgumentError, /past 16 values/)
    end

    it "raises an error with a formatted message, of any length a message has" do
      expect { NupurTest.raise_formatted(:a_value) }.to raise_error(ArgumentError, "nupur: refused :a_value")
      expect { NupurTest.raise_formatted("s" * 1000) }.to raise_error(ArgumentError) { |e|
        expect(e.message).to start_with('nupur: refused "sss').and end_with("...")
        expect(e.message.bytesize).to be <= 256
      }
      expect { NupurTest.raise_formatted("é" * 300) }.to raise_error(ArgumentError) { |e|
        expect(e.message).to be_valid_encoding
        expect(e.message.encoding).to eq(Encoding::UTF_8)
      }
    end

    it "holds a program of as many steps as it has room for, and refuses one more" do
      values, = NupurTest.machine_run([Array.new(15) { ["value", 1] } + [["array", 15]]])
      expect(values).to eq([[1] * 15])
      expect { NupurTest.machine_run([Array.new(17) { ["value", 1] }]) }
        .to raise_error(ArgumentError, /past 16 steps/)
    end

    it "stops a recursion at the stack's margin, asking Ruby only as it goes deeper" do
      [64, 1024, 8192].each do |frame|
        main = NupurTest.stack_guard_depth(frame)
        expect(main).to be > 0
        expect(Thread.new { NupurTest.stack_guard_depth(frame) }.value).to be_between(1, main)
        expect(Fiber.new { NupurTest.stack_guard_depth(frame) }.resume).to be_between(1, main)
      end
    end

    it "clears the stack below a call no further than Ruby's margin" do
      expect(NupurTest.stack_clear_deep(64 * 1024)).to be > 0
      expect(NupurTest.stack_clear_deep(1 << 30)).to be > 0
      expect(Thread.new { NupurTest.stack_clear_deep(1 << 30) }.value).to be > 0
      expect(Fiber.new { NupurTest.stack_clear_deep(1 << 30) }.resume).to be > 0
    end

    it "tells the same object by identity, as equal? does" do
      s = +"x"
      expect(NupurTest.same_object(s, s)).to eq([true, true])
      expect(NupurTest.same_object(s, s.dup)[0]).to be(false)
      expect(NupurTest.same_object(:a, :a)).to eq([true, true])
      expect(NupurTest.same_object(1, 2)[0]).to be(false)
    end

    it "makes several UTF-8 Strings in one call" do
      made = NupurTest.strs_made(["a", "café", ""])
      expect(made).to eq(["a", "café", ""])
      expect(made.map(&:encoding)).to all(eq(Encoding::UTF_8))
      expect(made.map(&:frozen?)).to all(be(false))
      expect(NupurTest.strs_made([])).to eq([])
    end

    it "makes a Hash filled by one batch whole, in one call" do
      h = NupurTest.hash_whole(["a", 1, :b, 2, "a", 3])
      expect(h).to eq({ "a" => 3, b: 2 })
      expect(h.keys.first).to be_frozen
      expect(NupurTest.hash_whole([])).to eq({})
      expect(NupurTest.hash_filled([], 1) { |_| nil }).to eq({ last: true })
      expect { NupurTest.hash_whole([Object.new, 1]) }.to raise_error(TypeError)
      expect { NupurTest.hash_whole([:odd]) }.to raise_error(ArgumentError)
    end

    it "refuses a frozen value without calling its inspect, the caller's Ruby" do
      loud = Class.new(Array) { def inspect = throw(:ran) }
      a = loud.new([1]).freeze
      expect { NupurTest.push_onto(a, 2) }
        .to raise_error(FrozenError, /\Acan't modify frozen #<Class:/) { |e| expect(e.receiver).to equal(a) }
      expect { NupurTest.frozen_check(a) }.to raise_error(FrozenError)
    end

    it "answers a hidden object of Ruby's own, kept as an ivar, as nil" do
      expect(NupurTest.struct_members_ivar(Struct.new(:a))).to be_nil
    end

    it "writes an extension's ivar under a name of its own, apart from the bare one" do
      obj = Object.new
      expect(NupurTest.set_kept_ivar(obj, 1)).to eq(1)
      # The bare spelling is another name, as Ruby's own (`encoding`, `mesg`) are.
      expect(NupurTest.bare_kept_ivar(obj)).to be_nil
    end

    it "keeps in a class's hidden ivar only a value Ractors may share" do
      klass = Class.new
      expect { NupurTest.set_kept_ivar(klass, +"kept") }.to raise_error(TypeError, /already shareable/)
      expect(NupurTest.set_kept_ivar(klass, "kept".freeze)).to eq("kept")
      expect(NupurTest.set_kept_ivar(Object.new, +"kept")).to eq("kept")
    end

    it "reads a Range's ends and the part of a collection it selects" do
      expect(NupurTest.range_parts(1..3, 10)).to eq([1, 3, false, [1, 3]])
      expect(NupurTest.range_parts(2...5, 10)).to eq([2, 5, true, [2, 3]])
      expect(NupurTest.range_parts(-3..-1, 10)).to eq([-3, -1, false, [7, 3]])
      expect(NupurTest.range_parts(nil..nil, 4)).to eq([nil, nil, false, [0, 4]])
      expect(NupurTest.range_parts(11..12, 10)).to eq([11, 12, false, nil])
      expect { NupurTest.range_parts("a".."c", 5) }.to raise_error(TypeError, /Integers/)
      expect { NupurTest.range_parts(1, 5) }.to raise_error(TypeError, /Range/)
      expect { NupurTest.range_parts((2**80)..(2**81), 5) }.to raise_error(RangeError)
      sub = Class.new(Range)
      expect(NupurTest.range_parts(sub.new(1, 2), 5)).to eq([1, 2, false, [1, 2]])
    end

    it "selects of a collection as Array#[] does, for any Integer ends" do
      ends = [nil, 0, 1, 2, 4, 5, 6, -1, -2, -5, -6, 2**62, -(2**62), 2**63 - 1, -(2**63)]
      [0, 1, 5].each do |n|
        a = (0...n).to_a
        ends.product(ends, [true, false]).each do |b, e, excl|
          r = Range.new(b, e, excl)
          part = NupurTest.range_parts(r, n)[3]
          want = a[r]
          expect(part.nil?).to eq(want.nil?), "#{r.inspect} of #{n}"
          next if part.nil?

          expect(a[part[0], part[1]]).to eq(want), "#{r.inspect} of #{n}"
        end
      end
    end

    it "refuses a superclass that was never initialised, as Class.new does" do
      m = Module.new
      expect { NupurTest.class_under(m, "Bad", Class.allocate) }.to raise_error(TypeError, /uninitialized/)
      expect(NupurTest.class_under(m, "Good", Object).superclass).to eq(Object)
    end

    it "refuses a frozen Array without calling its inspect" do
      calls = []
      klass = Class.new(Array) { define_method(:inspect) { calls << :inspect; "x" } }
      ary = klass.new([1]).freeze
      expect { NupurTest.push_onto(ary, 2) }.to raise_error(FrozenError)
      expect(calls).to eq([])
    end

    it "calls a method and reads a constant by an ID interned once" do
      m = Module.new
      m.const_set(:Name, :found)
      expect(NupurTest.by_id([1, 2, 3], m)).to eq([3, :found, true])
      expect { NupurTest.by_id([1], Module.new) }.to raise_error(NameError)
      expect { NupurTest.by_id(Object.new, m) }.to raise_error(NoMethodError)
    end

    it "reads a constant whose name is past ASCII, and refuses to define a method by one" do
      m = Module.new
      m.const_set(:Café, 1)
      expect(NupurTest.const_of(m, "Café")).to eq(1)
      expect { NupurTest.define_named(m, "café") }.to raise_error(ArgumentError, /ASCII/)
      NupurTest.define_named(m, "cafe")
      expect(m.cafe).to eq([true, false])
    end
  end

  describe "immediates and numbers" do
    it "makes true and false" do
      expect(NupurTest.booleans).to eq([true, false])
    end

    it "reads an Integer as a usize, refusing a negative one and one past it" do
      expect(NupurTest.usize_of(0)).to eq(0)
      expect(NupurTest.usize_of(2**62)).to eq(2**62)
      expect(NupurTest.usize_of(2**64 - 1)).to eq(2**64 - 1)
      expect { NupurTest.usize_of(-1) }.to raise_error(RangeError)
      expect { NupurTest.usize_of(2**64) }.to raise_error(RangeError)
    end

    it "tells a builtin class's own instance from a subclass's and a singleton's" do
      expect(NupurTest.exact_class([])).to eq(:Array)
      expect(NupurTest.exact_class({})).to eq(:Hash)
      expect(NupurTest.exact_class(+"s")).to eq(:String)
      expect(NupurTest.exact_class(2**70)).to eq(:Integer)
      # 1e300 is past a flonum's range, so a heap Float with a header.
      expect(NupurTest.exact_class(1e300)).to eq(:Float)
      expect(NupurTest.exact_class(1.5)).to be_nil
      expect(NupurTest.exact_class(Class.new(Hash).new)).to be_nil
      s = +"s"
      def s.to_json(*) = "x"
      expect(NupurTest.exact_class(s)).to be_nil
      # Immediates have no header: a Fixnum, a Symbol, nil.
      expect(NupurTest.exact_class(1)).to be_nil
      expect(NupurTest.exact_class(:a)).to be_nil
      expect(NupurTest.exact_class(nil)).to be_nil
    end

    it "writes an Integer's decimal digits, a Bignum's included" do
      [0, 7, -7, 2**62, -(2**62), 2**63, -(2**63), 10**40, -(10**40)].each do |n|
        expect(NupurTest.decimal_of(n)).to eq(n.to_s)
      end
    end

    it "makes an Integer from decimal digits, refusing anything else" do
      %w[0 -1 9223372036854775807 9223372036854775808 -9223372036854775809].each do |d|
        expect(NupurTest.int_from_decimal(d)).to eq(Integer(d))
      end
      expect(NupurTest.int_from_decimal("1" * 400)).to eq(Integer("1" * 400))
      ["", "-", "1_000", " 1", "1e3", "0x10", "+1", "1\0"].each do |bad|
        expect { NupurTest.int_from_decimal(bad) }.to raise_error(ArgumentError)
      end
    end

    it "reads a Symbol's name" do
      expect(NupurTest.symbol_name(:abc)).to eq("abc")
      expect(NupurTest.symbol_name(:"é")).to eq("é")
    end

    it "reads a Float as an f64, bit for bit" do
      bits = ->(x) { [x].pack("D").unpack1("Q") }
      [0.0, -0.0, 1.5, 1e300, -2.5e-310, Float::INFINITY, Float::NAN].each do |x|
        expect(NupurTest.f64_bits_of(x)).to eq(bits.(x))
      end
    end
  end
  describe "encodings" do
    it "reads the encoding a String is tagged with" do
      expect(NupurTest.encoding_of("a")).to eq("UTF-8")
      expect(NupurTest.encoding_of("a".b)).to eq("ASCII-8BIT")
      expect(NupurTest.encoding_of("a".encode("Shift_JIS"))).to eq("Shift_JIS")
    end

    it "finds an encoding by name, or answers nil for one Ruby does not know" do
      expect(NupurTest.find_encoding("utf-8")).to eq("UTF-8")
      expect(NupurTest.find_encoding("EUC-JP")).to eq("EUC-JP")
      expect(NupurTest.find_encoding("no-such-encoding")).to be_nil
      expect(NupurTest.find_encoding("")).to be_nil
      expect(NupurTest.find_encoding("UTF-8\0x")).to be_nil
      expect(NupurTest.find_encoding("x" * 1000)).to be_nil
    end

    it "takes an Encoding or a name as an encoding" do
      expect(NupurTest.encoding_named(Encoding::ISO_8859_1)).to eq("ISO-8859-1")
      expect(NupurTest.encoding_named("ascii")).to eq("US-ASCII")
      expect { NupurTest.encoding_named("no-such-encoding") }.to raise_error(ArgumentError)
      expect { NupurTest.encoding_named(1) }.to raise_error(TypeError)
    end
  end

end
