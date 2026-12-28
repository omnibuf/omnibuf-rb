#!/usr/bin/env ruby
# frozen_string_literal: true

$LOAD_PATH.unshift(File.expand_path("../lib", __dir__))
$LOAD_PATH.unshift(File.expand_path("../gen", __dir__))

require "fileutils"
require "json"
require "rbconfig"
require "omnibuf"
require_relative "../test/support/conformance_models"
require "google/protobuf/descriptor_pb"
require "omnibuf/bench/peer_pb"

NEIGHBOR_SPECS = [
  [3356, "ae0.fra1.level3.net", 850, true],
  [1299, "ffm-b5-link.telia.net", 920, true],
  [174, "be2040.ccr41.fra03.atlas.cogentco.com", 1120, true],
  [2914, "ae-12.r24.frnkge08.de.bb.gin.ntt.net", 980, false]
].freeze

PREFIXES = [
  167_772_160,
  172_032_000,
  3_232_235_520,
  2_886_729_728,
  134_744_072,
  134_743_040
].freeze

TAGS = %w[tier1 ebgp eu-central ixp-de-cix].freeze

def build_sample_dsl(neighbor_repeats = 1)
  neighbors = []
  neighbor_repeats.times do
    NEIGHBOR_SPECS.each do |pasn, rtr, lat, est|
      neighbors << OmniBufConformance::Neighbor.new(peer_asn: pasn, router: rtr, latency_us: lat, established: est)
    end
  end

  OmniBufConformance::PeerUpdate.new(
    asn: 64_512,
    router_id: "edge-rtr-fra01.core.backbone.net",
    active: true,
    uptime_sec: 1_849_203,
    rssi_dbm: -62,
    cpu_load: 0.42875,
    tags: TAGS.dup,
    prefixes: PREFIXES.dup,
    location: OmniBufConformance::Location.new(
      region: "eu-central-1",
      datacenter: "FRA-Equinix-FR5",
      city: "Frankfurt",
      rack: 42,
      latitude: 50.1109,
      longitude: 8.6821
    ),
    neighbors: neighbors,
    sequence: 9_876_543_210
  )
end

def build_sample_proto(neighbor_repeats = 1)
  neighbors = []
  neighbor_repeats.times do
    NEIGHBOR_SPECS.each do |pasn, rtr, lat, est|
      neighbors << Omnibuf::Bench::Neighbor.new(peer_asn: pasn, router: rtr, latency_us: lat, established: est)
    end
  end

  Omnibuf::Bench::PeerUpdate.new(
    asn: 64_512,
    router_id: "edge-rtr-fra01.core.backbone.net",
    active: true,
    uptime_sec: 1_849_203,
    rssi_dbm: -62,
    cpu_load: 0.42875,
    tags: TAGS.dup,
    prefixes: PREFIXES.dup,
    location: Omnibuf::Bench::Location.new(
      region: "eu-central-1",
      datacenter: "FRA-Equinix-FR5",
      city: "Frankfurt",
      rack: 42,
      latitude: 50.1109,
      longitude: 8.6821
    ),
    neighbors: neighbors,
    sequence: 9_876_543_210
  )
end

def build_sample_hash(neighbor_repeats = 1)
  neighbors = []
  neighbor_repeats.times do
    NEIGHBOR_SPECS.each do |pasn, rtr, lat, est|
      neighbors << {
        "peer_asn" => pasn,
        "router" => rtr,
        "latency_us" => lat,
        "established" => est
      }
    end
  end

  {
    "asn" => 64_512,
    "router_id" => "edge-rtr-fra01.core.backbone.net",
    "active" => true,
    "uptime_sec" => 1_849_203,
    "rssi_dbm" => -62,
    "cpu_load" => 0.42875,
    "tags" => TAGS.dup,
    "prefixes" => PREFIXES.dup,
    "location" => {
      "region" => "eu-central-1",
      "datacenter" => "FRA-Equinix-FR5",
      "city" => "Frankfurt",
      "rack" => 42,
      "latitude" => 50.1109,
      "longitude" => 8.6821
    },
    "neighbors" => neighbors,
    "sequence" => 9_876_543_210
  }
end

def consume_message(m)
  acc = m.asn + m.router_id.bytesize + (m.active ? 1 : 0) + m.uptime_sec + m.rssi_dbm +
        (m.cpu_load * 1000.0).to_i + m.sequence
  m.tags.each { |t| acc += t.bytesize }
  m.prefixes.each { |p| acc += p }
  if m.location
    loc = m.location
    acc += loc.region.bytesize + loc.datacenter.bytesize + loc.city.bytesize + loc.rack +
           (loc.latitude * 1000.0).to_i + (loc.longitude * 1000.0).to_i
  end
  m.neighbors.each do |nb|
    acc += nb.peer_asn + nb.router.bytesize + nb.latency_us + (nb.established ? 1 : 0)
  end
  acc
end

def consume_hash(m)
  acc = m["asn"] + m["router_id"].bytesize + (m["active"] ? 1 : 0) + m["uptime_sec"] + m["rssi_dbm"] +
        (m["cpu_load"] * 1000.0).to_i + m["sequence"]
  m["tags"].each { |t| acc += t.bytesize }
  m["prefixes"].each { |p| acc += p }
  if m["location"]
    loc = m["location"]
    acc += loc["region"].bytesize + loc["datacenter"].bytesize + loc["city"].bytesize + loc["rack"] +
           (loc["latitude"] * 1000.0).to_i + (loc["longitude"] * 1000.0).to_i
  end
  m["neighbors"].each do |nb|
    acc += nb["peer_asn"] + nb["router"].bytesize + nb["latency_us"] + (nb["established"] ? 1 : 0)
  end
  acc
end

def run_bench(name, wire_bytes: nil, highlight: false, baseline: false, warmup_ms: 100.0, sample_ms: 350.0)
  warmup_ns = (warmup_ms * 1_000_000).to_i
  sample_ns = (sample_ms * 1_000_000).to_i

  w_start = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
  while Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - w_start < warmup_ns
    i = 0
    while i < 16
      yield
      i += 1
    end
  end

  GC.start
  iterations = 0
  batch = 32
  start = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
  elapsed = 0
  while elapsed < sample_ns
    i = 0
    while i < batch
      yield
      i += 1
    end
    iterations += batch
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - start
  end

  ns_per_op = elapsed.to_f / iterations
  ops_per_sec = (iterations * 1_000_000_000.0) / elapsed

  entry = {
    "name" => name,
    "nsPerOp" => ns_per_op.round,
    "opsPerSec" => ops_per_sec.round
  }
  entry["wireBytes"] = wire_bytes unless wire_bytes.nil?
  entry["highlight"] = true if highlight
  entry["baseline"] = true if baseline
  entry
end

def format_int(n)
  n.to_s.reverse.gsub(/(\d{3})(?=\d)/, '\\1,').reverse
end

def format_table(title, results)
  lines = ["\n### #{title}\n"]
  show_bytes = results.any? { |r| r.key?("wireBytes") }
  base_row = results.find { |r| r["baseline"] } || results.first
  base_ns = [base_row["nsPerOp"], 1].max

  if show_bytes
    lines << "| Codec / Operation | Latency (ns/op) | Throughput (ops/sec) | Wire Size (B) | vs Baseline |"
    lines << "|---|---:|---:|---:|---:|"
  else
    lines << "| Codec / Operation | Latency (ns/op) | Throughput (ops/sec) | vs Baseline |"
    lines << "|---|---:|---:|---:|"
  end

  results.each do |r|
    ratio = r["nsPerOp"].to_f / base_ns
    rel = if r["baseline"] || (ratio - 1.0).abs < 0.03
            "1.00x (baseline)"
          elsif ratio > 1.0
            format("%.2fx slower", ratio)
          else
            format("%.2fx faster", 1.0 / ratio)
          end
    ns_str = format_int(r["nsPerOp"])
    ops_str = format_int(r["opsPerSec"])
    if show_bytes
      wb = r.key?("wireBytes") ? r["wireBytes"].to_s : "-"
      lines << "| #{r["name"]} | #{ns_str} ns | #{ops_str} | #{wb} | #{rel} |"
    else
      lines << "| #{r["name"]} | #{ns_str} ns | #{ops_str} | #{rel} |"
    end
  end
  lines
end

def detect_cpu
  if RbConfig::CONFIG["host_os"] =~ /darwin/i
    out = `sysctl -n machdep.cpu.brand_string 2>/dev/null`.strip
    return out unless out.empty?
  elsif File.readable?("/proc/cpuinfo")
    line = File.readlines("/proc/cpuinfo").find { |l| l.start_with?("model name") }
    return line.split(":", 2).last.strip if line
  end
  RbConfig::CONFIG["host_cpu"]
end

smoke = ARGV.include?("--smoke")
warmup_ms = smoke ? 2.0 : 120.0
sample_ms = smoke ? 5.0 : 350.0
has_native = OmniBuf.native?

sample_dsl = build_sample_dsl
sample_pb = build_sample_proto
sample_hash = build_sample_hash

omnibuf_bytes = sample_dsl.to_omnibuf
omnibuf_pure_bytes = OmniBuf.with_pure_ruby { sample_dsl.to_omnibuf }
pb_bytes = Omnibuf::Bench::PeerUpdate.encode(sample_pb)
json_bytes = JSON.generate(sample_hash)

raise "expected 365B OmniBuf wire size, got #{omnibuf_bytes.bytesize}" unless omnibuf_bytes.bytesize == 365
raise "native vs pure Ruby wire mismatch" unless omnibuf_bytes == omnibuf_pure_bytes
raise "expected 341B Protobuf wire size, got #{pb_bytes.bytesize}" unless pb_bytes.bytesize == 341

cpu = detect_cpu
runtime = "Ruby #{RUBY_VERSION}"
platform = RbConfig::CONFIG["host_os"] =~ /darwin/i ? "darwin" : "linux"
arch = RbConfig::CONFIG["host_cpu"] == "aarch64" ? "arm64" : RbConfig::CONFIG["host_cpu"]

output = [
  "============================================================================",
  "OmniBuf-Ruby Benchmark Suite (#{runtime} / #{platform}-#{arch} / #{cpu} / native=#{has_native})",
  "Workload: 11-field PeerUpdate (#{omnibuf_bytes.bytesize}B OmniBuf, #{pb_bytes.bytesize}B Protobuf) " \
  "+ >16 KiB stress cases",
  "============================================================================"
]

# 1. Full Message Encode Speed
encode_results = []
if has_native
  encode_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    wire_bytes: omnibuf_bytes.bytesize,
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms
  ) { sample_dsl.to_omnibuf }
end
encode_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    wire_bytes: omnibuf_pure_bytes.bytesize,
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms
  ) { sample_dsl.to_omnibuf }
end
encode_results << run_bench(
  "google-protobuf (C ext)",
  wire_bytes: pb_bytes.bytesize,
  warmup_ms: warmup_ms,
  sample_ms: sample_ms
) { Omnibuf::Bench::PeerUpdate.encode(sample_pb) }
encode_results << run_bench(
  "JSON (stdlib)",
  wire_bytes: json_bytes.bytesize,
  warmup_ms: warmup_ms,
  sample_ms: sample_ms
) { JSON.generate(sample_hash) }
output.concat(format_table("1. Full Message Encode Speed", encode_results))

# 2. Full Message Decode Speed
decode_dsl = -> { consume_message(OmniBufConformance::PeerUpdate.unmarshal(omnibuf_bytes)) }
decode_pb = -> { consume_message(Omnibuf::Bench::PeerUpdate.decode(pb_bytes)) }
decode_json = -> { consume_hash(JSON.parse(json_bytes)) }

checksum = decode_dsl.call
raise "decode_pure checksum mismatch" unless OmniBuf.with_pure_ruby(&decode_dsl) == checksum
raise "decode_pb checksum mismatch" unless decode_pb.call == checksum
raise "decode_json checksum mismatch" unless decode_json.call == checksum

decode_results = []
if has_native
  decode_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &decode_dsl
  )
end
decode_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &decode_dsl
  )
end
decode_results << run_bench("google-protobuf (C ext)", warmup_ms: warmup_ms, sample_ms: sample_ms, &decode_pb)
decode_results << run_bench("JSON (stdlib)", warmup_ms: warmup_ms, sample_ms: sample_ms, &decode_json)
output.concat(format_table("2. Full Message Decode Speed", decode_results))

# 3. Read a Single Nested Field
lookup_omnibuf = lambda do
  view = OmniBuf::Opaque.new(omnibuf_bytes)
  loc = view.opaque_submessage(9)
  loc ? loc.get_string(3) : ""
end
lookup_pb = -> { Omnibuf::Bench::PeerUpdate.decode(pb_bytes).location&.city || "" }
lookup_json = -> { JSON.parse(json_bytes)["location"]["city"] }

raise "lookup_omnibuf mismatch" unless lookup_omnibuf.call == "Frankfurt"
raise "lookup_pure mismatch" unless OmniBuf.with_pure_ruby(&lookup_omnibuf) == "Frankfurt"
raise "lookup_pb mismatch" unless lookup_pb.call == "Frankfurt"
raise "lookup_json mismatch" unless lookup_json.call == "Frankfurt"

lookup_results = []
if has_native
  lookup_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &lookup_omnibuf
  )
end
lookup_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &lookup_omnibuf
  )
end
lookup_results << run_bench("google-protobuf (C ext)", warmup_ms: warmup_ms, sample_ms: sample_ms, &lookup_pb)
lookup_results << run_bench("JSON (stdlib)", warmup_ms: warmup_ms, sample_ms: sample_ms, &lookup_json)
output.concat(format_table("3. Read a Single Nested Field", lookup_results))

# 4. Selective Single-Field Mutation
mutate_omnibuf = lambda do
  view = OmniBuf::Opaque.new(omnibuf_bytes)
  loc = view.opaque_submessage(9)
  view.splice_field(11, :uint64, view.get_uint64(11) + 1) if loc && loc.get_string(3) == "Frankfurt"
  view.marshal
end
mutate_pb = lambda do
  m = Omnibuf::Bench::PeerUpdate.decode(pb_bytes)
  m.sequence += 1 if m.location&.city == "Frankfurt"
  Omnibuf::Bench::PeerUpdate.encode(m)
end
mutate_json = lambda do
  h = JSON.parse(json_bytes)
  h["sequence"] += 1 if h["location"]["city"] == "Frankfurt"
  JSON.generate(h)
end

unless OmniBufConformance::PeerUpdate.unmarshal(mutate_omnibuf.call).sequence == 9_876_543_211
  raise "mutate_omnibuf mismatch"
end

mutate_results = []
if has_native
  mutate_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &mutate_omnibuf
  )
end
mutate_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &mutate_omnibuf
  )
end
mutate_results << run_bench("google-protobuf (C ext)", warmup_ms: warmup_ms, sample_ms: sample_ms, &mutate_pb)
mutate_results << run_bench("JSON (stdlib)", warmup_ms: warmup_ms, sample_ms: sample_ms, &mutate_json)
output.concat(format_table("4. Selective Single-Field Mutation", mutate_results))

# 5. Large Embedded Message Encode (>16 KiB container shift)
large_dc = "d" * 20_480
large_rtr = "n" * 18_432

large_dsl = build_sample_dsl
large_dsl.location.datacenter = large_dc
large_dsl.neighbors[0].router = large_rtr

large_pb = build_sample_proto
large_pb.location.datacenter = large_dc
large_pb.neighbors[0].router = large_rtr

large_hash = build_sample_hash
large_hash["location"]["datacenter"] = large_dc
large_hash["neighbors"][0]["router"] = large_rtr

large_omnibuf_bytes = large_dsl.to_omnibuf
large_pure_bytes = OmniBuf.with_pure_ruby { large_dsl.to_omnibuf }
large_pb_bytes = Omnibuf::Bench::PeerUpdate.encode(large_pb)
large_json_bytes = JSON.generate(large_hash)

encode_large_results = []
if has_native
  encode_large_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    wire_bytes: large_omnibuf_bytes.bytesize,
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms
  ) { large_dsl.to_omnibuf }
end
encode_large_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    wire_bytes: large_pure_bytes.bytesize,
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms
  ) { large_dsl.to_omnibuf }
end
encode_large_results << run_bench(
  "google-protobuf (C ext)",
  wire_bytes: large_pb_bytes.bytesize,
  warmup_ms: warmup_ms,
  sample_ms: sample_ms
) { Omnibuf::Bench::PeerUpdate.encode(large_pb) }
encode_large_results << run_bench(
  "JSON (stdlib)",
  wire_bytes: large_json_bytes.bytesize,
  warmup_ms: warmup_ms,
  sample_ms: sample_ms
) { JSON.generate(large_hash) }
output.concat(format_table("5. Large Embedded Message Encode", encode_large_results))

# 6. Embedded Message Growth (32-neighbor packet, growing location.datacenter to 20 KiB)
routing_dsl = build_sample_dsl(8)
routing_pb = build_sample_proto(8)
routing_hash = build_sample_hash(8)

routing_omnibuf_bytes = routing_dsl.to_omnibuf
routing_pb_bytes = Omnibuf::Bench::PeerUpdate.encode(routing_pb)
routing_json_bytes = JSON.generate(routing_hash)

grow_omnibuf = lambda do
  view = OmniBuf::Opaque.new(routing_omnibuf_bytes)
  loc = view.get_submessage(9, OmniBufConformance::Location)
  if loc && loc.city == "Frankfurt"
    loc.datacenter = large_dc
    view.splice_field(9, :message, loc)
  end
  view.marshal
end
grow_pb = lambda do
  m = Omnibuf::Bench::PeerUpdate.decode(routing_pb_bytes)
  m.location.datacenter = large_dc if m.location&.city == "Frankfurt"
  Omnibuf::Bench::PeerUpdate.encode(m)
end
grow_json = lambda do
  h = JSON.parse(routing_json_bytes)
  h["location"]["datacenter"] = large_dc if h["location"]["city"] == "Frankfurt"
  JSON.generate(h)
end

grown_verify = OmniBufConformance::PeerUpdate.unmarshal(grow_omnibuf.call)
raise "grow_omnibuf datacenter mismatch" unless grown_verify.location&.datacenter == large_dc
raise "grow_omnibuf neighbor count mismatch" unless grown_verify.neighbors.length == 32

grow_results = []
if has_native
  grow_results << run_bench(
    "OmniBuf (Native Rust Ext)",
    highlight: true,
    baseline: true,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &grow_omnibuf
  )
end
grow_results << OmniBuf.with_pure_ruby do
  run_bench(
    "OmniBuf (Pure Ruby)",
    highlight: true,
    baseline: !has_native,
    warmup_ms: warmup_ms,
    sample_ms: sample_ms,
    &grow_omnibuf
  )
end
grow_results << run_bench("google-protobuf (C ext)", warmup_ms: warmup_ms, sample_ms: sample_ms, &grow_pb)
grow_results << run_bench("JSON (stdlib)", warmup_ms: warmup_ms, sample_ms: sample_ms, &grow_json)
output.concat(format_table("6. Embedded Message Growth", grow_results))

full_text = "#{output.join("\n")}\n"
puts full_text

if smoke
  puts "\nSmoke run complete (testdata/benchmarks.json left untouched)."
  exit(0)
end

testdata_dir = File.expand_path("../testdata", __dir__)
FileUtils.mkdir_p(testdata_dir)

File.write(File.join(testdata_dir, "benchmarks.txt"), full_text)

payload = {
  "language" => "ruby",
  "runtime" => runtime,
  "platform" => platform,
  "arch" => arch,
  "cpu" => cpu,
  "workload" => "PeerUpdate",
  "categories" => [
    { "id" => "encode", "title" => "Full Message Encode Speed", "unit" => "ns", "results" => encode_results },
    { "id" => "decode", "title" => "Full Message Decode Speed", "unit" => "ns", "results" => decode_results },
    { "id" => "lookup_city", "title" => "Read a Single Nested Field", "unit" => "ns", "results" => lookup_results },
    { "id" => "mutate_sequence", "title" => "Selective Single-Field Mutation", "unit" => "ns",
      "results" => mutate_results },
    { "id" => "encode_nested_shift", "title" => "Large Embedded Message Encode", "unit" => "ns",
      "results" => encode_large_results },
    { "id" => "mutate_embedded_grow", "title" => "Embedded Message Growth", "unit" => "ns", "results" => grow_results }
  ]
}

File.write(File.join(testdata_dir, "benchmarks.json"), "#{JSON.pretty_generate(payload)}\n")
puts "\nSaved benchmark results to testdata/benchmarks.txt and testdata/benchmarks.json"
