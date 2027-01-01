# frozen_string_literal: true

require_relative "test_helper"

class BlindTest < Minitest::Test
  def test_trailing_field0_resolves_earlier_fields
    enc = OmniBuf::Encoder.new
    enc.write_uint32_field(1, 42)
    enc.write_string_field(2, "frankfurt")
    # Append Field #0 AFTER the data fields
    OmniBuf::SchemaMeta.new(type_name: "Node", fields: { 1 => "id", 2 => "city" }).write_to(enc)
    pkt = enc.finish

    decoded = OmniBuf.decode_blind(pkt)
    assert_equal({ "id" => 42, "city" => "frankfurt" }, decoded)

    json = OmniBuf.decode_blind_json(pkt)
    assert_equal '{"city":"frankfurt","id":42}', json
  end

  def test_rejects_field0_name_collision
    enc = OmniBuf::Encoder.new
    enc.write_uint32_field(1, 1)
    enc.write_uint32_field(2, 2)
    OmniBuf::SchemaMeta.new(fields: { 1 => "dup", 2 => "dup" }).write_to(enc)

    assert_raises(OmniBuf::DecodeError) { OmniBuf.decode_blind(enc.finish) }
  end

  def test_float_formatting_thresholds_and_negative_zero
    enc = OmniBuf::Encoder.new
    enc.write_float64_field(1, 1e-5)
    enc.write_float64_field(2, 1.5e7)
    enc.write_float64_field(3, -0.0)
    enc.write_float32_field(4, 3.4028234663852886e+38)
    pkt = enc.finish

    json = OmniBuf.decode_blind_json(pkt)
    assert_includes json, '"field_1":0.00001'
    assert_includes json, '"field_2":15000000'
    assert_includes json, '"field_3":-0'
    refute_includes json, "-0.0"
    assert_includes json, '"field_4":3.4028235e+38'
  end

  def test_float32_shortest_decimal_and_fixed_expansion
    enc = OmniBuf::Encoder.new
    enc.write_float32_field(1, [0xce8a5783].pack("V").unpack1("e"))
    enc.write_float32_field(2, [0x5a0e1bca].pack("V").unpack1("e"))
    enc.write_float32_field(3, [1e-6].pack("e").unpack1("e"))
    enc.write_float32_field(4, [1e11].pack("e").unpack1("e"))
    pkt = enc.finish

    expected = '{"field_1":-1160495500,"field_2":10000000000000000,"field_3":0.000001,"field_4":100000000000}'
    assert_equal expected, OmniBuf.decode_blind_json(pkt)
    assert_equal(expected, OmniBuf.with_pure_ruby { OmniBuf.decode_blind_json(pkt) })

    # Exact crucible regression payload containing field_13 = WireFloat32(0xce8a5783)
    crucible_pkt = ["620383578ace3ccb1b0a8c4cb58df7d6b631"].pack("H*")
    expected_crucible = '{"field_13":-1160495500,"field_1324950":3582286912342543500}'
    assert_equal expected_crucible, OmniBuf.decode_blind_json(crucible_pkt)
    assert_equal(expected_crucible, OmniBuf.with_pure_ruby { OmniBuf.decode_blind_json(crucible_pkt) })

    # Verify allow_nan: true preserves identical canonical float formatting in both native and pure Ruby
    enc_nan = OmniBuf::Encoder.new
    enc_nan.write_float32_field(1, [0xce8a5783].pack("V").unpack1("e"))
    enc_nan.write_float32_field(2, [0x5a0e1bca].pack("V").unpack1("e"))
    enc_nan.write_float32_field(3, Float::NAN)
    nan_pkt = enc_nan.finish
    expected_nan = '{"field_1":-1160495500,"field_2":10000000000000000,"field_3":null}'
    assert_equal expected_nan, OmniBuf.decode_blind_json(nan_pkt, allow_nan: true)
    assert_equal(expected_nan, OmniBuf.with_pure_ruby { OmniBuf.decode_blind_json(nan_pkt, allow_nan: true) })
  end

  def test_bytes_base64_in_blind_json
    enc = OmniBuf::Encoder.new
    enc.write_bytes_field(1, "\x01\x02\x03".b)
    pkt = enc.finish

    assert_equal({ "field_1" => "\x01\x02\x03".b }, OmniBuf.decode_blind(pkt))
    assert_equal({ "field_1" => "AQID" }, OmniBuf.decode_blind(pkt, bytes_as_base64: true))
    assert_equal '{"field_1":"AQID"}', OmniBuf.decode_blind_json(pkt)
  end

  def test_rejects_wire_type_change_on_repeated_field
    enc = OmniBuf::Encoder.new
    enc.write_uint32_field(1, 10)
    enc.write_string_field(1, "conflict")
    assert_raises(OmniBuf::DecodeError) { OmniBuf.decode_blind(enc.finish) }
  end
end
