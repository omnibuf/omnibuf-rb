use std::collections::BTreeMap;

use omnibuf_core::blind::{
    BlindValue, DecodeBlindOptions, decode_blind_with_options, encode_base64, stringify_blind_json,
};

use crate::NativeError;
use crate::ruby_ffi::{
    VALUE, gc_guard, make_bin_str, make_utf8_str_already_valid, ob_ary_new_capa, ob_ary_push,
    ob_dbl2num, ob_hash_aset, ob_hash_new_capa, ob_i64_to_num, ob_qfalse, ob_qtrue, ob_u64_to_num,
};

fn map_has_non_finite(map: &BTreeMap<String, BlindValue>) -> bool {
    map.values().any(val_has_non_finite)
}

fn val_has_non_finite(val: &BlindValue) -> bool {
    match val {
        BlindValue::Float32(f) => !f.is_finite(),
        BlindValue::Float64(f) => !f.is_finite(),
        BlindValue::Array(items) => items.iter().any(val_has_non_finite),
        BlindValue::Object(obj) => map_has_non_finite(obj),
        _ => false,
    }
}

fn write_escaped_json_str(dst: &mut String, s: &str) {
    dst.push('"');
    for ch in s.chars() {
        match ch {
            '"' => dst.push_str("\\\""),
            '\\' => dst.push_str("\\\\"),
            '\x08' => dst.push_str("\\b"),
            '\x0c' => dst.push_str("\\f"),
            '\n' => dst.push_str("\\n"),
            '\r' => dst.push_str("\\r"),
            '\t' => dst.push_str("\\t"),
            c if (c as u32) < 0x20 => dst.push_str(&format!("\\u{:04x}", c as u32)),
            c => dst.push(c),
        }
    }
    dst.push('"');
}

fn format_allow_nan_object(
    dst: &mut String,
    map: &BTreeMap<String, BlindValue>,
    step: &str,
    cur_indent: &str,
) {
    if map.is_empty() {
        dst.push_str("{}");
        return;
    }
    if step.is_empty() {
        dst.push('{');
        for (i, (k, v)) in map.iter().enumerate() {
            if i > 0 {
                dst.push(',');
            }
            write_escaped_json_str(dst, k);
            dst.push(':');
            format_allow_nan_val(dst, v, step, "");
        }
        dst.push('}');
    } else {
        let next_indent = format!("{cur_indent}{step}");
        dst.push_str("{\n");
        for (i, (k, v)) in map.iter().enumerate() {
            if i > 0 {
                dst.push_str(",\n");
            }
            dst.push_str(&next_indent);
            write_escaped_json_str(dst, k);
            dst.push_str(": ");
            format_allow_nan_val(dst, v, step, &next_indent);
        }
        dst.push('\n');
        dst.push_str(cur_indent);
        dst.push('}');
    }
}

fn format_allow_nan_val(dst: &mut String, val: &BlindValue, step: &str, cur_indent: &str) {
    match val {
        BlindValue::Bool(b) => dst.push_str(if *b { "true" } else { "false" }),
        BlindValue::Uint(u) => {
            let mut b = itoa::Buffer::new();
            dst.push_str(b.format(*u));
        }
        BlindValue::Int(i) => {
            let mut b = itoa::Buffer::new();
            dst.push_str(b.format(*i));
        }
        BlindValue::Float32(f) => {
            if !f.is_finite() {
                dst.push_str("null");
            } else {
                let mut b = ryu::Buffer::new();
                let s = b.format_finite(*f);
                if s == "-0.0" {
                    dst.push_str("-0");
                } else if let Some(stripped) = s.strip_suffix(".0") {
                    dst.push_str(stripped);
                } else {
                    dst.push_str(s);
                }
            }
        }
        BlindValue::Float64(f) => {
            if !f.is_finite() {
                dst.push_str("null");
            } else {
                let mut b = ryu::Buffer::new();
                let s = b.format_finite(*f);
                if s == "-0.0" {
                    dst.push_str("-0");
                } else if let Some(stripped) = s.strip_suffix(".0") {
                    dst.push_str(stripped);
                } else {
                    dst.push_str(s);
                }
            }
        }
        BlindValue::String(s) => write_escaped_json_str(dst, s),
        BlindValue::Bytes(b) => {
            let b64 = encode_base64(b);
            write_escaped_json_str(dst, &b64);
        }
        BlindValue::Array(items) => {
            if items.is_empty() {
                dst.push_str("[]");
                return;
            }
            if step.is_empty() {
                dst.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        dst.push(',');
                    }
                    format_allow_nan_val(dst, item, step, "");
                }
                dst.push(']');
            } else {
                let next_indent = format!("{cur_indent}{step}");
                dst.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        dst.push_str(",\n");
                    }
                    dst.push_str(&next_indent);
                    format_allow_nan_val(dst, item, step, &next_indent);
                }
                dst.push('\n');
                dst.push_str(cur_indent);
                dst.push(']');
            }
        }
        BlindValue::Object(m) => format_allow_nan_object(dst, m, step, cur_indent),
    }
}

fn blind_value_to_ruby(val: &BlindValue, bytes_as_base64: bool) -> VALUE {
    match val {
        BlindValue::Bool(b) => unsafe { if *b { ob_qtrue() } else { ob_qfalse() } },
        BlindValue::Uint(u) => unsafe { ob_u64_to_num(*u) },
        BlindValue::Int(i) => unsafe { ob_i64_to_num(*i) },
        BlindValue::Float32(f) => unsafe { ob_dbl2num(f64::from(*f)) },
        BlindValue::Float64(f) => unsafe { ob_dbl2num(*f) },
        BlindValue::String(s) => make_utf8_str_already_valid(s),
        BlindValue::Bytes(b) => {
            if bytes_as_base64 {
                make_utf8_str_already_valid(&encode_base64(b))
            } else {
                make_bin_str(b)
            }
        }
        BlindValue::Array(items) => {
            let ary = unsafe { ob_ary_new_capa(items.len()) };
            for item in items {
                let v = blind_value_to_ruby(item, bytes_as_base64);
                unsafe { ob_ary_push(ary, v) };
                gc_guard(v);
            }
            gc_guard(ary);
            ary
        }
        BlindValue::Object(map) => blind_map_to_ruby(map, bytes_as_base64),
    }
}

fn blind_map_to_ruby(map: &BTreeMap<String, BlindValue>, bytes_as_base64: bool) -> VALUE {
    let h = unsafe { ob_hash_new_capa(map.len()) };
    for (k, v) in map {
        let rk = make_utf8_str_already_valid(k);
        let rv = blind_value_to_ruby(v, bytes_as_base64);
        unsafe {
            ob_hash_aset(h, rk, rv);
        }
        gc_guard(rk);
        gc_guard(rv);
    }
    gc_guard(h);
    h
}

pub fn decode_blind(
    raw: &[u8],
    bytes_as_base64: bool,
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    let opts = DecodeBlindOptions {
        max_depth,
        max_elements,
        ..DecodeBlindOptions::default()
    };
    let map =
        decode_blind_with_options(raw, opts).map_err(|e| NativeError::Decode(e.to_string()))?;
    Ok(blind_map_to_ruby(&map, bytes_as_base64))
}

pub fn decode_blind_json(
    raw: &[u8],
    allow_nan: bool,
    fallback_on_non_finite: bool,
    indent: usize,
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    let opts = DecodeBlindOptions {
        max_depth,
        max_elements,
        ..DecodeBlindOptions::default()
    };
    let map =
        decode_blind_with_options(raw, opts).map_err(|e| NativeError::Decode(e.to_string()))?;

    if map_has_non_finite(&map) {
        if fallback_on_non_finite {
            return Ok(make_utf8_str_already_valid("{}"));
        }
        if !allow_nan {
            return Err(NativeError::Encode(
                "omnibuf: non-finite float (NaN or Infinity) cannot be represented in JSON".into(),
            ));
        }
        let step = if indent > 0 {
            " ".repeat(indent.min(10))
        } else {
            String::new()
        };
        let mut dst = String::with_capacity(map.len() * 24 + 2);
        format_allow_nan_object(&mut dst, &map, &step, "");
        return Ok(make_utf8_str_already_valid(&dst));
    }

    let indent_opt = if indent > 0 {
        Some(indent.min(10))
    } else {
        None
    };
    let json = stringify_blind_json(&map, indent_opt, false);
    Ok(make_utf8_str_already_valid(&json))
}
