# frozen_string_literal: true

module OmniBuf
  # Reflection-cached codec for Google::Protobuf::MessageExts instances.
  # Requires the optional `google-protobuf` gem when used.
  module ProtoCodec
    PROTO_TO_KIND = {
      uint32: :uint32,
      uint64: :uint64,
      int32: :sint32,
      sint32: :sint32,
      enum: :enum,
      int64: :sint64,
      sint64: :sint64,
      bool: :bool,
      fixed32: :fixed32,
      fixed64: :fixed64,
      sfixed32: :sfixed32,
      sfixed64: :sfixed64,
      float: :float32,
      double: :float64,
      string: :string,
      bytes: :bytes,
      message: :message,
      group: :message
    }.freeze

    PROTO_TO_WIRE_TYPE = {
      uint32: Wire::WIRE_UINT,
      uint64: Wire::WIRE_UINT,
      int32: Wire::WIRE_SINT,
      sint32: Wire::WIRE_SINT,
      enum: Wire::WIRE_SINT,
      int64: Wire::WIRE_SINT,
      sint64: Wire::WIRE_SINT,
      bool: Wire::WIRE_BOOL_FALSE,
      fixed32: Wire::WIRE_FIXED32,
      fixed64: Wire::WIRE_FIXED64,
      sfixed32: Wire::WIRE_SFIXED32,
      sfixed64: Wire::WIRE_SFIXED64,
      float: Wire::WIRE_FLOAT32,
      double: Wire::WIRE_FLOAT64,
      string: Wire::WIRE_STRING,
      bytes: Wire::WIRE_BYTES,
      message: Wire::WIRE_SUB_MSG,
      group: Wire::WIRE_SUB_MSG
    }.freeze

    ProtoFieldInfo = Struct.new(
      :descriptor,
      :number,
      :name,
      :kind,
      :wire_type,
      :category, # :scalar, :message, :array, :map
      :has_presence,
      :elem_kind,
      :elem_wire_type,
      :key_kind,
      :key_wire_type,
      :val_kind,
      :val_wire_type,
      :sub_desc,
      :enum_desc,
      keyword_init: true
    )

    ProtoMsgInfo = Struct.new(:name, :fields, :by_number, keyword_init: true)

    @cache = {}

    class << self
      def protobuf_message?(obj)
        defined?(::Google::Protobuf::MessageExts) && obj.is_a?(::Google::Protobuf::MessageExts)
      end

      def protobuf_target?(target)
        return false unless defined?(::Google::Protobuf::MessageExts)

        if target.is_a?(Class)
          target.include?(::Google::Protobuf::MessageExts)
        else
          target.is_a?(::Google::Protobuf::MessageExts)
        end
      end

      def marshal(msg, deterministic: true, self_describing: false)
        enc = Encoder.new
        schema_meta_for_value(msg, 1).write_to(enc, deterministic: true) if self_describing
        marshal_to(msg, enc, deterministic: deterministic, depth: 0)
        enc.finish
      end

      def unmarshal(
        data,
        target,
        merge: false,
        options: nil,
        max_depth: Wire::MAX_NESTING_DEPTH,
        max_elements: Wire::DEFAULT_MAX_ELEMENTS
      )
        msg = target.is_a?(Class) ? target.new : target
        bin = data.b
        dec = Decoder.new(
          bin, 0, bin.bytesize,
          max_depth: max_depth, max_elements: max_elements, options: options
        )
        decode_into(dec, msg, merge: merge)
      end

      def describe(desc)
        cached = @cache[desc]
        return cached if cached

        require "google/protobuf/descriptor_pb"
        fields = []
        by_number = {}

        desc.each do |f|
          is_map = f.label == :repeated && f.type == :message && f.subtype&.options&.map_entry == true
          info = if is_map
                   kf = f.subtype.lookup("key")
                   vf = f.subtype.lookup("value")
                   ProtoFieldInfo.new(
                     descriptor: f,
                     number: f.number,
                     name: f.name,
                     kind: :map,
                     wire_type: Wire::WIRE_MAP,
                     category: :map,
                     has_presence: false,
                     key_kind: PROTO_TO_KIND.fetch(kf.type),
                     key_wire_type: PROTO_TO_WIRE_TYPE.fetch(kf.type),
                     val_kind: PROTO_TO_KIND.fetch(vf.type),
                     val_wire_type: PROTO_TO_WIRE_TYPE.fetch(vf.type),
                     sub_desc: %i[message group].include?(vf.type) ? vf.subtype : nil,
                     enum_desc: vf.type == :enum ? vf.subtype : nil
                   )
                 elsif f.label == :repeated
                   ek = PROTO_TO_KIND.fetch(f.type)
                   ewt = PROTO_TO_WIRE_TYPE.fetch(f.type)
                   ProtoFieldInfo.new(
                     descriptor: f,
                     number: f.number,
                     name: f.name,
                     kind: :array,
                     wire_type: Wire::WIRE_ARRAY,
                     category: :array,
                     has_presence: false,
                     elem_kind: ek,
                     elem_wire_type: ewt,
                     sub_desc: %i[message group].include?(f.type) ? f.subtype : nil,
                     enum_desc: f.type == :enum ? f.subtype : nil
                   )
                 elsif %i[message group].include?(f.type)
                   ProtoFieldInfo.new(
                     descriptor: f,
                     number: f.number,
                     name: f.name,
                     kind: :message,
                     wire_type: Wire::WIRE_SUB_MSG,
                     category: :message,
                     has_presence: true,
                     sub_desc: f.subtype
                   )
                 else
                   ProtoFieldInfo.new(
                     descriptor: f,
                     number: f.number,
                     name: f.name,
                     kind: PROTO_TO_KIND.fetch(f.type),
                     wire_type: PROTO_TO_WIRE_TYPE.fetch(f.type),
                     category: :scalar,
                     has_presence: f.has_presence?,
                     enum_desc: f.type == :enum ? f.subtype : nil
                   )
                 end

          fields << info
          by_number[f.number] = info
        end

        fields.sort_by!(&:number)
        @cache[desc] = ProtoMsgInfo.new(name: desc.name.split(".").last.to_s, fields: fields, by_number: by_number)
      end

      def marshal_to(msg, enc, deterministic: true, depth: 0)
        if depth > Wire::MAX_NESTING_DEPTH
          raise EncodeError, "omnibuf: encode nesting depth #{depth} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
        end

        info = describe(msg.class.descriptor)
        info.fields.each do |f|
          fd = f.descriptor
          case f.category
          when :message
            next unless fd.has?(msg)

            sub = fd.get(msg)
            next if sub.nil?

            enc.write_tag(f.number, Wire::WIRE_SUB_MSG)
            enc.begin_container
            marshal_to(sub, enc, deterministic: deterministic, depth: depth + 1)
            enc.end_container
          when :array
            arr = fd.get(msg)
            next if arr.empty?

            enc.write_tag(f.number, Wire::WIRE_ARRAY)
            enc.begin_container
            enc.write_byte(f.elem_wire_type)
            enc.write_varint(arr.length)
            arr.each do |item|
              write_collection_item(enc, f.elem_kind, item, f.enum_desc, deterministic: deterministic, depth: depth + 1)
            end
            enc.end_container
          when :map
            map = fd.get(msg)
            next if map.length == 0 # rubocop:disable Style/ZeroLengthPredicate

            entries = map.map { |k, v| [k, v] }
            entries = Encoder.sort_map_entries(entries, f.key_wire_type) if deterministic
            enc.write_tag(f.number, Wire::WIRE_MAP)
            enc.begin_container
            enc.write_byte(f.key_wire_type)
            enc.write_byte(f.val_wire_type)
            enc.write_varint(entries.length)
            entries.each do |k, v|
              write_collection_item(enc, f.key_kind, k, nil, deterministic: deterministic, depth: depth + 1)
              write_collection_item(enc, f.val_kind, v, f.enum_desc, deterministic: deterministic, depth: depth + 1)
            end
            enc.end_container
          when :scalar
            if f.has_presence
              next unless fd.has?(msg)

              val = resolve_scalar_val(fd.get(msg), f.kind, f.enum_desc)
            else
              val = resolve_scalar_val(fd.get(msg), f.kind, f.enum_desc)
              next if zero_scalar?(f.kind, val)

            end
            write_scalar_field(enc, f.number, f.kind, val)
          end
        end
      end

      def decode_into(dec, msg, merge: false)
        info = describe(msg.class.descriptor)
        reset_proto_message!(msg, info) unless merge
        by_number = info.by_number

        while dec.more?
          field_num, wire_type = dec.read_tag
          if field_num == 0
            dec.read_field0
            next
          end

          f = by_number[field_num]
          if f.nil?
            dec.skip_unknown(wire_type)
            next
          end

          fd = f.descriptor
          if f.kind == :bool
            if wire_type == Wire::WIRE_BOOL_FALSE
              fd.set(msg, false)
            elsif wire_type == Wire::WIRE_BOOL_TRUE
              fd.set(msg, true)
            else
              dec.skip_unknown(wire_type)
            end
            next
          end

          if wire_type != f.wire_type
            dec.skip_unknown(wire_type)
            next
          end

          case f.category
          when :message
            sub_dec = dec.read_sub_message_decoder
            if fd.has?(msg)
              existing = fd.get(msg)
              decode_into(sub_dec, existing, merge: true)
            else
              child = f.sub_desc.msgclass.new
              decode_into(sub_dec, child, merge: false)
              fd.set(msg, child)
            end
          when :array
            arr_dec, _et, count = dec.read_array_header(f.elem_wire_type)
            arr = fd.get(msg)
            count.times do
              arr.push(read_collection_item(arr_dec, f.elem_kind, f.sub_desc))
            end
            arr_dec.assert_at_end("WireArray")
          when :map
            map_dec, _kt, _vt, count = dec.read_map_header(f.key_wire_type, f.val_wire_type)
            map = fd.get(msg)
            count.times do
              k = read_map_key(map_dec, f.key_kind)
              map[k] = read_collection_item(map_dec, f.val_kind, f.sub_desc)
            end
            map_dec.assert_at_end("WireMap")
          when :scalar
            fd.set(msg, read_scalar(dec, f.kind))
          end
        end
        msg
      end

      def schema_meta_for_value(msg, schema_depth = 1)
        info = describe(msg.class.descriptor)
        fields_map = {}
        children_map = {}
        can_expand = (schema_depth + 3) <= Wire::MAX_NESTING_DEPTH

        info.fields.each do |f|
          fields_map[f.number] = f.name
          next unless can_expand && f.sub_desc

          fd = f.descriptor
          case f.category
          when :message
            if fd.has?(msg)
              sub = fd.get(msg)
              children_map[f.number] = schema_meta_for_value(sub, schema_depth + 2) if sub
            end
          when :array
            arr = fd.get(msg)
            merged = nil
            arr.each do |item|
              merged = SchemaMeta.merge(merged, schema_meta_for_value(item, schema_depth + 2)) if item
            end
            children_map[f.number] = merged unless merged.nil?
          when :map
            map = fd.get(msg)
            merged = nil
            map.each_value do |item|
              merged = SchemaMeta.merge(merged, schema_meta_for_value(item, schema_depth + 2)) if item
            end
            children_map[f.number] = merged unless merged.nil?
          end
        end

        SchemaMeta.new(type_name: info.name, fields: fields_map, children: children_map)
      end

      private

      def reset_proto_message!(msg, info)
        info.fields.each do |f|
          f.descriptor.clear(msg)
        end
      end

      def resolve_scalar_val(val, kind, enum_desc)
        return val unless kind == :enum
        return val if val.is_a?(Integer)

        enum_desc.lookup_name(val) || 0
      end

      def zero_scalar?(kind, val)
        kind == :enum ? val == 0 : Message::Codec.zero_scalar?(kind, val)
      end

      def write_scalar_field(enc, num, kind, val)
        actual_kind = kind == :enum ? :sint32 : kind
        Message::Codec.write_scalar_field(enc, num, actual_kind, val)
      end

      def write_collection_item(enc, kind, val, enum_desc, deterministic:, depth:)
        if kind == :message
          enc.begin_container
          marshal_to(val, enc, deterministic: deterministic, depth: depth + 1)
          enc.end_container
          return
        end
        if kind == :enum
          int_val = val.is_a?(Integer) ? val : (enum_desc.lookup_name(val) || 0)
          enc.write_sint32_raw(int_val)
          return
        end
        Message::Codec.write_collection_item(enc, kind, val, deterministic: deterministic, depth: depth)
      end

      def read_scalar(dec, kind)
        actual_kind = kind == :enum ? :sint32 : kind
        Message::Codec.read_scalar(dec, actual_kind)
      end

      def read_map_key(dec, kind)
        Message::Codec.read_map_key(dec, kind)
      end

      def read_collection_item(dec, kind, sub_desc)
        return dec.read_bool_byte if kind == :bool

        if kind == :message
          sub_dec = dec.read_sub_message_decoder
          child = sub_desc.msgclass.new
          decode_into(sub_dec, child, merge: false)
          return child
        end
        read_scalar(dec, kind)
      end
    end
  end
end
