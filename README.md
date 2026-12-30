# omnibuf-rb

[![CI](https://github.com/omnibuf/omnibuf-rb/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/omnibuf/omnibuf-rb/actions/workflows/ci.yml?query=branch%3Amain)
[![RubyGems](https://img.shields.io/gem/v/omnibuf?label=RubyGems&color=CC342D)](https://rubygems.org/gems/omnibuf)
[![GitHub Release](https://img.shields.io/github/v/release/omnibuf/omnibuf-rb)](https://github.com/omnibuf/omnibuf-rb/releases/latest)
[![OmniBuf Spec: v1](https://img.shields.io/badge/OmniBuf%20Spec-v1-FF4F18)](https://omnibuf.com/spec/v1)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](./LICENSE)
[![Website](https://img.shields.io/badge/website-omnibuf.com-111111?style=flat&labelColor=111111&color=D4FF33)](https://omnibuf.com/rb)

Pure Ruby 3.3+ implementation of the [OmniBuf v1 wire specification](https://omnibuf.com/spec/v1) with zero required runtime gem dependencies. Documentation and benchmarks live at [omnibuf.com/rb](https://omnibuf.com/rb).

## Install

```ruby
gem "omnibuf"
```

## Quick Usage

```ruby
require "omnibuf"

class Node
  include OmniBuf::Message

  message_name "Node"
  field 1, :id, :uint32
  field 2, :city, :string
  field 3, :active, :bool
end

node = Node.new(id: 300, city: "FRA", active: true)
wire = node.to_omnibuf(deterministic: true, self_describing: true)

decoded = Node.unmarshal(wire)
blind_json = OmniBuf.decode_blind_json(wire)
```

### Lazy Header-Hop Inspection and Splicing

```ruby
view = OmniBuf::Opaque.new(wire)
city = view.get_string(2)

view.splice_field(2, :string, "Berlin")
updated_wire = view.marshal
```

## Components

- **Wire Primitives (`lib/omnibuf/wire.rb`)**: TZCNT prefix-varint codec rejecting reserved markers, ZigZag32/ZigZag64, little-endian fixed/float primitives, strict RFC 3629 UTF-8 validation, O(1) value skipping, and prefix-preserving wire splicing.
- **Encoder and Decoder (`lib/omnibuf/encoder.rb`, `lib/omnibuf/decoder.rb`)**: Single-pass binary writer with 2-byte container length backpatching, `Field #0` inline `SchemaMeta`, deterministic map key sorting, `MAX_NESTING_DEPTH = 32`, canonical `0x00`/`0x01` collection booleans, and `DecodeOptions` safety budgets.
- **Declarative Message DSL (`lib/omnibuf/message.rb`)**: Include `OmniBuf::Message` in plain Ruby classes for typed scalars, nested messages, recursive types (`class_name: :self`), arrays, maps, and `oneof` groups.
- **Opaque Packet Views (`lib/omnibuf/opaque.rb`)**: Zero-decode header-hop field lookups, nested submessage hopping (`opaque_submessage`), and in-place field splicing (`splice_field`, `delete_field`, `marshal`).
- **Blind Inspection (`lib/omnibuf/blind.rb`)**: `OmniBuf.decode_blind` and `OmniBuf.decode_blind_json` with full `Field #0` merging (including trailing metadata blocks) and deterministic UTF-8 byte-order JSON output.
- **`google-protobuf` Interop (`lib/omnibuf/proto_codec.rb`)**: Reflection-cached codec serializing `Google::Protobuf::MessageExts` classes, including Protobuf Editions 2023, 2024, and 2026.
- **Optional Rust Native Extension (`ext/omnibuf_native/`)**: Compiled Ruby C-API `cdylib` backed by `omnibuf` (Rust) with `TypedData` slot storage, an inlined C fast-path encoder with single-copy large blobs, NEON/SSE2 SIMD ASCII and bool validation, zero-copy `Opaque` header hopping and splicing, and seamless automatic fallback to pure Ruby (`OmniBuf.native?`).

## Development

```bash
just install && just build-ext && just ci
```

## License

Apache-2.0. See [LICENSE](./LICENSE).
