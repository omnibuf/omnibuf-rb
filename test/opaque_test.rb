# frozen_string_literal: true

require_relative "test_helper"

class OpaqueTest < Minitest::Test
  def build_sample_wire
    OmniBufConformance::PeerUpdate.new(
      asn: 64_512,
      router_id: "edge-rtr-fra01.core.backbone.net",
      active: true,
      uptime_sec: 1_849_203,
      rssi_dbm: -62,
      cpu_load: 0.42875,
      tags: %w[tier1 ebgp],
      prefixes: [167_772_160, 172_032_000],
      location: OmniBufConformance::Location.new(
        region: "eu-central-1",
        datacenter: "FRA-Equinix-FR5",
        city: "Frankfurt",
        rack: 42,
        latitude: 50.1109,
        longitude: 8.6821
      ),
      neighbors: [
        OmniBufConformance::Neighbor.new(peer_asn: 3356, router: "ae0.fra1.level3.net", latency_us: 850,
                                         established: true)
      ],
      sequence: 9_876_543_210
    ).to_omnibuf
  end

  def test_lazy_header_hop_and_nested_submessage
    wire = build_sample_wire
    view = OmniBuf::Opaque.new(wire)

    assert_equal 64_512, view.get_field(1, :uint32)
    assert_equal "edge-rtr-fra01.core.backbone.net", view.get_string(2)
    assert_equal true, view.get_bool(3)
    assert_equal(-62, view.get_sint32(5))
    assert_equal 9_876_543_210, view.get_uint64(11)

    loc = view.opaque_submessage(9)
    refute_nil loc
    assert_equal "Frankfurt", loc.get_string(3)
    assert_equal 42, loc.get_uint32(4)
  end

  def test_splice_field_grow_shrink_and_delete
    wire = build_sample_wire
    original_copy = wire.dup
    view = OmniBuf::Opaque.new(wire)

    # Grow string and increment sequence
    long_id = "edge-rtr-" * 30
    view.splice_field(2, :string, long_id)
    view.splice_field(11, :uint64, view.get_uint64(11) + 1)
    assert_equal long_id, view.get_string(2)
    assert_equal 9_876_543_211, view.get_uint64(11)

    spliced = view.marshal
    assert_equal original_copy, wire, "source packet must never be mutated"

    decoded = OmniBufConformance::PeerUpdate.unmarshal(spliced)
    assert_equal long_id, decoded.router_id
    assert_equal 9_876_543_211, decoded.sequence
    assert_equal "Frankfurt", decoded.location.city
    assert_equal 1, decoded.neighbors.length

    # Shrink and delete
    view2 = OmniBuf::Opaque.new(spliced)
    view2.splice_field(2, :string, "r")
    view2.delete_field(7)
    shrunk = view2.marshal
    assert_operator shrunk.bytesize, :<, spliced.bytesize

    decoded2 = OmniBufConformance::PeerUpdate.unmarshal(shrunk)
    assert_equal "r", decoded2.router_id
    assert_equal [], decoded2.tags
  end

  def test_splice_preserves_prefix_verbatim
    wire = build_sample_wire
    prefix = "\xDE\xAD\xBE\xEF".b
    view = OmniBuf::Opaque.new(wire)
    view.splice_field(1, :uint32, 99_999)
    out = view.marshal(prefix: prefix)

    assert_equal prefix, out.byteslice(0, 4)
    decoded = OmniBufConformance::PeerUpdate.unmarshal(out.byteslice(4, out.bytesize - 4))
    assert_equal 99_999, decoded.asn
  end
end
