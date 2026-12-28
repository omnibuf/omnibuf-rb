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
