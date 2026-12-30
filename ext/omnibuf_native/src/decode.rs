use omnibuf_core::field0::validate_field0;
use omnibuf_core::wire::{
    MAX_NESTING_DEPTH, WIRE_BOOL_FALSE, WIRE_BOOL_TRUE, WIRE_SUB_MSG, decode_varint, decode_zigzag,
    read_tag_at, validate_value,
};

use crate::NativeError;
use crate::ruby_ffi::{
    VALUE, fast_i64_to_num, fast_qfalse, fast_qnil, fast_qtrue, fast_u64_to_num, gc_guard, is_nil,
    make_bin_str, make_utf8_str_checked, ob_array_p, ob_ary_new_capa, ob_ary_new_from_values,
    ob_ary_push, ob_ary_push_u64s, ob_dbl2num, ob_hash_aset, ob_hash_new_capa, ob_hash_p,
    ob_msg_alloc_raw, ob_msg_alloc_with_slots, ob_msg_get_oneof_cases, ob_msg_get_slot,
    ob_msg_set_oneof_cases, ob_msg_set_slot, ob_obj_class, ob_obj_is_kind_of,
    ob_str_new_utf8_ascii,
};
use crate::schema::{ElemKind, FieldDef, FieldKind, ScalarKind, SchemaDef, with_schemas};
use crate::simd::valid_bool_bytes_simd;

struct DecodeLimits {
    max_depth: usize,
    max_elements: usize,
    elements_used: usize,
}

impl DecodeLimits {
    #[inline(always)]
    fn consume(&mut self, count: usize) -> Result<(), NativeError> {
        self.elements_used = self
            .elements_used
            .checked_add(count)
            .ok_or_else(|| NativeError::Decode("omnibuf: element budget exceeded".into()))?;
        if self.elements_used > self.max_elements {
            return Err(NativeError::Decode(
                "omnibuf: element budget exceeded".into(),
            ));
        }
        Ok(())
    }
}

#[inline(always)]
fn read_varint_at(raw: &[u8], pos: &mut usize) -> Result<u64, NativeError> {
    let (v, n) = decode_varint(&raw[*pos..])
        .ok_or_else(|| NativeError::Decode("omnibuf: truncated or invalid varint".into()))?;
    *pos += n;
    Ok(v)
}

#[inline(always)]
fn read_len_at(raw: &[u8], pos: &mut usize) -> Result<usize, NativeError> {
    let v = read_varint_at(raw, pos)?;
    usize::try_from(v)
        .map_err(|_| NativeError::Decode("omnibuf: length exceeds platform address space".into()))
}

#[inline(always)]
fn read_bytes_slice<'a>(
    raw: &'a [u8],
    pos: &mut usize,
    len: usize,
) -> Result<&'a [u8], NativeError> {
    let end = pos
        .checked_add(len)
        .ok_or_else(|| NativeError::Decode("omnibuf: length overflow".into()))?;
    if end > raw.len() {
        return Err(NativeError::Decode(
            "omnibuf: unexpected end of buffer".into(),
        ));
    }
    let slice = &raw[*pos..end];
    *pos = end;
    Ok(slice)
}

#[inline(always)]
fn default_value_for_field(kind: FieldKind) -> VALUE {
    match kind {
        FieldKind::Scalar(
            ScalarKind::Uint32
            | ScalarKind::Uint64
            | ScalarKind::Sint32
            | ScalarKind::Sint64
            | ScalarKind::Fixed32
            | ScalarKind::Fixed64
            | ScalarKind::Sfixed32
            | ScalarKind::Sfixed64,
        ) => fast_i64_to_num(0),
        FieldKind::Scalar(ScalarKind::Bool) => fast_qfalse(),
        FieldKind::Scalar(ScalarKind::Float32 | ScalarKind::Float64) => unsafe { ob_dbl2num(0.0) },
        FieldKind::Scalar(ScalarKind::String) => unsafe { ob_str_new_utf8_ascii(b"".as_ptr(), 0) },
        FieldKind::Scalar(ScalarKind::Bytes) => make_bin_str(b""),
        FieldKind::SubMsg(_) => fast_qnil(),
        FieldKind::Array(_) => unsafe { ob_ary_new_capa(0) },
        FieldKind::Map { .. } => unsafe { ob_hash_new_capa(0) },
    }
}

fn reset_object_fields(schema: &SchemaDef, obj: VALUE) {
    if schema.has_oneofs {
        let h = unsafe { ob_hash_new_capa(schema.oneof_groups.len()) };
        unsafe { ob_msg_set_oneof_cases(obj, h) };
    }
    for f in &schema.fields {
        let def_val = default_value_for_field(f.kind);
        unsafe { ob_msg_set_slot(obj, f.slot_idx, def_val) };
    }
}

#[inline(always)]
fn read_scalar_val(raw: &[u8], pos: &mut usize, kind: ScalarKind) -> Result<VALUE, NativeError> {
    match kind {
        ScalarKind::Uint32 => {
            let v = read_varint_at(raw, pos)? & 0xFFFF_FFFF;
            Ok(fast_u64_to_num(v))
        }
        ScalarKind::Uint64 => {
            let v = read_varint_at(raw, pos)?;
            Ok(fast_u64_to_num(v))
        }
        ScalarKind::Sint32 => {
            let v = decode_zigzag(read_varint_at(raw, pos)?) as i32;
            Ok(fast_i64_to_num(i64::from(v)))
        }
        ScalarKind::Sint64 => {
            let v = decode_zigzag(read_varint_at(raw, pos)?);
            Ok(fast_i64_to_num(v))
        }
        ScalarKind::Bool => {
            let b = read_bytes_slice(raw, pos, 1)?[0];
            if b > 1 {
                return Err(NativeError::Decode("omnibuf: invalid bool byte".into()));
            }
            Ok(if b != 0 { fast_qtrue() } else { fast_qfalse() })
        }
        ScalarKind::Fixed32 => {
            let b = read_bytes_slice(raw, pos, 4)?;
            let v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            Ok(fast_u64_to_num(u64::from(v)))
        }
        ScalarKind::Fixed64 => {
            let b = read_bytes_slice(raw, pos, 8)?;
            let v = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            Ok(fast_u64_to_num(v))
        }
        ScalarKind::Sfixed32 => {
            let b = read_bytes_slice(raw, pos, 4)?;
            let v = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            Ok(fast_i64_to_num(i64::from(v)))
        }
        ScalarKind::Sfixed64 => {
            let b = read_bytes_slice(raw, pos, 8)?;
            let v = i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            Ok(fast_i64_to_num(v))
        }
        ScalarKind::Float32 => {
            let b = read_bytes_slice(raw, pos, 4)?;
            let v = f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            Ok(unsafe { ob_dbl2num(v) })
        }
        ScalarKind::Float64 => {
            let b = read_bytes_slice(raw, pos, 8)?;
            let v = f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            Ok(unsafe { ob_dbl2num(v) })
        }
        ScalarKind::String => {
            let len = read_len_at(raw, pos)?;
            let bytes = read_bytes_slice(raw, pos, len)?;
            make_utf8_str_checked(bytes).map_err(|e| NativeError::Decode(e.into()))
        }
        ScalarKind::Bytes => {
            let len = read_len_at(raw, pos)?;
            let bytes = read_bytes_slice(raw, pos, len)?;
            Ok(make_bin_str(bytes))
        }
    }
}

#[inline(always)]
fn read_elem_val(
    raw: &[u8],
    pos: &mut usize,
    schemas: &[SchemaDef],
    elem: ElemKind,
    depth: usize,
    limits: &mut DecodeLimits,
) -> Result<VALUE, NativeError> {
    match elem {
        ElemKind::Scalar(s) => read_scalar_val(raw, pos, s),
        ElemKind::SubMsg(sub_id) => {
            let len = read_len_at(raw, pos)?;
            let body = read_bytes_slice(raw, pos, len)?;
            decode_new_object(body, schemas, sub_id, depth + 1, limits)
        }
    }
}

fn assign_oneof_field(schema: &SchemaDef, obj: VALUE, f: &FieldDef, val: VALUE) {
    if let Some(group_sym) = f.oneof_sym {
        let mut h = unsafe { ob_msg_get_oneof_cases(obj) };
        if unsafe { ob_hash_p(h) } == 0 {
            h = unsafe { ob_hash_new_capa(schema.oneof_groups.len()) };
            unsafe { ob_msg_set_oneof_cases(obj, h) };
        }
        if let Some(siblings) = schema.oneof_groups.get(&group_sym) {
            for &sib_idx in siblings {
                let sib = &schema.fields[sib_idx];
                if sib.attr_sym != f.attr_sym {
                    let def_v = default_value_for_field(sib.kind);
                    unsafe { ob_msg_set_slot(obj, sib.slot_idx, def_v) };
                }
            }
        }
        unsafe { ob_hash_aset(h, group_sym, f.attr_sym) };
        gc_guard(h);
    }
    unsafe { ob_msg_set_slot(obj, f.slot_idx, val) };
    gc_guard(val);
}

fn decode_into_object(
    raw: &[u8],
    schemas: &[SchemaDef],
    schema_id: usize,
    obj: VALUE,
    depth: usize,
    limits: &mut DecodeLimits,
    is_fresh: bool,
) -> Result<(), NativeError> {
    if depth > limits.max_depth {
        return Err(NativeError::Decode(
            "omnibuf: nesting depth limit exceeded".into(),
        ));
    }
    let schema = schemas
        .get(schema_id)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid schema_id".into()))?;

    let mut seen_mask: u64 = 0;
    let mut seen_overflow: Option<Vec<bool>> = if is_fresh && schema.fields.len() > 64 {
        Some(vec![false; schema.fields.len()])
    } else {
        None
    };

    let mut pos = 0usize;
    while pos < raw.len() {
        let Some((field_num, wt, next)) = read_tag_at(raw, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: truncated or invalid tag".into(),
            ));
        };
        pos = next;

        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_field0(raw, pos, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed Field #0".into()))?;
            continue;
        }

        let Some(fidx) = schema.field_index(field_num) else {
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_value(raw, pos, wt, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed unknown field".into()))?;
            continue;
        };

        let f = &schema.fields[fidx];

        if let FieldKind::Scalar(ScalarKind::Bool) = f.kind {
            if wt == WIRE_BOOL_FALSE || wt == WIRE_BOOL_TRUE {
                let bval = if wt == WIRE_BOOL_TRUE {
                    fast_qtrue()
                } else {
                    fast_qfalse()
                };
                if schema.has_oneofs {
                    assign_oneof_field(schema, obj, f, bval);
                } else {
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, bval) };
                }
                mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
            } else {
                let adj_depth =
                    depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
                pos = validate_value(raw, pos, wt, adj_depth).map_err(|_| {
                    NativeError::Decode("omnibuf: malformed mismatched field".into())
                })?;
            }
            continue;
        }

        if wt != f.kind.wire_type() {
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_value(raw, pos, wt, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed mismatched field".into()))?;
            continue;
        }

        match f.kind {
            FieldKind::Scalar(scalar) => {
                let val = read_scalar_val(raw, &mut pos, scalar)?;
                if schema.has_oneofs {
                    assign_oneof_field(schema, obj, f, val);
                } else {
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, val) };
                }
                mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
            }
            FieldKind::SubMsg(sub_id) => {
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                let sub_schema = &schemas[sub_id];
                let existing = if !is_fresh || is_seen(fidx, seen_mask, &seen_overflow) {
                    let cur = unsafe { ob_msg_get_slot(obj, f.slot_idx) };
                    if !is_nil(cur) && unsafe { ob_obj_class(cur) } == sub_schema.klass {
                        Some(cur)
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(child) = existing {
                    decode_into_object(body, schemas, sub_id, child, depth + 1, limits, false)?;
                } else {
                    let child = decode_new_object(body, schemas, sub_id, depth + 1, limits)?;
                    if schema.has_oneofs {
                        assign_oneof_field(schema, obj, f, child);
                    } else {
                        unsafe { ob_msg_set_slot(obj, f.slot_idx, child) };
                    }
                    gc_guard(child);
                }
                mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
            }
            FieldKind::Array(elem_kind) => {
                if depth + 1 > limits.max_depth {
                    return Err(NativeError::Decode(
                        "omnibuf: nesting depth limit exceeded".into(),
                    ));
                }
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                if body.len() < 2 {
                    return Err(NativeError::Decode(
                        "omnibuf: truncated WireArray header".into(),
                    ));
                }
                let actual_et = body[0];
                if actual_et != elem_kind.wire_type() {
                    return Err(NativeError::Decode(
                        "omnibuf: WireArray element type mismatch".into(),
                    ));
                }
                let mut bpos = 1usize;
                let count = read_len_at(body, &mut bpos)?;
                let rem = body.len() - bpos;
                if count == 0 {
                    if rem != 0 {
                        return Err(NativeError::Decode(
                            "omnibuf: WireArray with count=0 has trailing bytes".into(),
                        ));
                    }
                    if !is_seen(fidx, seen_mask, &seen_overflow) && is_fresh {
                        let ary = unsafe { ob_ary_new_capa(0) };
                        unsafe { ob_msg_set_slot(obj, f.slot_idx, ary) };
                        mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
                    }
                    continue;
                }
                if count > rem {
                    return Err(NativeError::Decode(
                        "omnibuf: WireArray count exceeds remaining bytes".into(),
                    ));
                }
                limits.consume(count)?;

                // Batch-create small arrays on fresh objects in one Ruby C-API call.
                let fresh_field = is_fresh && !is_seen(fidx, seen_mask, &seen_overflow);
                if fresh_field && count <= 32 {
                    let mut vals = [0usize; 32];
                    if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Bool)) {
                        if rem != count {
                            return Err(NativeError::Decode(
                                "omnibuf: WireArray bool count mismatches byte length".into(),
                            ));
                        }
                        let slice = &body[bpos..];
                        if !valid_bool_bytes_simd(slice) {
                            return Err(NativeError::Decode(
                                "omnibuf: invalid WireArray bool byte".into(),
                            ));
                        }
                        let qtrue = fast_qtrue();
                        let qfalse = fast_qfalse();
                        for (i, &b) in slice.iter().enumerate() {
                            vals[i] = if b != 0 { qtrue } else { qfalse };
                        }
                        bpos = body.len();
                    } else if matches!(
                        elem_kind,
                        ElemKind::Scalar(ScalarKind::Uint32 | ScalarKind::Uint64)
                    ) {
                        let mask = if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Uint32)) {
                            0xFFFF_FFFFu64
                        } else {
                            u64::MAX
                        };
                        for val in vals.iter_mut().take(count) {
                            *val = fast_u64_to_num(read_varint_at(body, &mut bpos)? & mask);
                        }
                    } else {
                        for val in vals.iter_mut().take(count) {
                            *val = read_elem_val(
                                body,
                                &mut bpos,
                                schemas,
                                elem_kind,
                                depth + 1,
                                limits,
                            )?;
                        }
                    }
                    if bpos != body.len() {
                        return Err(NativeError::Decode(
                            "omnibuf: trailing bytes in WireArray".into(),
                        ));
                    }
                    let ary = unsafe { ob_ary_new_from_values(vals.as_ptr(), count) };
                    std::hint::black_box(&vals);
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, ary) };
                    gc_guard(ary);
                    mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
                    continue;
                }

                let ary = if !fresh_field {
                    let cur = unsafe { ob_msg_get_slot(obj, f.slot_idx) };
                    if unsafe { ob_array_p(cur) } != 0 {
                        cur
                    } else {
                        let a = unsafe { ob_ary_new_capa(count.min(4096)) };
                        unsafe { ob_msg_set_slot(obj, f.slot_idx, a) };
                        a
                    }
                } else {
                    let a = unsafe { ob_ary_new_capa(count.min(4096)) };
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, a) };
                    a
                };

                if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Bool)) {
                    if rem != count {
                        return Err(NativeError::Decode(
                            "omnibuf: WireArray bool count mismatches byte length".into(),
                        ));
                    }
                    let slice = &body[bpos..];
                    if !valid_bool_bytes_simd(slice) {
                        return Err(NativeError::Decode(
                            "omnibuf: invalid WireArray bool byte".into(),
                        ));
                    }
                    let qtrue = fast_qtrue();
                    let qfalse = fast_qfalse();
                    for &b in slice {
                        unsafe { ob_ary_push(ary, if b != 0 { qtrue } else { qfalse }) };
                    }
                    bpos = body.len();
                } else if matches!(
                    elem_kind,
                    ElemKind::Scalar(ScalarKind::Uint32 | ScalarKind::Uint64)
                ) {
                    let mask = if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Uint32)) {
                        0xFFFF_FFFFu64
                    } else {
                        u64::MAX
                    };
                    let mut chunk = [0u64; 64];
                    let mut c_len = 0usize;
                    for _ in 0..count {
                        chunk[c_len] = read_varint_at(body, &mut bpos)? & mask;
                        c_len += 1;
                        if c_len == 64 {
                            unsafe { ob_ary_push_u64s(ary, chunk.as_ptr(), 64) };
                            c_len = 0;
                        }
                    }
                    if c_len > 0 {
                        unsafe { ob_ary_push_u64s(ary, chunk.as_ptr(), c_len) };
                    }
                } else {
                    for _ in 0..count {
                        let item =
                            read_elem_val(body, &mut bpos, schemas, elem_kind, depth + 1, limits)?;
                        unsafe { ob_ary_push(ary, item) };
                        gc_guard(item);
                    }
                }
                gc_guard(ary);
                if bpos != body.len() {
                    return Err(NativeError::Decode(
                        "omnibuf: trailing bytes in WireArray".into(),
                    ));
                }
                mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
            }
            FieldKind::Map { key, val: val_kind } => {
                if depth + 1 > limits.max_depth {
                    return Err(NativeError::Decode(
                        "omnibuf: nesting depth limit exceeded".into(),
                    ));
                }
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                if body.len() < 3 {
                    return Err(NativeError::Decode(
                        "omnibuf: truncated WireMap header".into(),
                    ));
                }
                if body[0] != key.wire_type() || body[1] != val_kind.wire_type() {
                    return Err(NativeError::Decode("omnibuf: WireMap type mismatch".into()));
                }
                let mut bpos = 2usize;
                let count = read_len_at(body, &mut bpos)?;
                let rem = body.len() - bpos;
                if count == 0 {
                    if rem != 0 {
                        return Err(NativeError::Decode(
                            "omnibuf: WireMap with count=0 has trailing bytes".into(),
                        ));
                    }
                    if !is_seen(fidx, seen_mask, &seen_overflow) && is_fresh {
                        let h = unsafe { ob_hash_new_capa(0) };
                        unsafe { ob_msg_set_slot(obj, f.slot_idx, h) };
                        mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
                    }
                    continue;
                }
                if count > rem / 2 {
                    return Err(NativeError::Decode(
                        "omnibuf: WireMap count exceeds remaining bytes".into(),
                    ));
                }
                limits.consume(count)?;

                let h = if !is_fresh || is_seen(fidx, seen_mask, &seen_overflow) {
                    let cur = unsafe { ob_msg_get_slot(obj, f.slot_idx) };
                    if unsafe { ob_hash_p(cur) } != 0 {
                        cur
                    } else {
                        let nh = unsafe { ob_hash_new_capa(count.min(4096)) };
                        unsafe { ob_msg_set_slot(obj, f.slot_idx, nh) };
                        nh
                    }
                } else {
                    let nh = unsafe { ob_hash_new_capa(count.min(4096)) };
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, nh) };
                    nh
                };

                for _ in 0..count {
                    let k = read_scalar_val(body, &mut bpos, key)?;
                    let v = read_elem_val(body, &mut bpos, schemas, val_kind, depth + 1, limits)?;
                    unsafe { ob_hash_aset(h, k, v) };
                    gc_guard(k);
                    gc_guard(v);
                }
                gc_guard(h);
                if bpos != body.len() {
                    return Err(NativeError::Decode(
                        "omnibuf: trailing bytes in WireMap".into(),
                    ));
                }
                mark_seen(fidx, &mut seen_mask, &mut seen_overflow);
            }
        }
    }

    // For freshly allocated objects, initialize only the fields that did not appear on the wire.
    if is_fresh {
        let field_count = schema.fields.len();
        if field_count <= 64 {
            let all_mask = if field_count == 64 {
                u64::MAX
            } else {
                (1u64 << field_count) - 1
            };
            let mut missing = (!seen_mask) & all_mask;
            while missing != 0 {
                let idx = missing.trailing_zeros() as usize;
                missing &= missing - 1;
                let f = &schema.fields[idx];
                let def_v = default_value_for_field(f.kind);
                unsafe { ob_msg_set_slot(obj, f.slot_idx, def_v) };
            }
        } else if let Some(ref seen_vec) = seen_overflow {
            for (idx, &was_seen) in seen_vec.iter().enumerate() {
                if !was_seen {
                    let f = &schema.fields[idx];
                    let def_v = default_value_for_field(f.kind);
                    unsafe { ob_msg_set_slot(obj, f.slot_idx, def_v) };
                }
            }
        }
        if schema.has_oneofs && unsafe { ob_hash_p(ob_msg_get_oneof_cases(obj)) } == 0 {
            let h = unsafe { ob_hash_new_capa(schema.oneof_groups.len()) };
            unsafe { ob_msg_set_oneof_cases(obj, h) };
        }
    }

    gc_guard(obj);
    Ok(())
}

#[inline(always)]
fn mark_seen(idx: usize, mask: &mut u64, overflow: &mut Option<Vec<bool>>) {
    if idx < 64 {
        *mask |= 1u64 << idx;
    }
    if let Some(vec) = overflow {
        vec[idx] = true;
    }
}

#[inline(always)]
fn is_seen(idx: usize, mask: u64, overflow: &Option<Vec<bool>>) -> bool {
    if idx < 64 {
        (mask & (1u64 << idx)) != 0
    } else if let Some(vec) = overflow {
        vec[idx]
    } else {
        false
    }
}

fn decode_new_object(
    raw: &[u8],
    schemas: &[SchemaDef],
    schema_id: usize,
    depth: usize,
    limits: &mut DecodeLimits,
) -> Result<VALUE, NativeError> {
    if depth > limits.max_depth {
        return Err(NativeError::Decode(
            "omnibuf: nesting depth limit exceeded".into(),
        ));
    }
    let schema = schemas
        .get(schema_id)
        .ok_or_else(|| NativeError::Decode("omnibuf: invalid schema_id".into()))?;
    if !schema.has_oneofs && schema.slot_count <= 32 && schema.fields.len() <= 32 {
        return decode_new_object_batched(raw, schemas, schema_id, schema, depth, limits);
    }
    let obj = unsafe { ob_msg_alloc_raw(schema.klass, schema.slot_count, schema_id) };
    decode_into_object(raw, schemas, schema_id, obj, depth, limits, true)?;
    Ok(obj)
}

/// Fast path for fresh non-oneof messages (<=32 slots): decodes all fields onto the
/// stack (pinned by CRuby's conservative stack scanner) and constructs the ObMsg in
/// a single C call, avoiding per-field FFI crossings.
fn decode_new_object_batched(
    raw: &[u8],
    schemas: &[SchemaDef],
    schema_id: usize,
    schema: &SchemaDef,
    depth: usize,
    limits: &mut DecodeLimits,
) -> Result<VALUE, NativeError> {
    let qnil = fast_qnil();
    let mut slots = [qnil; 32];
    let mut seen_mask: u64 = 0;

    let mut pos = 0usize;
    while pos < raw.len() {
        let Some((field_num, wt, next)) = read_tag_at(raw, pos) else {
            return Err(NativeError::Decode(
                "omnibuf: truncated or invalid tag".into(),
            ));
        };
        pos = next;

        if field_num == 0 {
            if wt != WIRE_SUB_MSG {
                return Err(NativeError::Decode(
                    "omnibuf: Field #0 must be WireSubMsg".into(),
                ));
            }
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_field0(raw, pos, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed Field #0".into()))?;
            continue;
        }

        let Some(fidx) = schema.field_index(field_num) else {
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_value(raw, pos, wt, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed unknown field".into()))?;
            continue;
        };

        let f = &schema.fields[fidx];
        let sidx = f.slot_idx as usize;

        if let FieldKind::Scalar(ScalarKind::Bool) = f.kind {
            if wt == WIRE_BOOL_FALSE || wt == WIRE_BOOL_TRUE {
                slots[sidx] = if wt == WIRE_BOOL_TRUE {
                    fast_qtrue()
                } else {
                    fast_qfalse()
                };
                seen_mask |= 1u64 << fidx;
            } else {
                let adj_depth =
                    depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
                pos = validate_value(raw, pos, wt, adj_depth).map_err(|_| {
                    NativeError::Decode("omnibuf: malformed mismatched field".into())
                })?;
            }
            continue;
        }

        if wt != f.kind.wire_type() {
            let adj_depth =
                depth.saturating_add(MAX_NESTING_DEPTH.saturating_sub(limits.max_depth));
            pos = validate_value(raw, pos, wt, adj_depth)
                .map_err(|_| NativeError::Decode("omnibuf: malformed mismatched field".into()))?;
            continue;
        }

        match f.kind {
            FieldKind::Scalar(scalar) => {
                slots[sidx] = read_scalar_val(raw, &mut pos, scalar)?;
                seen_mask |= 1u64 << fidx;
            }
            FieldKind::SubMsg(sub_id) => {
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                let bit = 1u64 << fidx;
                if (seen_mask & bit) != 0 && !is_nil(slots[sidx]) {
                    decode_into_object(
                        body,
                        schemas,
                        sub_id,
                        slots[sidx],
                        depth + 1,
                        limits,
                        false,
                    )?;
                } else {
                    slots[sidx] = decode_new_object(body, schemas, sub_id, depth + 1, limits)?;
                    seen_mask |= bit;
                }
            }
            FieldKind::Array(elem_kind) => {
                if depth + 1 > limits.max_depth {
                    return Err(NativeError::Decode(
                        "omnibuf: nesting depth limit exceeded".into(),
                    ));
                }
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                if body.len() < 2 {
                    return Err(NativeError::Decode(
                        "omnibuf: truncated WireArray header".into(),
                    ));
                }
                if body[0] != elem_kind.wire_type() {
                    return Err(NativeError::Decode(
                        "omnibuf: WireArray element type mismatch".into(),
                    ));
                }
                let mut bpos = 1usize;
                let count = read_len_at(body, &mut bpos)?;
                let rem = body.len() - bpos;
                let bit = 1u64 << fidx;
                if count == 0 {
                    if rem != 0 {
                        return Err(NativeError::Decode(
                            "omnibuf: WireArray with count=0 has trailing bytes".into(),
                        ));
                    }
                    if (seen_mask & bit) == 0 {
                        slots[sidx] = unsafe { ob_ary_new_capa(0) };
                        seen_mask |= bit;
                    }
                    continue;
                }
                if count > rem {
                    return Err(NativeError::Decode(
                        "omnibuf: WireArray count exceeds remaining bytes".into(),
                    ));
                }
                limits.consume(count)?;

                if (seen_mask & bit) == 0 && count <= 32 {
                    let mut vals = [0usize; 32];
                    if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Bool)) {
                        if rem != count {
                            return Err(NativeError::Decode(
                                "omnibuf: WireArray bool count mismatches byte length".into(),
                            ));
                        }
                        let slice = &body[bpos..];
                        if !valid_bool_bytes_simd(slice) {
                            return Err(NativeError::Decode(
                                "omnibuf: invalid WireArray bool byte".into(),
                            ));
                        }
                        let qtrue = fast_qtrue();
                        let qfalse = fast_qfalse();
                        for (i, &b) in slice.iter().enumerate() {
                            vals[i] = if b != 0 { qtrue } else { qfalse };
                        }
                        bpos = body.len();
                    } else if matches!(
                        elem_kind,
                        ElemKind::Scalar(ScalarKind::Uint32 | ScalarKind::Uint64)
                    ) {
                        let mask = if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Uint32)) {
                            0xFFFF_FFFFu64
                        } else {
                            u64::MAX
                        };
                        for val in vals.iter_mut().take(count) {
                            *val = fast_u64_to_num(read_varint_at(body, &mut bpos)? & mask);
                        }
                    } else {
                        for val in vals.iter_mut().take(count) {
                            *val = read_elem_val(
                                body,
                                &mut bpos,
                                schemas,
                                elem_kind,
                                depth + 1,
                                limits,
                            )?;
                        }
                    }
                    if bpos != body.len() {
                        return Err(NativeError::Decode(
                            "omnibuf: trailing bytes in WireArray".into(),
                        ));
                    }
                    slots[sidx] = unsafe { ob_ary_new_from_values(vals.as_ptr(), count) };
                    std::hint::black_box(&vals);
                    seen_mask |= bit;
                    continue;
                }

                let ary = if (seen_mask & bit) != 0 && unsafe { ob_array_p(slots[sidx]) } != 0 {
                    slots[sidx]
                } else {
                    let a = unsafe { ob_ary_new_capa(count.min(4096)) };
                    slots[sidx] = a;
                    a
                };

                if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Bool)) {
                    if rem != count {
                        return Err(NativeError::Decode(
                            "omnibuf: WireArray bool count mismatches byte length".into(),
                        ));
                    }
                    let slice = &body[bpos..];
                    if !valid_bool_bytes_simd(slice) {
                        return Err(NativeError::Decode(
                            "omnibuf: invalid WireArray bool byte".into(),
                        ));
                    }
                    let qtrue = fast_qtrue();
                    let qfalse = fast_qfalse();
                    for &b in slice {
                        unsafe { ob_ary_push(ary, if b != 0 { qtrue } else { qfalse }) };
                    }
                    bpos = body.len();
                } else if matches!(
                    elem_kind,
                    ElemKind::Scalar(ScalarKind::Uint32 | ScalarKind::Uint64)
                ) {
                    let mask = if matches!(elem_kind, ElemKind::Scalar(ScalarKind::Uint32)) {
                        0xFFFF_FFFFu64
                    } else {
                        u64::MAX
                    };
                    let mut chunk = [0u64; 64];
                    let mut c_len = 0usize;
                    for _ in 0..count {
                        chunk[c_len] = read_varint_at(body, &mut bpos)? & mask;
                        c_len += 1;
                        if c_len == 64 {
                            unsafe { ob_ary_push_u64s(ary, chunk.as_ptr(), 64) };
                            c_len = 0;
                        }
                    }
                    if c_len > 0 {
                        unsafe { ob_ary_push_u64s(ary, chunk.as_ptr(), c_len) };
                    }
                } else {
                    for _ in 0..count {
                        let item =
                            read_elem_val(body, &mut bpos, schemas, elem_kind, depth + 1, limits)?;
                        unsafe { ob_ary_push(ary, item) };
                        gc_guard(item);
                    }
                }
                if bpos != body.len() {
                    return Err(NativeError::Decode(
                        "omnibuf: trailing bytes in WireArray".into(),
                    ));
                }
                seen_mask |= bit;
            }
            FieldKind::Map { key, val: val_kind } => {
                if depth + 1 > limits.max_depth {
                    return Err(NativeError::Decode(
                        "omnibuf: nesting depth limit exceeded".into(),
                    ));
                }
                let len = read_len_at(raw, &mut pos)?;
                let body = read_bytes_slice(raw, &mut pos, len)?;
                if body.len() < 3 {
                    return Err(NativeError::Decode(
                        "omnibuf: truncated WireMap header".into(),
                    ));
                }
                if body[0] != key.wire_type() || body[1] != val_kind.wire_type() {
                    return Err(NativeError::Decode("omnibuf: WireMap type mismatch".into()));
                }
                let mut bpos = 2usize;
                let count = read_len_at(body, &mut bpos)?;
                let rem = body.len() - bpos;
                let bit = 1u64 << fidx;
                if count == 0 {
                    if rem != 0 {
                        return Err(NativeError::Decode(
                            "omnibuf: WireMap with count=0 has trailing bytes".into(),
                        ));
                    }
                    if (seen_mask & bit) == 0 {
                        slots[sidx] = unsafe { ob_hash_new_capa(0) };
                        seen_mask |= bit;
                    }
                    continue;
                }
                if count > rem / 2 {
                    return Err(NativeError::Decode(
                        "omnibuf: WireMap count exceeds remaining bytes".into(),
                    ));
                }
                limits.consume(count)?;

                let h = if (seen_mask & bit) != 0 && unsafe { ob_hash_p(slots[sidx]) } != 0 {
                    slots[sidx]
                } else {
                    let nh = unsafe { ob_hash_new_capa(count.min(4096)) };
                    slots[sidx] = nh;
                    nh
                };
                for _ in 0..count {
                    let k = read_scalar_val(body, &mut bpos, key)?;
                    let v = read_elem_val(body, &mut bpos, schemas, val_kind, depth + 1, limits)?;
                    unsafe { ob_hash_aset(h, k, v) };
                    gc_guard(k);
                    gc_guard(v);
                }
                if bpos != body.len() {
                    return Err(NativeError::Decode(
                        "omnibuf: trailing bytes in WireMap".into(),
                    ));
                }
                seen_mask |= bit;
            }
        }
    }

    let field_count = schema.fields.len();
    let all_mask = (1u64 << field_count) - 1;
    let mut missing = (!seen_mask) & all_mask;
    while missing != 0 {
        let idx = missing.trailing_zeros() as usize;
        missing &= missing - 1;
        let f = &schema.fields[idx];
        slots[f.slot_idx as usize] = default_value_for_field(f.kind);
    }

    let obj = unsafe {
        ob_msg_alloc_with_slots(schema.klass, schema.slot_count, schema_id, slots.as_ptr())
    };
    std::hint::black_box(&slots);
    Ok(obj)
}

pub fn decode_with_schema(
    schema_id: usize,
    raw: &[u8],
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    let mut limits = DecodeLimits {
        max_depth,
        max_elements,
        elements_used: 0,
    };
    with_schemas(|schemas| decode_new_object(raw, schemas, schema_id, 0, &mut limits))
}

pub fn decode_into_with_schema(
    schema_id: usize,
    target: VALUE,
    raw: &[u8],
    merge: bool,
    max_depth: usize,
    max_elements: usize,
) -> Result<VALUE, NativeError> {
    let mut limits = DecodeLimits {
        max_depth,
        max_elements,
        elements_used: 0,
    };
    with_schemas(|schemas| {
        let schema = schemas
            .get(schema_id)
            .ok_or_else(|| NativeError::Decode("omnibuf: invalid schema_id".into()))?;
        if unsafe { ob_obj_class(target) } != schema.klass
            && unsafe { ob_obj_is_kind_of(target, schema.klass) } == 0
        {
            return Err(NativeError::Decode(
                "omnibuf: target object class mismatch".into(),
            ));
        }
        if !merge {
            reset_object_fields(schema, target);
        }
        decode_into_object(raw, schemas, schema_id, target, 0, &mut limits, false)?;
        gc_guard(target);
        Ok(target)
    })
}
