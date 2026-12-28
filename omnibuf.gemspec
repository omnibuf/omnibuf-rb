# frozen_string_literal: true

require_relative "lib/omnibuf/version"

gem_version = ENV.fetch("OMNIBUF_GEM_VERSION", "").strip
gem_version = OmniBuf::VERSION if gem_version.empty?
gem_platform = ENV.fetch("OMNIBUF_GEM_PLATFORM", "").strip

base_files = Dir.glob("lib/**/*.rb") + %w[LICENSE README.md]
if gem_platform.empty? || gem_platform == "ruby"
  target_platform = Gem::Platform::RUBY
  ext_files = Dir.glob("ext/omnibuf_native/{Cargo.toml,Cargo.lock,build.rs,extconf.rb}") +
              Dir.glob("ext/omnibuf_native/src/**/*.rs") +
              Dir.glob("ext/omnibuf_native/csrc/**/*")
  target_files = (base_files + ext_files).uniq.sort
  target_extensions = ["ext/omnibuf_native/extconf.rb"]
else
  target_platform = Gem::Platform.new(gem_platform)
  precompiled = Dir.glob("lib/omnibuf/[0-9]*.[0-9]*/omnibuf_native.{bundle,so}")
  if precompiled.empty?
    raise "omnibuf.gemspec: OMNIBUF_GEM_PLATFORM=#{gem_platform} requires precompiled binaries in " \
          "lib/omnibuf/<ruby_minor>/omnibuf_native.{bundle,so}"
  end

  target_files = (base_files + precompiled).uniq.sort
  target_extensions = []
end

Gem::Specification.new do |spec|
  spec.name = "omnibuf"
  spec.version = gem_version
  spec.platform = target_platform
  spec.authors = ["Kevin McDonald"]
  spec.email = ["kevin@kmcd.dev"]

  spec.summary = "OmniBuf v1 DRAFT-1 wire format for Ruby with optional Rust native acceleration"
  spec.description = "Self-describing, header-hoppable binary serialization implementing the OmniBuf v1 DRAFT-1 " \
                     "wire specification with declarative message DSL, lazy Opaque splicing, blind JSON inspection, " \
                     "google-protobuf interop, and an optional Rust native C-API extension."
  spec.homepage = "https://omnibuf.com/rb"
  spec.license = "Apache-2.0"
  spec.required_ruby_version = ">= 3.3.0"

  spec.metadata["homepage_uri"] = spec.homepage
  spec.metadata["source_code_uri"] = "https://github.com/omnibuf/omnibuf-rb"
  spec.metadata["documentation_uri"] = "https://omnibuf.com/spec"
  spec.metadata["rubygems_mfa_required"] = "true"

  spec.files = target_files
  spec.extensions = target_extensions
  spec.bindir = "bin"
  spec.executables = []
  spec.require_paths = ["lib"]
end
