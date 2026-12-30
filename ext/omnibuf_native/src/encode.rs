use std::cell::RefCell;
use std::ffi::c_int;

use omnibuf_core::wire::{MAX_FIELD_NUMBER, MAX_NESTING_DEPTH, WIRE_SUB_MSG, encode_zigzag};

use crate::NativeError;
use crate::ruby_ffi::{
    ST_CONTINUE, VALUE, fast_qnil, fast_try_num2dbl, fast_try_num2i64, fast_try_num2u64, gc_guard,
    is_nil, is_truthy, make_bin_str, make_bin_str_uninit, ob_hash_foreach, ob_hash_lookup,
    ob_hash_p, ob_hash_size, ob_msg_get_oneof_cases, ob_msg_inspect, ob_msg_set_schema_id,
    ob_obj_class, ob_obj_is_kind_of, ob_rarray_info, ob_rstring_bytes_info, ob_rstring_info,
    ob_rstring_ptr, rstring_bytes,
};
use crate::schema::{ElemKind, FieldDef, FieldKind, ScalarKind, SchemaDef, with_schemas};
use crate::simd::is_ascii_simd;

const INITIAL_BUF_LEN: usize = 8192;
const MAX_RETAINED_BUF_LEN: usize = 262_144;
const LARGE_BLOB_THRESHOLD: usize = 2048;
const MAX_DEFERRED_BLOBS: usize = 16;

thread_local! {
    static ENCODE_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; INITIAL_BUF_LEN]);
}

struct EncodeBufGuard<'a> {
    buf: &'a mut Vec<u8>,
}

impl Drop for EncodeBufGuard<'_> {
    fn drop(&mut self) {
        if self.buf.len() > MAX_RETAINED_BUF_LEN {
            self.buf.resize(INITIAL_BUF_LEN, 0);
            self.buf.shrink_to(INITIAL_BUF_LEN);
        }
    }
}

#[inline(always)]
fn with_encode_buf<R>(
    f: impl FnOnce(&mut Vec<u8>) -> Result<R, NativeError>,
) -> Result<R, NativeError> {
    ENCODE_BUF.with(|cell| {
        if let Ok(mut storage) = cell.try_borrow_mut() {
            let guard = EncodeBufGuard { buf: &mut storage };
            f(guard.buf)
        } else {
            let mut fallback = vec![0u8; INITIAL_BUF_LEN];
            f(&mut fallback)
        }
    })
}

#[derive(Clone, Copy)]
struct DeferredBlob {
    /// Bytes already stored in `ENCODE_BUF` to the right (after) this blob.
    buf_written_after: usize,
    /// Ruby String VALUE (kept on the C/Rust stack so CRuby's conservative GC pins it).
    val: VALUE,
    len: usize,
}

/// Backward-writing byte buffer that emits container length prefixes directly
/// after encoding children, avoiding memmove shifts on containers >16 KiB,
/// and defers large string/bytes blobs so they are copied once straight into
/// the final Ruby String.
struct RevBuf<'a> {
    buf: &'a mut Vec<u8>,
    pos: usize,
    deferred_bytes: usize,
    blobs: [DeferredBlob; MAX_DEFERRED_BLOBS],
    blobs_len: usize,
}

impl<'a> RevBuf<'a> {
    #[inline(always)]
    fn new(buf: &'a mut Vec<u8>) -> Self {
        let pos = buf.len();
        Self {
            buf,
            pos,
            deferred_bytes: 0,
            blobs: [DeferredBlob {
                buf_written_after: 0,
                val: 0,
                len: 0,
            }; MAX_DEFERRED_BLOBS],
            blobs_len: 0,
        }
    }

    #[inline(always)]
    fn buf_written(&self) -> usize {
        self.buf.len() - self.pos
    }

    #[inline(always)]
    fn written(&self) -> usize {
        (self.buf.len() - self.pos) + self.deferred_bytes
    }

    #[inline(always)]
    fn as_buf_slice(&self) -> &[u8] {
        unsafe { self.buf.get_unchecked(self.pos..) }
    }

    #[inline(always)]
    fn defer_blob(&mut self, val: VALUE, len: usize) -> bool {
        if self.blobs_len < MAX_DEFERRED_BLOBS {
            self.blobs[self.blobs_len] = DeferredBlob {
                buf_written_after: self.buf_written(),
                val,
                len,
            };
            self.blobs_len += 1;
            self.deferred_bytes += len;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn ensure(&mut self, n: usize) {
        if self.pos < n {
            self.grow(n);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, n: usize) {
        let old_len = self.buf.len();
        let used = old_len - self.pos;
        let needed = used
            .checked_add(n)
            .expect("omnibuf: encode buffer overflow");
        let new_len = needed.next_power_of_two().max(old_len.saturating_mul(2));
        self.buf.resize(new_len, 0);
        let new_pos = new_len - used;
        self.buf.copy_within(self.pos..old_len, new_pos);
        self.pos = new_pos;
    }

    #[inline(always)]
    fn write_u8(&mut self, b: u8) {
        self.ensure(1);
        self.pos -= 1;
        unsafe {
            *self.buf.as_mut_ptr().add(self.pos) = b;
        }
    }

    #[inline(always)]
    fn write_bytes(&mut self, src: &[u8]) {
        let len = src.len();
        if len == 0 {
            return;
        }
        self.ensure(len);
        self.pos -= len;
        unsafe {
            std::ptr::copy_nonoverlapping(src.as_ptr(), self.buf.as_mut_ptr().add(self.pos), len);
        }
    }

    #[inline(always)]
    fn write_u16_le(&mut self, v: u16) {
        self.ensure(2);
        self.pos -= 2;
        unsafe {
            std::ptr::copy_nonoverlapping(
                v.to_le_bytes().as_ptr(),
                self.buf.as_mut_ptr().add(self.pos),
                2,
            );
        }
    }

    #[inline(always)]
    fn write_u32_le(&mut self, v: u32) {
        self.ensure(4);
        self.pos -= 4;
        unsafe {
            std::ptr::copy_nonoverlapping(
                v.to_le_bytes().as_ptr(),
                self.buf.as_mut_ptr().add(self.pos),
                4,
            );
        }
    }

    #[inline(always)]
    fn write_u64_le(&mut self, v: u64) {
        self.ensure(8);
        self.pos -= 8;
        unsafe {
            std::ptr::copy_nonoverlapping(
                v.to_le_bytes().as_ptr(),
                self.buf.as_mut_ptr().add(self.pos),
                8,
            );
        }
    }

    #[inline(always)]
    fn write_varint(&mut self, v: u64) {
        if v < 128 {
            self.write_u8(((v as u8) << 1) | 1);
        } else if v < 16_384 {
            self.write_u16_le(((v as u16) << 2) | 2);
        } else if v < 536_870_912 {
            self.write_u32_le(((v as u32) << 3) | 4);
        } else {
            self.ensure(9);
            self.pos -= 9;
            unsafe {
                let p = self.buf.as_mut_ptr().add(self.pos);
                *p = 0;
                std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), p.add(1), 8);
            }
        }
    }

    #[inline(always)]
    fn write_container_len(&mut self, body_len: usize) {
        if body_len <= 16_383 {
            self.write_u16_le(((body_len as u16) << 2) | 2);
        } else {
            self.write_varint(body_len as u64);
        }
    }

    #[inline(always)]
    fn finish_to_bin_str(self, root_guard: VALUE) -> VALUE {
        if self.blobs_len == 0 {
            let s = make_bin_str(self.as_buf_slice());
            gc_guard(root_guard);
            return s;
        }
        self.finish_with_blobs(root_guard)
    }

    #[cold]
    #[inline(never)]
    fn finish_with_blobs(self, root_guard: VALUE) -> VALUE {
        let total_len = self.written();
        let (str_val, dst_ptr) = make_bin_str_uninit(total_len);
        let buf_slice = self.as_buf_slice();
        let buf_len = buf_slice.len();
        let mut buf_cursor = 0usize;
        let mut dst_cursor = 0usize;

        for i in (0..self.blobs_len).rev() {
            let blob = self.blobs[i];
            let split = buf_len - blob.buf_written_after;
            let prefix_chunk = split - buf_cursor;
            if prefix_chunk > 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        buf_slice.as_ptr().add(buf_cursor),
                        dst_ptr.add(dst_cursor),
                        prefix_chunk,
                    );
                }
                dst_cursor += prefix_chunk;
                buf_cursor = split;
            }
            // Re-fetch RSTRING_PTR after make_bin_str_uninit so GC compaction is handled safely.
            let src_ptr = unsafe { ob_rstring_ptr(blob.val) };
            unsafe {
                std::ptr::copy_nonoverlapping(src_ptr, dst_ptr.add(dst_cursor), blob.len);
            }
            dst_cursor += blob.len;
        }

        let rem = buf_len - buf_cursor;
        if rem > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buf_slice.as_ptr().add(buf_cursor),
                    dst_ptr.add(dst_cursor),
                    rem,
                );
            }
        }

        std::hint::black_box(&self.blobs);
        gc_guard(root_guard);
        str_val
    }
}

#[inline(always)]
fn validate_string_val(v: VALUE) -> Result<(*const u8, usize), NativeError> {
    let mut ptr: *const u8 = std::ptr::null();
    let mut len: usize = 0;
    let mut utf8_ok: c_int = 0;
    if unsafe { ob_rstring_info(v, &raw mut ptr, &raw mut len, &raw mut utf8_ok) } == 0 {
        return Err(NativeError::Encode("omnibuf: expected String".into()));
    }
    if len > 0 && utf8_ok == 0 {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        if !is_ascii_simd(bytes) && std::str::from_utf8(bytes).is_err() {
            return Err(NativeError::Encode("omnibuf: invalid UTF-8 string".into()));
        }
    }
    Ok((ptr, len))
}

#[inline(always)]
fn write_string_checked_rev(
    out: &mut RevBuf<'_>,
    v: VALUE,
    omit_empty: bool,
) -> Result<bool, NativeError> {
    let (ptr, len) = validate_string_val(v)?;
    if len == 0 {
        if omit_empty {
            return Ok(false);
        }
        out.write_varint(0);
        return Ok(true);
    }
    if len >= LARGE_BLOB_THRESHOLD && out.defer_blob(v, len) {
        out.write_varint(len as u64);
        return Ok(true);
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    out.write_bytes(bytes);
    out.write_varint(len as u64);
    gc_guard(v);
    Ok(true)
}

#[inline(always)]
fn write_bytes_checked_rev(
    out: &mut RevBuf<'_>,
    v: VALUE,
    omit_empty: bool,
) -> Result<bool, NativeError> {
    let mut ptr: *const u8 = std::ptr::null();
    let mut len: usize = 0;
    if unsafe { ob_rstring_bytes_info(v, &raw mut ptr, &raw mut len) } == 0 {
        return Err(NativeError::Encode(
            "omnibuf: expected binary String".into(),
        ));
    }
    if len == 0 {
        if omit_empty {
            return Ok(false);
        }
        out.write_varint(0);
        return Ok(true);
    }
    if len >= LARGE_BLOB_THRESHOLD && out.defer_blob(v, len) {
        out.write_varint(len as u64);
        return Ok(true);
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    out.write_bytes(bytes);
    out.write_varint(len as u64);
    gc_guard(v);
    Ok(true)
}

#[inline(always)]
fn read_u64_checked(v: VALUE) -> Result<u64, NativeError> {
    fast_try_num2u64(v).ok_or_else(|| {
        NativeError::Encode("omnibuf: expected non-negative Integer in uint64 range".into())
    })
}

#[inline(always)]
fn read_i64_checked(v: VALUE) -> Result<i64, NativeError> {
    fast_try_num2i64(v)
        .ok_or_else(|| NativeError::Encode("omnibuf: expected Integer in int64 range".into()))
}

#[inline(always)]
fn read_f64_checked(v: VALUE) -> Result<f64, NativeError> {
    fast_try_num2dbl(v)
        .ok_or_else(|| NativeError::Encode("omnibuf: expected Numeric for float field".into()))
}

#[inline(always)]
fn write_scalar_payload_rev(
    out: &mut RevBuf<'_>,
    kind: ScalarKind,
    v: VALUE,
) -> Result<(), NativeError> {
    match kind {
        ScalarKind::Uint32 => {
            let u = read_u64_checked(v)? & 0xFFFF_FFFF;
            out.write_varint(u);
        }
        ScalarKind::Uint64 => {
            let u = read_u64_checked(v)?;
            out.write_varint(u);
        }
        ScalarKind::Sint32 => {
            let n = read_i64_checked(v)?;
            if n < i64::from(i32::MIN) || n > i64::from(i32::MAX) {
                return Err(NativeError::Encode(
                    "omnibuf: sint32 out of int32 range".into(),
                ));
            }
            out.write_varint(encode_zigzag(i64::from(n as i32)));
        }
        ScalarKind::Sint64 => {
            let n = read_i64_checked(v)?;
            out.write_varint(encode_zigzag(n));
        }
        ScalarKind::Bool => {
            out.write_u8(if is_truthy(v) { 1 } else { 0 });
        }
        ScalarKind::Fixed32 => {
            let u = read_u64_checked(v)? as u32;
            out.write_u32_le(u);
        }
        ScalarKind::Fixed64 => {
            let u = read_u64_checked(v)?;
            out.write_u64_le(u);
        }
        ScalarKind::Sfixed32 => {
            let n = read_i64_checked(v)? as i32;
            out.write_u32_le(n as u32);
        }
        ScalarKind::Sfixed64 => {
            let n = read_i64_checked(v)?;
            out.write_u64_le(n as u64);
        }
        ScalarKind::Float32 => {
            let f = read_f64_checked(v)? as f32;
            out.write_u32_le(f.to_bits());
        }
        ScalarKind::Float64 => {
            let f = read_f64_checked(v)?;
            out.write_u64_le(f.to_bits());
        }
        ScalarKind::String => {
            write_string_checked_rev(out, v, false)?;
        }
        ScalarKind::Bytes => {
            write_bytes_checked_rev(out, v, false)?;
        }
    }
    Ok(())
}

#[inline(always)]
fn write_elem_rev(
    out: &mut RevBuf<'_>,
    schemas: &[SchemaDef],
    elem: ElemKind,
    v: VALUE,
    deterministic: bool,
    depth: usize,
) -> Result<(), NativeError> {
    match elem {
        ElemKind::Scalar(s) => write_scalar_payload_rev(out, s, v),
        ElemKind::SubMsg(sub_id) => {
            let start = out.written();
            encode_object_rev(out, schemas, sub_id, v, deterministic, depth + 1)?;
            let body_len = out.written() - start;
            out.write_container_len(body_len);
            Ok(())
        }
    }
}

struct HashCollectCtx {
    stack: [(VALUE, VALUE); 16],
    stack_len: usize,
    heap: Option<Vec<(VALUE, VALUE)>>,
}

unsafe extern "C" fn collect_hash_cb(key: VALUE, val: VALUE, arg: VALUE) -> c_int {
    let ctx = unsafe { &mut *(arg as *mut HashCollectCtx) };
    if let Some(ref mut vec) = ctx.heap {
        vec.push((key, val));
    } else if ctx.stack_len < ctx.stack.len() {
        ctx.stack[ctx.stack_len] = (key, val);
        ctx.stack_len += 1;
    } else {
        let mut vec = Vec::with_capacity(32);
        vec.extend_from_slice(&ctx.stack);
        vec.push((key, val));
        ctx.heap = Some(vec);
    }
    ST_CONTINUE
}

/// Extracts and writes a scalar field in ONE pass (no double extraction for omit_empty).
#[inline(always)]
fn write_scalar_field_rev(
    out: &mut RevBuf<'_>,
    f: &FieldDef,
    scalar: ScalarKind,
    val: VALUE,
) -> Result<(), NativeError> {
    if is_nil(val) {
        return Ok(());
    }
    let omit = f.omit_empty && f.oneof_sym.is_none();
    match scalar {
        ScalarKind::Bool => {
            let b = is_truthy(val);
            if !b && omit {
                return Ok(());
            }
            if b {
                out.write_bytes(&f.bool_true_tag_bytes[..f.bool_true_tag_len as usize]);
            } else {
                out.write_bytes(&f.tag_bytes[..f.tag_len as usize]);
            }
            return Ok(());
        }
        ScalarKind::Uint32 => {
            let u = read_u64_checked(val)? & 0xFFFF_FFFF;
            if omit && u == 0 {
                return Ok(());
            }
            out.write_varint(u);
        }
        ScalarKind::Uint64 => {
            let u = read_u64_checked(val)?;
            if omit && u == 0 {
                return Ok(());
            }
            out.write_varint(u);
        }
        ScalarKind::Sint32 => {
            let n = read_i64_checked(val)?;
            if n < i64::from(i32::MIN) || n > i64::from(i32::MAX) {
                return Err(NativeError::Encode(
                    "omnibuf: sint32 out of int32 range".into(),
                ));
            }
            let n32 = n as i32;
            if omit && n32 == 0 {
                return Ok(());
            }
            out.write_varint(encode_zigzag(i64::from(n32)));
        }
        ScalarKind::Sint64 => {
            let n = read_i64_checked(val)?;
            if omit && n == 0 {
                return Ok(());
            }
            out.write_varint(encode_zigzag(n));
        }
        ScalarKind::Fixed32 => {
            let u = (read_u64_checked(val)? & 0xFFFF_FFFF) as u32;
            if omit && u == 0 {
                return Ok(());
            }
            out.write_u32_le(u);
        }
        ScalarKind::Fixed64 => {
            let u = read_u64_checked(val)?;
            if omit && u == 0 {
                return Ok(());
            }
            out.write_u64_le(u);
        }
        ScalarKind::Sfixed32 => {
            let n = read_i64_checked(val)? as i32;
            if omit && n == 0 {
                return Ok(());
            }
            out.write_u32_le(n as u32);
        }
        ScalarKind::Sfixed64 => {
            let n = read_i64_checked(val)?;
            if omit && n == 0 {
                return Ok(());
            }
            out.write_u64_le(n as u64);
        }
        ScalarKind::Float32 => {
            let bits = (read_f64_checked(val)? as f32).to_bits();
            if omit && bits == 0 {
                return Ok(());
            }
            out.write_u32_le(bits);
        }
        ScalarKind::Float64 => {
            let bits = read_f64_checked(val)?.to_bits();
            if omit && bits == 0 {
                return Ok(());
            }
            out.write_u64_le(bits);
        }
        ScalarKind::String => {
            if !write_string_checked_rev(out, val, omit)? {
                return Ok(());
            }
        }
        ScalarKind::Bytes => {
            if !write_bytes_checked_rev(out, val, omit)? {
                return Ok(());
            }
        }
    }
    out.write_bytes(&f.tag_bytes[..f.tag_len as usize]);
    Ok(())
}

#[inline(always)]
fn write_field_rev(
    out: &mut RevBuf<'_>,
    schemas: &[SchemaDef],
    f: &FieldDef,
    val: VALUE,
    deterministic: bool,
    depth: usize,
) -> Result<(), NativeError> {
    match f.kind {
        FieldKind::Scalar(scalar) => write_scalar_field_rev(out, f, scalar, val),
        FieldKind::SubMsg(sub_id) => {
            if is_nil(val) {
                return Ok(());
            }
            let start = out.written();
            encode_object_rev(out, schemas, sub_id, val, deterministic, depth + 1)?;
            let body_len = out.written() - start;
            out.write_container_len(body_len);
            out.write_bytes(&f.tag_bytes[..f.tag_len as usize]);
            Ok(())
        }
        FieldKind::Array(elem_kind) => {
            if is_nil(val) {
                return Ok(());
            }
            let mut ptr: *const VALUE = std::ptr::null();
            let mut len: usize = 0;
            if unsafe { ob_rarray_info(val, &raw mut ptr, &raw mut len) } == 0 {
                return Err(NativeError::Encode("omnibuf: expected Array".into()));
            }
            if len == 0 && f.omit_empty {
                return Ok(());
            }
            if depth + 1 > MAX_NESTING_DEPTH {
                return Err(NativeError::Encode(
                    "omnibuf: container nesting depth exceeded".into(),
                ));
            }
            let start = out.written();
            if len <= 32 {
                let mut stack_items = [0usize; 32];
                if len > 0 {
                    let src = unsafe { std::slice::from_raw_parts(ptr, len) };
                    stack_items[..len].copy_from_slice(src);
                }
                for &item in stack_items[..len].iter().rev() {
                    write_elem_rev(out, schemas, elem_kind, item, deterministic, depth + 1)?;
                }
                gc_guard(val);
            } else {
                let items: Vec<VALUE> = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
                for &item in items.iter().rev() {
                    write_elem_rev(out, schemas, elem_kind, item, deterministic, depth + 1)?;
                }
                gc_guard(val);
            }
            out.write_varint(len as u64);
            out.write_u8(elem_kind.wire_type());
            let body_len = out.written() - start;
            out.write_container_len(body_len);
            out.write_bytes(&f.tag_bytes[..f.tag_len as usize]);
            Ok(())
        }
        FieldKind::Map { key, val: val_kind } => {
            write_map_field_rev(out, schemas, f, key, val_kind, val, deterministic, depth)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_map_field_rev(
    out: &mut RevBuf<'_>,
    schemas: &[SchemaDef],
    f: &FieldDef,
    key: ScalarKind,
    val_kind: ElemKind,
    val: VALUE,
    deterministic: bool,
    depth: usize,
) -> Result<(), NativeError> {
    if is_nil(val) {
        return Ok(());
    }
    if unsafe { ob_hash_p(val) } == 0 {
        return Err(NativeError::Encode("omnibuf: expected Hash".into()));
    }
    let size = unsafe { ob_hash_size(val) };
    if size == 0 && f.omit_empty {
        return Ok(());
    }
    if depth + 1 > MAX_NESTING_DEPTH {
        return Err(NativeError::Encode(
            "omnibuf: container nesting depth exceeded".into(),
        ));
    }

    let mut ctx = HashCollectCtx {
        stack: [(0, 0); 16],
        stack_len: 0,
        heap: if size > 16 {
            Some(Vec::with_capacity(size))
        } else {
            None
        },
    };
    unsafe {
        ob_hash_foreach(val, collect_hash_cb, (&raw mut ctx) as VALUE);
    }

    let pairs: &mut [(VALUE, VALUE)] = match ctx.heap {
        Some(ref mut v) => v.as_mut_slice(),
        None => &mut ctx.stack[..ctx.stack_len],
    };

    let start = out.written();
    if deterministic && pairs.len() > 1 {
        match key {
            ScalarKind::String => {
                for &(k, _) in pairs.iter() {
                    validate_string_val(k)?;
                }
                pairs
                    .sort_unstable_by(|a, b| unsafe { rstring_bytes(a.0).cmp(rstring_bytes(b.0)) });
                for &(k, v) in pairs.iter().rev() {
                    write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                    let k_bytes = unsafe { rstring_bytes(k) };
                    if k_bytes.len() >= LARGE_BLOB_THRESHOLD && out.defer_blob(k, k_bytes.len()) {
                        out.write_varint(k_bytes.len() as u64);
                    } else {
                        out.write_bytes(k_bytes);
                        out.write_varint(k_bytes.len() as u64);
                    }
                }
            }
            ScalarKind::Uint32 | ScalarKind::Uint64 | ScalarKind::Fixed32 | ScalarKind::Fixed64 => {
                if pairs.len() <= 16 {
                    let mut keyed = [(0u64, 0usize, 0usize); 16];
                    for (i, &(k, v)) in pairs.iter().enumerate() {
                        keyed[i] = (read_u64_checked(k)?, k, v);
                    }
                    let slice = &mut keyed[..pairs.len()];
                    slice.sort_unstable_by_key(|e| e.0);
                    for &(_, k, v) in slice.iter().rev() {
                        write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                        write_scalar_payload_rev(out, key, k)?;
                    }
                } else {
                    let mut keyed: Vec<(u64, VALUE, VALUE)> = Vec::with_capacity(pairs.len());
                    for &(k, v) in pairs.iter() {
                        keyed.push((read_u64_checked(k)?, k, v));
                    }
                    keyed.sort_unstable_by_key(|e| e.0);
                    for (_, k, v) in keyed.into_iter().rev() {
                        write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                        write_scalar_payload_rev(out, key, k)?;
                    }
                }
            }
            ScalarKind::Sint32
            | ScalarKind::Sint64
            | ScalarKind::Sfixed32
            | ScalarKind::Sfixed64 => {
                if pairs.len() <= 16 {
                    let mut keyed = [(0i64, 0usize, 0usize); 16];
                    for (i, &(k, v)) in pairs.iter().enumerate() {
                        keyed[i] = (read_i64_checked(k)?, k, v);
                    }
                    let slice = &mut keyed[..pairs.len()];
                    slice.sort_unstable_by_key(|e| e.0);
                    for &(_, k, v) in slice.iter().rev() {
                        write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                        write_scalar_payload_rev(out, key, k)?;
                    }
                } else {
                    let mut keyed: Vec<(i64, VALUE, VALUE)> = Vec::with_capacity(pairs.len());
                    for &(k, v) in pairs.iter() {
                        keyed.push((read_i64_checked(k)?, k, v));
                    }
                    keyed.sort_unstable_by_key(|e| e.0);
                    for (_, k, v) in keyed.into_iter().rev() {
                        write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                        write_scalar_payload_rev(out, key, k)?;
                    }
                }
            }
            ScalarKind::Bool => {
                pairs.sort_unstable_by_key(|&(k, _)| u8::from(is_truthy(k)));
                for &(k, v) in pairs.iter().rev() {
                    write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
                    out.write_u8(u8::from(is_truthy(k)));
                }
            }
            _ => unreachable!(),
        }
    } else {
        for &(k, v) in pairs.iter().rev() {
            write_elem_rev(out, schemas, val_kind, v, deterministic, depth + 1)?;
            write_scalar_payload_rev(out, key, k)?;
        }
    }
    gc_guard(val);
    out.write_varint(size as u64);
    out.write_u8(val_kind.wire_type());
    out.write_u8(key.wire_type());
    let body_len = out.written() - start;
    out.write_container_len(body_len);
    out.write_bytes(&f.tag_bytes[..f.tag_len as usize]);
    Ok(())
}

fn encode_object_rev(
    out: &mut RevBuf<'_>,
    schemas: &[SchemaDef],
    schema_id: usize,
    obj: VALUE,
    deterministic: bool,
    depth: usize,
) -> Result<(), NativeError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(NativeError::Encode(
            "omnibuf: encode nesting depth exceeded".into(),
        ));
    }
    let schema = schemas
        .get(schema_id)
        .ok_or_else(|| NativeError::Encode("omnibuf: invalid schema_id".into()))?;

    let mut obj_schema_id: usize = usize::MAX;
    let mut slots_ptr: *const VALUE = std::ptr::null();
    let mut cap: u32 = 0;
    if unsafe {
        ob_msg_inspect(
            obj,
            &raw mut obj_schema_id,
            &raw mut slots_ptr,
            &raw mut cap,
        )
    } == 0
    {
        return Err(NativeError::Encode(
            "omnibuf: unexpected submessage class".into(),
        ));
    }
    if obj_schema_id != schema_id {
        let obj_klass = unsafe { ob_obj_class(obj) };
        if obj_klass == schema.klass {
            unsafe { ob_msg_set_schema_id(obj, schema_id) };
        } else if unsafe { ob_obj_is_kind_of(obj, schema.klass) } == 0 {
            return Err(NativeError::Encode(
                "omnibuf: unexpected submessage class".into(),
            ));
        }
    }

    let qnil = fast_qnil();
    let cap_usize = cap as usize;

    if !schema.has_oneofs {
        for f in schema.fields.iter().rev() {
            let slot = f.slot_idx as usize;
            let val = if slot < cap_usize {
                unsafe { *slots_ptr.add(slot) }
            } else {
                qnil
            };
            write_field_rev(out, schemas, f, val, deterministic, depth)?;
        }
        gc_guard(obj);
        return Ok(());
    }

    let oneof_cases = {
        let h = unsafe { ob_msg_get_oneof_cases(obj) };
        if unsafe { ob_hash_p(h) } != 0 {
            Some(h)
        } else {
            None
        }
    };

    for f in schema.fields.iter().rev() {
        if let Some(group_sym) = f.oneof_sym {
            let Some(h) = oneof_cases else {
                continue;
            };
            let active = unsafe { ob_hash_lookup(h, group_sym) };
            if active != f.attr_sym {
                continue;
            }
        }
        let slot = f.slot_idx as usize;
        let val = if slot < cap_usize {
            unsafe { *slots_ptr.add(slot) }
        } else {
            qnil
        };
        write_field_rev(out, schemas, f, val, deterministic, depth)?;
    }

    gc_guard(obj);
    Ok(())
}

pub fn encode_with_schema(
    schema_id: usize,
    obj: VALUE,
    deterministic: bool,
) -> Result<VALUE, NativeError> {
    with_encode_buf(|storage| {
        let mut out = RevBuf::new(storage);
        with_schemas(|schemas| {
            encode_object_rev(&mut out, schemas, schema_id, obj, deterministic, 0)
        })?;
        Ok(out.finish_to_bin_str(obj))
    })
}

/// Encodes `[tag(field_num, WireSubMsg)][len][encoded_submsg]` for Opaque#splice_field.
pub fn encode_submsg_field(
    field_num: i64,
    schema_id: usize,
    obj: VALUE,
    deterministic: bool,
) -> Result<VALUE, NativeError> {
    if field_num <= 0 || field_num > MAX_FIELD_NUMBER as i64 {
        return Err(NativeError::Encode(
            "omnibuf: field number out of valid range".into(),
        ));
    }
    with_encode_buf(|storage| {
        let mut out = RevBuf::new(storage);
        let start = out.written();
        with_schemas(|schemas| {
            encode_object_rev(&mut out, schemas, schema_id, obj, deterministic, 1)
        })?;
        let body_len = out.written() - start;
        out.write_container_len(body_len);
        let tag = ((field_num as u64) << 4) | u64::from(WIRE_SUB_MSG);
        out.write_varint(tag);
        Ok(out.finish_to_bin_str(obj))
    })
}

/// Encodes `[tag(field_num, WireUint)][varint(val)]` into a caller-provided stack buffer.
#[inline(always)]
pub fn encode_uint64_field_into(
    field_num: i64,
    val: u64,
    dst: &mut [u8; 24],
) -> Result<usize, NativeError> {
    if field_num <= 0 || field_num > MAX_FIELD_NUMBER as i64 {
        return Err(NativeError::Encode(
            "omnibuf: field number out of valid range".into(),
        ));
    }
    let mut len = 0usize;
    let tag = ((field_num as u64) << 4) | u64::from(omnibuf_core::wire::WIRE_UINT);
    len += write_varint_into(&mut dst[len..], tag);
    len += write_varint_into(&mut dst[len..], val);
    Ok(len)
}

/// Encodes `[tag(field_num, WireUint)][varint(val)]` directly in Rust.
pub fn encode_uint64_field(field_num: i64, val: u64) -> Result<VALUE, NativeError> {
    let mut tmp = [0u8; 24];
    let len = encode_uint64_field_into(field_num, val, &mut tmp)?;
    Ok(make_bin_str(&tmp[..len]))
}

#[inline(always)]
fn write_varint_into(dst: &mut [u8], v: u64) -> usize {
    if v < 128 {
        dst[0] = ((v as u8) << 1) | 1;
        1
    } else if v < 16_384 {
        let le = (((v as u16) << 2) | 2).to_le_bytes();
        dst[0] = le[0];
        dst[1] = le[1];
        2
    } else if v < 536_870_912 {
        let le = (((v as u32) << 3) | 4).to_le_bytes();
        dst[..4].copy_from_slice(&le);
        4
    } else {
        dst[0] = 0;
        dst[1..9].copy_from_slice(&v.to_le_bytes());
        9
    }
}
