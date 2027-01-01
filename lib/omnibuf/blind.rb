# frozen_string_literal: true

require "json"

module OmniBuf
  # Schema-less blind decoder with Field #0 SchemaMeta resolution and deterministic JSON output.
  module BlindDecoder
    BlindBytes = Struct.new(:bytes)
    BlindFloat32 = Struct.new(:value)
    BlindObject = Struct.new(:fields)

    # Tracks container wire types recursively to detect heterogeneous nested collections.
    class ArrayShape
      attr_reader :elem_type, :inner

      def initialize(elem_type, inner = nil)
        @elem_type = elem_type
        @inner = inner
      end

      def unify(other)
        return nil unless other.is_a?(ArrayShape) && @elem_type == other.elem_type
        return self if @inner.nil? && other.inner.nil?
        return other if @inner.nil?
        return self if other.inner.nil?

        unified = @inner.unify(other.inner)
        return nil if unified.nil?

        ArrayShape.new(@elem_type, unified)
      end
    end

    class MapShape
      attr_reader :key_type, :val_type, :inner

      def initialize(key_type, val_type, inner = nil)
        @key_type = key_type
        @val_type = val_type
        @inner = inner
      end

      def unify(other)
        return nil unless other.is_a?(MapShape) && @key_type == other.key_type && @val_type == other.val_type
        return self if @inner.nil? && other.inner.nil?
        return other if @inner.nil?
        return self if other.inner.nil?

        unified = @inner.unify(other.inner)
        return nil if unified.nil?

        MapShape.new(@key_type, @val_type, unified)
      end
    end

    module_function

    def decode(
      packet,
      bytes_as_base64: false,
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS,
      options: nil
    )
      if options
        max_depth = options.max_depth
        max_elements = options.max_elements
      end
      bin = packet.b
      return Native.decode_blind(bin, bytes_as_base64, max_depth, max_elements) if OmniBuf.native?

      budget = ElementBudget.new(max_elements)
      obj = decode_message_internal(bin, [[0, bin.bytesize]], nil, 0, max_depth, max_elements, budget)
      unwrap_to_ruby(obj, bytes_as_base64: bytes_as_base64)
    end

    def decode_json(
      packet,
      allow_nan: false,
      fallback_on_non_finite: false,
      indent: 0,
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS,
      options: nil
    )
      if options
        max_depth = options.max_depth
        max_elements = options.max_elements
      end
      bin = packet.b
      if OmniBuf.native?
        return Native.decode_blind_json(bin, allow_nan, fallback_on_non_finite, indent, max_depth, max_elements)
      end

      budget = ElementBudget.new(max_elements)
      obj = decode_message_internal(bin, [[0, bin.bytesize]], nil, 0, max_depth, max_elements, budget)
      state = { has_non_finite: false }
      step = indent > 0 ? " " * [indent, 10].min : ""
      json = serialize_json(obj, step, "", state)
      if state[:has_non_finite]
        return "{}" if fallback_on_non_finite
        raise EncodeError, "omnibuf: non-finite float (NaN or Infinity) cannot be represented in JSON" unless allow_nan
      end
      json
    end

    def decode_message_internal(buf, slices, inherited_meta, depth, max_depth, max_elements, budget)
      raise DecodeError, "omnibuf: nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth

      meta = inherited_meta
      fields = {}

      # Pass 1: scan all slices, merge all Field #0 blocks (including trailing ones),
      # collect scalar values and container/submessage byte ranges.
      slices.each do |start_pos, end_pos|
        dec = Decoder.new(
          buf, start_pos, end_pos,
          depth: depth, max_depth: max_depth, max_elements: max_elements, budget: budget
        )
        while dec.more?
          field_num, wire_type = dec.read_tag
          if field_num == 0
            block_meta = dec.read_field0
            meta = SchemaMeta.merge(meta, block_meta)
            next
          end

          norm_wt = wire_type == Wire::WIRE_BOOL_TRUE ? Wire::WIRE_BOOL_FALSE : wire_type
          if fields.key?(field_num) && fields[field_num][:wire_type] != norm_wt
            raise DecodeError,
                  "omnibuf: field ##{field_num} wire type changed from " \
                  "#{Wire.wire_type_name(fields[field_num][:wire_type])} to #{Wire.wire_type_name(norm_wt)}"
          end

          case wire_type
          when Wire::WIRE_UINT
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_uint64 }
          when Wire::WIRE_SINT
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_sint64 }
          when Wire::WIRE_BOOL_FALSE
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: false }
          when Wire::WIRE_BOOL_TRUE
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: true }
          when Wire::WIRE_FIXED32
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_fixed32 }
          when Wire::WIRE_FIXED64
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_fixed64 }
          when Wire::WIRE_SFIXED32
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_sfixed32 }
          when Wire::WIRE_SFIXED64
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_sfixed64 }
          when Wire::WIRE_FLOAT32
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: BlindFloat32.new(dec.read_float32) }
          when Wire::WIRE_FLOAT64
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_float64 }
          when Wire::WIRE_STRING
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: dec.read_string }
          when Wire::WIRE_BYTES
            fields[field_num] = { kind: :scalar, wire_type: norm_wt, value: BlindBytes.new(dec.read_bytes) }
          when Wire::WIRE_SUB_MSG
            b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 0)
            dec.pos = next_pos
            if fields.key?(field_num)
              fields[field_num][:value] << [b_start, b_end]
            else
              fields[field_num] = { kind: :submsg, wire_type: norm_wt, value: [[b_start, b_end]] }
            end
          when Wire::WIRE_ARRAY
            b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 2)
            dec.pos = next_pos
            if fields.key?(field_num)
              fields[field_num][:value] << [b_start, b_end]
            else
              fields[field_num] = { kind: :array, wire_type: norm_wt, value: [[b_start, b_end]] }
            end
          when Wire::WIRE_MAP
            b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 3)
            dec.pos = next_pos
            if fields.key?(field_num)
              fields[field_num][:value] << [b_start, b_end]
            else
              fields[field_num] = { kind: :map, wire_type: norm_wt, value: [[b_start, b_end]] }
            end
          when Wire::WIRE_EXTENDED
            e_start, _e_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 1)
            dec.pos = next_pos
            ext_type = dec.buf.getbyte(e_start)
            raise DecodeError, format("omnibuf: unrecognized WireExtended subtype 0x%02x", ext_type)
          else
            raise DecodeError, "omnibuf: invalid wire type #{wire_type}"
          end
        end
      end

      # Pass 2: resolve field names using merged Field #0 metadata and decode nested structures.
      out = {}
      fields.keys.sort.each do |field_num|
        entry = fields[field_num]
        child_meta = meta&.children&.[](field_num)
        val = case entry[:kind]
              when :submsg
                decode_message_internal(buf, entry[:value], child_meta, depth + 1, max_depth, max_elements, budget)
              when :array
                decode_array_occurrences(buf, entry[:value], child_meta, depth + 1, max_depth, max_elements, budget)
              when :map
                decode_map_occurrences(buf, entry[:value], child_meta, depth + 1, max_depth, max_elements, budget)
              else
                entry[:value]
              end

        name = meta&.fields&.[](field_num)
        key = name && !name.empty? ? name : "field_#{field_num}"
        raise DecodeError, "omnibuf: Field #0 name collision on '#{key}' for field ##{field_num}" if out.key?(key)

        out[key] = val
      end

      BlindObject.new(out)
    end

    def decode_array_occurrences(buf, ranges, child_meta, depth, max_depth, max_elements, budget)
      result = []
      expected_shape = nil
      ranges.each do |start_pos, end_pos|
        shape = decode_single_array_body(
          buf, start_pos, end_pos, child_meta, depth, max_depth, max_elements, budget, result
        )
        if expected_shape.nil?
          expected_shape = shape
        else
          unified = expected_shape.unify(shape)
          raise DecodeError, "omnibuf: WireArray element type conflict across occurrences" if unified.nil?

          expected_shape = unified
        end
      end
      result
    end

    def decode_single_array_body(buf, start_pos, end_pos, child_meta, depth, max_depth, max_elements, budget, result)
      raise DecodeError, "omnibuf: array nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth
      raise DecodeError, "omnibuf: truncated WireArray header" if end_pos - start_pos < 2

      elem_type = buf.getbyte(start_pos)
      unless Wire.valid_collection_type?(elem_type)
        raise DecodeError, "omnibuf: invalid WireArray element type #{elem_type}"
      end

      count, p = Wire.decode_varint(buf, start_pos + 1, end_pos)
      rem = end_pos - p
      if count == 0
        raise DecodeError, "omnibuf: WireArray with count=0 has #{rem} trailing bytes" if rem != 0

        return ArrayShape.new(elem_type, nil)
      end

      fixed_width = Wire.collection_fixed_width(elem_type)
      if fixed_width > 0
        if (rem % fixed_width) != 0 || count != (rem / fixed_width)
          raise DecodeError, "omnibuf: WireArray fixed-width count #{count} mismatches #{rem} bytes"
        end
      elsif count > rem
        raise DecodeError, "omnibuf: WireArray count #{count} exceeds remaining #{rem} bytes"
      end

      budget.consume(count, "WireArray")
      dec = Decoder.new(buf, p, end_pos, depth: depth, max_depth: max_depth, max_elements: max_elements, budget: budget)
      inner_shape = nil

      count.times do
        val, item_shape = decode_collection_value_with_shape(dec, elem_type, child_meta)
        unless item_shape.nil?
          if inner_shape.nil?
            inner_shape = item_shape
          else
            unified = inner_shape.unify(item_shape)
            raise DecodeError, "omnibuf: nested WireArray inner element type conflict" if unified.nil?

            inner_shape = unified
          end
        end
        result << val
      end
      dec.assert_at_end("WireArray")
      ArrayShape.new(elem_type, inner_shape)
    end

    def decode_map_occurrences(buf, ranges, child_meta, depth, max_depth, max_elements, budget)
      result = {}
      expected_shape = nil
      ranges.each do |start_pos, end_pos|
        shape = decode_single_map_body(
          buf, start_pos, end_pos, child_meta, depth, max_depth, max_elements, budget, result
        )
        if expected_shape.nil?
          expected_shape = shape
        else
          unified = expected_shape.unify(shape)
          raise DecodeError, "omnibuf: WireMap types conflict across occurrences" if unified.nil?

          expected_shape = unified
        end
      end
      BlindObject.new(result)
    end

    def decode_single_map_body(buf, start_pos, end_pos, child_meta, depth, max_depth, max_elements, budget, result)
      raise DecodeError, "omnibuf: map nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth
      raise DecodeError, "omnibuf: truncated WireMap header" if end_pos - start_pos < 3

      key_type = buf.getbyte(start_pos)
      val_type = buf.getbyte(start_pos + 1)
      raise DecodeError, "omnibuf: invalid WireMap key type #{key_type}" unless Wire.valid_key_type?(key_type)
      raise DecodeError, "omnibuf: invalid WireMap value type #{val_type}" unless Wire.valid_collection_type?(val_type)

      count, p = Wire.decode_varint(buf, start_pos + 2, end_pos)
      rem = end_pos - p
      if count == 0
        raise DecodeError, "omnibuf: WireMap with count=0 has #{rem} trailing bytes" if rem != 0

        return MapShape.new(key_type, val_type, nil)
      end

      raise DecodeError, "omnibuf: WireMap count #{count} exceeds remaining #{rem} bytes / 2" if count > (rem / 2)

      budget.consume(count, "WireMap")
      dec = Decoder.new(buf, p, end_pos, depth: depth, max_depth: max_depth, max_elements: max_elements, budget: budget)
      inner_shape = nil

      count.times do
        key = decode_map_key_string(dec, key_type)
        val, item_shape = decode_collection_value_with_shape(dec, val_type, child_meta)
        unless item_shape.nil?
          if inner_shape.nil?
            inner_shape = item_shape
          else
            unified = inner_shape.unify(item_shape)
            raise DecodeError, "omnibuf: nested WireMap inner value type conflict" if unified.nil?

            inner_shape = unified
          end
        end
        result[key] = val
      end
      dec.assert_at_end("WireMap")
      MapShape.new(key_type, val_type, inner_shape)
    end

    def decode_map_key_string(dec, key_type)
      case key_type
      when Wire::WIRE_UINT
        dec.read_uint64.to_s
      when Wire::WIRE_SINT
        dec.read_sint64.to_s
      when Wire::WIRE_BOOL_FALSE
        dec.read_bool_byte ? "true" : "false"
      when Wire::WIRE_FIXED32
        dec.read_fixed32.to_s
      when Wire::WIRE_FIXED64
        dec.read_fixed64.to_s
      when Wire::WIRE_SFIXED32
        dec.read_sfixed32.to_s
      when Wire::WIRE_SFIXED64
        dec.read_sfixed64.to_s
      when Wire::WIRE_STRING
        dec.read_string
      else
        raise DecodeError, "omnibuf: invalid WireMap key type #{key_type}"
      end
    end

    def decode_collection_value_with_shape(dec, val_type, child_meta)
      case val_type
      when Wire::WIRE_UINT
        [dec.read_uint64, nil]
      when Wire::WIRE_SINT
        [dec.read_sint64, nil]
      when Wire::WIRE_BOOL_FALSE
        [dec.read_bool_byte, nil]
      when Wire::WIRE_FIXED32
        [dec.read_fixed32, nil]
      when Wire::WIRE_FIXED64
        [dec.read_fixed64, nil]
      when Wire::WIRE_SFIXED32
        [dec.read_sfixed32, nil]
      when Wire::WIRE_SFIXED64
        [dec.read_sfixed64, nil]
      when Wire::WIRE_FLOAT32
        [BlindFloat32.new(dec.read_float32), nil]
      when Wire::WIRE_FLOAT64
        [dec.read_float64, nil]
      when Wire::WIRE_STRING
        [dec.read_string, nil]
      when Wire::WIRE_BYTES
        [BlindBytes.new(dec.read_bytes), nil]
      when Wire::WIRE_SUB_MSG
        b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 0)
        dec.pos = next_pos
        msg = decode_message_internal(
          dec.buf, [[b_start, b_end]], child_meta, dec.depth + 1, dec.max_depth, dec.max_elements, dec.budget
        )
        [msg, nil]
      when Wire::WIRE_ARRAY
        b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 2)
        dec.pos = next_pos
        arr = []
        shape = decode_single_array_body(
          dec.buf, b_start, b_end, child_meta, dec.depth + 1, dec.max_depth, dec.max_elements, dec.budget, arr
        )
        [arr, shape]
      when Wire::WIRE_MAP
        b_start, b_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 3)
        dec.pos = next_pos
        map = {}
        shape = decode_single_map_body(
          dec.buf, b_start, b_end, child_meta, dec.depth + 1, dec.max_depth, dec.max_elements, dec.budget, map
        )
        [BlindObject.new(map), shape]
      when Wire::WIRE_EXTENDED
        e_start, _e_end, next_pos = Wire.read_len_range(dec.buf, dec.pos, dec.end_pos, 1)
        dec.pos = next_pos
        ext_type = dec.buf.getbyte(e_start)
        raise DecodeError, format("omnibuf: unrecognized WireExtended subtype 0x%02x", ext_type)
      else
        raise DecodeError, "omnibuf: invalid collection wire type #{val_type}"
      end
    end

    def unwrap_to_ruby(val, bytes_as_base64: false)
      case val
      when BlindObject
        val.fields.transform_values { |v| unwrap_to_ruby(v, bytes_as_base64: bytes_as_base64) }
      when BlindBytes
        bytes_as_base64 ? [val.bytes].pack("m0") : val.bytes
      when BlindFloat32
        val.value
      when Array
        val.map { |item| unwrap_to_ruby(item, bytes_as_base64: bytes_as_base64) }
      else
        val
      end
    end

    def format_json_float(val, is_float32:, state:)
      unless val.finite?
        state[:has_non_finite] = true
        return "null"
      end

      if val == 0.0
        return [val].pack("E") == Wire::NEG_ZERO_FLOAT64_BYTES ? "-0" : "0"
      end

      raw = is_float32 ? Wire.format_float32_shortest(val) : val.to_s
      canonicalize_decimal_float(raw)
    end

    def canonicalize_decimal_float(raw)
      neg = raw.start_with?("-")
      body = neg ? raw.byteslice(1, raw.bytesize - 1) : raw
      mant, exp_str = body.split(/[eE]/, 2)
      raw_exp = exp_str ? exp_str.to_i : 0

      dot_idx = mant.index(".")
      dot_pos = dot_idx || mant.length
      digits = dot_idx ? mant.delete(".") : mant

      lead = 0
      lead += 1 while lead < digits.length && digits.getbyte(lead) == 48
      return neg ? "-0" : "0" if lead == digits.length

      sci_exp = raw_exp + dot_pos - lead - 1
      end_idx = digits.length
      end_idx -= 1 while end_idx > lead + 1 && digits.getbyte(end_idx - 1) == 48
      sig = digits.byteslice(lead, end_idx - lead)
      prefix = neg ? "-" : ""

      if sci_exp.between?(-6, 20)
        point_pos = sci_exp + 1
        if point_pos <= 0
          "#{prefix}0.#{"0" * (-point_pos)}#{sig}"
        elsif point_pos >= sig.length
          "#{prefix}#{sig}#{"0" * (point_pos - sig.length)}"
        else
          "#{prefix}#{sig.byteslice(0, point_pos)}.#{sig.byteslice(point_pos, sig.length - point_pos)}"
        end
      else
        mant_out = sig.length > 1 ? "#{sig.byteslice(0, 1)}.#{sig.byteslice(1, sig.length - 1)}" : sig
        exp_sign = sci_exp >= 0 ? "e+" : "e"
        "#{prefix}#{mant_out}#{exp_sign}#{sci_exp}"
      end
    end

    def serialize_json(val, step, current_indent, state)
      case val
      when Integer
        val.to_s
      when BlindFloat32
        format_json_float(val.value, is_float32: true, state: state)
      when Float
        format_json_float(val, is_float32: false, state: state)
      when true
        "true"
      when false
        "false"
      when nil
        "null"
      when String
        JSON.generate(val)
      when BlindBytes
        "\"#{[val.bytes].pack("m0")}\""
      when BlindObject
        map = val.fields
        return "{}" if map.empty?

        # Sort keys by raw UTF-8 byte order (never UTF-16 code units).
        keys = map.keys.sort_by(&:b)
        next_indent = step.empty? ? "" : "#{current_indent}#{step}"
        parts = keys.map do |k|
          k_json = JSON.generate(k)
          v_json = serialize_json(map[k], step, next_indent, state)
          step.empty? ? "#{k_json}:#{v_json}" : "#{next_indent}#{k_json}: #{v_json}"
        end
        step.empty? ? "{#{parts.join(",")}}" : "{\n#{parts.join(",\n")}\n#{current_indent}}"
      when Array
        return "[]" if val.empty?

        next_indent = step.empty? ? "" : "#{current_indent}#{step}"
        parts = val.map do |item|
          v_json = serialize_json(item, step, next_indent, state)
          step.empty? ? v_json : "#{next_indent}#{v_json}"
        end
        step.empty? ? "[#{parts.join(",")}]" : "[\n#{parts.join(",\n")}\n#{current_indent}]"
      else
        JSON.generate(val.to_s)
      end
    end
  end
end
