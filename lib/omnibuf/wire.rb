# frozen_string_literal: true

module OmniBuf
  module Wire
    WIRE_UINT = 0
    WIRE_SINT = 1
    WIRE_BOOL_FALSE = 2
    WIRE_BOOL_TRUE = 3
    WIRE_FIXED32 = 4
    WIRE_FIXED64 = 5
    WIRE_SFIXED32 = 6
    WIRE_SFIXED64 = 7
    WIRE_FLOAT32 = 8
    WIRE_FLOAT64 = 9
    WIRE_STRING = 10
    WIRE_BYTES = 11
    WIRE_SUB_MSG = 12
    WIRE_ARRAY = 13
    WIRE_MAP = 14
    WIRE_EXTENDED = 15

    # Cross-language CamelCase aliases
    WireUint = WIRE_UINT
    WireSint = WIRE_SINT
    WireBoolFalse = WIRE_BOOL_FALSE
    WireBoolTrue = WIRE_BOOL_TRUE
    WireFixed32 = WIRE_FIXED32
    WireFixed64 = WIRE_FIXED64
    WireSfixed32 = WIRE_SFIXED32
    WireSfixed64 = WIRE_SFIXED64
    WireFloat32 = WIRE_FLOAT32
    WireFloat64 = WIRE_FLOAT64
    WireString = WIRE_STRING
    WireBytes = WIRE_BYTES
    WireSubMsg = WIRE_SUB_MSG
    WireArray = WIRE_ARRAY
    WireMap = WIRE_MAP
    WireExtended = WIRE_EXTENDED

    MAX_NESTING_DEPTH = 32
    MAX_FIELD_NUMBER = 536_870_911
    FIELD0_TAG = 0x19
    DEFAULT_MAX_ELEMENTS = 1_048_576

    MAX_1B_VARINT = 127
    MAX_2B_VARINT = 16_383
    MAX_4B_VARINT = 536_870_911
    UINT32_MAX = 0xFFFF_FFFF
    UINT64_MAX = 0xFFFF_FFFF_FFFF_FFFF
    INT32_MIN = -0x8000_0000
    INT32_MAX = 0x7FFF_FFFF
    INT64_MIN = -0x8000_0000_0000_0000
    INT64_MAX = 0x7FFF_FFFF_FFFF_FFFF

    WIRE_TYPE_NAMES = {
      WIRE_UINT => "WireUint",
      WIRE_SINT => "WireSint",
      WIRE_BOOL_FALSE => "WireBoolFalse",
      WIRE_BOOL_TRUE => "WireBoolTrue",
      WIRE_FIXED32 => "WireFixed32",
      WIRE_FIXED64 => "WireFixed64",
      WIRE_SFIXED32 => "WireSfixed32",
      WIRE_SFIXED64 => "WireSfixed64",
      WIRE_FLOAT32 => "WireFloat32",
      WIRE_FLOAT64 => "WireFloat64",
      WIRE_STRING => "WireString",
      WIRE_BYTES => "WireBytes",
      WIRE_SUB_MSG => "WireSubMsg",
      WIRE_ARRAY => "WireArray",
      WIRE_MAP => "WireMap",
      WIRE_EXTENDED => "WireExtended"
    }.freeze

    VALID_MAP_KEY_TYPES = [
      WIRE_UINT,
      WIRE_SINT,
      WIRE_BOOL_FALSE,
      WIRE_FIXED32,
      WIRE_FIXED64,
      WIRE_SFIXED32,
      WIRE_SFIXED64,
      WIRE_STRING
    ].freeze

    VALID_MAP_KEY_MASK = VALID_MAP_KEY_TYPES.reduce(0) { |mask, wt| mask | (1 << wt) }

    # TZCNT prefix-varint byte width lookup table (0 indicates reserved marker).
    TZCNT_WIDTH_TABLE = Array.new(256) do |b|
      if (b & 1) != 0
        1
      elsif (b & 2) != 0
        2
      elsif (b & 4) != 0
        4
      elsif b == 0
        9
      else
        0
      end
    end.freeze

    COLLECTION_FIXED_WIDTHS = [
      0, # WIRE_UINT
      0, # WIRE_SINT
      1, # WIRE_BOOL_FALSE
      0, # WIRE_BOOL_TRUE (invalid in collections)
      4, # WIRE_FIXED32
      8, # WIRE_FIXED64
      4, # WIRE_SFIXED32
      8, # WIRE_SFIXED64
      4, # WIRE_FLOAT32
      8, # WIRE_FLOAT64
      0, # WIRE_STRING
      0, # WIRE_BYTES
      0, # WIRE_SUB_MSG
      0, # WIRE_ARRAY
      0, # WIRE_MAP
      0  # WIRE_EXTENDED
    ].freeze

    ZERO_FLOAT32_BYTES = "\x00\x00\x00\x00".b.freeze
    ZERO_FLOAT64_BYTES = "\x00\x00\x00\x00\x00\x00\x00\x00".b.freeze
    NEG_ZERO_FLOAT64_BYTES = "\x00\x00\x00\x00\x00\x00\x00\x80".b.freeze
    FLT32_MAX = 3.4028234663852886e+38
    FLT32_OVERFLOW_THRESHOLD = 3.4028235677973366e+38
    FLT32_MAX_POS_BYTES = "\xFF\xFF\x7F\x7F".b.freeze
    FLT32_MAX_NEG_BYTES = "\xFF\xFF\x7F\xFF".b.freeze

    module_function

    def wire_type_name(wt)
      WIRE_TYPE_NAMES.fetch(wt, "WireUnknown(#{wt})")
    end

    def valid_collection_type?(wt)
      wt.between?(0, WIRE_EXTENDED) && wt != WIRE_BOOL_TRUE
    end

    def valid_key_type?(wt)
      wt.between?(0, WIRE_EXTENDED) && ((VALID_MAP_KEY_MASK >> wt) & 1) == 1
    end

    def collection_fixed_width(wt)
      COLLECTION_FIXED_WIDTHS[wt] || 0
    end

    def to_uint32(v)
      v & UINT32_MAX
    end

    def to_int32(v)
      u = v & UINT32_MAX
      u >= 0x8000_0000 ? u - 0x1_0000_0000 : u
    end

    def to_uint64(v)
      v & UINT64_MAX
    end

    def to_int64(v)
      u = v & UINT64_MAX
      u >= 0x8000_0000_0000_0000 ? u - 0x1_0000_0000_0000_0000 : u
    end

    def encode_zigzag32(n)
      raise EncodeError, "omnibuf: sint32 expected Integer, got #{n.class}" unless n.is_a?(Integer)
      raise EncodeError, "omnibuf: sint32 value #{n} out of int32 range" if n < INT32_MIN || n > INT32_MAX

      ((n << 1) ^ (n >> 31)) & UINT32_MAX
    end

    def decode_zigzag32(u)
      to_int32((u >> 1) ^ -(u & 1))
    end

    def encode_zigzag64(n)
      raise EncodeError, "omnibuf: sint64 expected Integer, got #{n.class}" unless n.is_a?(Integer)
      raise EncodeError, "omnibuf: sint64 value #{n} out of int64 range" if n < INT64_MIN || n > INT64_MAX

      ((n << 1) ^ (n >> 63)) & UINT64_MAX
    end

    def decode_zigzag64(u)
      to_int64((u >> 1) ^ -(u & 1))
    end

    def varint_size(u)
      raise EncodeError, "omnibuf: varint expected Integer, got #{u.class}" unless u.is_a?(Integer)
      raise EncodeError, "omnibuf: varint value #{u} out of uint64 range" if u < 0 || u > UINT64_MAX

      if u <= MAX_1B_VARINT
        1
      elsif u <= MAX_2B_VARINT
        2
      elsif u <= MAX_4B_VARINT
        4
      else
        9
      end
    end

    def encode_varint(u)
      raise EncodeError, "omnibuf: varint expected Integer, got #{u.class}" unless u.is_a?(Integer)
      raise EncodeError, "omnibuf: varint value #{u} out of uint64 range" if u < 0 || u > UINT64_MAX

      if u <= MAX_1B_VARINT
        ((u << 1) | 1).chr(Encoding::BINARY)
      elsif u <= MAX_2B_VARINT
        [(u << 2) | 2].pack("v")
      elsif u <= MAX_4B_VARINT
        [(u << 3) | 4].pack("V")
      else
        [0, u].pack("CQ<")
      end
    end

    def append_varint(buf, u)
      raise EncodeError, "omnibuf: varint expected Integer, got #{u.class}" unless u.is_a?(Integer)
      raise EncodeError, "omnibuf: varint value #{u} out of uint64 range" if u < 0 || u > UINT64_MAX

      if u <= MAX_1B_VARINT
        buf << ((u << 1) | 1)
      elsif u <= MAX_2B_VARINT
        v = (u << 2) | 2
        buf << (v & 0xFF) << ((v >> 8) & 0xFF)
      elsif u <= MAX_4B_VARINT
        buf << [(u << 3) | 4].pack("V")
      else
        buf << [0, u].pack("CQ<")
      end
    end

    # Decodes a Prefix-Varint from buf at pos (bounded by end_pos).
    # Returns [value, next_pos] or raises DecodeError on EOF, truncation, or reserved marker.
    def decode_varint(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: unexpected EOF reading prefix-varint at offset #{pos}" if pos >= end_pos

      b0 = buf.getbyte(pos)
      if (b0 & 1) != 0
        [b0 >> 1, pos + 1]
      elsif (b0 & 2) != 0
        raise DecodeError, "omnibuf: truncated 2-byte prefix-varint at offset #{pos}" if end_pos - pos < 2

        val = (b0 | (buf.getbyte(pos + 1) << 8)) >> 2
        [val, pos + 2]
      elsif (b0 & 4) != 0
        raise DecodeError, "omnibuf: truncated 4-byte prefix-varint at offset #{pos}" if end_pos - pos < 4

        val = (b0 |
               (buf.getbyte(pos + 1) << 8) |
               (buf.getbyte(pos + 2) << 16) |
               (buf.getbyte(pos + 3) << 24)) >> 3
        [val, pos + 4]
      elsif b0 == 0
        raise DecodeError, "omnibuf: truncated 9-byte prefix-varint at offset #{pos}" if end_pos - pos < 9

        val = buf.unpack1("Q<", offset: pos + 1)
        [val, pos + 9]
      else
        raise DecodeError,
              format("omnibuf: reserved prefix-varint marker 0x%<byte>02x at offset %<offset>d", byte: b0, offset: pos)
      end
    end

    def encode_tag(field_num, wire_type)
      if !field_num.is_a?(Integer) || field_num < 0 || field_num > MAX_FIELD_NUMBER
        raise EncodeError, "omnibuf: field number #{field_num} out of range [0..#{MAX_FIELD_NUMBER}]"
      end
      if !wire_type.is_a?(Integer) || wire_type < 0 || wire_type > WIRE_EXTENDED
        raise EncodeError, "omnibuf: invalid wire type #{wire_type}"
      end
      if field_num == 0 && wire_type != WIRE_SUB_MSG
        raise EncodeError, "omnibuf: field #0 must use WireSubMsg (12), got #{wire_type}"
      end

      encode_varint((field_num << 4) | wire_type)
    end

    def decode_tag(buf, pos = 0, end_pos = buf.bytesize)
      tag, next_pos = decode_varint(buf, pos, end_pos)
      field_num = tag >> 4
      if field_num > MAX_FIELD_NUMBER
        raise DecodeError, "omnibuf: field number #{field_num} exceeds max #{MAX_FIELD_NUMBER} at offset #{pos}"
      end

      wire_type = tag & 0x0F
      if field_num == 0 && wire_type != WIRE_SUB_MSG
        raise DecodeError, "omnibuf: field #0 must use WireSubMsg (12), got #{wire_type} at offset #{pos}"
      end

      [field_num, wire_type, next_pos]
    end

    def encode_fixed32(v)
      [v & UINT32_MAX].pack("V")
    end

    def decode_fixed32(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated fixed32 at offset #{pos}" if end_pos - pos < 4

      [buf.unpack1("V", offset: pos), pos + 4]
    end

    def encode_sfixed32(v)
      [to_int32(v)].pack("l<")
    end

    def decode_sfixed32(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated sfixed32 at offset #{pos}" if end_pos - pos < 4

      [buf.unpack1("l<", offset: pos), pos + 4]
    end

    def encode_fixed64(v)
      [v & UINT64_MAX].pack("Q<")
    end

    def decode_fixed64(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated fixed64 at offset #{pos}" if end_pos - pos < 8

      [buf.unpack1("Q<", offset: pos), pos + 8]
    end

    def encode_sfixed64(v)
      [to_int64(v)].pack("q<")
    end

    def decode_sfixed64(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated sfixed64 at offset #{pos}" if end_pos - pos < 8

      [buf.unpack1("q<", offset: pos), pos + 8]
    end

    def encode_float32(v)
      [v.to_f].pack("e")
    end

    def decode_float32(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated float32 at offset #{pos}" if end_pos - pos < 4

      [buf.unpack1("e", offset: pos), pos + 4]
    end

    def encode_float64(v)
      [v.to_f].pack("E")
    end

    def decode_float64(buf, pos = 0, end_pos = buf.bytesize)
      raise DecodeError, "omnibuf: truncated float64 at offset #{pos}" if end_pos - pos < 8

      [buf.unpack1("E", offset: pos), pos + 8]
    end

    # Strict RFC 3629 UTF-8 validation (rejects overlong sequences, UTF-16 surrogates, and > U+10FFFF).
    def valid_utf8?(str)
      return true if str.bytesize == 0

      if str.encoding == Encoding::UTF_8
        str.valid_encoding?
      else
        str.dup.force_encoding(Encoding::UTF_8).valid_encoding?
      end
    end

    def decode_utf8_slice(buf, start_pos, end_pos)
      return "".encode(Encoding::UTF_8) if start_pos == end_pos

      s = buf.byteslice(start_pos, end_pos - start_pos)
      s.force_encoding(Encoding::UTF_8)
      raise DecodeError, "omnibuf: invalid UTF-8 string at offset #{start_pos}" unless s.valid_encoding?

      s
    end

    # Converts float64 to IEEE-754 binary32 bytes using round-to-nearest-even (including the FLT_MAX overflow band).
    def float64_to_float32_bytes(d)
      abs_d = d.abs
      if abs_d > FLT32_MAX && abs_d < FLT32_OVERFLOW_THRESHOLD
        return d < 0 ? FLT32_MAX_NEG_BYTES : FLT32_MAX_POS_BYTES
      end

      [d].pack("e")
    end

    # Finds shortest decimal representation that round-trips to the exact IEEE-754 float32 bit pattern.
    def format_float32_shortest(f)
      return f.to_s unless f.finite?

      if f == 0.0
        return [f].pack("E") == NEG_ZERO_FLOAT64_BYTES ? "-0" : "0"
      end

      target = float64_to_float32_bytes(f)
      (1..9).each do |prec|
        cand = format("%.#{prec}g", f)
        return cand if float64_to_float32_bytes(cand.to_f) == target
      end
      f.to_s
    end

    def read_len_range(buf, pos, end_pos, min_len = 0)
      byte_len, body_start = decode_varint(buf, pos, end_pos)
      if byte_len < min_len
        raise DecodeError, "omnibuf: length #{byte_len} is below minimum #{min_len} at offset #{pos}"
      end
      if byte_len > end_pos - body_start
        raise DecodeError,
              "omnibuf: length #{byte_len} exceeds remaining #{end_pos - body_start} bytes at offset #{pos}"
      end

      body_end = body_start + byte_len
      [body_start, body_end, body_end]
    end

    # O(1) skips a single field value without iterating collection elements.
    def fast_skip_value(buf, pos, end_pos, wire_type)
      case wire_type
      when WIRE_BOOL_FALSE, WIRE_BOOL_TRUE
        pos
      when WIRE_UINT, WIRE_SINT
        _v, next_pos = decode_varint(buf, pos, end_pos)
        next_pos
      when WIRE_FIXED32, WIRE_SFIXED32, WIRE_FLOAT32
        raise DecodeError, "omnibuf: truncated 4-byte value at offset #{pos}" if end_pos - pos < 4

        pos + 4
      when WIRE_FIXED64, WIRE_SFIXED64, WIRE_FLOAT64
        raise DecodeError, "omnibuf: truncated 8-byte value at offset #{pos}" if end_pos - pos < 8

        pos + 8
      when WIRE_STRING, WIRE_BYTES, WIRE_SUB_MSG
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 0)
        next_pos
      when WIRE_ARRAY
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 2)
        next_pos
      when WIRE_MAP
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 3)
        next_pos
      when WIRE_EXTENDED
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 1)
        next_pos
      else
        raise DecodeError, "omnibuf: invalid wire type #{wire_type} at offset #{pos}"
      end
    end

    # O(1) skips a single field value while validating top-level WireArray and WireMap headers.
    def skip_value(buf, pos, end_pos, wire_type)
      if wire_type == WIRE_ARRAY
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 2)
        elem_type = buf.getbyte(b_start)
        unless valid_collection_type?(elem_type)
          raise DecodeError, "omnibuf: invalid WireArray element type #{elem_type} at offset #{b_start}"
        end

        count, p = decode_varint(buf, b_start + 1, b_end)
        rem = b_end - p
        fixed_width = collection_fixed_width(elem_type)
        if fixed_width > 0
          if (rem % fixed_width) != 0 || count != (rem / fixed_width)
            raise DecodeError, "omnibuf: WireArray fixed-width count #{count} does not match remaining #{rem} bytes"
          end
        elsif (count == 0 && rem != 0) || count > rem
          raise DecodeError, "omnibuf: WireArray count #{count} is incompatible with remaining #{rem} bytes"
        end
        return next_pos
      end

      if wire_type == WIRE_MAP
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 3)
        key_type = buf.getbyte(b_start)
        val_type = buf.getbyte(b_start + 1)
        unless valid_key_type?(key_type)
          raise DecodeError, "omnibuf: invalid WireMap key type #{key_type} at offset #{b_start}"
        end
        unless valid_collection_type?(val_type)
          raise DecodeError, "omnibuf: invalid WireMap value type #{val_type} at offset #{b_start + 1}"
        end

        count, p = decode_varint(buf, b_start + 2, b_end)
        rem = b_end - p
        if (count == 0 && rem != 0) || count > (rem / 2)
          raise DecodeError, "omnibuf: WireMap count #{count} is incompatible with remaining #{rem} bytes"
        end

        return next_pos
      end

      fast_skip_value(buf, pos, end_pos, wire_type)
    end

    def validate_value(
      buf,
      pos,
      end_pos,
      wire_type,
      depth: 0,
      max_depth: MAX_NESTING_DEPTH,
      max_elements: DEFAULT_MAX_ELEMENTS,
      validate_utf8: true,
      budget: nil
    )
      budget ||= ElementBudget.new(max_elements)
      case wire_type
      when WIRE_BOOL_FALSE, WIRE_BOOL_TRUE
        pos
      when WIRE_UINT, WIRE_SINT
        _v, next_pos = decode_varint(buf, pos, end_pos)
        next_pos
      when WIRE_FIXED32, WIRE_SFIXED32, WIRE_FLOAT32
        raise DecodeError, "omnibuf: truncated 4-byte value at offset #{pos}" if end_pos - pos < 4

        pos + 4
      when WIRE_FIXED64, WIRE_SFIXED64, WIRE_FLOAT64
        raise DecodeError, "omnibuf: truncated 8-byte value at offset #{pos}" if end_pos - pos < 8

        pos + 8
      when WIRE_STRING
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 0)
        if validate_utf8 && b_end > b_start && !valid_utf8?(buf.byteslice(b_start, b_end - b_start))
          raise DecodeError, "omnibuf: invalid UTF-8 string at offset #{b_start}"
        end

        next_pos
      when WIRE_BYTES
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 0)
        next_pos
      when WIRE_SUB_MSG
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 0)
        validate_message(
          buf,
          b_start,
          b_end,
          depth: depth + 1,
          max_depth: max_depth,
          max_elements: max_elements,
          validate_utf8: validate_utf8,
          budget: budget
        )
        next_pos
      when WIRE_ARRAY
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 2)
        validate_array_body(
          buf,
          b_start,
          b_end,
          depth: depth + 1,
          max_depth: max_depth,
          max_elements: max_elements,
          validate_utf8: validate_utf8,
          budget: budget
        )
        next_pos
      when WIRE_MAP
        b_start, b_end, next_pos = read_len_range(buf, pos, end_pos, 3)
        validate_map_body(
          buf,
          b_start,
          b_end,
          depth: depth + 1,
          max_depth: max_depth,
          max_elements: max_elements,
          validate_utf8: validate_utf8,
          budget: budget
        )
        next_pos
      when WIRE_EXTENDED
        _s, _e, next_pos = read_len_range(buf, pos, end_pos, 1)
        next_pos
      else
        raise DecodeError, "omnibuf: invalid wire type #{wire_type} at offset #{pos}"
      end
    end

    def validate_message(
      buf,
      start_pos = 0,
      end_pos = buf.bytesize,
      depth: 0,
      max_depth: MAX_NESTING_DEPTH,
      max_elements: DEFAULT_MAX_ELEMENTS,
      validate_utf8: true,
      budget: nil
    )
      raise DecodeError, "omnibuf: nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth

      budget ||= ElementBudget.new(max_elements)
      pos = start_pos
      while pos < end_pos
        field_num, wire_type, pos = decode_tag(buf, pos, end_pos)
        if field_num == 0
          b_start, b_end, pos = read_len_range(buf, pos, end_pos, 0)
          SchemaMeta.decode_range(
            buf,
            b_start,
            b_end,
            depth: depth + 1,
            max_depth: max_depth,
            max_elements: max_elements,
            budget: budget
          )
          next
        end
        pos = validate_value(
          buf,
          pos,
          end_pos,
          wire_type,
          depth: depth,
          max_depth: max_depth,
          max_elements: max_elements,
          validate_utf8: validate_utf8,
          budget: budget
        )
      end
      nil
    end

    def validate_array_body(
      buf,
      start_pos,
      end_pos,
      depth:,
      max_depth:,
      max_elements:,
      validate_utf8:,
      budget: nil
    )
      raise DecodeError, "omnibuf: array nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth
      raise DecodeError, "omnibuf: truncated WireArray header at offset #{start_pos}" if end_pos - start_pos < 2

      elem_type = buf.getbyte(start_pos)
      unless valid_collection_type?(elem_type)
        raise DecodeError, "omnibuf: invalid WireArray element type #{elem_type} at offset #{start_pos}"
      end

      count, pos = decode_varint(buf, start_pos + 1, end_pos)
      rem = end_pos - pos
      if count == 0
        raise DecodeError, "omnibuf: WireArray with count=0 has #{rem} trailing bytes at offset #{pos}" if rem != 0

        return
      end

      budget ||= ElementBudget.new(max_elements)
      budget.consume(count, "WireArray")

      fixed_width = collection_fixed_width(elem_type)
      if fixed_width > 0
        if (rem % fixed_width) != 0 || count != (rem / fixed_width)
          raise DecodeError, "omnibuf: WireArray fixed-width count #{count} does not match remaining #{rem} bytes"
        end

        if elem_type == WIRE_BOOL_FALSE
          i = pos
          while i < end_pos
            b = buf.getbyte(i)
            raise DecodeError, "omnibuf: invalid WireArray bool byte #{b} at offset #{i}" if b != 0 && b != 1

            i += 1
          end
        end
        return
      end

      raise DecodeError, "omnibuf: WireArray count #{count} exceeds remaining #{rem} bytes" if count > rem

      count.times do
        pos = validate_collection_item(
          buf, pos, end_pos, elem_type,
          depth: depth, max_depth: max_depth, max_elements: max_elements,
          validate_utf8: validate_utf8, budget: budget
        )
      end
      return if pos == end_pos

      raise DecodeError, "omnibuf: WireArray has #{end_pos - pos} trailing bytes at offset #{pos}"
    end

    def validate_map_body(
      buf,
      start_pos,
      end_pos,
      depth:,
      max_depth:,
      max_elements:,
      validate_utf8:,
      budget: nil
    )
      raise DecodeError, "omnibuf: map nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth
      raise DecodeError, "omnibuf: truncated WireMap header at offset #{start_pos}" if end_pos - start_pos < 3

      key_type = buf.getbyte(start_pos)
      val_type = buf.getbyte(start_pos + 1)
      unless valid_key_type?(key_type)
        raise DecodeError, "omnibuf: invalid WireMap key type #{key_type} at offset #{start_pos}"
      end
      unless valid_collection_type?(val_type)
        raise DecodeError, "omnibuf: invalid WireMap value type #{val_type} at offset #{start_pos + 1}"
      end

      count, pos = decode_varint(buf, start_pos + 2, end_pos)
      rem = end_pos - pos
      if count == 0
        raise DecodeError, "omnibuf: WireMap with count=0 has #{rem} trailing bytes at offset #{pos}" if rem != 0

        return
      end

      raise DecodeError, "omnibuf: WireMap count #{count} exceeds remaining #{rem} bytes / 2" if count > (rem / 2)

      budget ||= ElementBudget.new(max_elements)
      budget.consume(count, "WireMap")

      count.times do
        pos = validate_collection_item(
          buf, pos, end_pos, key_type,
          depth: depth, max_depth: max_depth, max_elements: max_elements,
          validate_utf8: validate_utf8, budget: budget
        )
        pos = validate_collection_item(
          buf, pos, end_pos, val_type,
          depth: depth, max_depth: max_depth, max_elements: max_elements,
          validate_utf8: validate_utf8, budget: budget
        )
      end
      return if pos == end_pos

      raise DecodeError, "omnibuf: WireMap has #{end_pos - pos} trailing bytes at offset #{pos}"
    end

    def validate_collection_item(buf, pos, end_pos, wire_type, depth:, max_depth:, max_elements:, validate_utf8:,
                                 budget:)
      if wire_type == WIRE_BOOL_FALSE
        raise DecodeError, "omnibuf: truncated collection bool at offset #{pos}" if pos >= end_pos

        b = buf.getbyte(pos)
        raise DecodeError, "omnibuf: invalid collection bool byte #{b} at offset #{pos}" if b != 0 && b != 1

        return pos + 1
      end

      validate_value(
        buf, pos, end_pos, wire_type,
        depth: depth, max_depth: max_depth, max_elements: max_elements,
        validate_utf8: validate_utf8, budget: budget
      )
    end

    # In-place wire splicing: replaces/deletes fields without decoding untouched fields,
    # preserving prefix verbatim and never mutating packet or prefix.
    def splice_fields(prefix, packet, replacements)
      prefix_bin = prefix ? prefix.b : "".b
      pkt = packet.b
      end_pos = pkt.bytesize
      budget = nil

      if replacements.empty?
        pos = 0
        while pos < end_pos
          field_num, wt, pos = decode_tag(pkt, pos, end_pos)
          if field_num == 0
            budget ||= ElementBudget.new(DEFAULT_MAX_ELEMENTS)
            b_start, b_end, pos = read_len_range(pkt, pos, end_pos, 0)
            SchemaMeta.decode_range(pkt, b_start, b_end, depth: 1, budget: budget)
          else
            pos = skip_value(pkt, pos, end_pos, wt)
          end
        end
        return prefix_bin + pkt
      end

      replacements.each_key do |fnum|
        if !fnum.is_a?(Integer) || fnum < 1 || fnum > MAX_FIELD_NUMBER
          raise DecodeError, "omnibuf: splice field number #{fnum} out of valid range"
        end
      end

      sorted_keys = replacements.keys.sort
      emitted = {}
      out = String.new(prefix_bin, capacity: prefix_bin.bytesize + end_pos, encoding: Encoding::BINARY)
      pos = 0
      copy_start = 0

      while pos < end_pos
        field_start = pos
        field_num, wt, pos = decode_tag(pkt, pos, end_pos)
        if field_num == 0
          budget ||= ElementBudget.new(DEFAULT_MAX_ELEMENTS)
          b_start, b_end, pos = read_len_range(pkt, pos, end_pos, 0)
          SchemaMeta.decode_range(pkt, b_start, b_end, depth: 1, budget: budget)
          next
        end
        pos = skip_value(pkt, pos, end_pos, wt)

        next unless replacements.key?(field_num)

        out << pkt.byteslice(copy_start, field_start - copy_start) if field_start > copy_start
        unless emitted[field_num]
          encoded = replacements[field_num]
          out << encoded.b if encoded && !encoded.empty?
          emitted[field_num] = true
        end
        copy_start = pos
      end

      out << pkt.byteslice(copy_start, end_pos - copy_start) if end_pos > copy_start

      sorted_keys.each do |field_num|
        next if emitted[field_num]

        encoded = replacements[field_num]
        out << encoded.b if encoded && !encoded.empty?
      end

      out
    end
  end
end
