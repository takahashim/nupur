# frozen_string_literal: true

# A release is a tag `vX.Y.Z` on main, not a crates.io upload: RELEASING.md.

# The crates whose version is the release's.
RELEASE_MANIFESTS = %w[nupur/Cargo.toml nupur/sys/Cargo.toml lints/nupur_lints/Cargo.toml].freeze

def release_manifest_version(path)
  File.read(File.join(ROOT, path))[/^\[package\].*?^version = "([^"]+)"/m, 1] or abort "release: no version in #{path}"
end

# The CHANGELOG's section for a version, without its heading.
def release_notes(version)
  text = File.read(File.join(ROOT, "CHANGELOG.md"))
  body = text[/^## v#{Regexp.escape(version)}\b[^\n]*\n(.*?)(?=^## |\z)/m, 1]
  abort "release: CHANGELOG.md has no section for v#{version}" if body.nil? || body.strip.empty?
  body.strip
end

namespace :release do
  desc "The crates' versions and CHANGELOG.md agree with TAG (default: the crates' version)"
  task :check, [:tag] do |_, args|
    versions = RELEASE_MANIFESTS.to_h { |path| [path, release_manifest_version(path)] }
    abort "release: the crates' versions differ: #{versions}" unless versions.values.uniq.size == 1
    version = versions.values.first
    tag = args[:tag] || "v#{version}"
    abort "release: #{tag} is not vMAJOR.MINOR.PATCH" unless tag.match?(/\Av\d+\.\d+\.\d+\z/)
    abort "release: #{tag} but the crates are #{version}" unless tag == "v#{version}"
    release_notes(version)
    puts "release: #{tag} ok"
  end

  desc "Print the CHANGELOG.md section of TAG, the GitHub release's notes"
  task :notes, [:tag] do |_, args|
    tag = args[:tag] or abort "usage: rake release:notes[vX.Y.Z]"
    puts release_notes(tag.delete_prefix("v"))
  end
end
