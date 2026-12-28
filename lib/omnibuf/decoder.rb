# frozen_string_literal: true

module OmniBuf
  # Low-level cursor decoder over an OmniBuf binary string slice [pos...end_pos].
  class Decoder
    attr_reader :buf, :end_pos, :depth, :max_depth, :max_elements, :budget, :validate_utf8
    attr_accessor :pos

    def initialize(
      buf,
      pos = 0,
      end_pos = nil,
      depth: 0,
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS,
      validate_utf8: true,
      budget: nil,
      options: nil
    )
      if options
        max_depth = options.max_depth
        max_elements = options.max_elements
        validate_utf8 = options.validate_utf8
      end
      @buf = buf.encoding == Encoding::BINARY ? buf : buf.b
      @pos = pos
      @end_pos = end_pos.nil? ? @buf.bytesize : end_pos
      @depth = depth
      @max_depth = max_depth
      @max_elements = max_elements
      @validate_utf8 = validate_utf8
      raise DecodeError, "omnibuf: nesting depth #{@depth} exceeds maximum #{@max_depth}" if @depth > @max_depth

      @budget = budget || ElementBudget.new(@max_elements)
    end

    def more?
      @pos < @end_pos
    end

    def remaining
      @end_pos - @pos
    end

    def read_tag
      field_num, wire_type, next_pos = Wire.decode_tag(@buf, @pos, @end_pos)
      @pos = next_pos
      [field_num, wire_type]
    end

    def read_varint
      val, next_pos = Wire.decode_varint(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_uint32
      read_varint & Wire::UINT32_MAX
    end

    def read_uint64
      read_varint
    end

    def read_sint32
      Wire.decode_zigzag32(read_varint)
    end

    def read_sint64
      Wire.decode_zigzag64(read_varint)
    end

    def read_fixed32
      val, next_pos = Wire.decode_fixed32(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_sfixed32
      val, next_pos = Wire.decode_sfixed32(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_fixed64
      val, next_pos = Wire.decode_fixed64(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_sfixed64
      val, next_pos = Wire.decode_sfixed64(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_float32
      val, next_pos = Wire.decode_float32(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_float64
      val, next_pos = Wire.decode_float64(@buf, @pos, @end_pos)
      @pos = next_pos
      val
    end

    def read_bool_byte
      raise DecodeError, "omnibuf: truncated collection bool at offset #{@pos}" if @pos >= @end_pos

      b = @buf.getbyte(@pos)
      @pos += 1
      return false if b == 0
      return true if b == 1

      raise DecodeError, "omnibuf: invalid collection bool byte #{b}"
    end

    def read_string
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 0)
      @pos = next_pos
      return "".encode(Encoding::UTF_8) if b_start == b_end

      if @validate_utf8
        Wire.decode_utf8_slice(@buf, b_start, b_end)
      else
        @buf.byteslice(b_start, b_end - b_start).force_encoding(Encoding::UTF_8)
      end
    end

    def read_bytes
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 0)
      @pos = next_pos
      return "".b if b_start == b_end

      @buf.byteslice(b_start, b_end - b_start)
    end

    def read_sub_message_decoder
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 0)
      @pos = next_pos
      Decoder.new(
        @buf, b_start, b_end,
        depth: @depth + 1,
        max_depth: @max_depth,
        max_elements: @max_elements,
        validate_utf8: @validate_utf8,
        budget: @budget
      )
    end

    def read_field0
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 0)
      @pos = next_pos
      SchemaMeta.decode_range(
        @buf, b_start, b_end,
        depth: @depth + 1,
        max_depth: @max_depth,
        max_elements: @max_elements,
        budget: @budget
      )
    end

    # Reads a WireArray header and validates element type, count bounds, and fixed-width alignment.
    # Returns [body_decoder, elem_type, count].
    def read_array_header(expected_elem_type = nil)
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 2)
      @pos = next_pos
      child_depth = @depth + 1
      if child_depth > @max_depth
        raise DecodeError, "omnibuf: array nesting depth #{child_depth} exceeds maximum #{@max_depth}"
      end

      elem_type = @buf.getbyte(b_start)
      unless Wire.valid_collection_type?(elem_type)
        raise DecodeError, "omnibuf: invalid WireArray element type #{elem_type}"
      end
      if !expected_elem_type.nil? && elem_type != expected_elem_type
        raise DecodeError,
              "omnibuf: WireArray element type mismatch: expected #{Wire.wire_type_name(expected_elem_type)}, " \
              "got #{Wire.wire_type_name(elem_type)}"
      end

      count, p = Wire.decode_varint(@buf, b_start + 1, b_end)
      rem = b_end - p
      if count == 0
        raise DecodeError, "omnibuf: WireArray with count=0 has #{rem} trailing bytes" if rem != 0

        body_dec = Decoder.new(
          @buf, p, b_end,
          depth: child_depth, max_depth: @max_depth, max_elements: @max_elements,
          validate_utf8: @validate_utf8, budget: @budget
        )
        return [body_dec, elem_type, 0]
      end

      fixed_width = Wire.collection_fixed_width(elem_type)
      if fixed_width > 0
        if (rem % fixed_width) != 0 || count != (rem / fixed_width)
          raise DecodeError, "omnibuf: WireArray fixed-width count #{count} mismatches #{rem} remaining bytes"
        end
      elsif count > rem
        raise DecodeError, "omnibuf: WireArray count #{count} exceeds remaining #{rem} bytes"
      end

      @budget.consume(count, "WireArray")
      body_dec = Decoder.new(
        @buf, p, b_end,
        depth: child_depth, max_depth: @max_depth, max_elements: @max_elements,
        validate_utf8: @validate_utf8, budget: @budget
      )
      [body_dec, elem_type, count]
    end

    # Reads a WireMap header and validates key/value types and count bounds.
    # Returns [body_decoder, key_type, val_type, count].
    def read_map_header(expected_key_type = nil, expected_val_type = nil)
      b_start, b_end, next_pos = Wire.read_len_range(@buf, @pos, @end_pos, 3)
      @pos = next_pos
      child_depth = @depth + 1
      if child_depth > @max_depth
        raise DecodeError, "omnibuf: map nesting depth #{child_depth} exceeds maximum #{@max_depth}"
      end

      key_type = @buf.getbyte(b_start)
      val_type = @buf.getbyte(b_start + 1)
      raise DecodeError, "omnibuf: invalid WireMap key type #{key_type}" unless Wire.valid_key_type?(key_type)
      raise DecodeError, "omnibuf: invalid WireMap value type #{val_type}" unless Wire.valid_collection_type?(val_type)
      if !expected_key_type.nil? && key_type != expected_key_type
        raise DecodeError,
              "omnibuf: WireMap key type mismatch: expected #{Wire.wire_type_name(expected_key_type)}, " \
              "got #{Wire.wire_type_name(key_type)}"
      end
      if !expected_val_type.nil? && val_type != expected_val_type
        raise DecodeError,
              "omnibuf: WireMap value type mismatch: expected #{Wire.wire_type_name(expected_val_type)}, " \
              "got #{Wire.wire_type_name(val_type)}"
      end

      count, p = Wire.decode_varint(@buf, b_start + 2, b_end)
      rem = b_end - p
      if count == 0
        raise DecodeError, "omnibuf: WireMap with count=0 has #{rem} trailing bytes" if rem != 0

        body_dec = Decoder.new(
          @buf, p, b_end,
          depth: child_depth, max_depth: @max_depth, max_elements: @max_elements,
          validate_utf8: @validate_utf8, budget: @budget
        )
        return [body_dec, key_type, val_type, 0]
      end

      raise DecodeError, "omnibuf: WireMap count #{count} exceeds remaining #{rem} bytes / 2" if count > (rem / 2)

      @budget.consume(count, "WireMap")
      body_dec = Decoder.new(
        @buf, p, b_end,
        depth: child_depth, max_depth: @max_depth, max_elements: @max_elements,
        validate_utf8: @validate_utf8, budget: @budget
      )
      [body_dec, key_type, val_type, count]
    end

    def skip_unknown(wire_type)
      @pos = Wire.validate_value(
        @buf, @pos, @end_pos, wire_type,
        depth: @depth,
        max_depth: @max_depth,
        max_elements: @max_elements,
        validate_utf8: @validate_utf8,
        budget: @budget
      )
    end

    def assert_at_end(context = "container")
      return if @pos == @end_pos

      raise DecodeError, "omnibuf: #{context} has #{@end_pos - @pos} trailing bytes at offset #{@pos}"
    end
  end
end
