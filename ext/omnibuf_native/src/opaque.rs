use std::ffi::c_int;

use omnibuf_core::field0::validate_field0;
use omnibuf_core::wire::{
    MAX_FIELD_NUMBER, WIRE_BOOL_FALSE, WIRE_BOOL_TRUE, WIRE_FIXED32, WIRE_FIXED64, WIRE_FLOAT32,
    WIRE_FLOAT64, WIRE_SFIXED32, WIRE_SFIXED64, WIRE_SINT, WIRE_STRING, WIRE_SUB_MSG, WIRE_UINT,
    decode_varint, decode_zigzag, read_tag_at, skip_value_opt, validate_message,
};

use crate::NativeError;
use crate::ruby_ffi::{
    ST_CONTINUE, ST_STOP, VALUE, fast_i64_to_num, fast_qfalse, fast_qnil, fast_qtrue,
    fast_u64_to_num, gc_guard, make_bin_str, make_bin_str_uninit, ob_ary_new_from_values,
    ob_dbl2num, ob_hash_foreach, ob_hash_lookup, ob_hash_p, ob_hash_size, ob_nil_p,
    ob_opaque_get_inline_rep_at, ob_opaque_new_raw, ob_rstring_len, ob_rstring_ptr,
    ob_str_new_utf8_ascii, ob_str_new_utf8_valid, ob_string_p, ob_try_num2u64, rstring_bytes,
};
use crate::simd::is_ascii_simd;

#[inline(always)]
fn varint_to_usize(v: u64) -> Result<usize, NativeError> {
    usize::try_from(v)
        .map_err(|_| NativeError::Decode("omnibuf: length exceeds platform address space".into()))
}

#[inline(always)]
fn borrow_slice<'a>(buf_v: VALUE, start: usize, end: usize) -> Result<&'a [u8], NativeError> {
    if unsafe { ob_string_p(buf_v) } == 0 {
        return Err(NativeError::Decode("omnibuf: expected String".into()));
    }
    let raw = unsafe { rstring_bytes(buf_v) };
    if start > end || end > raw.len() {
        gc_guard(buf_v);
        return Err(NativeError::Decode(
            "omnibuf: slice bounds out of range".into(),
        ));
    }
    Ok(&raw[start..end])
}

#[inline]
fn locate_last_inner(
    slice: &[u8],
    target_field: i64,
    expected_wt: i64,
) -> Result<Option<(usize, usize, u8)>, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(None);
    }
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
                    found = Some((next, val_end, wt));
                }
            } else if i64::from(wt) == expected_wt {
                found = Some((next, val_end, wt));
            }
        }
        pos = val_end;
    }

    Ok(found)
}

/// Zero-buffer-copy UTF-8 string lookup: scans `buf_v[start..end]` directly (no GC possible),
/// validates UTF-8, copies ONLY the matched string value, then allocates the Ruby String.
pub fn get_string_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let Some((vs, ve, _)) = locate_last_inner(slice, field_num, i64::from(WIRE_STRING))? else {
        gc_guard(buf_v);
        return Ok(unsafe { ob_str_new_utf8_ascii(b"".as_ptr(), 0) });
    };
    let val_slice = &slice[vs..ve];
    let (len, n) = decode_varint(val_slice)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid string length".into()))?;
    let blen = varint_to_usize(len)?;
    let str_end = n
        .checked_add(blen)
        .ok_or_else(|| NativeError::Decode("omnibuf: string length overflow".into()))?;
    if str_end != val_slice.len() {
        gc_guard(buf_v);
        return Err(NativeError::Decode(
            "omnibuf: truncated string value".into(),
        ));
    }
    let str_bytes = &val_slice[n..str_end];
    let is_ascii = is_ascii_simd(str_bytes);
    if !is_ascii && std::str::from_utf8(str_bytes).is_err() {
        gc_guard(buf_v);
        return Err(NativeError::Decode("omnibuf: invalid UTF-8 string".into()));
    }
    if blen <= 256 {
        let mut stack_buf = [0u8; 256];
        stack_buf[..blen].copy_from_slice(str_bytes);
        gc_guard(buf_v);
        Ok(unsafe {
            if is_ascii {
                ob_str_new_utf8_ascii(stack_buf.as_ptr(), blen)
            } else {
                ob_str_new_utf8_valid(stack_buf.as_ptr(), blen)
            }
        })
    } else {
        let owned = str_bytes.to_vec();
        gc_guard(buf_v);
        Ok(unsafe {
            if is_ascii {
                ob_str_new_utf8_ascii(owned.as_ptr(), blen)
            } else {
                ob_str_new_utf8_valid(owned.as_ptr(), blen)
            }
        })
    }
}

pub fn get_bytes_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let Some((vs, ve, _)) =
        locate_last_inner(slice, field_num, i64::from(omnibuf_core::wire::WIRE_BYTES))?
    else {
        gc_guard(buf_v);
        return Ok(make_bin_str(b""));
    };
    let val_slice = &slice[vs..ve];
    let (len, n) = decode_varint(val_slice)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid bytes length".into()))?;
    let blen = varint_to_usize(len)?;
    let bytes_end = n
        .checked_add(blen)
        .ok_or_else(|| NativeError::Decode("omnibuf: bytes length overflow".into()))?;
    if bytes_end != val_slice.len() {
        gc_guard(buf_v);
        return Err(NativeError::Decode("omnibuf: truncated bytes value".into()));
    }
    let abs_off = start + vs + n;
    let (out_str, dst_ptr) = make_bin_str_uninit(blen);
    if blen > 0 {
        let fresh_src = unsafe { ob_rstring_ptr(buf_v).add(abs_off) };
        unsafe { std::ptr::copy_nonoverlapping(fresh_src, dst_ptr, blen) };
    }
    gc_guard(buf_v);
    Ok(out_str)
}

pub fn get_uint64_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_UINT))? {
        None => 0u64,
        Some((vs, ve, _)) => {
            decode_varint(&slice[vs..ve])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid uint64 varint".into()))?
                .0
        }
    };
    gc_guard(buf_v);
    Ok(fast_u64_to_num(res))
}

pub fn get_uint32_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_UINT))? {
        None => 0u64,
        Some((vs, ve, _)) => {
            decode_varint(&slice[vs..ve])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid uint32 varint".into()))?
                .0
                & 0xFFFF_FFFF
        }
    };
    gc_guard(buf_v);
    Ok(fast_u64_to_num(res))
}

pub fn get_sint64_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_SINT))? {
        None => 0i64,
        Some((vs, ve, _)) => {
            let (u, _) = decode_varint(&slice[vs..ve])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid sint64 varint".into()))?;
            decode_zigzag(u)
        }
    };
    gc_guard(buf_v);
    Ok(fast_i64_to_num(res))
}

pub fn get_sint32_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_SINT))? {
        None => 0i64,
        Some((vs, ve, _)) => {
            let (u, _) = decode_varint(&slice[vs..ve])
                .ok_or_else(|| NativeError::Decode("omnibuf: invalid sint32 varint".into()))?;
            i64::from(decode_zigzag(u) as i32)
        }
    };
    gc_guard(buf_v);
    Ok(fast_i64_to_num(res))
}

pub fn get_bool_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = matches!(
        locate_last_inner(slice, field_num, i64::from(WIRE_BOOL_FALSE))?,
        Some((_, _, WIRE_BOOL_TRUE))
    );
    gc_guard(buf_v);
    Ok(if res { fast_qtrue() } else { fast_qfalse() })
}

pub fn get_fixed32_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_FIXED32))? {
        None => 0u64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        }
    };
    gc_guard(buf_v);
    Ok(fast_u64_to_num(res))
}

pub fn get_sfixed32_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_SFIXED32))? {
        None => 0i64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        }
    };
    gc_guard(buf_v);
    Ok(fast_i64_to_num(res))
}

pub fn get_fixed64_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_FIXED64))? {
        None => 0u64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        }
    };
    gc_guard(buf_v);
    Ok(fast_u64_to_num(res))
}

pub fn get_sfixed64_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_SFIXED64))? {
        None => 0i64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        }
    };
    gc_guard(buf_v);
    Ok(fast_i64_to_num(res))
}

pub fn get_float32_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_FLOAT32))? {
        None => 0.0f64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        }
    };
    gc_guard(buf_v);
    Ok(unsafe { ob_dbl2num(res) })
}

pub fn get_float64_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    field_num: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let res = match locate_last_inner(slice, field_num, i64::from(WIRE_FLOAT64))? {
        None => 0.0f64,
        Some((vs, ve, _)) => {
            let b = &slice[vs..ve];
            f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        }
    };
    gc_guard(buf_v);
    Ok(unsafe { ob_dbl2num(res) })
}

enum SubmsgSpan {
    Absent,
    Single(usize, usize),
    Merged(Vec<u8>),
}

fn scan_submsg_segments(slice: &[u8], target_field: i64) -> Result<SubmsgSpan, NativeError> {
    if target_field <= 0 || target_field > MAX_FIELD_NUMBER as i64 {
        return Ok(SubmsgSpan::Absent);
    }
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
            let blen = varint_to_usize(len)?;
            let body_start = next + n;
            let body_end = body_start
                .checked_add(blen)
                .ok_or_else(|| NativeError::Decode("omnibuf: submessage length overflow".into()))?;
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
        return Ok(SubmsgSpan::Absent);
    };
    if let Some(ranges) = extra {
        let mut total = 0usize;
        for &(x, y) in &ranges {
            validate_message(&slice[x..y], 0).map_err(|_| {
                NativeError::Decode("omnibuf: malformed WireSubMsg segment in merge".into())
            })?;
            total = total
                .checked_add(y - x)
                .ok_or_else(|| NativeError::Decode("omnibuf: merged submessage overflow".into()))?;
        }
        let mut out = Vec::with_capacity(total);
        for (x, y) in ranges {
            out.extend_from_slice(&slice[x..y]);
        }
        Ok(SubmsgSpan::Merged(out))
    } else {
        Ok(SubmsgSpan::Single(a, b))
    }
}

pub fn locate_submsg_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    target_field: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let span = scan_submsg_segments(slice, target_field)?;
    gc_guard(buf_v);
    match span {
        SubmsgSpan::Absent => Ok(fast_qnil()),
        SubmsgSpan::Single(a, b) => {
            let vals = [
                fast_u64_to_num((start + a) as u64),
                fast_u64_to_num((start + b) as u64),
            ];
            Ok(unsafe { ob_ary_new_from_values(vals.as_ptr(), 2) })
        }
        SubmsgSpan::Merged(out) => Ok(make_bin_str(&out)),
    }
}

/// Zero-copy submessage locator that allocates a child ObOpaque TypedData directly.
pub fn opaque_submsg_obj_direct(
    opaque_klass: VALUE,
    buf_v: VALUE,
    start: usize,
    end: usize,
    target_field: i64,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let span = scan_submsg_segments(slice, target_field)?;
    match span {
        SubmsgSpan::Absent => {
            gc_guard(buf_v);
            Ok(fast_qnil())
        }
        SubmsgSpan::Single(a, b) => {
            let child = unsafe { ob_opaque_new_raw(opaque_klass, buf_v, start + a, start + b) };
            gc_guard(buf_v);
            Ok(child)
        }
        SubmsgSpan::Merged(out) => {
            let merged = make_bin_str(&out);
            let child = unsafe { ob_opaque_new_raw(opaque_klass, merged, 0, out.len()) };
            gc_guard(merged);
            gc_guard(buf_v);
            Ok(child)
        }
    }
}

/// Fused zero-copy locate + submessage-only copy + decode into a compiled schema class.
pub fn decode_submsg_direct(
    buf_v: VALUE,
    start: usize,
    end: usize,
    target_field: i64,
    schema_id: usize,
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    let slice = borrow_slice(buf_v, start, end)?;
    let span = scan_submsg_segments(slice, target_field)?;
    match span {
        SubmsgSpan::Absent => {
            gc_guard(buf_v);
            Ok(fast_qnil())
        }
        SubmsgSpan::Single(a, b) => {
            let len = b - a;
            if len <= 512 {
                let mut stack_buf = [0u8; 512];
                stack_buf[..len].copy_from_slice(&slice[a..b]);
                gc_guard(buf_v);
                crate::decode::decode_with_schema(
                    schema_id,
                    &stack_buf[..len],
                    max_depth,
                    max_elements,
                )
            } else {
                let owned = slice[a..b].to_vec();
                gc_guard(buf_v);
                crate::decode::decode_with_schema(schema_id, &owned, max_depth, max_elements)
            }
        }
        SubmsgSpan::Merged(out) => {
            gc_guard(buf_v);
            crate::decode::decode_with_schema(schema_id, &out, max_depth, max_elements)
        }
    }
}

#[derive(Clone, Copy)]
enum PatchSrc {
    Empty,
    Inline([u8; 24], u8),
    RubyStr(VALUE, usize),
}

impl PatchSrc {
    #[inline(always)]
    fn len(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Inline(_, n) => n as usize,
            Self::RubyStr(_, n) => n,
        }
    }
}

#[derive(Clone, Copy)]
struct PatchEntry {
    fnum: u64,
    src: PatchSrc,
}

#[derive(Clone, Copy)]
enum CopySpan {
    Orig(usize, usize),
    Patch(usize),
}

struct PatchCollectCtx {
    stack: [PatchEntry; 8],
    stack_len: usize,
    heap: Option<Vec<PatchEntry>>,
    error: Option<&'static str>,
}

unsafe extern "C" fn collect_patches_cb(key: VALUE, val: VALUE, arg: VALUE) -> c_int {
    let ctx = unsafe { &mut *(arg as *mut PatchCollectCtx) };
    let mut fnum: u64 = 0;
    if unsafe { ob_try_num2u64(key, &raw mut fnum) } == 0 || fnum == 0 || fnum > MAX_FIELD_NUMBER {
        ctx.error = Some("omnibuf: splice field number out of valid range");
        return ST_STOP;
    }
    let src = if unsafe { ob_string_p(val) } != 0 {
        let len = unsafe { ob_rstring_len(val) };
        if len == 0 {
            PatchSrc::Empty
        } else {
            PatchSrc::RubyStr(val, len)
        }
    } else {
        PatchSrc::Empty
    };

    let entry = PatchEntry { fnum, src };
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

/// 1-allocation, 1-copy, GC-compaction-safe wire splicer directly into the final Ruby String.
#[allow(clippy::too_many_arguments)]
pub fn splice_direct(
    prefix_v: Option<VALUE>,
    buf_v: VALUE,
    start: usize,
    end: usize,
    opaque_obj: VALUE,
    inline_count: u8,
    replacements_hash: VALUE,
) -> Result<VALUE, NativeError> {
    let prefix_len = if let Some(pv) = prefix_v {
        if unsafe { ob_string_p(pv) } == 0 {
            return Err(NativeError::Decode("omnibuf: expected String".into()));
        }
        unsafe { ob_rstring_len(pv) }
    } else {
        0
    };

    let mut ctx = PatchCollectCtx {
        stack: [PatchEntry {
            fnum: 0,
            src: PatchSrc::Empty,
        }; 8],
        stack_len: 0,
        heap: None,
        error: None,
    };

    if inline_count > 0 {
        for i in 0..inline_count {
            let mut fnum: u64 = 0;
            let mut is_inline: u8 = 0;
            let mut raw_str: VALUE = 0;
            let mut inline_ptr: *const u8 = std::ptr::null();
            let mut inline_len: u8 = 0;
            unsafe {
                ob_opaque_get_inline_rep_at(
                    opaque_obj,
                    i,
                    &raw mut fnum,
                    &raw mut is_inline,
                    &raw mut raw_str,
                    &raw mut inline_ptr,
                    &raw mut inline_len,
                );
            }
            if fnum == 0 || fnum > MAX_FIELD_NUMBER {
                return Err(NativeError::Decode(
                    "omnibuf: splice field number out of valid range".into(),
                ));
            }
            let src = if is_inline != 0 {
                if inline_len == 0 {
                    PatchSrc::Empty
                } else {
                    let mut arr = [0u8; 24];
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            inline_ptr,
                            arr.as_mut_ptr(),
                            inline_len as usize,
                        );
                    }
                    PatchSrc::Inline(arr, inline_len)
                }
            } else if unsafe { ob_string_p(raw_str) } != 0 {
                let len = unsafe { ob_rstring_len(raw_str) };
                if len == 0 {
                    PatchSrc::Empty
                } else {
                    PatchSrc::RubyStr(raw_str, len)
                }
            } else {
                PatchSrc::Empty
            };
            ctx.stack[ctx.stack_len] = PatchEntry { fnum, src };
            ctx.stack_len += 1;
        }
    } else if unsafe { ob_nil_p(replacements_hash) } == 0 {
        if unsafe { ob_hash_p(replacements_hash) } == 0 {
            return Err(NativeError::Decode(
                "omnibuf: splice replacements must be a Hash".into(),
            ));
        }
        if unsafe { ob_hash_size(replacements_hash) } > 0 {
            unsafe {
                ob_hash_foreach(
                    replacements_hash,
                    collect_patches_cb,
                    (&raw mut ctx) as VALUE,
                );
            }
        }
    }

    if let Some(err) = ctx.error {
        return Err(NativeError::Decode(err.into()));
    }

    if let Some(ref mut vec) = ctx.heap {
        vec.sort_unstable_by_key(|e| e.fnum);
    } else if ctx.stack_len > 1 {
        ctx.stack[..ctx.stack_len].sort_unstable_by_key(|e| e.fnum);
    }

    let patches: &[PatchEntry] = match ctx.heap {
        Some(ref v) => v.as_slice(),
        None => &ctx.stack[..ctx.stack_len],
    };

    let slice = borrow_slice(buf_v, start, end)?;
    let slice_len = slice.len();

    if patches.is_empty() {
        validate_message(slice, 0).map_err(|_| {
            NativeError::Decode("omnibuf: splice failed on malformed packet".into())
        })?;
        let total_len = prefix_len
            .checked_add(slice_len)
            .ok_or_else(|| NativeError::Decode("omnibuf: splice output size overflow".into()))?;
        let (out_str, dst_ptr) = make_bin_str_uninit(total_len);
        let mut cursor = 0usize;
        if let Some(pv) = prefix_v
            && prefix_len > 0
        {
            let p_ptr = unsafe { ob_rstring_ptr(pv) };
            unsafe { std::ptr::copy_nonoverlapping(p_ptr, dst_ptr, prefix_len) };
            cursor += prefix_len;
        }
        if slice_len > 0 {
            let s_ptr = unsafe { ob_rstring_ptr(buf_v).add(start) };
            unsafe { std::ptr::copy_nonoverlapping(s_ptr, dst_ptr.add(cursor), slice_len) };
        }
        gc_guard(buf_v);
        if let Some(pv) = prefix_v {
            gc_guard(pv);
        }
        return Ok(out_str);
    }

    let mut spans_stack = [CopySpan::Orig(0, 0); 16];
    let mut spans_len = 0usize;
    let mut spans_heap: Option<Vec<CopySpan>> = None;
    let mut total_len = prefix_len;

    macro_rules! push_span {
        ($span:expr) => {
            if let Some(ref mut v) = spans_heap {
                v.push($span);
            } else if spans_len < spans_stack.len() {
                spans_stack[spans_len] = $span;
                spans_len += 1;
            } else {
                let mut v = Vec::with_capacity(32);
                v.extend_from_slice(&spans_stack);
                v.push($span);
                spans_heap = Some(v);
            }
        };
    }

    let mut emitted_mask: u64 = 0;
    let mut emitted_vec: Option<Vec<bool>> = if patches.len() > 64 {
        Some(vec![false; patches.len()])
    } else {
        None
    };

    let mut pos = 0usize;
    let mut span_start = 0usize;

    while pos < slice_len {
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

        if let Some(idx) = patches.iter().position(|e| e.fnum == u64::from(field_num)) {
            if field_start > span_start {
                let chunk_len = field_start - span_start;
                total_len = total_len.checked_add(chunk_len).ok_or_else(|| {
                    NativeError::Decode("omnibuf: splice output size overflow".into())
                })?;
                push_span!(CopySpan::Orig(span_start, field_start));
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
            if !already {
                let plen = patches[idx].src.len();
                if plen > 0 {
                    total_len = total_len.checked_add(plen).ok_or_else(|| {
                        NativeError::Decode("omnibuf: splice output size overflow".into())
                    })?;
                    push_span!(CopySpan::Patch(idx));
                }
            }
            span_start = field_end;
        }
        pos = field_end;
    }

    if span_start < slice_len {
        let chunk_len = slice_len - span_start;
        total_len = total_len
            .checked_add(chunk_len)
            .ok_or_else(|| NativeError::Decode("omnibuf: splice output size overflow".into()))?;
        push_span!(CopySpan::Orig(span_start, slice_len));
    }

    for (i, entry) in patches.iter().enumerate() {
        let was_emitted = match emitted_vec {
            Some(ref v) => v[i],
            None => (emitted_mask & (1u64 << i)) != 0,
        };
        if !was_emitted {
            let plen = entry.src.len();
            if plen > 0 {
                total_len = total_len.checked_add(plen).ok_or_else(|| {
                    NativeError::Decode("omnibuf: splice output size overflow".into())
                })?;
                push_span!(CopySpan::Patch(i));
            }
        }
    }

    // Single allocation of the final Ruby String; re-fetch all RSTRING_PTRs after this point.
    let (out_str, dst_ptr) = make_bin_str_uninit(total_len);
    let mut cursor = 0usize;

    if let Some(pv) = prefix_v
        && prefix_len > 0
    {
        let p_ptr = unsafe { ob_rstring_ptr(pv) };
        unsafe { std::ptr::copy_nonoverlapping(p_ptr, dst_ptr, prefix_len) };
        cursor += prefix_len;
    }

    let orig_base = unsafe { ob_rstring_ptr(buf_v).add(start) };
    let spans: &[CopySpan] = match spans_heap {
        Some(ref v) => v.as_slice(),
        None => &spans_stack[..spans_len],
    };

    for &span in spans {
        match span {
            CopySpan::Orig(a, b) => {
                let len = b - a;
                unsafe {
                    std::ptr::copy_nonoverlapping(orig_base.add(a), dst_ptr.add(cursor), len);
                }
                cursor += len;
            }
            CopySpan::Patch(idx) => match patches[idx].src {
                PatchSrc::Empty => {}
                PatchSrc::Inline(ref arr, len) => {
                    let n = len as usize;
                    unsafe {
                        std::ptr::copy_nonoverlapping(arr.as_ptr(), dst_ptr.add(cursor), n);
                    }
                    cursor += n;
                }
                PatchSrc::RubyStr(str_v, len) => {
                    // When >8 patches spilled to ctx.heap, re-fetch VALUE from the rooted Hash
                    // in case GC compaction moved the RString object during make_bin_str_uninit.
                    let fresh_v = if ctx.heap.is_some() {
                        unsafe {
                            ob_hash_lookup(replacements_hash, fast_u64_to_num(patches[idx].fnum))
                        }
                    } else {
                        str_v
                    };
                    let p_ptr = unsafe { ob_rstring_ptr(fresh_v) };
                    unsafe {
                        std::ptr::copy_nonoverlapping(p_ptr, dst_ptr.add(cursor), len);
                    }
                    cursor += len;
                }
            },
        }
    }

    std::hint::black_box(&ctx.stack);
    gc_guard(buf_v);
    gc_guard(opaque_obj);
    gc_guard(replacements_hash);
    if let Some(pv) = prefix_v {
        gc_guard(pv);
    }
    Ok(out_str)
}
