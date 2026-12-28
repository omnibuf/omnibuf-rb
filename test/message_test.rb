# frozen_string_literal: true

require_relative "test_helper"

class OneofSample
  include OmniBuf::Message

  message_name "OneofSample"
  field 1, :id, :uint32
  oneof :payload do
    field 2, :code, :sint32
    field 3, :note, :string
    field 4, :child, :message, class_name: OmniBufConformance::AllTypesSubMsg
  end
end

class MessageTest < Minitest::Test
  def test_peer_update_round_trip_and_self_describing
    peer = OmniBufConformance::PeerUpdate.new(
      asn: 64_512,
      router_id: "edge-rtr-fra01.core.backbone.net",
      active: true,
      uptime_sec: 1_849_203,
      rssi_dbm: -62,
      cpu_load: 0.42875,
      tags: %w[tier1 ebgp eu-central],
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
    )

    wire = peer.to_omnibuf(deterministic: true, self_describing: true)
    meta = OmniBuf.read_field0_schema_meta(wire)
    assert_equal "PeerUpdate", meta.type_name
    assert_equal "router_id", meta.fields[2]
    assert_equal "city", meta.children[9].fields[3]

    decoded = OmniBufConformance::PeerUpdate.unmarshal(wire)
    assert_equal peer.asn, decoded.asn
    assert_equal peer.router_id, decoded.router_id
    assert_equal peer.rssi_dbm, decoded.rssi_dbm
    assert_equal peer.location.city, decoded.location.city
    assert_equal 1, decoded.neighbors.length
    assert_equal 3356, decoded.neighbors[0].peer_asn
    assert_equal peer.sequence, decoded.sequence
  end

  def test_oneof_dsl_switching_and_last_wins
    m = OneofSample.new(id: 7, code: -12)
    assert_equal :code, m.payload_case
    assert_equal(-12, m.code)

    m.note = "hello"
    assert_equal :note, m.payload_case
    assert_equal "hello", m.note
    assert_equal 0, m.code

    decoded = OneofSample.unmarshal(m.to_omnibuf)
    assert_equal 7, decoded.id
    assert_equal :note, decoded.payload_case
    assert_equal "hello", decoded.note
    assert_equal 0, decoded.code

    # Concatenated oneof wire: later member wins
    w1 = OneofSample.new(id: 7, code: -99).to_omnibuf
    w2 = OneofSample.new(note: "winner").to_omnibuf
    merged = OneofSample.unmarshal(w1 + w2)
    assert_equal :note, merged.payload_case
    assert_equal "winner", merged.note
    assert_equal 0, merged.code
  end

  def test_unmarshal_into_resets_stale_fields_by_default
    stale = OmniBufConformance::Location.new(region: "stale", city: "stale-city", rack: 99)
    fresh_wire = OmniBufConformance::Location.new(city: "Berlin").to_omnibuf

    stale.unmarshal_into(fresh_wire, merge: false)
    assert_equal "", stale.region
    assert_equal "Berlin", stale.city
    assert_equal 0, stale.rack
  end

  def test_recursive_tree_self_describing_respects_depth_cap
    leaf = OmniBufConformance::TreeNode.new(id: 20, name: "node-20")
    cur = leaf
    19.downto(1) do |i|
      cur = OmniBufConformance::TreeNode.new(id: i, name: "node-#{i}", primary: cur)
    end

    wire = cur.to_omnibuf(self_describing: true)
    blind = OmniBuf.decode_blind(wire)
    assert_equal "node-1", blind["name"]
    assert_equal "node-2", blind["primary"]["name"]
  end
end
