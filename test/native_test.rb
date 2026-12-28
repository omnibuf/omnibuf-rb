# frozen_string_literal: true

require_relative "test_helper"

class NativeTest < Minitest::Test
  def test_native_and_pure_ruby_parity
    skip "native extension not loaded" unless OmniBuf.native?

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

    native_wire = peer.to_omnibuf
    pure_wire = OmniBuf.with_pure_ruby { peer.to_omnibuf }
    assert_equal pure_wire, native_wire

    native_decoded = OmniBufConformance::PeerUpdate.unmarshal(native_wire)
    pure_decoded = OmniBuf.with_pure_ruby { OmniBufConformance::PeerUpdate.unmarshal(native_wire) }
    assert_equal pure_decoded, native_decoded

    native_json = OmniBuf.decode_blind_json(native_wire)
    pure_json = OmniBuf.with_pure_ruby { OmniBuf.decode_blind_json(native_wire) }
    assert_equal pure_json, native_json

    native_spliced = begin
      v = OmniBuf::Opaque.new(native_wire)
      v.splice_field(11, :uint64, 9_876_543_211)
      v.marshal
    end
    pure_spliced = OmniBuf.with_pure_ruby do
      v = OmniBuf::Opaque.new(native_wire)
      v.splice_field(11, :uint64, 9_876_543_211)
      v.marshal
    end
    assert_equal pure_spliced, native_spliced
  end

  def test_with_pure_ruby_restores_native_state
    initial = OmniBuf.native?
    OmniBuf.with_pure_ruby do
      refute OmniBuf.native?
    end
    assert_equal initial, OmniBuf.native?
  end
end
