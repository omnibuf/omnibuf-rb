# frozen_string_literal: true

require_relative "test_helper"
require "google/protobuf/descriptor_pb"
require "omnibuf/bench/peer_pb"
require "omnibuf/conformance/editions_2023_pb"

class ProtoCodecTest < Minitest::Test
  def test_peer_update_proto_round_trip_and_cross_decode_with_dsl
    pb = Omnibuf::Bench::PeerUpdate.new(
      asn: 64_512,
      router_id: "edge-rtr-fra01.core.backbone.net",
      active: true,
      uptime_sec: 1_849_203,
      rssi_dbm: -62,
      cpu_load: 0.42875,
      tags: %w[tier1 ebgp],
      prefixes: [167_772_160, 172_032_000],
      location: Omnibuf::Bench::Location.new(
        region: "eu-central-1",
        datacenter: "FRA-Equinix-FR5",
        city: "Frankfurt",
        rack: 42,
        latitude: 50.1109,
        longitude: 8.6821
      ),
      neighbors: [
        Omnibuf::Bench::Neighbor.new(peer_asn: 3356, router: "ae0.fra1.level3.net", latency_us: 850, established: true)
      ],
      sequence: 9_876_543_210
    )

    wire = OmniBuf.marshal(pb, deterministic: true, self_describing: true)
    decoded_pb = OmniBuf.unmarshal(wire, Omnibuf::Bench::PeerUpdate)
    assert_equal pb.asn, decoded_pb.asn
    assert_equal pb.router_id, decoded_pb.router_id
    assert_equal pb.rssi_dbm, decoded_pb.rssi_dbm
    assert_equal pb.location.city, decoded_pb.location.city
    assert_equal pb.sequence, decoded_pb.sequence

    # Cross-decode into declarative Ruby DSL class
    decoded_dsl = OmniBuf.unmarshal(wire, OmniBufConformance::PeerUpdate)
    assert_equal 64_512, decoded_dsl.asn
    assert_equal "Frankfurt", decoded_dsl.location.city
  end

  def test_editions_2023_explicit_presence_and_open_enum
    ed = Omnibuf::Conformance::TestEditions2023.new(
      explicit_int: 0,
      explicit_bool: false,
      explicit_string: "",
      status: 777,
      delimited_child: Omnibuf::Conformance::Editions2023Child.new(id: 5, note: "delim"),
      choice_int: -42
    )

    wire = OmniBuf.marshal(ed, deterministic: true)
    decoded = OmniBuf.unmarshal(wire, Omnibuf::Conformance::TestEditions2023)

    assert decoded.has_explicit_int?
    assert_equal 0, decoded.explicit_int
    assert decoded.has_explicit_bool?
    assert_equal false, decoded.explicit_bool
    assert decoded.has_explicit_string?
    assert_equal "", decoded.explicit_string
    assert_equal 777, decoded.status
    assert_equal "delim", decoded.delimited_child.note
    assert_equal(-42, decoded.choice_int)
  end
end
