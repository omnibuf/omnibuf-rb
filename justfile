default: ci

# Install Ruby gem dependencies via Bundler
install:
    bundle install

# Build the Rust native Ruby C-API extension in release mode
build-ext:
    #!/usr/bin/env bash
    set -euo pipefail
    RUBY_BIN="$(command -v ruby)"
    DLEXT="$("$RUBY_BIN" -rrbconfig -e 'print RbConfig::CONFIG["DLEXT"]')"
    (cd ext/omnibuf_native && RUBY="$RUBY_BIN" cargo build --release)
    if [[ -f ext/omnibuf_native/target/release/libomnibuf_native.dylib ]]; then
        cp ext/omnibuf_native/target/release/libomnibuf_native.dylib "lib/omnibuf/omnibuf_native.${DLEXT}"
    else
        cp ext/omnibuf_native/target/release/libomnibuf_native.so "lib/omnibuf/omnibuf_native.${DLEXT}"
    fi

# Format Ruby and Rust sources
fmt:
    bundle exec rubocop -A
    cargo fmt --manifest-path ext/omnibuf_native/Cargo.toml

# Check Ruby and Rust formatting without modifying files
fmt-check:
    bundle exec rubocop --only Layout,Style
    cargo fmt --manifest-path ext/omnibuf_native/Cargo.toml --check

# Run RuboCop and Clippy static analysis
lint:
    bundle exec rubocop
    cargo clippy --manifest-path ext/omnibuf_native/Cargo.toml --all-targets -- -D warnings

# Run Minitest unit tests for both the native Rust extension and the pure Ruby fallback
test:
    bundle exec ruby -I lib:test -e 'Dir.glob("test/*_test.rb").sort.each { |f| require File.expand_path(f) }'
    OMNIBUF_PURE_RUBY=1 bundle exec ruby -I lib:test -e 'Dir.glob("test/*_test.rb").sort.each { |f| require File.expand_path(f) }'

# Run the language-independent OmniBuf conformance suite across blind, struct, and proto tiers (native + pure Ruby)
conformance:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -n "${CONFORMANCE_RUNNER:-}" ]]; then
        RUNNER="$CONFORMANCE_RUNNER"
    elif [[ -x "../omnibuf-go/bin/conformance-runner" ]]; then
        RUNNER="../omnibuf-go/bin/conformance-runner"
    elif command -v conformance-runner >/dev/null 2>&1; then
        RUNNER="conformance-runner"
    elif command -v go >/dev/null 2>&1; then
        echo "=== Conformance (Native Rust Extension) ==="
        go run github.com/omnibuf/omnibuf-go/cmd/conformance-runner@v0.2.17 -tier blind,struct,proto bundle exec ruby bin/conformance-rb
        echo "=== Conformance (Pure Ruby Fallback) ==="
        OMNIBUF_PURE_RUBY=1 exec go run github.com/omnibuf/omnibuf-go/cmd/conformance-runner@v0.2.17 -tier blind,struct,proto bundle exec ruby bin/conformance-rb
    else
        echo "conformance-runner binary not found; set CONFORMANCE_RUNNER or install conformance-runner" >&2
        exit 1
    fi
    echo "=== Conformance (Native Rust Extension) ==="
    "$RUNNER" -tier blind,struct,proto bundle exec ruby bin/conformance-rb
    echo "=== Conformance (Pure Ruby Fallback) ==="
    OMNIBUF_PURE_RUBY=1 "$RUNNER" -tier blind,struct,proto bundle exec ruby bin/conformance-rb

# Run the reproducible PeerUpdate benchmark suite and write testdata/benchmarks.json
bench *ARGS:
    bundle exec ruby benchmarks/bench.rb {{ARGS}}

# Build both the source gem and a local precompiled platform gem into pkg/
pack-gem: build-ext
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p pkg
    rm -f pkg/*.gem
    RUBY_BIN="$(command -v ruby)"
    RUBY_MINOR="$("$RUBY_BIN" -e 'print RUBY_VERSION[/^\d+\.\d+/]')"
    DLEXT="$("$RUBY_BIN" -rrbconfig -e 'print RbConfig::CONFIG["DLEXT"]')"
    PLATFORM="$("$RUBY_BIN" -e 'p = Gem::Platform.local; print "#{p.cpu}-#{p.os}"')"
    # 1. Source gem (includes Rust ext source + extconf.rb)
    OMNIBUF_GEM_PLATFORM="" gem build omnibuf.gemspec
    mv omnibuf-*.gem pkg/
    # 2. Local precompiled platform gem (bundles lib/omnibuf/<minor>/omnibuf_native.<DLEXT>)
    STAGE_DIR="lib/omnibuf/${RUBY_MINOR}"
    mkdir -p "$STAGE_DIR"
    trap 'rm -rf "$STAGE_DIR"' EXIT
    cp "lib/omnibuf/omnibuf_native.${DLEXT}" "${STAGE_DIR}/omnibuf_native.${DLEXT}"
    OMNIBUF_GEM_PLATFORM="$PLATFORM" gem build omnibuf.gemspec
    mv omnibuf-*.gem pkg/
    ls -lh pkg/*.gem

# Run all build, formatting, linting, unit test, and conformance gates
ci: build-ext fmt-check lint test conformance
