# AGENTS.md

Repository guide for autonomous coding agents working inside `omnibuf-rb`.

## Toolchain & Commands

Tools are pinned in `mise.toml` (`ruby = "3.4.4"`, `rust = "1.101.0"`, `buf = "1.76.0"`, `just = "1.60.0"`, `protobuf = "37.1"`).

- `just install`: Install Ruby gem dependencies via `bundle install`.
- `just build-ext`: Compile the Rust native Ruby C-API extension (`ext/omnibuf_native/`) in release mode and install `lib/omnibuf/omnibuf_native.<DLEXT>`.
- `just fmt`: Format Ruby (`rubocop -A`) and Rust (`cargo fmt`) sources.
- `just fmt-check`: Verify Ruby and Rust formatting without editing files.
- `just lint`: Run RuboCop and `cargo clippy --all-targets -- -D warnings`.
- `just test`: Run the Minitest suite in `test/*_test.rb` for both native Rust and `OMNIBUF_PURE_RUBY=1` modes.
- `just conformance`: Run the cross-language OmniBuf conformance runner against `bin/conformance-rb` across `blind`, `struct`, and `proto` tiers for both native Rust and pure Ruby (`0 skipped, 0 failed` required).
- `just bench`: Run `benchmarks/bench.rb` and write `testdata/benchmarks.json` plus `testdata/benchmarks.txt` (pass `--smoke` to smoke-check without updating `testdata/`).
- `just pack-gem`: Build both the source `.gem` and a local precompiled platform `.gem` into `pkg/`.
- `just ci`: Full verification gate (`build-ext`, `fmt-check`, `lint`, `test`, `conformance`).

## Architecture

- `lib/omnibuf/wire.rb`: OmniBuf v1 DRAFT-1 TZCNT Prefix-Varint primitives, ZigZag32/ZigZag64, little-endian fixed/float helpers, strict UTF-8 validation, shortest round-trip `float32`, O(1) skipping, recursive validation, and non-mutating `splice_fields`.
- `lib/omnibuf/schema_meta.rb`: `Field #0` (`omnibuf.v1.SchemaMeta`) encoding, decoding, and recursive merging.
- `lib/omnibuf/encoder.rb` & `lib/omnibuf/decoder.rb`: Single-pass `Encoding::BINARY` writer with 2-byte length backpatching and depth/element-bounded cursor reader (`MAX_NESTING_DEPTH = 32`, `DecodeOptions`, `ElementBudget`).
- `lib/omnibuf/blind.rb`: Schema-less `decode_blind` and deterministic `decode_blind_json` with trailing `Field #0` resolution, container shape unification, UTF-8 byte-order JSON key sorting, and `[1e-6, 1e21)` decimal float formatting.
- `lib/omnibuf/opaque.rb`: Lazy header-hop `Opaque` view (`get_field`, `opaque_submessage`, `splice_field`, `delete_field`, `marshal`).
- `lib/omnibuf/message.rb`: Declarative `OmniBuf::Message` DSL supporting scalars, nested and recursive messages, arrays, maps, `oneof` groups, and depth-capped `self_describing: true`.
- `lib/omnibuf/proto_codec.rb`: Optional `google-protobuf` reflection codec supporting Proto3 and Protobuf Editions 2023, 2024, and 2026.
- `ext/omnibuf_native/`: Rust `cdylib` Ruby C-API extension (`csrc/ruby_shim.c`, `src/simd.rs`, `src/schema.rs`, `src/encode.rs`, `src/decode.rs`, `src/opaque.rs`, `src/blind.rs`) accelerating `Message`, `Opaque`, and `BlindDecoder` with automatic pure Ruby fallback (`OmniBuf.native?`).
- `bin/conformance-rb`: Length-prefixed binary stdin/stdout conformance adapter (`$stdin.binmode`, `$stdout.binmode`, `$stdout.sync = true`).

## Invariants

1. `MAX_NESTING_DEPTH` is `32`. Submessages, `WireArray`, `WireMap`, and `SchemaMeta` blocks all increment nesting depth.
2. Reserved Prefix-Varint markers (`(b & 0x07) == 0` when `b != 0`) must always raise `OmniBuf::DecodeError`.
3. `WireExtended` (`15`) requires at least 1 payload byte (subtype byte in `0x00..0xFF`).
4. Collection booleans in `WireArray` and `WireMap` must be canonical `0x00` or `0x01`, and `count == 0` containers must reject trailing bytes.
5. `Field #0` (`tag = 0x19`) must use `WireSubMsg` (`12`) everywhere and cannot be nested inside `SchemaMeta`.
6. Never use em-dashes in documentation, comments, or strings.
