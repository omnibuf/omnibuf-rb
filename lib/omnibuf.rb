# frozen_string_literal: true

require_relative "omnibuf/version"
require_relative "omnibuf/wire"
require_relative "omnibuf/errors"
require_relative "omnibuf/schema_meta"
require_relative "omnibuf/encoder"
require_relative "omnibuf/decoder"
require_relative "omnibuf/blind"
require_relative "omnibuf/message"
require_relative "omnibuf/opaque"
require_relative "omnibuf/proto_codec"

module OmniBuf
  NATIVE_AVAILABLE = if ENV["OMNIBUF_PURE_RUBY"] == "1"
                       false
                     else
                       ruby_minor = RUBY_VERSION[/^\d+\.\d+/]
                       loaded = false
                       candidates = [
                         [:relative, "omnibuf/#{ruby_minor}/omnibuf_native"],
                         [:load_path, "omnibuf/#{ruby_minor}/omnibuf_native"],
                         [:relative, "omnibuf/omnibuf_native"],
                         [:load_path, "omnibuf/omnibuf_native"]
                       ]
                       candidates.each do |mode, path|
                         mode == :relative ? require_relative(path) : require(path)
                         loaded = true
                         break
                       rescue LoadError
                         next
                       end
                       Native.install_fast_paths if loaded
                       loaded
                     end

  @native_enabled = NATIVE_AVAILABLE

  module_function

  def native?
    @native_enabled
  end

  def with_pure_ruby
    prev = @native_enabled
    @native_enabled = false
    Native.set_enabled(false) if NATIVE_AVAILABLE
    yield
  ensure
    @native_enabled = prev
    Native.set_enabled(prev) if NATIVE_AVAILABLE
  end

  def marshal(msg, deterministic: true, self_describing: false)
    if msg.is_a?(Message)
      return Message::Codec.marshal(msg, deterministic: deterministic, self_describing: self_describing)
    end
    if defined?(ProtoCodec) && ProtoCodec.protobuf_message?(msg)
      return ProtoCodec.marshal(msg, deterministic: deterministic, self_describing: self_describing)
    end

    raise EncodeError, "omnibuf: unsupported message type #{msg.class}"
  end

  def unmarshal(
    data,
    target,
    merge: false,
    options: nil,
    max_depth: Wire::MAX_NESTING_DEPTH,
    max_elements: Wire::DEFAULT_MAX_ELEMENTS
  )
    if target.is_a?(Class) && target < Message
      return target.unmarshal(data, options: options, max_depth: max_depth, max_elements: max_elements)
    end
    if target.is_a?(Message)
      return target.unmarshal_into(
        data, merge: merge, options: options, max_depth: max_depth, max_elements: max_elements
      )
    end
    if defined?(ProtoCodec) && ProtoCodec.protobuf_target?(target)
      return ProtoCodec.unmarshal(
        data, target, merge: merge, options: options, max_depth: max_depth, max_elements: max_elements
      )
    end

    raise DecodeError, "omnibuf: unsupported unmarshal target #{target.inspect}"
  end

  def decode_blind(
    packet,
    bytes_as_base64: false,
    options: nil,
    max_depth: Wire::MAX_NESTING_DEPTH,
    max_elements: Wire::DEFAULT_MAX_ELEMENTS
  )
    BlindDecoder.decode(
      packet,
      bytes_as_base64: bytes_as_base64,
      options: options,
      max_depth: max_depth,
      max_elements: max_elements
    )
  end

  def decode_blind_json(
    packet,
    allow_nan: false,
    fallback_on_non_finite: false,
    indent: 0,
    options: nil,
    max_depth: Wire::MAX_NESTING_DEPTH,
    max_elements: Wire::DEFAULT_MAX_ELEMENTS
  )
    BlindDecoder.decode_json(
      packet,
      allow_nan: allow_nan,
      fallback_on_non_finite: fallback_on_non_finite,
      indent: indent,
      options: options,
      max_depth: max_depth,
      max_elements: max_elements
    )
  end

  def read_field0_schema_meta(packet, max_depth: Wire::MAX_NESTING_DEPTH, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
    SchemaMeta.read_from_packet(packet, max_depth: max_depth, max_elements: max_elements)
  end
end
