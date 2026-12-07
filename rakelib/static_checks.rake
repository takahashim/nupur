# frozen_string_literal: true

namespace :unsafe do
  desc "Check each file's unsafe count and the forbid files against the recorded tables"
  task :boundaries do
    ruby File.join(ROOT, "script/check_unsafe_boundaries.rb")
  end

  desc "Rewrite the recorded unsafe islands and forbid list from what is there"
  task :fix do
    ruby File.join(ROOT, "script/check_unsafe_boundaries.rb"), "--fix"
  end
end
