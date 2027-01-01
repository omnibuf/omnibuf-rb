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
    }

    let indent_opt = if indent > 0 {
        Some(indent.min(10))
    } else {
        None
    };
    let json = stringify_blind_json(&map, indent_opt, false);
    Ok(make_utf8_str_already_valid(&json))
}
