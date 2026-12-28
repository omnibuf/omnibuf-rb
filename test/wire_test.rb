# frozen_string_literal: true

require_relative "test_helper"

class WireTest < Minitest::Test
  def test_prefix_varint_boundaries
    boundaries = [
      [0, 1],
      [1, 1],
      [127, 1],
      [128, 2],
      [16_383, 2],
      [16_384, 4],
      [536_870_911, 4],
      [536_870_912, 9],
      [OmniBuf::Wire::UINT64_MAX, 9]
    ]

    boundaries.each do |val, expected_width|
      encoded = OmniBuf::Wire.encode_varint(val)
      assert_equal expected_width, encoded.bytesize, "width mismatch for #{val}"
      assert_equal expected_width, OmniBuf::Wire.varint_size(val)
      decoded, next_pos = OmniBuf::Wire.decode_varint(encoded)
      assert_equal val, decoded
      assert_equal expected_width, next_pos
    end
  end

  def test_rejects_all_reserved_prefix_varint_markers
    (1..255).each do |b|
      next unless (b & 0x07) == 0

      assert_equal 0, OmniBuf::Wire::TZCNT_WIDTH_TABLE[b]
      buf = [b, 0, 0, 0, 0, 0, 0, 0, 0].pack("C*")
      assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.decode_varint(buf) }
    end
  end

  def test_accepts_overlong_varints
    # 0 encoded as 2-byte, 4-byte, and 9-byte prefix-varints
    ["\x02\x00".b, "\x04\x00\x00\x00".b, ("\x00" * 9).b].each do |raw|
      val, next_pos = OmniBuf::Wire.decode_varint(raw)
      assert_equal 0, val
      assert_equal raw.bytesize, next_pos
    end
  end

  def test_zigzag32_and_zigzag64_round_trip
    [-2_147_483_648, -1000, -1, 0, 1, 1000, 2_147_483_647].each do |n|
      u = OmniBuf::Wire.encode_zigzag32(n)
      assert_equal n, OmniBuf::Wire.decode_zigzag32(u)
    end

    [OmniBuf::Wire::INT64_MIN, -1_000_000_000_000, -1, 0, 1, 1_000_000_000_000, OmniBuf::Wire::INT64_MAX].each do |n|
      u = OmniBuf::Wire.encode_zigzag64(n)
      assert_equal n, OmniBuf::Wire.decode_zigzag64(u)
    end
  end

  def test_field0_requires_wire_sub_msg
    assert_equal "\x19".b, OmniBuf::Wire.encode_tag(0, OmniBuf::Wire::WIRE_SUB_MSG)
    assert_raises(OmniBuf::EncodeError) { OmniBuf::Wire.encode_tag(0, OmniBuf::Wire::WIRE_UINT) }

    bad_tag = OmniBuf::Wire.encode_varint((0 << 4) | OmniBuf::Wire::WIRE_STRING)
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.decode_tag(bad_tag) }
  end

  def test_strict_utf8_validation
    assert OmniBuf::Wire.valid_utf8?("hello 🚀 日本語")
    assert OmniBuf::Wire.valid_utf8?("")

    # Overlong 2-byte NUL (C0 80), lone UTF-16 surrogate (ED A0 80), > U+10FFFF (F4 90 80 80), truncated 3-byte
    invalid_sequences = [
      "\xC0\x80".b,
      "\xED\xA0\x80".b,
      "\xED\xBF\xBF".b,
      "\xF4\x90\x80\x80".b,
      "\xE2\x82".b,
      "\xFF".b
    ]

    invalid_sequences.each do |seq|
      refute OmniBuf::Wire.valid_utf8?(seq), "expected invalid UTF-8 for #{seq.unpack1("H*")}"
      assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.decode_utf8_slice(seq, 0, seq.bytesize) }
    end
  end

  def test_fixed_and_float_little_endian_primitives
    assert_equal 0xDEADBEEF, OmniBuf::Wire.decode_fixed32(OmniBuf::Wire.encode_fixed32(0xDEADBEEF)).first
    assert_equal(-42, OmniBuf::Wire.decode_sfixed32(OmniBuf::Wire.encode_sfixed32(-42)).first)
    assert_equal 0xCAFEBABEDEADBEEF,
                 OmniBuf::Wire.decode_fixed64(OmniBuf::Wire.encode_fixed64(0xCAFEBABEDEADBEEF)).first
    assert_equal(-9_000_000_000_000,
                 OmniBuf::Wire.decode_sfixed64(OmniBuf::Wire.encode_sfixed64(-9_000_000_000_000)).first)

    f32 = OmniBuf::Wire.decode_float32(OmniBuf::Wire.encode_float32(-0.0)).first
    assert_equal "\x00\x00\x00\x80".b, [f32].pack("e")

    f64 = OmniBuf::Wire.decode_float64(OmniBuf::Wire.encode_float64(-0.0)).first
    assert_equal "\x00\x00\x00\x00\x00\x00\x00\x80".b, [f64].pack("E")
  end

  def test_rejects_wire_extended_zero_length
    # Field #1, WireExtended (15), length = 0 (varint 0x01)
    pkt = OmniBuf::Wire.encode_tag(1, OmniBuf::Wire::WIRE_EXTENDED) + OmniBuf::Wire.encode_varint(0)
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(pkt) }
  end

  def test_rejects_non_canonical_bool_in_array_and_map
    # WireArray of BOOL_FALSE with byte 0x02
    enc = OmniBuf::Encoder.new
    enc.write_tag(1, OmniBuf::Wire::WIRE_ARRAY)
    enc.begin_container
    enc.write_byte(OmniBuf::Wire::WIRE_BOOL_FALSE)
    enc.write_varint(1)
    enc.write_byte(2)
    enc.end_container
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(enc.finish) }

    # WireMap with BOOL_FALSE value byte 0x02
    enc2 = OmniBuf::Encoder.new
    enc2.write_tag(1, OmniBuf::Wire::WIRE_MAP)
    enc2.begin_container
    enc2.write_byte(OmniBuf::Wire::WIRE_UINT)
    enc2.write_byte(OmniBuf::Wire::WIRE_BOOL_FALSE)
    enc2.write_varint(1)
    enc2.write_varint(1)
    enc2.write_byte(2)
    enc2.end_container
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(enc2.finish) }
  end

  def test_rejects_trailing_bytes_when_collection_count_is_zero
    enc = OmniBuf::Encoder.new
    enc.write_tag(1, OmniBuf::Wire::WIRE_ARRAY)
    enc.begin_container
    enc.write_byte(OmniBuf::Wire::WIRE_UINT)
    enc.write_varint(0)
    enc.write_byte(0xAA)
    enc.end_container
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(enc.finish) }

    enc2 = OmniBuf::Encoder.new
    enc2.write_tag(1, OmniBuf::Wire::WIRE_MAP)
    enc2.begin_container
    enc2.write_byte(OmniBuf::Wire::WIRE_STRING)
    enc2.write_byte(OmniBuf::Wire::WIRE_UINT)
    enc2.write_varint(0)
    enc2.write_byte(0xBB)
    enc2.end_container
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(enc2.finish) }
  end

  def test_enforces_max_nesting_depth_and_decode_options
    # Nest 33 levels of submessages (exceeds MaxNestingDepth = 32)
    pkt = "".b
    33.times do
      pkt = OmniBuf::Wire.encode_tag(1, OmniBuf::Wire::WIRE_SUB_MSG) + OmniBuf::Wire.encode_varint(pkt.bytesize) + pkt
    end
    assert_raises(OmniBuf::DecodeError) { OmniBuf::Wire.validate_message(pkt) }

    # Custom tighter DecodeOptions limit
    shallow = OmniBuf::Wire.encode_tag(1, OmniBuf::Wire::WIRE_SUB_MSG) +
              OmniBuf::Wire.encode_varint(2) +
              OmniBuf::Wire.encode_tag(1, OmniBuf::Wire::WIRE_SUB_MSG) +
              OmniBuf::Wire.encode_varint(0)
    opts = OmniBuf::DecodeOptions.new(max_depth: 1)
    assert_raises(OmniBuf::DecodeError) { OmniBuf.decode_blind(shallow, options: opts) }

    # Element budget limit
    enc = OmniBuf::Encoder.new
    enc.write_tag(1, OmniBuf::Wire::WIRE_ARRAY)
    enc.begin_container
    enc.write_byte(OmniBuf::Wire::WIRE_UINT)
    enc.write_varint(10)
    10.times { |i| enc.write_varint(i) }
    enc.end_container
    budget_opts = OmniBuf::DecodeOptions.new(max_elements: 5)
    assert_raises(OmniBuf::DecodeError) { OmniBuf.decode_blind(enc.finish, options: budget_opts) }
  end
end
