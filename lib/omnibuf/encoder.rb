# frozen_string_literal: true

module OmniBuf
  # Single-pass forward OmniBuf v1 DRAFT-1 wire encoder with 2-byte container length backpatching.
  class Encoder
    attr_reader :buf

    def initialize(capacity: 256)
      @buf = String.new(capacity: capacity, encoding: Encoding::BINARY)
      @containers = []
    end

    def finish
      raise EncodeError, "omnibuf: unclosed container(s) in encoder" unless @containers.empty?

      @buf
    end

    def reset
      @buf.clear
      @containers.clear
    end

    def write_byte(b)
      @buf << (b & 0xFF)
    end

    def write_raw(bytes)
      @buf << bytes.b
    end

    def write_varint(u)
      Wire.append_varint(@buf, u)
    end

    def write_tag(field_num, wire_type)
      if !field_num.is_a?(Integer) || field_num < 0 || field_num > Wire::MAX_FIELD_NUMBER
        raise EncodeError, "omnibuf: field number #{field_num} out of range [0..#{Wire::MAX_FIELD_NUMBER}]"
      end
      if !wire_type.is_a?(Integer) || wire_type < 0 || wire_type > Wire::WIRE_EXTENDED
        raise EncodeError, "omnibuf: invalid wire type #{wire_type}"
      end
      if field_num == 0 && wire_type != Wire::WIRE_SUB_MSG
        raise EncodeError, "omnibuf: field #0 must use WireSubMsg (12), got #{wire_type}"
      end

      tag = (field_num << 4) | wire_type
      if tag <= Wire::MAX_1B_VARINT
        @buf << ((tag << 1) | 1)
      elsif tag <= Wire::MAX_2B_VARINT
        v = (tag << 2) | 2
        @buf << (v & 0xFF) << ((v >> 8) & 0xFF)
      elsif tag <= Wire::MAX_4B_VARINT
        @buf << [(tag << 3) | 4].pack("V")
      else
        @buf << [0, tag].pack("CQ<")
      end
    end

    def begin_container
      if @containers.length >= Wire::MAX_NESTING_DEPTH
        raise EncodeError, "omnibuf: container nesting depth exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
      end

      @containers << @buf.bytesize
      @buf << "\x00\x00".b
    end

    def end_container
      len_pos = @containers.pop
      raise EncodeError, "omnibuf: end_container called without matching begin_container" if len_pos.nil?

      byte_len = @buf.bytesize - (len_pos + 2)
      if byte_len <= Wire::MAX_2B_VARINT
        v = (byte_len << 2) | 2
        @buf.setbyte(len_pos, v & 0xFF)
        @buf.setbyte(len_pos + 1, (v >> 8) & 0xFF)
      else
        @buf[len_pos, 2] = Wire.encode_varint(byte_len)
      end
    end

    def write_uint_field(field_num, val)
      write_tag(field_num, Wire::WIRE_UINT)
      Wire.append_varint(@buf, val)
    end

    def write_uint32_field(field_num, val)
      write_tag(field_num, Wire::WIRE_UINT)
      Wire.append_varint(@buf, val & Wire::UINT32_MAX)
    end

    def write_sint_field(field_num, val)
      write_tag(field_num, Wire::WIRE_SINT)
      Wire.append_varint(@buf, Wire.encode_zigzag64(val))
    end

    def write_sint32_field(field_num, val)
      write_tag(field_num, Wire::WIRE_SINT)
      Wire.append_varint(@buf, Wire.encode_zigzag32(Wire.to_int32(val)))
    end

    def write_bool_field(field_num, val)
      write_tag(field_num, val ? Wire::WIRE_BOOL_TRUE : Wire::WIRE_BOOL_FALSE)
    end

    def write_fixed32_field(field_num, val)
      write_tag(field_num, Wire::WIRE_FIXED32)
      @buf << [val & Wire::UINT32_MAX].pack("V")
    end

    def write_fixed64_field(field_num, val)
      write_tag(field_num, Wire::WIRE_FIXED64)
      @buf << [val & Wire::UINT64_MAX].pack("Q<")
    end

    def write_sfixed32_field(field_num, val)
      write_tag(field_num, Wire::WIRE_SFIXED32)
      @buf << [Wire.to_int32(val)].pack("l<")
    end

    def write_sfixed64_field(field_num, val)
      write_tag(field_num, Wire::WIRE_SFIXED64)
      @buf << [Wire.to_int64(val)].pack("q<")
    end

    def write_float32_field(field_num, val)
      write_tag(field_num, Wire::WIRE_FLOAT32)
      @buf << [val.to_f].pack("e")
    end

    def write_float64_field(field_num, val)
      write_tag(field_num, Wire::WIRE_FLOAT64)
      @buf << [val.to_f].pack("E")
    end

    def write_string_field(field_num, val)
      raise EncodeError, "omnibuf: invalid UTF-8 string in field ##{field_num}" unless Wire.valid_utf8?(val)

      bin = val.b
      write_tag(field_num, Wire::WIRE_STRING)
      Wire.append_varint(@buf, bin.bytesize)
      @buf << bin
    end

    def write_bytes_field(field_num, val)
      bin = val.b
      write_tag(field_num, Wire::WIRE_BYTES)
      Wire.append_varint(@buf, bin.bytesize)
      @buf << bin
    end

    def write_raw_string_payload(val)
      raise EncodeError, "omnibuf: invalid UTF-8 string payload" unless Wire.valid_utf8?(val)

      bin = val.b
      Wire.append_varint(@buf, bin.bytesize)
      @buf << bin
    end

    def write_raw_bytes_payload(val)
      bin = val.b
      Wire.append_varint(@buf, bin.bytesize)
      @buf << bin
    end

    def write_fixed32_raw(val)
      @buf << [val & Wire::UINT32_MAX].pack("V")
    end

    def write_sfixed32_raw(val)
      @buf << [Wire.to_int32(val)].pack("l<")
    end

    def write_fixed64_raw(val)
      @buf << [val & Wire::UINT64_MAX].pack("Q<")
    end

    def write_sfixed64_raw(val)
      @buf << [Wire.to_int64(val)].pack("q<")
    end

    def write_float32_raw(val)
      @buf << [val.to_f].pack("e")
    end

    def write_float64_raw(val)
      @buf << [val.to_f].pack("E")
    end

    def write_sint_raw(val)
      Wire.append_varint(@buf, Wire.encode_zigzag64(val))
    end

    def write_sint32_raw(val)
      Wire.append_varint(@buf, Wire.encode_zigzag32(Wire.to_int32(val)))
    end

    def self.sort_map_entries(entries, key_wire_type)
      case key_wire_type
      when Wire::WIRE_STRING
        entries.sort_by { |k, _v| k.to_s.b }
      when Wire::WIRE_UINT, Wire::WIRE_FIXED32, Wire::WIRE_FIXED64
        entries.sort_by { |k, _v| k.to_i & Wire::UINT64_MAX }
      when Wire::WIRE_SINT, Wire::WIRE_SFIXED32, Wire::WIRE_SFIXED64
        entries.sort_by { |k, _v| k.to_i }
      when Wire::WIRE_BOOL_FALSE
        entries.sort_by { |k, _v| k ? 1 : 0 }
      else
        entries.to_a
      end
    end
  end
end
