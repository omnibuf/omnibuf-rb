# frozen_string_literal: true

module OmniBuf
  # Field #0 (omnibuf.v1.SchemaMeta) inline field naming metadata.
  class SchemaMeta
    attr_accessor :type_name, :fields, :children

    def initialize(type_name: "", fields: {}, children: {})
      @type_name = type_name
      @fields = fields
      @children = children
    end

    def write_to(enc, deterministic: true)
      enc.write_byte(Wire::FIELD0_TAG)
      enc.begin_container
      write_body_to(enc, deterministic: deterministic, depth: 1)
      enc.end_container
    end

    def encode(deterministic: true)
      enc = Encoder.new
      write_to(enc, deterministic: deterministic)
      enc.finish
    end

    def write_body_to(enc, deterministic: true, depth: 1)
      if depth > Wire::MAX_NESTING_DEPTH
        raise EncodeError, "omnibuf: SchemaMeta nesting depth #{depth} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
      end

      unless @type_name.empty?
        enc.write_byte(0x35) # Field #1, WireString
        enc.write_raw_string_payload(@type_name)
      end

      unless @fields.empty?
        if depth + 1 > Wire::MAX_NESTING_DEPTH
          raise EncodeError,
                "omnibuf: SchemaMeta fields map nesting depth #{depth + 1} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
        end

        keys = @fields.keys
        keys.each do |k|
          if !k.is_a?(Integer) || k < 1 || k > Wire::MAX_FIELD_NUMBER
            raise EncodeError, "omnibuf: invalid SchemaMeta field number #{k}"
          end
        end
        keys.sort! if deterministic

        enc.write_byte(0x5D) # Field #2, WireMap
        enc.begin_container
        enc.write_byte(Wire::WIRE_UINT)
        enc.write_byte(Wire::WIRE_STRING)
        enc.write_varint(keys.length)
        keys.each do |k|
          enc.write_varint(k)
          enc.write_raw_string_payload(@fields[k])
        end
        enc.end_container
      end

      return if @children.empty?

      if depth + 1 > Wire::MAX_NESTING_DEPTH
        raise EncodeError,
              "omnibuf: SchemaMeta children map nesting depth #{depth + 1} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
      end

      keys = @children.keys
      keys.each do |k|
        if !k.is_a?(Integer) || k < 1 || k > Wire::MAX_FIELD_NUMBER
          raise EncodeError, "omnibuf: invalid SchemaMeta child field number #{k}"
        end
      end
      keys.sort! if deterministic

      enc.write_byte(0x7D) # Field #3, WireMap
      enc.begin_container
      enc.write_byte(Wire::WIRE_UINT)
      enc.write_byte(Wire::WIRE_SUB_MSG)
      enc.write_varint(keys.length)
      keys.each do |k|
        enc.write_varint(k)
        enc.begin_container
        @children[k].write_body_to(enc, deterministic: deterministic, depth: depth + 2)
        enc.end_container
      end
      enc.end_container
    end

    def self.decode(bytes, depth: 0, max_depth: Wire::MAX_NESTING_DEPTH, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
      bin = bytes.b
      decode_range(bin, 0, bin.bytesize, depth: depth, max_depth: max_depth, max_elements: max_elements)
    end

    def self.decode_range(
      buf,
      start_pos,
      end_pos,
      depth: 0,
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS,
      budget: nil
    )
      raise DecodeError, "omnibuf: SchemaMeta nesting depth #{depth} exceeds maximum #{max_depth}" if depth > max_depth

      meta = new
      dec = Decoder.new(buf, start_pos, end_pos, depth: depth, max_depth: max_depth, max_elements: max_elements,
                                                 budget: budget)
      while dec.more?
        field_num, wire_type = dec.read_tag
        raise DecodeError, "omnibuf: invalid nested Field #0 inside SchemaMeta" if field_num == 0

        case field_num
        when 1
          unless wire_type == Wire::WIRE_STRING
            raise DecodeError, "omnibuf: SchemaMeta field #1 (type_name) must be WireString, got #{wire_type}"
          end

          meta.type_name = dec.read_string
        when 2
          unless wire_type == Wire::WIRE_MAP
            raise DecodeError, "omnibuf: SchemaMeta field #2 (fields) must be WireMap, got #{wire_type}"
          end

          map_dec, _kt, _vt, count = dec.read_map_header(Wire::WIRE_UINT, Wire::WIRE_STRING)
          count.times do
            k = map_dec.read_varint
            if k < 1 || k > Wire::MAX_FIELD_NUMBER
              raise DecodeError, "omnibuf: SchemaMeta field number #{k} out of range"
            end

            meta.fields[k] = map_dec.read_string
          end
          map_dec.assert_at_end("SchemaMeta.fields")
        when 3
          unless wire_type == Wire::WIRE_MAP
            raise DecodeError, "omnibuf: SchemaMeta field #3 (children) must be WireMap, got #{wire_type}"
          end

          map_dec, _kt, _vt, count = dec.read_map_header(Wire::WIRE_UINT, Wire::WIRE_SUB_MSG)
          local_children = {}
          count.times do
            k = map_dec.read_varint
            if k < 1 || k > Wire::MAX_FIELD_NUMBER
              raise DecodeError, "omnibuf: SchemaMeta child field number #{k} out of range"
            end

            c_start, c_end, next_pos = Wire.read_len_range(map_dec.buf, map_dec.pos, map_dec.end_pos, 0)
            map_dec.pos = next_pos
            # Duplicate key inside a single WireMap replaces prior entry (Spec 6.6).
            local_children[k] = decode_range(
              map_dec.buf, c_start, c_end,
              depth: map_dec.depth + 1,
              max_depth: max_depth,
              max_elements: max_elements,
              budget: dec.budget
            )
          end
          map_dec.assert_at_end("SchemaMeta.children")
          # Recursively merge across separate children WireMap fields (Spec 8.2).
          local_children.each do |k, child_meta|
            meta.children[k] = meta.children.key?(k) ? merge(meta.children[k], child_meta) : child_meta
          end
        else
          dec.skip_unknown(wire_type)
        end
      end
      meta
    end

    def self.merge(base, nxt, depth: 0)
      if depth > Wire::MAX_NESTING_DEPTH
        raise DecodeError, "omnibuf: SchemaMeta merge nesting depth #{depth} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
      end

      return base if nxt.nil?

      if base.nil?
        children = {}
        nxt.children.each do |k, c|
          merged = merge(nil, c, depth: depth + 1)
          children[k] = merged unless merged.nil?
        end
        return new(type_name: nxt.type_name, fields: nxt.fields.dup, children: children)
      end

      type_name = nxt.type_name.empty? ? base.type_name : nxt.type_name
      fields = base.fields.merge(nxt.fields)
      children = base.children.dup
      nxt.children.each do |k, c|
        children[k] = children.key?(k) ? merge(children[k], c, depth: depth + 1) : c
      end
      new(type_name: type_name, fields: fields, children: children)
    end

    # Scans a packet for top-level Field #0 blocks and merges them. Returns nil if none present.
    def self.read_from_packet(packet, max_depth: Wire::MAX_NESTING_DEPTH, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
      bin = packet.b
      dec = Decoder.new(bin, 0, bin.bytesize, depth: 0, max_depth: max_depth, max_elements: max_elements)
      meta = nil
      while dec.more?
        field_num, wire_type = dec.read_tag
        if field_num == 0
          meta = merge(meta, dec.read_field0)
        else
          dec.pos = Wire.skip_value(dec.buf, dec.pos, dec.end_pos, wire_type)
        end
      end
      meta
    end
  end
end
