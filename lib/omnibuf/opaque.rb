# frozen_string_literal: true

module OmniBuf
  # Lazy O(fields) header-hop view over an OmniBuf wire packet supporting zero-decode
  # field lookups, nested submessage hopping, and in-place field splicing.
  class Opaque
    EMPTY_REPLACEMENTS = {}.freeze

    attr_reader :buf, :start_pos, :end_pos

    def initialize(buf, start_pos = 0, end_pos = nil)
      @buf = buf.encoding == Encoding::BINARY ? buf : buf.b
      @start_pos = start_pos
      @end_pos = end_pos.nil? ? @buf.bytesize : end_pos
      @replacements = nil
    end

    def raw_bytes
      b = buf
      s = start_pos
      e = end_pos
      return b if s == 0 && e == b.bytesize

      b.byteslice(s, e - s)
    end

    # Scans buf[start_pos...end_pos] in O(fields) and returns [val_start, val_end, wire_type]
    # for the LAST occurrence of target_field matching expected_wire_type, or nil if absent.
    def self.locate_last(buf, start_pos, end_pos, target_field, expected_wire_type)
      pos = start_pos
      found = nil
      is_bool = [Wire::WIRE_BOOL_FALSE, Wire::WIRE_BOOL_TRUE].include?(expected_wire_type)

      while pos < end_pos
        field_num, wt, pos = Wire.decode_tag(buf, pos, end_pos)
        val_start = pos
        pos = Wire.fast_skip_value(buf, pos, end_pos, wt)
        next unless field_num == target_field

        if is_bool
          found = [val_start, pos, wt] if [Wire::WIRE_BOOL_FALSE, Wire::WIRE_BOOL_TRUE].include?(wt)
        elsif wt == expected_wire_type
          found = [val_start, pos, wt]
        end
      end
      found
    end

    def self.locate_all_length_prefixed(buf, start_pos, end_pos, target_field, expected_wire_type, min_len = 0)
      pos = start_pos
      ranges = []
      while pos < end_pos
        field_num, wt, pos = Wire.decode_tag(buf, pos, end_pos)
        if field_num == target_field && wt == expected_wire_type
          b_start, b_end, pos = Wire.read_len_range(buf, pos, end_pos, min_len)
          ranges << [b_start, b_end]
          next
        end
        pos = Wire.fast_skip_value(buf, pos, end_pos, wt)
      end
      ranges
    end

    def self.locate_all_raw_ranges(buf, start_pos, end_pos, target_field, expected_wire_type)
      pos = start_pos
      ranges = []
      while pos < end_pos
        field_num, wt, pos = Wire.decode_tag(buf, pos, end_pos)
        val_start = pos
        pos = Wire.fast_skip_value(buf, pos, end_pos, wt)
        ranges << [val_start, pos] if field_num == target_field && wt == expected_wire_type
      end
      ranges
    end

    # High-level generic getter by kind symbol (:uint32, :uint64, :sint32, :sint64, :bool,
    # :fixed32, :fixed64, :sfixed32, :sfixed64, :float32, :float64, :string, :bytes, :submsg).
    def get_field(field_num, kind, message_class: nil, of: nil, key: nil, value: nil)
      case kind
      when :uint32 then get_uint32(field_num)
      when :uint64 then get_uint64(field_num)
      when :sint32 then get_sint32(field_num)
      when :sint64 then get_sint64(field_num)
      when :bool then get_bool(field_num)
      when :fixed32 then get_fixed32(field_num)
      when :fixed64 then get_fixed64(field_num)
      when :sfixed32 then get_sfixed32(field_num)
      when :sfixed64 then get_sfixed64(field_num)
      when :float32 then get_float32(field_num)
      when :float64 then get_float64(field_num)
      when :string then get_string(field_num)
      when :bytes then get_bytes(field_num)
      when :message, :submsg
        message_class ? get_submessage(field_num, message_class) : opaque_submessage(field_num)
      when :array
        get_array(field_num, of, message_class: message_class)
      when :map
        get_map(field_num, key, value, message_class: message_class)
      else
        raise DecodeError, "omnibuf: unsupported opaque field kind #{kind.inspect}"
      end
    end

    def get_uint32(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_uint32(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_UINT)
      return 0 if hit.nil?

      val, _next = Wire.decode_varint(src_buf, hit[0], hit[1])
      val & Wire::UINT32_MAX
    end

    def get_uint64(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_uint64(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_UINT)
      return 0 if hit.nil?

      val, _next = Wire.decode_varint(src_buf, hit[0], hit[1])
      val
    end
    alias _get_uint64_ruby get_uint64

    def get_sint32(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_sint32(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_SINT)
      return 0 if hit.nil?

      u, _next = Wire.decode_varint(src_buf, hit[0], hit[1])
      Wire.decode_zigzag32(u)
    end

    def get_sint64(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_sint64(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_SINT)
      return 0 if hit.nil?

      u, _next = Wire.decode_varint(src_buf, hit[0], hit[1])
      Wire.decode_zigzag64(u)
    end

    def get_bool(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_bool(buf, start_pos, end_pos, field_num)
      end

      _src_buf, hit = locate_effective(field_num, Wire::WIRE_BOOL_FALSE)
      return false if hit.nil?

      hit[2] == Wire::WIRE_BOOL_TRUE
    end

    def get_fixed32(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_fixed32(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_FIXED32)
      return 0 if hit.nil?

      src_buf.unpack1("V", offset: hit[0])
    end

    def get_sfixed32(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_sfixed32(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_SFIXED32)
      return 0 if hit.nil?

      src_buf.unpack1("l<", offset: hit[0])
    end

    def get_fixed64(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_fixed64(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_FIXED64)
      return 0 if hit.nil?

      src_buf.unpack1("Q<", offset: hit[0])
    end

    def get_sfixed64(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_sfixed64(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_SFIXED64)
      return 0 if hit.nil?

      src_buf.unpack1("q<", offset: hit[0])
    end

    def get_float32(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_float32(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_FLOAT32)
      return 0.0 if hit.nil?

      src_buf.unpack1("e", offset: hit[0])
    end

    def get_float64(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_float64(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_FLOAT64)
      return 0.0 if hit.nil?

      src_buf.unpack1("E", offset: hit[0])
    end

    def get_string(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_string(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_STRING)
      return "".encode(Encoding::UTF_8) if hit.nil?

      b_start, b_end, _next = Wire.read_len_range(src_buf, hit[0], hit[1], 0)
      Wire.decode_utf8_slice(src_buf, b_start, b_end)
    end
    alias _get_string_ruby get_string

    def get_bytes(field_num)
      if OmniBuf.native? && !reps_hash&.key?(field_num)
        return Native.opaque_get_bytes(buf, start_pos, end_pos, field_num)
      end

      src_buf, hit = locate_effective(field_num, Wire::WIRE_BYTES)
      return "".b if hit.nil?

      b_start, b_end, _next = Wire.read_len_range(src_buf, hit[0], hit[1], 0)
      return "".b if b_start == b_end

      src_buf.byteslice(b_start, b_end - b_start)
    end

    # Returns a nested Opaque view over the submessage at field_num without decoding sibling fields.
    def opaque_submessage(field_num)
      reps = reps_hash
      if reps&.key?(field_num)
        rep = reps[field_num]
        return nil if rep.empty?

        ranges = Opaque.locate_all_length_prefixed(rep, 0, rep.bytesize, field_num, Wire::WIRE_SUB_MSG, 0)
        return nil if ranges.empty?
        return Opaque.new(rep, ranges[0][0], ranges[0][1]) if ranges.length == 1

        merged = String.new(encoding: Encoding::BINARY)
        ranges.each do |s, e|
          Wire.validate_message(rep, s, e)
          merged << rep.byteslice(s, e - s)
        end
        return Opaque.new(merged)
      end

      b = buf
      sp = start_pos
      ep = end_pos

      if OmniBuf.native?
        located = Native.opaque_locate_submsg(b, sp, ep, field_num)
        return nil if located.nil?
        return Opaque.new(b, located[0], located[1]) if located.is_a?(Array)

        return Opaque.new(located)
      end

      ranges = Opaque.locate_all_length_prefixed(b, sp, ep, field_num, Wire::WIRE_SUB_MSG, 0)
      return nil if ranges.empty?
      return Opaque.new(b, ranges[0][0], ranges[0][1]) if ranges.length == 1

      merged = String.new(encoding: Encoding::BINARY)
      ranges.each do |s, e|
        Wire.validate_message(b, s, e)
        merged << b.byteslice(s, e - s)
      end
      Opaque.new(merged)
    end
    alias _opaque_submessage_ruby opaque_submessage

    def get_submessage(field_num, message_class)
      if OmniBuf.native? && !reps_hash&.key?(field_num) && message_class < Message
        b = buf
        located = Native.opaque_locate_submsg(b, start_pos, end_pos, field_num)
        return nil if located.nil?

        schema_id = message_class.omnibuf_native_schema_id
        if schema_id
          if located.is_a?(Array)
            return Native.decode_slice_schema(
              schema_id, b, located[0], located[1], Wire::MAX_NESTING_DEPTH, Wire::DEFAULT_MAX_ELEMENTS
            )
          end
          return Native.decode_schema(schema_id, located, Wire::MAX_NESTING_DEPTH, Wire::DEFAULT_MAX_ELEMENTS)
        end
      end

      sub = opaque_submessage(field_num)
      return nil if sub.nil?

      msg = message_class.new
      dec = Decoder.new(sub.buf, sub.start_pos, sub.end_pos)
      message_class.decode_into(dec, msg, merge: false)
      msg
    end
    alias _get_submessage_ruby get_submessage

    def get_array(field_num, elem_kind, message_class: nil, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
      elem_wt = Message::Kind.to_wire_type(elem_kind)
      src_buf, ranges = locate_all_raw_effective(field_num, Wire::WIRE_ARRAY)
      out = []
      budget = ElementBudget.new(max_elements)
      ranges.each do |s, e|
        dec = Decoder.new(src_buf, s, e, max_elements: max_elements, budget: budget)
        arr_dec, _et, count = dec.read_array_header(elem_wt)
        count.times do
          out << Message::Codec.read_collection_item(arr_dec, elem_kind, message_class)
        end
        arr_dec.assert_at_end("WireArray")
      end
      out
    end

    def get_map(field_num, key_kind, val_kind, message_class: nil, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
      key_wt = Message::Kind.to_wire_type(key_kind)
      val_wt = Message::Kind.to_wire_type(val_kind)
      src_buf, ranges = locate_all_raw_effective(field_num, Wire::WIRE_MAP)
      out = {}
      budget = ElementBudget.new(max_elements)
      ranges.each do |s, e|
        dec = Decoder.new(src_buf, s, e, max_elements: max_elements, budget: budget)
        map_dec, _kt, _vt, count = dec.read_map_header(key_wt, val_wt)
        count.times do
          k = Message::Codec.read_map_key(map_dec, key_kind)
          out[k] = Message::Codec.read_collection_item(map_dec, val_kind, message_class)
        end
        map_dec.assert_at_end("WireMap")
      end
      out
    end

    # Stages a field replacement to be spliced into the packet upon #marshal.
    def splice_field(field_num, kind, value, of: nil, key: nil, value_kind: nil, deterministic: true)
      if %i[message submsg].include?(kind) && !value.nil? && value.is_a?(Message) && OmniBuf.native?
        schema_id = value.class.omnibuf_native_schema_id
        if schema_id
          stage_rep(field_num, Native.encode_submsg_field(field_num, schema_id, value, deterministic))
          return self
        end
      end

      if kind == :uint64 && !value.nil?
        raw = if OmniBuf.native?
                Native.encode_uint64_field(field_num, value)
              else
                Wire.encode_tag(field_num, Wire::WIRE_UINT) << Wire.encode_varint(value)
              end
        stage_rep(field_num, raw)
        return self
      end

      if kind == :uint32 && !value.nil?
        v32 = value & Wire::UINT32_MAX
        raw = if OmniBuf.native?
                Native.encode_uint64_field(field_num, v32)
              else
                Wire.encode_tag(field_num, Wire::WIRE_UINT) << Wire.encode_varint(v32)
              end
        stage_rep(field_num, raw)
        return self
      end

      enc = Encoder.new
      case kind
      when :message, :submsg
        if value.nil?
          stage_rep(field_num, "".b)
          return self
        end
        enc.write_tag(field_num, Wire::WIRE_SUB_MSG)
        enc.begin_container
        if value.is_a?(Opaque)
          enc.write_raw(value.marshal)
        else
          Message::Codec.marshal_to(value, enc, deterministic: deterministic, depth: 1)
        end
        enc.end_container
      when :array
        if value.nil? || value.empty?
          stage_rep(field_num, "".b)
          return self
        end
        elem_kind = Message::Kind.normalize(of)
        elem_wt = Message::Kind.to_wire_type(elem_kind)
        enc.write_tag(field_num, Wire::WIRE_ARRAY)
        enc.begin_container
        enc.write_byte(elem_wt)
        enc.write_varint(value.length)
        value.each do |item|
          Message::Codec.write_collection_item(enc, elem_kind, item, deterministic: deterministic, depth: 1)
        end
        enc.end_container
      when :map
        if value.nil? || value.empty?
          stage_rep(field_num, "".b)
          return self
        end
        k_kind = Message::Kind.normalize(key)
        v_kind = Message::Kind.normalize(value_kind)
        k_wt = Message::Kind.to_wire_type(k_kind)
        v_wt = Message::Kind.to_wire_type(v_kind)
        entries = deterministic ? Encoder.sort_map_entries(value, k_wt) : value.to_a
        enc.write_tag(field_num, Wire::WIRE_MAP)
        enc.begin_container
        enc.write_byte(k_wt)
        enc.write_byte(v_wt)
        enc.write_varint(entries.length)
        entries.each do |k, v|
          Message::Codec.write_collection_item(enc, k_kind, k, deterministic: deterministic, depth: 1)
          Message::Codec.write_collection_item(enc, v_kind, v, deterministic: deterministic, depth: 1)
        end
        enc.end_container
      else
        if value.nil?
          stage_rep(field_num, "".b)
          return self
        end
        Message::Codec.write_scalar_field(enc, field_num, Message::Kind.normalize(kind), value)
      end

      stage_rep(field_num, enc.finish)
      self
    end
    alias _splice_field_ruby splice_field

    def set_raw_field(field_num, encoded_field)
      stage_rep(field_num, encoded_field ? encoded_field.b : "".b)
      self
    end

    def delete_field(field_num)
      stage_rep(field_num, "".b)
      self
    end

    # Produces the updated packet by splicing staged replacements without decoding untouched fields.
    def marshal(prefix: "".b)
      reps = reps_hash || EMPTY_REPLACEMENTS
      if OmniBuf.native?
        prefix_bin = prefix.encoding == Encoding::BINARY ? prefix : prefix.b
        return Native.opaque_splice(prefix_bin, buf, start_pos, end_pos, reps)
      end

      Wire.splice_fields(prefix, raw_bytes, reps)
    end
    alias _marshal_ruby marshal

    private

    def reps_hash
      OmniBuf::NATIVE_AVAILABLE ? _opaque_reps_hash : @replacements
    end

    def stage_rep(field_num, raw_str)
      if OmniBuf::NATIVE_AVAILABLE
        _opaque_set_rep(field_num, raw_str)
      else
        (@replacements ||= {})[field_num] = raw_str
      end
    end

    def locate_effective(field_num, expected_wire_type)
      reps = reps_hash
      if reps&.key?(field_num)
        rep = reps[field_num]
        return [rep, nil] if rep.empty?

        return [rep, Opaque.locate_last(rep, 0, rep.bytesize, field_num, expected_wire_type)]
      end

      b = buf
      [b, Opaque.locate_last(b, start_pos, end_pos, field_num, expected_wire_type)]
    end

    def locate_all_raw_effective(field_num, expected_wire_type)
      reps = reps_hash
      if reps&.key?(field_num)
        rep = reps[field_num]
        return [rep, []] if rep.empty?

        return [rep, Opaque.locate_all_raw_ranges(rep, 0, rep.bytesize, field_num, expected_wire_type)]
      end

      b = buf
      [b, Opaque.locate_all_raw_ranges(b, start_pos, end_pos, field_num, expected_wire_type)]
    end
  end
end
