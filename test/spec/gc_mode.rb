# frozen_string_literal: true

# Runs the specs under a harsher GC, chosen by NUPUR_GC (`rake nupur:spec:gc`):
#
# - `stress`:  GC.stress around each example, so every allocation collects.
# - `compact`: every object that may move is moved before each example
#              (GC.verify_compaction_references) and after it, and
#              GC.auto_compact keeps moving them as the example runs.
#
# What a wrapped object keeps in a slot, a hidden Hash or a lent String must
# survive both; an example that only passes with a calm GC is a bug here.
mode = ENV.fetch("NUPUR_GC", nil)

if mode
  RSpec.configure do |config|
    config.around do |example|
      case mode
      when "stress"
        GC.stress = true
        begin
          example.run
        ensure
          GC.stress = false
        end
      when "compact"
        compact = -> { GC.verify_compaction_references(expand_heap: true, toward: :empty) }
        GC.auto_compact = true
        begin
          compact.call
          example.run
          compact.call
        ensure
          GC.auto_compact = false
        end
      else
        raise "NUPUR_GC=#{mode}: expected stress or compact"
      end
    end
  end
end
