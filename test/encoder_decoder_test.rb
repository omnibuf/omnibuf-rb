# frozen_string_literal: true

require_relative "test_helper"

class EncoderDecoderTest < Minitest::Test
  def test_container_backpatch_small_and_large
    # Small container (< 16384 bytes) backpatches 2-byte varint in place
    enc = OmniBuf::Encoder.new
    enc.write_tag(1, OmniBuf::Wire::WIRE_SUB_MSG)
    enc.begin_container
    enc.write_string_field(1, "hello")
    enc.end_container
    small_pkt = enc.finish

    dec = OmniBuf::Decoder.new(small_pkt)
    fnum, wt = dec.read_tag
    assert_equal 1, fnum
    assert_equal OmniBuf::Wire::WIRE_SUB_MSG, wt
    sub = dec.read_sub_message_decoder
    assert_equal [1, OmniBuf::Wire::WIRE_STRING], sub.read_tag
    assert_equal "hello", sub.read_string
    sub.assert_at_end
    dec.assert_at_end

    # Large container (>= 16384 bytes) expands 2-byte placeholder to 4-byte varint
    large_str = "x" * 20_000
    enc2 = OmniBuf::Encoder.new
    enc2.write_tag(1, OmniBuf::Wire::WIRE_SUB_MSG)
    enc2.begin_container
    enc2.write_string_field(1, large_str)
    enc2.end_container
    large_pkt = enc2.finish

    dec2 = OmniBuf::Decoder.new(large_pkt)
    assert_equal [1, OmniBuf::Wire::WIRE_SUB_MSG], dec2.read_tag
    sub2 = dec2.read_sub_message_decoder
    assert_equal [1, OmniBuf::Wire::WIRE_STRING], sub2.read_tag
    assert_equal large_str, sub2.read_string
    sub2.assert_at_end
    dec2.assert_at_end
  end

  def test_deterministic_utf8_byte_order_map_sorting
    entries = {
      "🚀_astral" => 1,
      "！_fullwidth" => 2,
      "alpha" => 3
    }
    sorted = OmniBuf::Encoder.sort_map_entries(entries, OmniBuf::Wire::WIRE_STRING).map(&:first)
    # UTF-8 bytes: 'a' (0x61) < U+FF01 (0xEF 0xBC 0x81) < U+1F680 (0xF0 0x9F 0x9A 0x80)
    assert_equal ["alpha", "！_fullwidth", "🚀_astral"], sorted
  end

  def test_schema_meta_encode_decode_and_merge
    meta1 = OmniBuf::SchemaMeta.new(
      type_name: "Outer",
      fields: { 1 => "id", 2 => "child" },
      children: { 2 => OmniBuf::SchemaMeta.new(type_name: "Inner", fields: { 1 => "a" }) }
    )
    meta2 = OmniBuf::SchemaMeta.new(
      fields: { 3 => "extra" },
      children: { 2 => OmniBuf::SchemaMeta.new(fields: { 2 => "b" }) }
    )

    pkt = meta1.encode + meta2.encode
    merged = OmniBuf.read_field0_schema_meta(pkt)
    assert_equal "Outer", merged.type_name
    assert_equal({ 1 => "id", 2 => "child", 3 => "extra" }, merged.fields)
    assert_equal({ 1 => "a", 2 => "b" }, merged.children[2].fields)
  end
end
