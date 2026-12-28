# frozen_string_literal: true

require "omnibuf"

module OmniBufConformance
  class ConformanceFrameRequest
    include OmniBuf::Message

    message_name "ConformanceRequest"
    field 1, :test_name, :string
    field 2, :message_type, :string
    field 3, :tier, :uint32
    field 4, :requested_output_format, :uint32
    field 5, :omnibuf_payload, :bytes
    field 6, :json_payload, :string
    field 7, :self_describing, :bool
    field 8, :test_opaque_splice, :bool
    field 9, :test_opaque_splice_shrink, :bool
  end

  class ConformanceFrameResponse
    include OmniBuf::Message

    message_name "ConformanceResponse"
    field 1, :parse_error, :string
    field 2, :serialize_error, :string
    field 3, :runtime_error, :string
    field 4, :skipped, :string
    field 5, :omnibuf_payload, :bytes
    field 6, :json_payload, :string
  end

  class Location
    include OmniBuf::Message

    message_name "Location"
    field 1, :region, :string
    field 2, :datacenter, :string
    field 3, :city, :string
    field 4, :rack, :uint32
    field 5, :latitude, :float32
    field 6, :longitude, :float32
  end

  class Neighbor
    include OmniBuf::Message

    message_name "Neighbor"
    field 1, :peer_asn, :uint32
    field 2, :router, :string
    field 3, :latency_us, :uint32
    field 4, :established, :bool
  end

  class PeerUpdate
    include OmniBuf::Message

    message_name "PeerUpdate"
    field 1, :asn, :uint32
    field 2, :router_id, :string
    field 3, :active, :bool
    field 4, :uptime_sec, :uint64
    field 5, :rssi_dbm, :sint32
    field 6, :cpu_load, :float64
    field 7, :tags, :array, of: :string
    field 8, :prefixes, :array, of: :uint32
    field 9, :location, :message, class_name: Location
    field 10, :neighbors, :array, of: :message, class_name: Neighbor
    field 11, :sequence, :uint64
  end

  class AllTypesSubMsg
    include OmniBuf::Message

    message_name "AllTypesSubMsg"
    field 1, :id, :uint32
    field 2, :label, :string
    field 3, :flag, :bool
    field 4, :score, :sint64
  end

  class TestAllTypes
    include OmniBuf::Message

    message_name "TestAllTypes"
    field 1, :f1_uint32, :uint32
    field 2, :f2_uint64, :uint64
    field 3, :f3_sint32, :sint32
    field 4, :f4_sint64, :sint64
    field 5, :f5_bool, :bool
    field 6, :f6_string, :string
    field 7, :f7_bytes, :bytes
    field 8, :f8_sub_msg, :message, class_name: AllTypesSubMsg
    field 9, :f9_string_arr, :array, of: :string
    field 10, :f10_uint32_arr, :array, of: :uint32
    field 11, :f11_sub_msg_arr, :array, of: :message, class_name: AllTypesSubMsg
    field 12, :f12_map_str_uint, :map, key: :string, value: :uint64
    field 13, :f13_float32, :float32
    field 14, :f14_float64, :float64
    field 15, :f15_fixed32, :fixed32
    field 16, :f16_fixed64, :fixed64
    field 20, :f20_overflow_str, :string
  end

  class TreeNode
    include OmniBuf::Message

    message_name "TreeNode"
    field 1, :id, :uint32
    field 2, :name, :string
    field 3, :weight, :sint64
    field 4, :primary, :message, class_name: :self
    field 5, :children, :array, of: :message, class_name: :self, omit_empty: false
    field 6, :branches, :array, of: :message, class_name: :self, omit_empty: false
    field 7, :labels, :map, key: :string, value: :uint64, omit_empty: false
  end

  class NestedNIC
    include OmniBuf::Message

    message_name "NestedNIC"
    field 1, :if_index, :uint32
    field 2, :mac, :string
    field 3, :ips, :array, of: :uint32
  end

  class NestedServer
    include OmniBuf::Message

    message_name "NestedServer"
    field 1, :server_id, :uint32
    field 2, :hostname, :string
    field 3, :nics, :array, of: :message, class_name: NestedNIC
  end

  class NestedRack
    include OmniBuf::Message

    message_name "NestedRack"
    field 1, :rack_id, :uint32
    field 2, :zone, :string
    field 3, :servers, :array, of: :message, class_name: NestedServer
  end

  class NestedCluster
    include OmniBuf::Message

    message_name "NestedCluster"
    field 1, :cluster_name, :string
    field 2, :racks, :array, of: :message, class_name: NestedRack
    field 3, :epoch, :uint64
  end
end
