use std::cell::RefCell;
use std::ffi::c_int;

use omnibuf_core::field0::validate_field0;
use omnibuf_core::wire::{
    MAX_FIELD_NUMBER, WIRE_BOOL_FALSE, WIRE_BOOL_TRUE, WIRE_FIXED32, WIRE_FIXED64, WIRE_FLOAT32,
    WIRE_FLOAT64, WIRE_SFIXED32, WIRE_SFIXED64, WIRE_SINT, WIRE_STRING, WIRE_SUB_MSG, WIRE_UINT,
    decode_varint, decode_zigzag, read_tag_at, skip_value_opt, validate_message,
};

use crate::NativeError;
use crate::ruby_ffi::{
    ST_CONTINUE, ST_STOP, VALUE, make_bin_str, make_utf8_str_checked, ob_ary_new_capa, ob_ary_push,
    ob_dbl2num, ob_hash_foreach, ob_hash_p, ob_hash_size, ob_i64_to_num, ob_qfalse, ob_qnil,
    ob_qtrue, ob_str_new_utf8_ascii, ob_string_p, ob_try_num2u64, ob_u64_to_num, rstring_bytes,
};

const MAX_RETAINED_SPLICE_CAP: usize = 262_144;

thread_local! {
    static SPLICE_BUF: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(4096));
}

#[inline(always)]
fn check_slice(raw: &[u8], start: i64, end: i64) -> Result<(usize, usize), NativeError> {
    if start < 0 || end < start || (end as usize) > raw.len() {
        return Err(NativeError::Decode(
            "omnibuf: slice bounds out of range".into(),
        ));
    }
    Ok((start as usize, end as usize))
}

#[inline]
fn locate_last_inner(
    raw: &[u8],
    start: i64,
    end: i64,
    target_field: i64,
    expected_wt: i64,
) -> Result<Option<(usize, usize, u8)>, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(None);
    }
    let (s, e) = check_slice(raw, start, end)?;
    let slice = &raw[s..e];
    let target = target_field as u32;
    let is_bool =
        expected_wt == i64::from(WIRE_BOOL_FALSE) || expected_wt == i64::from(WIRE_BOOL_TRUE);

    let mut pos = 0usize;
    let mut found: Option<(usize, usize, u8)> = None;
    while pos < slice.len() {
        let Some((field_num, wt, next)) = read_tag_at(slice, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed tag in opaque scan".into(),
            ));
        };
        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            pos = validate_field0(slice, next, 0).map_err(|_| {
                NativeError::Decode("omnibuf: malformed Field #0 in opaque scan".into())
            })?;
            continue;
        }
        let Some(val_end) = skip_value_opt(slice, next, wt) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed field in opaque scan".into(),
            ));
        };
        if field_num == target {
            if is_bool {
                if wt == WIRE_BOOL_FALSE || wt == WIRE_BOOL_TRUE {
                    found = Some((s + next, s + val_end, wt));
                }
            } else if i64::from(wt) == expected_wt {
                found = Some((s + next, s + val_end, wt));
            }
        }
        pos = val_end;
    }

    Ok(found)
}

pub fn get_string(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_STRING))?
    else {
        return Ok(unsafe { ob_str_new_utf8_ascii(b"".as_ptr(), 0) });
    };
    let slice = &raw[vs..ve];
    let (len, n) = decode_varint(slice)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid string length".into()))?;
    let blen = len as usize;
    if n + blen != slice.len() {
        return Err(NativeError::Decode(
            "omnibuf: truncated string value".into(),
        ));
    }
    make_utf8_str_checked(&slice[n..n + blen]).map_err(|e| NativeError::Decode(e.into()))
}

pub fn get_bytes(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(
        raw,
        start,
        end,
        field_num,
        i64::from(omnibuf_core::wire::WIRE_BYTES),
    )?
    else {
        return Ok(make_bin_str(b""));
    };
    let slice = &raw[vs..ve];
    let (len, n) = decode_varint(slice)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid bytes length".into()))?;
    let blen = len as usize;
    if n + blen != slice.len() {
        return Err(NativeError::Decode("omnibuf: truncated bytes value".into()));
    }
    Ok(make_bin_str(&slice[n..n + blen]))
}

pub fn get_uint64(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_UINT))?
    else {
        return Ok(unsafe { ob_u64_to_num(0) });
    };
    let (v, _) = decode_varint(&raw[vs..ve])
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid uint64 varint".into()))?;
    Ok(unsafe { ob_u64_to_num(v) })
}

pub fn get_uint32(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_UINT))?
    else {
        return Ok(unsafe { ob_u64_to_num(0) });
    };
    let (v, _) = decode_varint(&raw[vs..ve])
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid uint32 varint".into()))?;
    Ok(unsafe { ob_u64_to_num(v & 0xFFFF_FFFF) })
}

pub fn get_sint64(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_SINT))?
    else {
        return Ok(unsafe { ob_i64_to_num(0) });
    };
    let (u, _) = decode_varint(&raw[vs..ve])
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid sint64 varint".into()))?;
    Ok(unsafe { ob_i64_to_num(decode_zigzag(u)) })
}

pub fn get_sint32(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_SINT))?
    else {
        return Ok(unsafe { ob_i64_to_num(0) });
    };
    let (u, _) = decode_varint(&raw[vs..ve])
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid sint32 varint".into()))?;
    Ok(unsafe { ob_i64_to_num(i64::from(decode_zigzag(u) as i32)) })
}

pub fn get_bool(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((_, _, wt)) =
        locate_last_inner(raw, start, end, field_num, i64::from(WIRE_BOOL_FALSE))?
    else {
        return Ok(unsafe { ob_qfalse() });
    };
    Ok(unsafe {
        if wt == WIRE_BOOL_TRUE {
            ob_qtrue()
        } else {
            ob_qfalse()
        }
    })
}

pub fn get_fixed32(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_FIXED32))?
    else {
        return Ok(unsafe { ob_u64_to_num(0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe { ob_u64_to_num(u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))) })
}

pub fn get_sfixed32(
    raw: &[u8],
    start: i64,
    end: i64,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) =
        locate_last_inner(raw, start, end, field_num, i64::from(WIRE_SFIXED32))?
    else {
        return Ok(unsafe { ob_i64_to_num(0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe { ob_i64_to_num(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))) })
}

pub fn get_fixed64(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_FIXED64))?
    else {
        return Ok(unsafe { ob_u64_to_num(0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe {
        ob_u64_to_num(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    })
}

pub fn get_sfixed64(
    raw: &[u8],
    start: i64,
    end: i64,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) =
        locate_last_inner(raw, start, end, field_num, i64::from(WIRE_SFIXED64))?
    else {
        return Ok(unsafe { ob_i64_to_num(0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe {
        ob_i64_to_num(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    })
}

pub fn get_float32(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_FLOAT32))?
    else {
        return Ok(unsafe { ob_dbl2num(0.0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe { ob_dbl2num(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))) })
}

pub fn get_float64(raw: &[u8], start: i64, end: i64, field_num: i64) -> Result<VALUE, NativeError> {
    let Some((vs, ve, _)) = locate_last_inner(raw, start, end, field_num, i64::from(WIRE_FLOAT64))?
    else {
        return Ok(unsafe { ob_dbl2num(0.0) });
    };
    let b = &raw[vs..ve];
    Ok(unsafe {
        ob_dbl2num(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    })
}

/// Zero-copy submessage locator:
/// - Returns `nil` if absent
/// - Returns `[abs_start, abs_end]` (2-element Array of Fixnums) for a single occurrence (zero copy!)
/// - Returns a merged binary String if multiple concatenated occurrences exist.
pub fn locate_submsg(
    raw: &[u8],
    start: i64,
    end: i64,
    target_field: i64,
) -> Result<VALUE, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(unsafe { ob_qnil() });
    }
    let (s, e) = check_slice(raw, start, end)?;
    let slice = &raw[s..e];
    let target = target_field as u32;

    let mut pos = 0usize;
    let mut first: Option<(usize, usize)> = None;
    let mut extra: Option<Vec<(usize, usize)>> = None;

    while pos < slice.len() {
        let Some((field_num, wt, next)) = read_tag_at(slice, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed tag in opaque scan".into(),
            ));
        };
        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            pos = validate_field0(slice, next, 0).map_err(|_| {
                NativeError::Decode("omnibuf: malformed Field #0 in opaque scan".into())
            })?;
            continue;
        }
        let Some(val_end) = skip_value_opt(slice, next, wt) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed field in opaque scan".into(),
            ));
        };
        if field_num == target && wt == WIRE_SUB_MSG {
            let (len, n) = decode_varint(&slice[next..val_end])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid submessage length".into()))?;
            let body_start = next + n;
            let body_end = body_start + (len as usize);
            if body_end != val_end {
                return Err(NativeError::Decode(
                    "omnibuf: truncated submessage payload".into(),
                ));
            }
            match first {
                None => first = Some((body_start, body_end)),
                Some(first_range) => {
                    let vec = extra.get_or_insert_with(|| vec![first_range]);
                    vec.push((body_start, body_end));
                }
            }
        }
        pos = val_end;
    }

    let Some((a, b)) = first else {
        return Ok(unsafe { ob_qnil() });
    };
    if let Some(ranges) = extra {
        let total: usize = ranges.iter().map(|(x, y)| y - x).sum();
        let mut out = Vec::with_capacity(total);
        for (x, y) in ranges {
            out.extend_from_slice(&slice[x..y]);
        }
        Ok(make_bin_str(&out))
    } else {
        let ary = unsafe { ob_ary_new_capa(2) };
        unsafe {
            ob_ary_push(ary, ob_u64_to_num((s + a) as u64));
            ob_ary_push(ary, ob_u64_to_num((s + b) as u64));
        }
        Ok(ary)
    }
}

pub struct OpaqueIvars {
    pub buf: crate::ruby_ffi::ID,
    pub start: crate::ruby_ffi::ID,
    pub end: crate::ruby_ffi::ID,
    pub reps: crate::ruby_ffi::ID,
}

/// Directly locates submessage at `target_field` and allocates a child `OmniBuf::Opaque` object
/// without allocating an intermediate Ruby Array or calling Ruby `initialize`.
pub fn opaque_submsg_obj(
    opaque_klass: VALUE,
    buf_val: VALUE,
    raw: &[u8],
    start: i64,
    end: i64,
    target_field: i64,
    ivars: OpaqueIvars,
) -> Result<VALUE, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(unsafe { ob_qnil() });
    }
    let (s, e) = check_slice(raw, start, end)?;
    let slice = &raw[s..e];
    let target = target_field as u32;

    let mut pos = 0usize;
    let mut first: Option<(usize, usize)> = None;
    let mut extra: Option<Vec<(usize, usize)>> = None;

    while pos < slice.len() {
        let Some((field_num, wt, next)) = read_tag_at(slice, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed tag in opaque scan".into(),
            ));
        };
        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            pos = validate_field0(slice, next, 0).map_err(|_| {
                NativeError::Decode("omnibuf: malformed Field #0 in opaque scan".into())
            })?;
            continue;
        }
        let Some(val_end) = skip_value_opt(slice, next, wt) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed field in opaque scan".into(),
            ));
        };
        if field_num == target && wt == WIRE_SUB_MSG {
            let (len, n) = decode_varint(&slice[next..val_end])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid submessage length".into()))?;
            let body_start = next + n;
            let body_end = body_start + (len as usize);
            if body_end != val_end {
                return Err(NativeError::Decode(
                    "omnibuf: truncated submessage payload".into(),
                ));
            }
            match first {
                None => first = Some((body_start, body_end)),
                Some(first_range) => {
                    let vec = extra.get_or_insert_with(|| vec![first_range]);
                    vec.push((body_start, body_end));
                }
            }
        }
        pos = val_end;
    }

    let Some((a, b)) = first else {
        return Ok(unsafe { ob_qnil() });
    };

    let child = unsafe { crate::ruby_ffi::ob_obj_alloc(opaque_klass) };
    if let Some(ranges) = extra {
        let total: usize = ranges.iter().map(|(x, y)| y - x).sum();
        let mut out = Vec::with_capacity(total);
        for (x, y) in ranges {
            out.extend_from_slice(&slice[x..y]);
        }
        let merged = make_bin_str(&out);
        unsafe {
            crate::ruby_ffi::ob_ivar_set(child, ivars.buf, merged);
            crate::ruby_ffi::ob_ivar_set(child, ivars.start, ob_u64_to_num(0));
            crate::ruby_ffi::ob_ivar_set(child, ivars.end, ob_u64_to_num(out.len() as u64));
            crate::ruby_ffi::ob_ivar_set(child, ivars.reps, ob_qnil());
        }
    } else {
        unsafe {
            crate::ruby_ffi::ob_ivar_set(child, ivars.buf, buf_val);
            crate::ruby_ffi::ob_ivar_set(child, ivars.start, ob_u64_to_num((s + a) as u64));
            crate::ruby_ffi::ob_ivar_set(child, ivars.end, ob_u64_to_num((s + b) as u64));
            crate::ruby_ffi::ob_ivar_set(child, ivars.reps, ob_qnil());
        }
    }
    Ok(child)
}

/// Fused zero-copy locate + decode of a submessage field into a compiled schema class.
pub fn decode_submsg(
    raw: &[u8],
    start: i64,
    end: i64,
    target_field: i64,
    schema_id: usize,
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(unsafe { ob_qnil() });
    }
    let (s, e) = check_slice(raw, start, end)?;
    let slice = &raw[s..e];
    let target = target_field as u32;

    let mut pos = 0usize;
    let mut first: Option<(usize, usize)> = None;
    let mut extra: Option<Vec<(usize, usize)>> = None;

    while pos < slice.len() {
        let Some((field_num, wt, next)) = read_tag_at(slice, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed tag in opaque scan".into(),
            ));
        };
        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            pos = validate_field0(slice, next, 0).map_err(|_| {
                NativeError::Decode("omnibuf: malformed Field #0 in opaque scan".into())
            })?;
            continue;
        }
        let Some(val_end) = skip_value_opt(slice, next, wt) else {
            return Err(NativeError::Decode(
                "omnibuf: malformed field in opaque scan".into(),
            ));
        };
        if field_num == target && wt == WIRE_SUB_MSG {
            let (len, n) = decode_varint(&slice[next..val_end])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid submessage length".into()))?;
            let body_start = next + n;
            let body_end = body_start + (len as usize);
            if body_end != val_end {
                return Err(NativeError::Decode(
                    "omnibuf: truncated submessage payload".into(),
                ));
            }
            match first {
                None => first = Some((body_start, body_end)),
                Some(first_range) => {
                    let vec = extra.get_or_insert_with(|| vec![first_range]);
                    vec.push((body_start, body_end));
                }
            }
        }
        pos = val_end;
    }

    let Some((a, b)) = first else {
        return Ok(unsafe { ob_qnil() });
    };
    if let Some(ranges) = extra {
        let total: usize = ranges.iter().map(|(x, y)| y - x).sum();
        let mut out = Vec::with_capacity(total);
        for (x, y) in ranges {
            out.extend_from_slice(&slice[x..y]);
        }
        crate::decode::decode_with_schema(schema_id, &out, max_depth, max_elements)
    } else {
        crate::decode::decode_with_schema(schema_id, &slice[a..b], max_depth, max_elements)
    }
}

type PatchEntry<'a> = (u64, Option<&'a [u8]>);

struct PatchCollectCtx {
    stack: [PatchEntry<'static>; 8],
    stack_len: usize,
    heap: Option<Vec<PatchEntry<'static>>>,
    extra_bytes: usize,
    error: Option<&'static str>,
}

unsafe extern "C" fn collect_patches_cb(key: VALUE, val: VALUE, arg: VALUE) -> c_int {
    let ctx = unsafe { &mut *(arg as *mut PatchCollectCtx) };
    let mut fnum: u64 = 0;
    if unsafe { ob_try_num2u64(key, &raw mut fnum) } == 0 || fnum == 0 || fnum > MAX_FIELD_NUMBER {
        ctx.error = Some("omnibuf: splice field number out of valid range");
        return ST_STOP;
    }
    let patch = if unsafe { ob_string_p(val) } != 0 {
        let bytes = unsafe { rstring_bytes(val) };
        if bytes.is_empty() {
            None
        } else {
            ctx.extra_bytes = ctx.extra_bytes.saturating_add(bytes.len());
            Some(bytes)
        }
    } else {
        None
    };

    let entry = (fnum, patch);
    if let Some(ref mut vec) = ctx.heap {
        vec.push(entry);
    } else if ctx.stack_len < ctx.stack.len() {
        ctx.stack[ctx.stack_len] = entry;
        ctx.stack_len += 1;
    } else {
        let mut vec = Vec::with_capacity(16);
        vec.extend_from_slice(&ctx.stack);
        vec.push(entry);
        ctx.heap = Some(vec);
    }
    ST_CONTINUE
}

pub fn splice(
    prefix: &[u8],
    raw: &[u8],
    start: i64,
    end: i64,
    replacements_hash: VALUE,
) -> Result<VALUE, NativeError> {
    let (s, e) = check_slice(raw, start, end)?;
    let slice = &raw[s..e];

    if unsafe { ob_hash_p(replacements_hash) } == 0 {
        return Err(NativeError::Decode(
            "omnibuf: splice replacements must be a Hash".into(),
        ));
    }

    let mut ctx = PatchCollectCtx {
        stack: [(0, None); 8],
        stack_len: 0,
        heap: None,
        extra_bytes: 0,
        error: None,
    };

    if unsafe { ob_hash_size(replacements_hash) } > 0 {
        unsafe {
            ob_hash_foreach(
                replacements_hash,
                collect_patches_cb,
                (&raw mut ctx) as VALUE,
            );
        }
    }
    if let Some(err) = ctx.error {
        return Err(NativeError::Decode(err.into()));
    }

    // Sort patches by field number so newly appended fields are emitted deterministically.
    if let Some(ref mut vec) = ctx.heap {
        vec.sort_unstable_by_key(|&(f, _)| f);
    } else if ctx.stack_len > 1 {
        ctx.stack[..ctx.stack_len].sort_unstable_by_key(|&(f, _)| f);
    }

    let patches: &[PatchEntry<'_>] = match ctx.heap {
        Some(ref v) => v.as_slice(),
        None => &ctx.stack[..ctx.stack_len],
    };

    if patches.is_empty() {
        validate_message(slice, 0).map_err(|_| {
            NativeError::Decode("omnibuf: splice failed on malformed packet".into())
        })?;
        if prefix.is_empty() {
            return Ok(make_bin_str(slice));
        }
        return SPLICE_BUF.with(|cell| {
            let mut out = cell.borrow_mut();
            out.clear();
            out.reserve(prefix.len() + slice.len());
            out.extend_from_slice(prefix);
            out.extend_from_slice(slice);
            let res = make_bin_str(out.as_slice());
            if out.capacity() > MAX_RETAINED_SPLICE_CAP {
                out.clear();
                out.shrink_to(4096);
            }
            Ok(res)
        });
    }

    let total_cap = prefix
        .len()
        .checked_add(slice.len())
        .and_then(|n| n.checked_add(ctx.extra_bytes))
        .ok_or_else(|| NativeError::Decode("omnibuf: splice output size overflow".into()))?;

    SPLICE_BUF.with(|cell| {
        let mut out = cell.borrow_mut();
        out.clear();
        out.reserve(total_cap);
        out.extend_from_slice(prefix);

        let mut emitted_mask: u64 = 0;
        let mut emitted_vec: Option<Vec<bool>> = if patches.len() > 64 {
            Some(vec![false; patches.len()])
        } else {
            None
        };

        let mut pos = 0usize;
        let mut span_start = 0usize;

        while pos < slice.len() {
            let field_start = pos;
            let Some((field_num, wt, next)) = read_tag_at(slice, pos) else {
                return Err(NativeError::Decode(
                    "omnibuf: splice failed on malformed packet".into(),
                ));
            };
            let field_end = if field_num == 0 {
                if wt != WIRE_SUB_MSG {
                    return Err(NativeError::Decode(
                        "omnibuf: splice failed on malformed Field #0 wire type".into(),
                    ));
                }
                validate_field0(slice, next, 0).map_err(|_| {
                    NativeError::Decode("omnibuf: splice failed on malformed packet".into())
                })?
            } else {
                skip_value_opt(slice, next, wt).ok_or_else(|| {
                    NativeError::Decode("omnibuf: splice failed on malformed packet".into())
                })?
            };

            if let Some(idx) = patches.iter().position(|&(f, _)| f == u64::from(field_num)) {
                if field_start > span_start {
                    out.extend_from_slice(&slice[span_start..field_start]);
                }
                let already = match emitted_vec {
                    Some(ref mut v) => {
                        let prev = v[idx];
                        v[idx] = true;
                        prev
                    }
                    None => {
                        let bit = 1u64 << idx;
                        let prev = (emitted_mask & bit) != 0;
                        emitted_mask |= bit;
                        prev
                    }
                };
                if !already && let Some(pbytes) = patches[idx].1 {
                    out.extend_from_slice(pbytes);
                }
                span_start = field_end;
            }
            pos = field_end;
        }

        if span_start < slice.len() {
            out.extend_from_slice(&slice[span_start..]);
        }

        for (i, &(_, patch_opt)) in patches.iter().enumerate() {
            let was_emitted = match emitted_vec {
                Some(ref v) => v[i],
                None => (emitted_mask & (1u64 << i)) != 0,
            };
            if !was_emitted && let Some(pbytes) = patch_opt {
                out.extend_from_slice(pbytes);
            }
        }

        let res = make_bin_str(out.as_slice());
        if out.capacity() > MAX_RETAINED_SPLICE_CAP {
            out.clear();
            out.shrink_to(4096);
        }
        Ok(res)
    })
}
