# frozen_string_literal: true

module OmniBuf
  # Declarative DSL for plain Ruby classes and structs.
  #
  # Example:
  #   class PeerUpdate
  #     include OmniBuf::Message
  #
  #     field 1, :asn, :uint32
  #     field 2, :router_id, :string
  #     field 5, :rssi_dbm, :sint32
  #     field 7, :tags, :array, of: :string
  #     field 9, :location, :message, class_name: Location
  #     field 12, :labels, :map, key: :string, value: :uint64
  #     oneof :choice do
  #       field 14, :choice_int, :sint32
  #       field 15, :choice_text, :string
  #     end
  #   end
  module Message
    module Kind
      KINDS = {
        uint32: :uint32,
        uint64: :uint64,
        uint: :uint64,
        sint32: :sint32,
        int32: :sint32,
        enum: :sint32,
        sint64: :sint64,
        sint: :sint64,
        int64: :sint64,
        bool: :bool,
        fixed32: :fixed32,
        fixed64: :fixed64,
        sfixed32: :sfixed32,
        sfixed64: :sfixed64,
        float: :float32,
        float32: :float32,
        double: :float64,
        float64: :float64,
        string: :string,
        bytes: :bytes,
        submsg: :message,
        message: :message,
        array: :array,
        map: :map
      }.freeze

      WIRE_TYPES = {
        uint32: Wire::WIRE_UINT,
        uint64: Wire::WIRE_UINT,
        sint32: Wire::WIRE_SINT,
        sint64: Wire::WIRE_SINT,
        bool: Wire::WIRE_BOOL_FALSE,
        fixed32: Wire::WIRE_FIXED32,
        fixed64: Wire::WIRE_FIXED64,
        sfixed32: Wire::WIRE_SFIXED32,
        sfixed64: Wire::WIRE_SFIXED64,
        float32: Wire::WIRE_FLOAT32,
        float64: Wire::WIRE_FLOAT64,
        string: Wire::WIRE_STRING,
        bytes: Wire::WIRE_BYTES,
        message: Wire::WIRE_SUB_MSG,
        array: Wire::WIRE_ARRAY,
        map: Wire::WIRE_MAP
      }.freeze

      module_function

      def normalize(kind)
        key = kind.to_sym
        KINDS.fetch(key) { raise EncodeError, "omnibuf: unknown wire kind #{kind.inspect}" }
      end

      def to_wire_type(kind)
        WIRE_TYPES.fetch(normalize(kind))
      end

      def default_value(kind)
        case kind
        when :uint32, :uint64, :sint32, :sint64, :fixed32, :fixed64, :sfixed32, :sfixed64
          0
        when :bool
          false
        when :float32, :float64
          0.0
        when :string
          "".encode(Encoding::UTF_8)
        when :bytes
          "".b
        when :array
          []
        when :map
          {}
        when :message
          nil
        end
      end
    end

    FieldDef = Struct.new(
      :number,
      :attr_name,
      :wire_name,
      :slot_index,
      :kind,
      :wire_type,
      :elem_kind,
      :elem_wire_type,
      :key_kind,
      :key_wire_type,
      :val_kind,
      :val_wire_type,
      :message_class_ref,
      :owner_class,
      :omit_empty,
      :oneof,
      keyword_init: true
    ) do
      def message_class
        return nil if message_class_ref.nil?
        return owner_class if message_class_ref == :self
        return message_class_ref.call if message_class_ref.respond_to?(:call)
        return Object.const_get(message_class_ref) if message_class_ref.is_a?(String)

        message_class_ref
      end
    end

    module Codec
      module_function

      def marshal(msg, deterministic: true, self_describing: false)
        if OmniBuf.native?
          schema_id = msg.class.omnibuf_native_schema_id
          if schema_id
            body = Native.encode_schema(schema_id, msg, deterministic)
            return body unless self_describing

            return schema_meta_for_value(msg, 1).encode(deterministic: true) << body
          end
        end
        marshal_pure(msg, deterministic: deterministic, self_describing: self_describing)
      end

      def marshal_pure(msg, deterministic: true, self_describing: false)
        enc = Encoder.new
        schema_meta_for_value(msg, 1).write_to(enc, deterministic: true) if self_describing
        marshal_to(msg, enc, deterministic: deterministic, depth: 0)
        enc.finish
      end

      def marshal_to(msg, enc, deterministic: true, depth: 0)
        if depth > Wire::MAX_NESTING_DEPTH
          raise EncodeError, "omnibuf: encode nesting depth #{depth} exceeds maximum #{Wire::MAX_NESTING_DEPTH}"
        end

        fields = msg.class.omnibuf_fields_ordered
        fields.each do |f|
          next if f.oneof && msg.oneof_case(f.oneof) != f.attr_name

          val = msg.omnibuf_read_field(f)
          num = f.number
          kind = f.kind

          case kind
          when :message
            next if val.nil?

            enc.write_tag(num, Wire::WIRE_SUB_MSG)
            enc.begin_container
            marshal_to(val, enc, deterministic: deterministic, depth: depth + 1)
            enc.end_container
          when :array
            next if val.nil? || (val.empty? && f.omit_empty)

            enc.write_tag(num, Wire::WIRE_ARRAY)
            enc.begin_container
            enc.write_byte(f.elem_wire_type)
            enc.write_varint(val.length)
            val.each do |item|
              write_collection_item(enc, f.elem_kind, item, deterministic: deterministic, depth: depth + 1)
            end
            enc.end_container
          when :map
            next if val.nil? || (val.empty? && f.omit_empty)

            entries = deterministic ? Encoder.sort_map_entries(val, f.key_wire_type) : val.to_a
            enc.write_tag(num, Wire::WIRE_MAP)
            enc.begin_container
            enc.write_byte(f.key_wire_type)
            enc.write_byte(f.val_wire_type)
            enc.write_varint(entries.length)
            entries.each do |k, v|
              write_collection_item(enc, f.key_kind, k, deterministic: deterministic, depth: depth + 1)
              write_collection_item(enc, f.val_kind, v, deterministic: deterministic, depth: depth + 1)
            end
            enc.end_container
          else
            next if val.nil?
            next if f.omit_empty && !f.oneof && zero_scalar?(kind, val)

            write_scalar_field(enc, num, kind, val)
          end
        end
      end

      def decode_into(dec, msg, merge: false)
        msg.reset_omnibuf_fields! unless merge
        by_number = msg.class.omnibuf_fields_by_number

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

          kind = f.kind
          if kind == :bool
            if wire_type == Wire::WIRE_BOOL_FALSE
              assign_decoded_field(msg, f, false)
            elsif wire_type == Wire::WIRE_BOOL_TRUE
              assign_decoded_field(msg, f, true)
            else
              dec.skip_unknown(wire_type)
            end
            next
          end

          if wire_type != f.wire_type
            dec.skip_unknown(wire_type)
            next
          end

          case kind
          when :message
            sub_dec = dec.read_sub_message_decoder
            cls = f.message_class
            raise DecodeError, "omnibuf: missing message class on field ##{field_num} (#{f.attr_name})" if cls.nil?

            existing = msg.omnibuf_read_field(f)
            if existing.is_a?(cls) && (!f.oneof || msg.oneof_case(f.oneof) == f.attr_name)
              decode_into(sub_dec, existing, merge: true)
            else
              child = cls.new
              decode_into(sub_dec, child, merge: false)
              assign_decoded_field(msg, f, child)
            end
          when :array
            arr_dec, _et, count = dec.read_array_header(f.elem_wire_type)
            arr = msg.omnibuf_read_field(f)
            arr = [] unless arr.is_a?(Array)
            cls = f.message_class
            count.times do
              arr << read_collection_item(arr_dec, f.elem_kind, cls)
            end
            arr_dec.assert_at_end("WireArray")
            msg.omnibuf_write_field(f, arr)
          when :map
            map_dec, _kt, _vt, count = dec.read_map_header(f.key_wire_type, f.val_wire_type)
            map = msg.omnibuf_read_field(f)
            map = {} unless map.is_a?(Hash)
            cls = f.message_class
            count.times do
              k = read_map_key(map_dec, f.key_kind)
              map[k] = read_collection_item(map_dec, f.val_kind, cls)
            end
            map_dec.assert_at_end("WireMap")
            msg.omnibuf_write_field(f, map)
          else
            assign_decoded_field(msg, f, read_scalar(dec, kind))
          end
        end
        msg
      end

      def assign_decoded_field(msg, f, val)
        if f.oneof
          msg.clear_oneof!(f.oneof, except: f.attr_name)
          msg.set_oneof_case!(f.oneof, f.attr_name)
        end
        msg.omnibuf_write_field(f, val)
      end

      def schema_meta_for_value(msg, schema_depth = 1)
        fields_map = {}
        children_map = {}
        # Each SchemaMeta.children hop adds +2 depth (children map + child SchemaMeta submsg);
        # leaf SchemaMeta.fields map adds +1 depth.
        can_expand = (schema_depth + 3) <= Wire::MAX_NESTING_DEPTH

        msg.class.omnibuf_fields_ordered.each do |f|
          fields_map[f.number] = f.wire_name
          next unless can_expand && !f.message_class_ref.nil?

          val = msg.omnibuf_read_field(f)
          case f.kind
          when :message
            children_map[f.number] = schema_meta_for_value(val, schema_depth + 2) if val.is_a?(Message)
          when :array
            next unless val.is_a?(Array)

            merged = nil
            val.each do |item|
              merged = SchemaMeta.merge(merged, schema_meta_for_value(item, schema_depth + 2)) if item.is_a?(Message)
            end
            children_map[f.number] = merged unless merged.nil?
          when :map
            next unless val.is_a?(Hash)

            merged = nil
            val.each_value do |item|
              merged = SchemaMeta.merge(merged, schema_meta_for_value(item, schema_depth + 2)) if item.is_a?(Message)
            end
            children_map[f.number] = merged unless merged.nil?
          end
        end

        SchemaMeta.new(type_name: msg.class.omnibuf_message_name, fields: fields_map, children: children_map)
      end

      def zero_scalar?(kind, val)
        case kind
        when :uint32, :uint64, :sint32, :sint64, :fixed32, :fixed64, :sfixed32, :sfixed64
          val == 0
        when :bool
          val == false
        when :float32
          val == 0.0 && [val.to_f].pack("e") == Wire::ZERO_FLOAT32_BYTES
        when :float64
          val == 0.0 && [val.to_f].pack("E") == Wire::ZERO_FLOAT64_BYTES
        when :string, :bytes
          val.empty?
        else
          false
        end
      end

      def write_scalar_field(enc, num, kind, val)
        case kind
        when :uint32 then enc.write_uint32_field(num, val)
        when :uint64 then enc.write_uint_field(num, val)
        when :sint32 then enc.write_sint32_field(num, val)
        when :sint64 then enc.write_sint_field(num, val)
        when :bool then enc.write_bool_field(num, val)
        when :fixed32 then enc.write_fixed32_field(num, val)
        when :fixed64 then enc.write_fixed64_field(num, val)
        when :sfixed32 then enc.write_sfixed32_field(num, val)
        when :sfixed64 then enc.write_sfixed64_field(num, val)
        when :float32 then enc.write_float32_field(num, val)
        when :float64 then enc.write_float64_field(num, val)
        when :string then enc.write_string_field(num, val)
        when :bytes then enc.write_bytes_field(num, val)
        else
          raise EncodeError, "omnibuf: unsupported scalar kind #{kind.inspect}"
        end
      end

      def write_collection_item(enc, kind, val, deterministic:, depth:)
        case kind
        when :uint32 then enc.write_varint(val & Wire::UINT32_MAX)
        when :uint64 then enc.write_varint(val)
        when :sint32 then enc.write_sint32_raw(val)
        when :sint64 then enc.write_sint_raw(val)
        when :bool then enc.write_byte(val ? 1 : 0)
        when :fixed32 then enc.write_fixed32_raw(val)
        when :sfixed32 then enc.write_sfixed32_raw(val)
        when :fixed64 then enc.write_fixed64_raw(val)
        when :sfixed64 then enc.write_sfixed64_raw(val)
        when :float32 then enc.write_float32_raw(val)
        when :float64 then enc.write_float64_raw(val)
        when :string then enc.write_raw_string_payload(val)
        when :bytes then enc.write_raw_bytes_payload(val)
        when :message
          enc.begin_container
          marshal_to(val, enc, deterministic: deterministic, depth: depth + 1)
          enc.end_container
        else
          raise EncodeError, "omnibuf: unsupported collection item kind #{kind.inspect}"
        end
      end

      def read_scalar(dec, kind)
        case kind
        when :uint32 then dec.read_uint32
        when :uint64 then dec.read_uint64
        when :sint32 then dec.read_sint32
        when :sint64 then dec.read_sint64
        when :fixed32 then dec.read_fixed32
        when :fixed64 then dec.read_fixed64
        when :sfixed32 then dec.read_sfixed32
        when :sfixed64 then dec.read_sfixed64
        when :float32 then dec.read_float32
        when :float64 then dec.read_float64
        when :string then dec.read_string
        when :bytes then dec.read_bytes
        else
          raise DecodeError, "omnibuf: unsupported scalar kind #{kind.inspect}"
        end
      end

      def read_map_key(dec, kind)
        case kind
        when :string then dec.read_string
        when :uint32 then dec.read_uint32
        when :uint64 then dec.read_uint64
        when :sint32 then dec.read_sint32
        when :sint64 then dec.read_sint64
        when :fixed32 then dec.read_fixed32
        when :fixed64 then dec.read_fixed64
        when :sfixed32 then dec.read_sfixed32
        when :sfixed64 then dec.read_sfixed64
        when :bool then dec.read_bool_byte
        else
          raise DecodeError, "omnibuf: unsupported map key kind #{kind.inspect}"
        end
      end

      def read_collection_item(dec, kind, message_class)
        return dec.read_bool_byte if kind == :bool

        if kind == :message
          raise DecodeError, "omnibuf: missing message class for message collection item" if message_class.nil?

          sub_dec = dec.read_sub_message_decoder
          child = message_class.new
          decode_into(sub_dec, child, merge: false)
          return child
        end
        read_scalar(dec, kind)
      end
    end

    def self.included(base)
      base.extend(ClassMethods)
      Native.install_message_allocator(base) if defined?(OmniBuf::NATIVE_AVAILABLE) && OmniBuf::NATIVE_AVAILABLE
    end

    module ClassMethods
      def message_name(name = nil)
        if name
          @omnibuf_message_name = name.to_s
        else
          omnibuf_message_name
        end
      end

      def omnibuf_message_name
        @omnibuf_message_name || name.to_s.split("::").last.to_s
      end

      def omnibuf_fields_by_number
        @omnibuf_fields_by_number ||= {}
      end

      def omnibuf_fields_by_name
        @omnibuf_fields_by_name ||= {}
      end

      def omnibuf_fields_ordered
        @omnibuf_fields_ordered ||= omnibuf_fields_by_number.values.sort_by(&:number)
      end

      def omnibuf_oneofs
        @omnibuf_oneofs ||= {}
      end

      def oneof(group_name, &)
        group_sym = group_name.to_sym
        omnibuf_oneofs[group_sym] ||= []
        prev = @current_oneof
        @current_oneof = group_sym
        instance_eval(&)

        define_method(:"#{group_sym}_case") do
          oneof_case(group_sym)
        end
      ensure
        @current_oneof = prev
      end

      def field(
        number,
        attr_name,
        type_kind,
        name: nil,
        of: nil,
        key: nil,
        value: nil,
        class_name: nil,
        type: nil,
        omit_empty: true
      )
        if !number.is_a?(Integer) || number < 1 || number > Wire::MAX_FIELD_NUMBER
          raise EncodeError, "omnibuf: field number #{number} out of range [1..#{Wire::MAX_FIELD_NUMBER}]"
        end
        if omnibuf_fields_by_number.key?(number)
          raise EncodeError, "omnibuf: duplicate field number ##{number} on #{self}"
        end

        attr_sym = attr_name.to_sym
        kind = Kind.normalize(type_kind)
        wire_type = Kind.to_wire_type(kind)

        elem_kind = of ? Kind.normalize(of) : nil
        elem_wire_type = elem_kind ? Kind.to_wire_type(elem_kind) : 0
        key_kind = key ? Kind.normalize(key) : nil
        key_wire_type = key_kind ? Kind.to_wire_type(key_kind) : 0
        val_kind = value ? Kind.normalize(value) : nil
        val_wire_type = val_kind ? Kind.to_wire_type(val_kind) : 0
        msg_ref = class_name || type
        oneof_group = @current_oneof

        slot_idx = (@omnibuf_slot_count ||= 0)
        @omnibuf_slot_count += 1
        Native.set_class_slot_count(self, @omnibuf_slot_count) if OmniBuf::NATIVE_AVAILABLE

        fdef = FieldDef.new(
          number: number,
          attr_name: attr_sym,
          wire_name: (name || attr_sym).to_s,
          slot_index: slot_idx,
          kind: kind,
          wire_type: wire_type,
          elem_kind: elem_kind,
          elem_wire_type: elem_wire_type,
          key_kind: key_kind,
          key_wire_type: key_wire_type,
          val_kind: val_kind,
          val_wire_type: val_wire_type,
          message_class_ref: msg_ref,
          owner_class: self,
          omit_empty: omit_empty,
          oneof: oneof_group
        )

        omnibuf_fields_by_number[number] = fdef
        omnibuf_fields_by_name[attr_sym] = fdef
        @omnibuf_fields_ordered = nil
        @omnibuf_native_schema_id = nil

        define_field_accessors(attr_sym, slot_idx, kind, oneof_group)
      end

      def define_field_accessors(attr_sym, slot_idx, kind, oneof_group)
        if oneof_group
          omnibuf_oneofs[oneof_group] << omnibuf_fields_by_name[attr_sym]
          if OmniBuf::NATIVE_AVAILABLE
            unless Native.define_slot_getter(self, attr_sym.to_s, slot_idx)
              define_method(attr_sym) { _omnibuf_get_slot(slot_idx) }
            end
            define_method(:"#{attr_sym}=") do |val|
              clear_oneof!(oneof_group, except: attr_sym)
              if val.nil?
                set_oneof_case!(oneof_group, nil)
                _omnibuf_set_slot(slot_idx, Kind.default_value(kind))
              else
                set_oneof_case!(oneof_group, attr_sym)
                _omnibuf_set_slot(slot_idx, val)
              end
            end
          else
            define_method(attr_sym) { instance_variable_get(:"@#{attr_sym}") }
            define_method(:"#{attr_sym}=") do |val|
              clear_oneof!(oneof_group, except: attr_sym)
              if val.nil?
                set_oneof_case!(oneof_group, nil)
                instance_variable_set(:"@#{attr_sym}", Kind.default_value(kind))
              else
                set_oneof_case!(oneof_group, attr_sym)
                instance_variable_set(:"@#{attr_sym}", val)
              end
            end
          end
        elsif OmniBuf::NATIVE_AVAILABLE
          unless Native.define_slot_getter(self, attr_sym.to_s, slot_idx)
            define_method(attr_sym) { _omnibuf_get_slot(slot_idx) }
          end
          unless Native.define_slot_setter(self, "#{attr_sym}=", slot_idx)
            define_method(:"#{attr_sym}=") { |val| _omnibuf_set_slot(slot_idx, val) }
          end
        else
          attr_accessor attr_sym
        end
      end

      def omnibuf_native_schema_id
        return @omnibuf_native_schema_id unless @omnibuf_native_schema_id.nil?
        return nil unless OmniBuf::NATIVE_AVAILABLE

        id = Native.reserve_schema(self)
        @omnibuf_native_schema_id = id

        specs = omnibuf_fields_ordered.map do |f|
          sub_id = nil
          if f.kind == :message || (f.kind == :array && f.elem_kind == :message) ||
             (f.kind == :map && f.val_kind == :message)
            sub_cls = f.message_class
            sub_id = sub_cls&.omnibuf_native_schema_id
          end
          {
            number: f.number,
            attr: f.attr_name.to_s,
            slot: f.slot_index,
            kind: f.kind.to_s,
            omit_empty: f.omit_empty,
            elem_kind: f.elem_kind&.to_s,
            key_kind: f.key_kind&.to_s,
            val_kind: f.val_kind&.to_s,
            sub_schema_id: sub_id,
            oneof: f.oneof
          }
        end
        Native.define_schema_fields(id, specs)
        id
      end

      def unmarshal(data, options: nil, max_depth: Wire::MAX_NESTING_DEPTH, max_elements: Wire::DEFAULT_MAX_ELEMENTS)
        if OmniBuf.native?
          md = options ? options.max_depth : max_depth
          me = options ? options.max_elements : max_elements
          if !options || options.validate_utf8
            schema_id = omnibuf_native_schema_id
            return Native.decode_schema(schema_id, data, md, me) if schema_id
          end
        end
        obj = new
        obj.unmarshal_into(data, merge: false, options: options, max_depth: max_depth, max_elements: max_elements)
      end
      alias _unmarshal_ruby unmarshal

      def decode_into(dec, obj, merge: false)
        Codec.decode_into(dec, obj, merge: merge)
      end
    end

    def initialize(**kwargs)
      reset_omnibuf_fields!
      kwargs.each do |k, v|
        public_send(:"#{k}=", v)
      end
    end

    def omnibuf_read_field(fdef)
      if OmniBuf::NATIVE_AVAILABLE
        _omnibuf_get_slot(fdef.slot_index)
      else
        instance_variable_get(:"@#{fdef.attr_name}")
      end
    end

    def omnibuf_write_field(fdef, val)
      if OmniBuf::NATIVE_AVAILABLE
        _omnibuf_set_slot(fdef.slot_index, val)
      else
        instance_variable_set(:"@#{fdef.attr_name}", val)
      end
    end

    def reset_omnibuf_fields!
      if OmniBuf::NATIVE_AVAILABLE
        _omnibuf_set_oneof_cases({}) unless self.class.omnibuf_oneofs.empty?
      else
        @omnibuf_oneof_cases = {}
      end
      self.class.omnibuf_fields_ordered.each do |f|
        omnibuf_write_field(f, Kind.default_value(f.kind))
      end
    end

    def oneof_case(group_name)
      cases = OmniBuf::NATIVE_AVAILABLE ? _omnibuf_get_oneof_cases : @omnibuf_oneof_cases
      cases&.[](group_name.to_sym)
    end

    def set_oneof_case!(group_name, attr_sym)
      if OmniBuf::NATIVE_AVAILABLE
        cases = _omnibuf_get_oneof_cases
        if cases.nil?
          cases = {}
          _omnibuf_set_oneof_cases(cases)
        end
        cases[group_name.to_sym] = attr_sym
      else
        (@omnibuf_oneof_cases ||= {})[group_name.to_sym] = attr_sym
      end
    end

    def clear_oneof!(group_name, except: nil)
      members = self.class.omnibuf_oneofs[group_name.to_sym] || []
      members.each do |f|
        next if f.attr_name == except

        omnibuf_write_field(f, Kind.default_value(f.kind))
      end
    end

    def to_omnibuf(deterministic: true, self_describing: false)
      if OmniBuf.native? && !self_describing
        schema_id = self.class.omnibuf_native_schema_id
        return Native.encode_schema(schema_id, self, deterministic) if schema_id
      end
      Codec.marshal(self, deterministic: deterministic, self_describing: self_describing)
    end
    alias marshal to_omnibuf
    alias _to_omnibuf_ruby to_omnibuf

    def unmarshal_into(
      data,
      merge: false,
      options: nil,
      max_depth: Wire::MAX_NESTING_DEPTH,
      max_elements: Wire::DEFAULT_MAX_ELEMENTS
    )
      if OmniBuf.native?
        md = options ? options.max_depth : max_depth
        me = options ? options.max_elements : max_elements
        if !options || options.validate_utf8
          schema_id = self.class.omnibuf_native_schema_id
          return Native.decode_into_schema(schema_id, self, data, merge, md, me) if schema_id
        end
      end
      bin = data.b
      dec = Decoder.new(
        bin, 0, bin.bytesize,
        max_depth: max_depth, max_elements: max_elements, options: options
      )
      Codec.decode_into(dec, self, merge: merge)
    end

    def ==(other)
      return false unless other.instance_of?(self.class)

      self.class.omnibuf_fields_ordered.all? do |f|
        omnibuf_read_field(f) == other.omnibuf_read_field(f)
      end
    end
  end
end
