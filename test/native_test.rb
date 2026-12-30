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

  class RaisingNumeric < Numeric
    def to_f
      raise "boom from to_f"
    end
  end

  def test_invalid_bignum_and_non_numeric_encode_does_not_poison_refcell
    skip "native extension not loaded" unless OmniBuf.native?

    # Overflow Bignum in uint64
    p1 = OmniBufConformance::PeerUpdate.new(sequence: 1 << 80)
    assert_raises(OmniBuf::EncodeError) { p1.to_omnibuf }

    # Negative Bignum in uint64
    p2 = OmniBufConformance::PeerUpdate.new(sequence: -(1 << 80))
    assert_raises(OmniBuf::EncodeError) { p2.to_omnibuf }

    # Overflow Bignum in sint32
    p3 = OmniBufConformance::PeerUpdate.new(rssi_dbm: 1 << 80)
    assert_raises(OmniBuf::EncodeError) { p3.to_omnibuf }

    # Non-numeric in float32 / float64
    p4 = OmniBufConformance::PeerUpdate.new(cpu_load: "not-a-float")
    assert_raises(OmniBuf::EncodeError) { p4.to_omnibuf }

    # Custom Numeric whose #to_f raises
    p5 = OmniBufConformance::PeerUpdate.new(cpu_load: RaisingNumeric.new)
    assert_raises(OmniBuf::EncodeError) { p5.to_omnibuf }

    # Valid encode immediately after errors on the same thread must succeed without RefCell borrow panic
    good = OmniBufConformance::PeerUpdate.new(asn: 64_512, router_id: "ok", sequence: (1 << 64) - 1, cpu_load: 0.5)
    wire = good.to_omnibuf
    decoded = OmniBufConformance::PeerUpdate.unmarshal(wire)
    assert_equal 64_512, decoded.asn
    assert_equal "ok", decoded.router_id
    assert_equal((1 << 64) - 1, decoded.sequence)
  end

  def test_wrong_submessage_class_rejected
    skip "native extension not loaded" unless OmniBuf.native?

    wrong_msg = OmniBufConformance::PeerUpdate.new(
      asn: 1,
      location: OmniBufConformance::Neighbor.new(peer_asn: 3356, router: "r1")
    )
    assert_raises(OmniBuf::EncodeError) { wrong_msg.to_omnibuf }

    wrong_scalar = OmniBufConformance::PeerUpdate.new(asn: 1, location: "not-a-location")
    assert_raises(OmniBuf::EncodeError) { wrong_scalar.to_omnibuf }

    wrong_array_elem = OmniBufConformance::PeerUpdate.new(
      asn: 1,
      neighbors: [OmniBufConformance::Location.new(city: "NYC")]
    )
    assert_raises(OmniBuf::EncodeError) { wrong_array_elem.to_omnibuf }
  end

  def test_gc_stress_and_compact_during_native_decode_and_splice
    skip "native extension not loaded" unless OmniBuf.native?

    peer = OmniBufConformance::PeerUpdate.new(
      asn: 64_512,
      router_id: "edge-rtr-fra01.core.backbone.net",
      active: true,
      uptime_sec: 1_849_203,
      rssi_dbm: -62,
      cpu_load: 0.42875,
      tags: %w[tier1 ebgp eu-central prod],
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
    expected_wire = peer.to_omnibuf
    expected_decoded = OmniBuf.with_pure_ruby { OmniBufConformance::PeerUpdate.unmarshal(expected_wire) }

    prev_stress = GC.stress
    begin
      GC.stress = true
      # Pass fresh unrooted String copy so GC/compaction can run mid-decode and mid-splice
      decoded = OmniBufConformance::PeerUpdate.unmarshal(expected_wire.dup)
      assert_equal expected_decoded, decoded

      view = OmniBuf::Opaque.new(expected_wire.dup)
      loc = view.opaque_submessage(9)
      assert_equal "Frankfurt", loc.get_string(3)

      view.splice_field(11, :uint64, 42)
      spliced = view.marshal
      if GC.respond_to?(:verify_compaction_references)
        GC.verify_compaction_references(expand_heap: true, toward: :empty)
      elsif GC.respond_to?(:compact)
        GC.compact
      end
      assert_equal 42, OmniBufConformance::PeerUpdate.unmarshal(spliced).sequence
      # Cached class handles (DecodeError, EncodeError, Opaque) must remain pinned after compaction
      assert_raises(OmniBuf::DecodeError) { OmniBufConformance::PeerUpdate.unmarshal("\xFF".b) }
      assert_raises(OmniBuf::EncodeError) { OmniBufConformance::PeerUpdate.new(sequence: 1 << 80).to_omnibuf }
      post_view = OmniBuf::Opaque.new(spliced)
      assert_equal "Frankfurt", post_view.opaque_submessage(9).get_string(3)
    ensure
      GC.stress = prev_stress
    end
  end

  def test_large_uint32_array_prefix_varint_regression
    skip "native extension not loaded" unless OmniBuf.native?

    # Values > 536,870,911 encode as 9-byte Prefix-Varints. Counts around 220..400 sit between
    # 2048/9 (~227) and 2048/5 (~409), exercising the C fast-path stack-buffer sizing guard.
    [220, 228, 300, 380, 500].each do |count|
      vals = Array.new(count) { |i| 536_870_912 + (i * 1_000_003) }
      vals[-1] = 0xFFFF_FFFF
      peer = OmniBufConformance::PeerUpdate.new(
        asn: 64_512,
        router_id: "rtr-#{count}",
        prefixes: vals,
        sequence: 9_876_543_210
      )

      # Call twice so the second call hits the C fast path with cached schema_id.
      first_wire = peer.to_omnibuf
      second_wire = peer.to_omnibuf
      pure_wire = OmniBuf.with_pure_ruby { peer.to_omnibuf }

      assert_equal pure_wire, first_wire
      assert_equal pure_wire, second_wire

      decoded = OmniBufConformance::PeerUpdate.unmarshal(second_wire)
      assert_equal vals, decoded.prefixes
      assert_equal 64_512, decoded.asn
      assert_equal 9_876_543_210, decoded.sequence
    end
  end

  def test_fast_copy_and_leaf_submessage_edge_lengths
    skip "native extension not loaded" unless OmniBuf.native?

    # Cover every branch of ob_fast_copy (0, 1, 2..3, 4..7, 8..15, 16..31, 32..64, >64, deferred >=2048).
    lengths = [0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 128, 2048, 4096]
    lengths.each do |len|
      str = ("a".."z").cycle.take(len).join
      loc = OmniBufConformance::Location.new(
        region: str,
        datacenter: "dc-#{len}",
        city: "c",
        rack: len,
        latitude: 1.5,
        longitude: -2.25
      )
      nb = OmniBufConformance::Neighbor.new(
        peer_asn: 3356,
        router: str,
        latency_us: 850,
        established: len.even?
      )
      peer = OmniBufConformance::PeerUpdate.new(
        asn: 64_512,
        router_id: str,
        tags: [str],
        location: loc,
        neighbors: [nb]
      )

      # Prime schema_id then exercise C fast path on both top-level leaf and nested message.
      loc.to_omnibuf
      assert_equal OmniBuf.with_pure_ruby { loc.to_omnibuf }, loc.to_omnibuf

      peer.to_omnibuf
      wire = peer.to_omnibuf
      assert_equal OmniBuf.with_pure_ruby { peer.to_omnibuf }, wire
      decoded = OmniBufConformance::PeerUpdate.unmarshal(wire)
      assert_equal str, decoded.router_id
      assert_equal str, decoded.location.region
      assert_equal str, decoded.neighbors.first.router
    end
  end
end
