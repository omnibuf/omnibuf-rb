mod blind;
mod decode;
mod encode;
mod opaque;
mod ruby_ffi;
mod schema;
mod simd;

use std::cell::RefCell;
use std::ffi::{CString, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use omnibuf_core::wire::MAX_NESTING_DEPTH;
use ruby_ffi::{
    ID, RB_PASS_KEYWORDS, VALUE, fast_qfalse, fast_qnil, fast_qtrue, fast_try_num2i64,
    fast_try_num2u64, gc_guard, intern_cstr, is_nil, ob_c_fast_msg_to_omnibuf,
    ob_c_fast_msg_unmarshal, ob_c_try_encode_submsg_field, ob_const_get, ob_define_method,
    ob_define_module, ob_define_module_under, ob_define_msg_alloc_func,
    ob_define_opaque_alloc_func, ob_define_singleton_method, ob_define_slot_getter,
    ob_define_slot_setter, ob_funcallv, ob_funcallv_kw, ob_gc_register_mark_object, ob_hash_lookup,
    ob_hash_p, ob_id2sym, ob_keyword_given_p, ob_msg_get_oneof_cases, ob_msg_get_slot,
    ob_msg_initialize_copy, ob_msg_inspect, ob_msg_set_oneof_cases, ob_msg_set_schema_id,
    ob_msg_set_slot, ob_nil_p, ob_obj_class, ob_opaque_buf_getter, ob_opaque_end_pos_getter,
    ob_opaque_has_inline_rep, ob_opaque_init, ob_opaque_initialize_copy, ob_opaque_inspect,
    ob_opaque_reps_hash, ob_opaque_set_rep_inline, ob_opaque_set_rep_str,
    ob_opaque_start_pos_getter, ob_qnil, ob_raise, ob_rstring_is_binary, ob_rstring_len,
    ob_set_native_enabled, ob_string_p, ob_test, ob_try_num2u64, ob_u64_to_num, rstring_bytes,
};

const DEFAULT_MAX_ELEMENTS: usize = 1_048_576;
const MAX_RETAINED_INPUT_CAP: usize = 262_144;

thread_local! {
    static DECODE_INPUT_BUF: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(4096));
}

struct InputBufGuard<'a> {
    buf: &'a mut Vec<u8>,
}

impl Drop for InputBufGuard<'_> {
    fn drop(&mut self) {
        if self.buf.capacity() > MAX_RETAINED_INPUT_CAP {
            self.buf.clear();
            self.buf.shrink_to(4096);
        }
    }
}

pub enum NativeError {
    Decode(String),
    Encode(String),
}

static NATIVE_ENABLED: AtomicBool = AtomicBool::new(true);
static DECODE_ERR_CLASS: AtomicUsize = AtomicUsize::new(0);
static ENCODE_ERR_CLASS: AtomicUsize = AtomicUsize::new(0);
static OPAQUE_CLASS: AtomicUsize = AtomicUsize::new(0);

static SYM_UINT64: AtomicUsize = AtomicUsize::new(0);
static SYM_UINT32: AtomicUsize = AtomicUsize::new(0);
static SYM_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static SYM_SUBMSG: AtomicUsize = AtomicUsize::new(0);

static MID_B: AtomicUsize = AtomicUsize::new(0);
static MID_TO_OMNIBUF_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_UNMARSHAL_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_SUBMSG_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_STRING_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_UINT64_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_SUBMSG_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_SPLICE_FIELD_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_MARSHAL_RUBY: AtomicUsize = AtomicUsize::new(0);

/// Raises a Ruby exception without leaking Rust heap allocations across Ruby's longjmp.
#[cold]
#[inline(never)]
fn raise_native_err(err: NativeError) -> ! {
    let mut stack_buf = [0u8; 512];
    let exc_class = {
        let (cls, msg) = match err {
            NativeError::Decode(m) => (DECODE_ERR_CLASS.load(Ordering::Relaxed), m),
            NativeError::Encode(m) => (ENCODE_ERR_CLASS.load(Ordering::Relaxed), m),
        };
        let bytes = msg.as_bytes();
        let copy_len = bytes.len().min(stack_buf.len() - 1);
        for i in 0..copy_len {
            stack_buf[i] = if bytes[i] == 0 { b' ' } else { bytes[i] };
        }
        stack_buf[copy_len] = 0;
        cls
    };
    unsafe { ob_raise(exc_class, stack_buf.as_ptr().cast()) }
}

#[inline(always)]
fn unwrap_or_raise(res: Result<VALUE, NativeError>) -> VALUE {
    match res {
        Ok(v) => v,
        Err(e) => raise_native_err(e),
    }
}

#[inline(always)]
fn require_i64_decode(v: VALUE, msg: &str) -> Result<i64, NativeError> {
    fast_try_num2i64(v).ok_or_else(|| NativeError::Decode(msg.into()))
}

#[inline(always)]
fn require_i64_encode(v: VALUE, msg: &str) -> Result<i64, NativeError> {
    fast_try_num2i64(v).ok_or_else(|| NativeError::Encode(msg.into()))
}

#[inline(always)]
fn require_usize_decode(v: VALUE, msg: &str) -> Result<usize, NativeError> {
    let n = require_i64_decode(v, msg)?;
    usize::try_from(n).map_err(|_| NativeError::Decode(msg.into()))
}

#[inline(always)]
fn require_usize_encode(v: VALUE, msg: &str) -> Result<usize, NativeError> {
    let n = require_i64_encode(v, msg)?;
    usize::try_from(n).map_err(|_| NativeError::Encode(msg.into()))
}

/// Copies a Ruby String into a stack buffer (for <=2 KiB) or bounded thread-local scratch buffer
/// before running `f`, ensuring no borrowed pointer into RSTRING_PTR survives across GC/compaction.
#[inline(always)]
fn with_copied_string<R>(
    v: VALUE,
    f: impl FnOnce(&[u8]) -> Result<R, NativeError>,
) -> Result<R, NativeError> {
    if unsafe { ob_string_p(v) } == 0 {
        return Err(NativeError::Decode("omnibuf: expected String".into()));
    }
    let src = unsafe { rstring_bytes(v) };
    let len = src.len();
    if len <= 2048 {
        let mut stack_buf = std::mem::MaybeUninit::<[u8; 2048]>::uninit();
        let dst = stack_buf.as_mut_ptr().cast::<u8>();
        if len > 0 {
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst, len) };
        }
        gc_guard(v);
        let slice = unsafe { std::slice::from_raw_parts(dst, len) };
        return f(slice);
    }
    DECODE_INPUT_BUF.with(|cell| {
        if let Ok(mut buf) = cell.try_borrow_mut() {
            let guard = InputBufGuard { buf: &mut buf };
            guard.buf.clear();
            guard.buf.extend_from_slice(src);
            gc_guard(v);
            f(guard.buf.as_slice())
        } else {
            let owned = src.to_vec();
            gc_guard(v);
            f(&owned)
        }
    })
}

/// Copies `v[start..end]` into a bounded thread-local Rust scratch buffer before running `f`.
#[inline(always)]
fn with_copied_string_slice<R>(
    v: VALUE,
    start: i64,
    end: i64,
    f: impl FnOnce(&[u8], usize) -> Result<R, NativeError>,
) -> Result<R, NativeError> {
    if unsafe { ob_string_p(v) } == 0 {
        return Err(NativeError::Decode("omnibuf: expected String".into()));
    }
    let s = usize::try_from(start)
        .map_err(|_| NativeError::Decode("omnibuf: slice bounds out of range".into()))?;
    let e = usize::try_from(end)
        .map_err(|_| NativeError::Decode("omnibuf: slice bounds out of range".into()))?;
    DECODE_INPUT_BUF.with(|cell| {
        if let Ok(mut buf) = cell.try_borrow_mut() {
            let guard = InputBufGuard { buf: &mut buf };
            let raw = unsafe { rstring_bytes(v) };
            if s > e || e > raw.len() {
                gc_guard(v);
                return Err(NativeError::Decode(
                    "omnibuf: slice bounds out of range".into(),
                ));
            }
            guard.buf.clear();
            guard.buf.extend_from_slice(&raw[s..e]);
            gc_guard(v);
            f(guard.buf.as_slice(), s)
        } else {
            let raw = unsafe { rstring_bytes(v) };
            if s > e || e > raw.len() {
                gc_guard(v);
                return Err(NativeError::Decode(
                    "omnibuf: slice bounds out of range".into(),
                ));
            }
            let owned = raw[s..e].to_vec();
            gc_guard(v);
            f(&owned, s)
        }
    })
}

#[inline(always)]
fn opaque_has_rep(recv: VALUE, overflow: VALUE, inline_count: u8, field_num_v: VALUE) -> bool {
    if inline_count > 0 {
        if let Some(fnum) = fast_try_num2u64(field_num_v) {
            return unsafe { ob_opaque_has_inline_rep(recv, fnum) } != 0;
        }
        return false;
    }
    if unsafe { ob_nil_p(overflow) } != 0 || unsafe { ob_hash_p(overflow) } == 0 {
        return false;
    }
    unsafe { ob_nil_p(ob_hash_lookup(overflow, field_num_v)) == 0 }
}

// ============================================================================
// Direct C-API Fast-Path Instance / Class Methods
// ============================================================================

/// Fallback encoder invoked from `ob_c_fast_msg_to_omnibuf` when the C fast path declines.
///
/// # Safety
/// Must be called on the Ruby VM thread with a valid `recv` VALUE and `argv` pointing to
/// at least `argc` valid Ruby VALUEs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ob_rust_msg_to_omnibuf_fallback(
    argc: c_int,
    argv: *const VALUE,
    recv: VALUE,
) -> VALUE {
    if argc == 0 && NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut schema_id: usize = usize::MAX;
        let mut slots: *const VALUE = std::ptr::null();
        let mut cap: u32 = 0;
        if unsafe { ob_msg_inspect(recv, &raw mut schema_id, &raw mut slots, &raw mut cap) } != 0 {
            if schema_id != usize::MAX {
                return unwrap_or_raise(encode::encode_with_schema(schema_id, recv, true));
            }
            let klass = unsafe { ob_obj_class(recv) };
            if let Some(id) = schema::lookup_schema_by_class(klass) {
                unsafe { ob_msg_set_schema_id(recv, id) };
                return unwrap_or_raise(encode::encode_with_schema(id, recv, true));
            }
        }
    }
    let kw = if unsafe { ob_keyword_given_p() } != 0 {
        RB_PASS_KEYWORDS
    } else {
        0
    };
    unsafe {
        ob_funcallv_kw(
            recv,
            MID_TO_OMNIBUF_RUBY.load(Ordering::Relaxed),
            argc,
            argv,
            kw,
        )
    }
}

/// Fallback decoder invoked from `ob_c_fast_msg_unmarshal` when the C fast path declines.
///
/// # Safety
/// Must be called on the Ruby VM thread with a valid `klass` VALUE and `argv` pointing to
/// at least `argc` valid Ruby VALUEs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ob_rust_msg_unmarshal_fallback(
    argc: c_int,
    argv: *const VALUE,
    klass: VALUE,
) -> VALUE {
    if argc == 1
        && unsafe { ob_keyword_given_p() } == 0
        && NATIVE_ENABLED.load(Ordering::Relaxed)
        && let Some(schema_id) = schema::lookup_schema_by_class(klass)
    {
        let raw_v = unsafe { *argv };
        let res = with_copied_string(raw_v, |raw| {
            decode::decode_with_schema(schema_id, raw, MAX_NESTING_DEPTH, DEFAULT_MAX_ELEMENTS)
        });
        return unwrap_or_raise(res);
    }
    let kw = if unsafe { ob_keyword_given_p() } != 0 {
        RB_PASS_KEYWORDS
    } else {
        0
    };
    unsafe {
        ob_funcallv_kw(
            klass,
            MID_UNMARSHAL_RUBY.load(Ordering::Relaxed),
            argc,
            argv,
            kw,
        )
    }
}

unsafe extern "C" fn rb_msg_get_slot(recv: VALUE, idx_v: VALUE) -> VALUE {
    let idx = unwrap_or_raise(
        require_usize_decode(idx_v, "omnibuf: invalid slot index").map(|n| n as VALUE),
    );
    unsafe { ob_msg_get_slot(recv, idx as u32) }
}

unsafe extern "C" fn rb_msg_set_slot(recv: VALUE, idx_v: VALUE, val: VALUE) -> VALUE {
    let idx = unwrap_or_raise(
        require_usize_encode(idx_v, "omnibuf: invalid slot index").map(|n| n as VALUE),
    );
    unsafe { ob_msg_set_slot(recv, idx as u32, val) };
    val
}

unsafe extern "C" fn rb_msg_get_oneof_cases(recv: VALUE) -> VALUE {
    unsafe { ob_msg_get_oneof_cases(recv) }
}

unsafe extern "C" fn rb_msg_set_oneof_cases(recv: VALUE, h: VALUE) -> VALUE {
    unsafe { ob_msg_set_oneof_cases(recv, h) };
    h
}

unsafe extern "C" fn rb_fast_opaque_initialize(
    argc: c_int,
    argv: *const VALUE,
    recv: VALUE,
) -> VALUE {
    let res: Result<VALUE, NativeError> = (|| {
        if !(1..=3).contains(&argc) {
            return Err(NativeError::Decode(
                "omnibuf: Opaque#initialize expects 1..3 arguments".into(),
            ));
        }
        let mut buf_v = unsafe { *argv };
        if unsafe { ob_rstring_is_binary(buf_v) } == 0 {
            buf_v =
                unsafe { ob_funcallv(buf_v, MID_B.load(Ordering::Relaxed), 0, std::ptr::null()) };
        }
        let buf_len = unsafe { ob_rstring_len(buf_v) };
        let start_pos = if argc >= 2 {
            require_usize_decode(unsafe { *argv.add(1) }, "omnibuf: invalid start_pos")?
        } else {
            0
        };
        let end_pos = if argc == 3 && !is_nil(unsafe { *argv.add(2) }) {
            require_usize_decode(unsafe { *argv.add(2) }, "omnibuf: invalid end_pos")?
        } else {
            buf_len
        };
        unsafe { ob_opaque_init(recv, buf_v, start_pos, end_pos) };
        Ok(recv)
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_opaque_reps_hash_method(recv: VALUE) -> VALUE {
    unsafe { ob_opaque_reps_hash(recv) }
}

unsafe extern "C" fn rb_opaque_set_rep_method(
    recv: VALUE,
    field_num_v: VALUE,
    raw_str: VALUE,
) -> VALUE {
    let res = (|| {
        let fnum = fast_try_num2u64(field_num_v)
            .ok_or_else(|| NativeError::Decode("omnibuf: invalid field number".into()))?;
        unsafe { ob_opaque_set_rep_str(recv, fnum, raw_str) };
        Ok(raw_str)
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_fast_opaque_submessage(recv: VALUE, field_num_v: VALUE) -> VALUE {
    if NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut buf_v: VALUE = 0;
        let mut start: usize = 0;
        let mut end: usize = 0;
        let mut overflow: VALUE = 0;
        let mut inline_count: u8 = 0;
        if unsafe {
            ob_opaque_inspect(
                recv,
                &raw mut buf_v,
                &raw mut start,
                &raw mut end,
                &raw mut overflow,
                &raw mut inline_count,
            )
        } != 0
            && !opaque_has_rep(recv, overflow, inline_count, field_num_v)
        {
            let res = (|| {
                let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
                opaque::opaque_submsg_obj_direct(
                    OPAQUE_CLASS.load(Ordering::Relaxed),
                    buf_v,
                    start,
                    end,
                    field_num,
                )
            })();
            return unwrap_or_raise(res);
        }
    }
    unsafe {
        ob_funcallv(
            recv,
            MID_OPAQUE_SUBMSG_RUBY.load(Ordering::Relaxed),
            1,
            &raw const field_num_v,
        )
    }
}

unsafe extern "C" fn rb_fast_opaque_get_string(recv: VALUE, field_num_v: VALUE) -> VALUE {
    if NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut buf_v: VALUE = 0;
        let mut start: usize = 0;
        let mut end: usize = 0;
        let mut overflow: VALUE = 0;
        let mut inline_count: u8 = 0;
        if unsafe {
            ob_opaque_inspect(
                recv,
                &raw mut buf_v,
                &raw mut start,
                &raw mut end,
                &raw mut overflow,
                &raw mut inline_count,
            )
        } != 0
            && !opaque_has_rep(recv, overflow, inline_count, field_num_v)
        {
            let res = (|| {
                let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
                opaque::get_string_direct(buf_v, start, end, field_num)
            })();
            return unwrap_or_raise(res);
        }
    }
    unsafe {
        ob_funcallv(
            recv,
            MID_OPAQUE_GET_STRING_RUBY.load(Ordering::Relaxed),
            1,
            &raw const field_num_v,
        )
    }
}

unsafe extern "C" fn rb_fast_opaque_get_uint64(recv: VALUE, field_num_v: VALUE) -> VALUE {
    if NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut buf_v: VALUE = 0;
        let mut start: usize = 0;
        let mut end: usize = 0;
        let mut overflow: VALUE = 0;
        let mut inline_count: u8 = 0;
        if unsafe {
            ob_opaque_inspect(
                recv,
                &raw mut buf_v,
                &raw mut start,
                &raw mut end,
                &raw mut overflow,
                &raw mut inline_count,
            )
        } != 0
            && !opaque_has_rep(recv, overflow, inline_count, field_num_v)
        {
            let res = (|| {
                let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
                opaque::get_uint64_direct(buf_v, start, end, field_num)
            })();
            return unwrap_or_raise(res);
        }
    }
    unsafe {
        ob_funcallv(
            recv,
            MID_OPAQUE_GET_UINT64_RUBY.load(Ordering::Relaxed),
            1,
            &raw const field_num_v,
        )
    }
}

unsafe extern "C" fn rb_fast_opaque_get_submessage(
    recv: VALUE,
    field_num_v: VALUE,
    msg_klass: VALUE,
) -> VALUE {
    if NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut buf_v: VALUE = 0;
        let mut start: usize = 0;
        let mut end: usize = 0;
        let mut overflow: VALUE = 0;
        let mut inline_count: u8 = 0;
        if unsafe {
            ob_opaque_inspect(
                recv,
                &raw mut buf_v,
                &raw mut start,
                &raw mut end,
                &raw mut overflow,
                &raw mut inline_count,
            )
        } != 0
            && !opaque_has_rep(recv, overflow, inline_count, field_num_v)
            && let Some(schema_id) = schema::lookup_schema_by_class(msg_klass)
        {
            let res = (|| {
                let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
                opaque::decode_submsg_direct(
                    buf_v,
                    start,
                    end,
                    field_num,
                    schema_id,
                    MAX_NESTING_DEPTH,
                    DEFAULT_MAX_ELEMENTS,
                )
            })();
            return unwrap_or_raise(res);
        }
    }
    let args = [field_num_v, msg_klass];
    unsafe {
        ob_funcallv(
            recv,
            MID_OPAQUE_GET_SUBMSG_RUBY.load(Ordering::Relaxed),
            2,
            args.as_ptr(),
        )
    }
}

unsafe extern "C" fn rb_fast_opaque_splice_field(
    argc: c_int,
    argv: *const VALUE,
    recv: VALUE,
) -> VALUE {
    if argc == 3 && unsafe { ob_keyword_given_p() } == 0 && NATIVE_ENABLED.load(Ordering::Relaxed) {
        let field_num_v = unsafe { *argv };
        let kind_v = unsafe { *argv.add(1) };
        let val_v = unsafe { *argv.add(2) };

        if !is_nil(val_v) {
            let sym_u64 = SYM_UINT64.load(Ordering::Relaxed);
            let sym_u32 = SYM_UINT32.load(Ordering::Relaxed);
            if kind_v == sym_u64 || kind_v == sym_u32 {
                let res = (|| {
                    let fnum = require_i64_encode(field_num_v, "omnibuf: invalid field number")?;
                    let mut u = fast_try_num2u64(val_v).ok_or_else(|| {
                        NativeError::Encode(
                            "omnibuf: expected non-negative Integer in uint64 range".into(),
                        )
                    })?;
                    if kind_v == sym_u32 {
                        u &= 0xFFFF_FFFF;
                    }
                    let mut tmp = [0u8; 24];
                    let len = encode::encode_uint64_field_into(fnum, u, &mut tmp)?;
                    unsafe { ob_opaque_set_rep_inline(recv, fnum as u64, tmp.as_ptr(), len as u8) };
                    Ok(recv)
                })();
                return unwrap_or_raise(res);
            }

            let sym_msg = SYM_MESSAGE.load(Ordering::Relaxed);
            let sym_sub = SYM_SUBMSG.load(Ordering::Relaxed);
            if kind_v == sym_msg || kind_v == sym_sub {
                let mut schema_id: usize = usize::MAX;
                let mut slots: *const VALUE = std::ptr::null();
                let mut cap: u32 = 0;
                if unsafe {
                    ob_msg_inspect(val_v, &raw mut schema_id, &raw mut slots, &raw mut cap)
                } != 0
                {
                    if schema_id == usize::MAX {
                        let klass = unsafe { ob_obj_class(val_v) };
                        if let Some(id) = schema::lookup_schema_by_class(klass) {
                            unsafe { ob_msg_set_schema_id(val_v, id) };
                            schema_id = id;
                        }
                    }
                    if schema_id != usize::MAX {
                        let res = (|| {
                            let fnum =
                                require_i64_encode(field_num_v, "omnibuf: invalid field number")?;
                            let c_res =
                                unsafe { ob_c_try_encode_submsg_field(fnum, schema_id, val_v) };
                            let encoded = if unsafe { ob_string_p(c_res) } != 0 {
                                c_res
                            } else {
                                encode::encode_submsg_field(fnum, schema_id, val_v, true)?
                            };
                            unsafe { ob_opaque_set_rep_str(recv, fnum as u64, encoded) };
                            gc_guard(encoded);
                            Ok(recv)
                        })();
                        return unwrap_or_raise(res);
                    }
                }
            }
        }
    }
    let kw = if unsafe { ob_keyword_given_p() } != 0 {
        RB_PASS_KEYWORDS
    } else {
        0
    };
    unsafe {
        ob_funcallv_kw(
            recv,
            MID_OPAQUE_SPLICE_FIELD_RUBY.load(Ordering::Relaxed),
            argc,
            argv,
            kw,
        )
    }
}

unsafe extern "C" fn rb_fast_opaque_marshal(argc: c_int, argv: *const VALUE, recv: VALUE) -> VALUE {
    if argc == 0 && NATIVE_ENABLED.load(Ordering::Relaxed) {
        let mut buf_v: VALUE = 0;
        let mut start: usize = 0;
        let mut end: usize = 0;
        let mut overflow: VALUE = 0;
        let mut inline_count: u8 = 0;
        if unsafe {
            ob_opaque_inspect(
                recv,
                &raw mut buf_v,
                &raw mut start,
                &raw mut end,
                &raw mut overflow,
                &raw mut inline_count,
            )
        } != 0
        {
            return unwrap_or_raise(opaque::splice_direct(
                None,
                buf_v,
                start,
                end,
                recv,
                inline_count,
                overflow,
            ));
        }
    }
    let kw = if unsafe { ob_keyword_given_p() } != 0 {
        RB_PASS_KEYWORDS
    } else {
        0
    };
    unsafe {
        ob_funcallv_kw(
            recv,
            MID_OPAQUE_MARSHAL_RUBY.load(Ordering::Relaxed),
            argc,
            argv,
            kw,
        )
    }
}

// ============================================================================
// OmniBuf::Native Singleton Methods
// ============================================================================

unsafe extern "C" fn rb_set_enabled(_self: VALUE, enabled_v: VALUE) -> VALUE {
    let en = unsafe { ob_test(enabled_v) } != 0;
    NATIVE_ENABLED.store(en, Ordering::Relaxed);
    unsafe { ob_set_native_enabled(c_int::from(en)) };
    fast_qnil()
}

unsafe extern "C" fn rb_install_message_allocator(_self: VALUE, klass: VALUE) -> VALUE {
    unsafe { ob_define_msg_alloc_func(klass) };
    fast_qnil()
}

unsafe extern "C" fn rb_set_class_slot_count(_self: VALUE, klass: VALUE, count_v: VALUE) -> VALUE {
    let res = (|| {
        let count = require_usize_encode(count_v, "omnibuf: invalid slot count")?;
        schema::set_class_slot_count(klass, count as u32);
        Ok(fast_qnil())
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_define_slot_getter(
    _self: VALUE,
    klass: VALUE,
    name_v: VALUE,
    slot_v: VALUE,
) -> VALUE {
    let res = (|| {
        if unsafe { ob_string_p(name_v) } == 0 {
            return Err(NativeError::Encode("omnibuf: expected String".into()));
        }
        let slot = require_usize_encode(slot_v, "omnibuf: invalid slot index")?;
        let name = CString::new(unsafe { rstring_bytes(name_v) })
            .map_err(|_| NativeError::Encode("omnibuf: invalid method name".into()))?;
        gc_guard(name_v);
        let ok = unsafe { ob_define_slot_getter(klass, name.as_ptr(), slot as u32) };
        Ok(if ok != 0 { fast_qtrue() } else { fast_qfalse() })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_define_slot_setter(
    _self: VALUE,
    klass: VALUE,
    name_v: VALUE,
    slot_v: VALUE,
) -> VALUE {
    let res = (|| {
        if unsafe { ob_string_p(name_v) } == 0 {
            return Err(NativeError::Encode("omnibuf: expected String".into()));
        }
        let slot = require_usize_encode(slot_v, "omnibuf: invalid slot index")?;
        let name = CString::new(unsafe { rstring_bytes(name_v) })
            .map_err(|_| NativeError::Encode("omnibuf: invalid method name".into()))?;
        gc_guard(name_v);
        let ok = unsafe { ob_define_slot_setter(klass, name.as_ptr(), slot as u32) };
        Ok(if ok != 0 { fast_qtrue() } else { fast_qfalse() })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_reserve_schema(_self: VALUE, klass: VALUE) -> VALUE {
    let id = schema::reserve_schema(klass);
    unsafe { ob_u64_to_num(id as u64) }
}

unsafe extern "C" fn rb_define_schema_fields(
    _self: VALUE,
    schema_id_v: VALUE,
    fields_ary: VALUE,
) -> VALUE {
    let res = (|| {
        let schema_id = require_usize_encode(schema_id_v, "omnibuf: invalid schema_id")?;
        schema::define_schema_fields(schema_id, fields_ary).map(|()| fast_qnil())
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    obj: VALUE,
    det_v: VALUE,
) -> VALUE {
    let det = unsafe { ob_test(det_v) } != 0;
    let res = (|| {
        let schema_id = require_usize_encode(schema_id_v, "omnibuf: invalid schema_id")?;
        encode::encode_with_schema(schema_id, obj, det)
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_submsg_field(
    _self: VALUE,
    field_num_v: VALUE,
    schema_id_v: VALUE,
    obj: VALUE,
    det_v: VALUE,
) -> VALUE {
    let det = unsafe { ob_test(det_v) } != 0;
    let res = (|| {
        let field_num = require_i64_encode(field_num_v, "omnibuf: invalid field number")?;
        let schema_id = require_usize_encode(schema_id_v, "omnibuf: invalid schema_id")?;
        encode::encode_submsg_field(field_num, schema_id, obj, det)
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_uint64_field(
    _self: VALUE,
    field_num_v: VALUE,
    val_v: VALUE,
) -> VALUE {
    let res = (|| {
        let field_num = require_i64_encode(field_num_v, "omnibuf: invalid field number")?;
        let mut u: u64 = 0;
        if unsafe { ob_try_num2u64(val_v, &raw mut u) } == 0 {
            Err(NativeError::Encode(
                "omnibuf: expected non-negative Integer in uint64 range".into(),
            ))
        } else {
            encode::encode_uint64_field(field_num, u)
        }
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    raw_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let res = (|| {
        let schema_id = require_usize_decode(schema_id_v, "omnibuf: invalid decode arguments")?;
        let max_depth = require_usize_decode(max_depth_v, "omnibuf: invalid decode arguments")?;
        let max_elements =
            require_usize_decode(max_elements_v, "omnibuf: invalid decode arguments")?;
        with_copied_string(raw_v, |raw| {
            decode::decode_with_schema(schema_id, raw, max_depth, max_elements)
        })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_slice_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    raw_v: VALUE,
    start_v: VALUE,
    end_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let res = (|| {
        let schema_id = require_usize_decode(schema_id_v, "omnibuf: invalid decode arguments")?;
        let start = require_i64_decode(start_v, "omnibuf: invalid decode arguments")?;
        let end = require_i64_decode(end_v, "omnibuf: invalid decode arguments")?;
        let max_depth = require_usize_decode(max_depth_v, "omnibuf: invalid decode arguments")?;
        let max_elements =
            require_usize_decode(max_elements_v, "omnibuf: invalid decode arguments")?;
        with_copied_string_slice(raw_v, start, end, |slice, _| {
            decode::decode_with_schema(schema_id, slice, max_depth, max_elements)
        })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_into_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    target: VALUE,
    raw_v: VALUE,
    merge_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let merge = unsafe { ob_test(merge_v) } != 0;
    let res = (|| {
        let schema_id = require_usize_decode(schema_id_v, "omnibuf: invalid decode arguments")?;
        let max_depth = require_usize_decode(max_depth_v, "omnibuf: invalid decode arguments")?;
        let max_elements =
            require_usize_decode(max_elements_v, "omnibuf: invalid decode arguments")?;
        with_copied_string(raw_v, |raw| {
            decode::decode_into_with_schema(schema_id, target, raw, merge, max_depth, max_elements)
        })
    })();
    unwrap_or_raise(res)
}

macro_rules! opaque_getter_fn {
    ($fn_name:ident, $target:path) => {
        unsafe extern "C" fn $fn_name(
            _self: VALUE,
            raw_v: VALUE,
            start_v: VALUE,
            end_v: VALUE,
            field_num_v: VALUE,
        ) -> VALUE {
            let res = (|| {
                let start = require_usize_decode(start_v, "omnibuf: invalid start_pos")?;
                let end = require_usize_decode(end_v, "omnibuf: invalid end_pos")?;
                let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
                $target(raw_v, start, end, field_num)
            })();
            unwrap_or_raise(res)
        }
    };
}

opaque_getter_fn!(rb_opaque_get_string, opaque::get_string_direct);
opaque_getter_fn!(rb_opaque_get_bytes, opaque::get_bytes_direct);
opaque_getter_fn!(rb_opaque_get_uint64, opaque::get_uint64_direct);
opaque_getter_fn!(rb_opaque_get_uint32, opaque::get_uint32_direct);
opaque_getter_fn!(rb_opaque_get_sint64, opaque::get_sint64_direct);
opaque_getter_fn!(rb_opaque_get_sint32, opaque::get_sint32_direct);
opaque_getter_fn!(rb_opaque_get_bool, opaque::get_bool_direct);
opaque_getter_fn!(rb_opaque_get_fixed32, opaque::get_fixed32_direct);
opaque_getter_fn!(rb_opaque_get_sfixed32, opaque::get_sfixed32_direct);
opaque_getter_fn!(rb_opaque_get_fixed64, opaque::get_fixed64_direct);
opaque_getter_fn!(rb_opaque_get_sfixed64, opaque::get_sfixed64_direct);
opaque_getter_fn!(rb_opaque_get_float32, opaque::get_float32_direct);
opaque_getter_fn!(rb_opaque_get_float64, opaque::get_float64_direct);

unsafe extern "C" fn rb_opaque_locate_submsg(
    _self: VALUE,
    raw_v: VALUE,
    start_v: VALUE,
    end_v: VALUE,
    field_num_v: VALUE,
) -> VALUE {
    let res = (|| {
        let start = require_usize_decode(start_v, "omnibuf: invalid start_pos")?;
        let end = require_usize_decode(end_v, "omnibuf: invalid end_pos")?;
        let field_num = require_i64_decode(field_num_v, "omnibuf: invalid field number")?;
        opaque::locate_submsg_direct(raw_v, start, end, field_num)
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_opaque_splice(
    _self: VALUE,
    prefix_v: VALUE,
    raw_v: VALUE,
    start_v: VALUE,
    end_v: VALUE,
    replacements_v: VALUE,
) -> VALUE {
    let res = (|| {
        let start = require_usize_decode(start_v, "omnibuf: invalid start_pos")?;
        let end = require_usize_decode(end_v, "omnibuf: invalid end_pos")?;
        opaque::splice_direct(
            Some(prefix_v),
            raw_v,
            start,
            end,
            fast_qnil(),
            0,
            replacements_v,
        )
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_blind(
    _self: VALUE,
    raw_v: VALUE,
    bytes_b64_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let bytes_b64 = unsafe { ob_test(bytes_b64_v) } != 0;
    let res = (|| {
        let max_depth = require_usize_decode(max_depth_v, "omnibuf: invalid blind decode options")?;
        let max_elements =
            require_usize_decode(max_elements_v, "omnibuf: invalid blind decode options")?;
        with_copied_string(raw_v, |raw| {
            blind::decode_blind(raw, bytes_b64, max_depth, max_elements)
        })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_blind_json(
    _self: VALUE,
    raw_v: VALUE,
    allow_nan_v: VALUE,
    fallback_v: VALUE,
    indent_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let allow_nan = unsafe { ob_test(allow_nan_v) } != 0;
    let fallback = unsafe { ob_test(fallback_v) } != 0;
    let res = (|| {
        let indent = require_usize_decode(indent_v, "omnibuf: invalid blind JSON options")?;
        let max_depth = require_usize_decode(max_depth_v, "omnibuf: invalid blind JSON options")?;
        let max_elements =
            require_usize_decode(max_elements_v, "omnibuf: invalid blind JSON options")?;
        with_copied_string(raw_v, |raw| {
            blind::decode_blind_json(raw, allow_nan, fallback, indent, max_depth, max_elements)
        })
    })();
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_install_fast_paths(_self: VALUE) -> VALUE {
    unsafe {
        let m_omnibuf = ob_define_module(c"OmniBuf".as_ptr());
        let m_msg = ob_const_get(m_omnibuf, intern_cstr(c"Message"));
        let m_msg_cm = ob_const_get(m_msg, intern_cstr(c"ClassMethods"));
        let c_opaque = ob_const_get(m_omnibuf, intern_cstr(c"Opaque"));
        ob_gc_register_mark_object(c_opaque);
        OPAQUE_CLASS.store(c_opaque, Ordering::Relaxed);

        // Message fast paths & TypedData helpers
        ob_define_method(
            m_msg,
            c"to_omnibuf".as_ptr(),
            ob_c_fast_msg_to_omnibuf as *const c_void,
            -1,
        );
        ob_define_method(
            m_msg,
            c"marshal".as_ptr(),
            ob_c_fast_msg_to_omnibuf as *const c_void,
            -1,
        );
        ob_define_method(
            m_msg,
            c"initialize_copy".as_ptr(),
            ob_msg_initialize_copy as *const c_void,
            1,
        );
        ob_define_method(
            m_msg,
            c"_omnibuf_get_slot".as_ptr(),
            rb_msg_get_slot as *const c_void,
            1,
        );
        ob_define_method(
            m_msg,
            c"_omnibuf_set_slot".as_ptr(),
            rb_msg_set_slot as *const c_void,
            2,
        );
        ob_define_method(
            m_msg,
            c"_omnibuf_get_oneof_cases".as_ptr(),
            rb_msg_get_oneof_cases as *const c_void,
            0,
        );
        ob_define_method(
            m_msg,
            c"_omnibuf_set_oneof_cases".as_ptr(),
            rb_msg_set_oneof_cases as *const c_void,
            1,
        );
        ob_define_method(
            m_msg_cm,
            c"unmarshal".as_ptr(),
            ob_c_fast_msg_unmarshal as *const c_void,
            -1,
        );

        // Opaque TypedData allocator, accessors & zero-copy fast paths
        ob_define_opaque_alloc_func(c_opaque);
        ob_define_method(
            c_opaque,
            c"initialize".as_ptr(),
            rb_fast_opaque_initialize as *const c_void,
            -1,
        );
        ob_define_method(
            c_opaque,
            c"initialize_copy".as_ptr(),
            ob_opaque_initialize_copy as *const c_void,
            1,
        );
        ob_define_method(
            c_opaque,
            c"buf".as_ptr(),
            ob_opaque_buf_getter as *const c_void,
            0,
        );
        ob_define_method(
            c_opaque,
            c"start_pos".as_ptr(),
            ob_opaque_start_pos_getter as *const c_void,
            0,
        );
        ob_define_method(
            c_opaque,
            c"end_pos".as_ptr(),
            ob_opaque_end_pos_getter as *const c_void,
            0,
        );
        ob_define_method(
            c_opaque,
            c"_opaque_reps_hash".as_ptr(),
            rb_opaque_reps_hash_method as *const c_void,
            0,
        );
        ob_define_method(
            c_opaque,
            c"_opaque_set_rep".as_ptr(),
            rb_opaque_set_rep_method as *const c_void,
            2,
        );
        ob_define_method(
            c_opaque,
            c"opaque_submessage".as_ptr(),
            rb_fast_opaque_submessage as *const c_void,
            1,
        );
        ob_define_method(
            c_opaque,
            c"get_string".as_ptr(),
            rb_fast_opaque_get_string as *const c_void,
            1,
        );
        ob_define_method(
            c_opaque,
            c"get_uint64".as_ptr(),
            rb_fast_opaque_get_uint64 as *const c_void,
            1,
        );
        ob_define_method(
            c_opaque,
            c"get_submessage".as_ptr(),
            rb_fast_opaque_get_submessage as *const c_void,
            2,
        );
        ob_define_method(
            c_opaque,
            c"splice_field".as_ptr(),
            rb_fast_opaque_splice_field as *const c_void,
            -1,
        );
        ob_define_method(
            c_opaque,
            c"marshal".as_ptr(),
            rb_fast_opaque_marshal as *const c_void,
            -1,
        );
        ob_qnil()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn Init_omnibuf_native() {
    ruby_ffi::init_ruby_constants();
    unsafe {
        let m_omnibuf = ob_define_module(c"OmniBuf".as_ptr());
        let decode_err = ob_const_get(m_omnibuf, intern_cstr(c"DecodeError"));
        let encode_err = ob_const_get(m_omnibuf, intern_cstr(c"EncodeError"));
        ob_gc_register_mark_object(decode_err);
        ob_gc_register_mark_object(encode_err);
        DECODE_ERR_CLASS.store(decode_err, Ordering::Relaxed);
        ENCODE_ERR_CLASS.store(encode_err, Ordering::Relaxed);

        SYM_UINT64.store(ob_id2sym(intern_cstr(c"uint64")), Ordering::Relaxed);
        SYM_UINT32.store(ob_id2sym(intern_cstr(c"uint32")), Ordering::Relaxed);
        SYM_MESSAGE.store(ob_id2sym(intern_cstr(c"message")), Ordering::Relaxed);
        SYM_SUBMSG.store(ob_id2sym(intern_cstr(c"submsg")), Ordering::Relaxed);

        MID_B.store(intern_cstr(c"b") as ID, Ordering::Relaxed);
        MID_TO_OMNIBUF_RUBY.store(intern_cstr(c"_to_omnibuf_ruby") as ID, Ordering::Relaxed);
        MID_UNMARSHAL_RUBY.store(intern_cstr(c"_unmarshal_ruby") as ID, Ordering::Relaxed);
        MID_OPAQUE_SUBMSG_RUBY.store(
            intern_cstr(c"_opaque_submessage_ruby") as ID,
            Ordering::Relaxed,
        );
        MID_OPAQUE_GET_STRING_RUBY.store(intern_cstr(c"_get_string_ruby") as ID, Ordering::Relaxed);
        MID_OPAQUE_GET_UINT64_RUBY.store(intern_cstr(c"_get_uint64_ruby") as ID, Ordering::Relaxed);
        MID_OPAQUE_GET_SUBMSG_RUBY.store(
            intern_cstr(c"_get_submessage_ruby") as ID,
            Ordering::Relaxed,
        );
        MID_OPAQUE_SPLICE_FIELD_RUBY
            .store(intern_cstr(c"_splice_field_ruby") as ID, Ordering::Relaxed);
        MID_OPAQUE_MARSHAL_RUBY.store(intern_cstr(c"_marshal_ruby") as ID, Ordering::Relaxed);

        let m_native = ob_define_module_under(m_omnibuf, c"Native".as_ptr());

        ob_define_singleton_method(
            m_native,
            c"set_enabled".as_ptr(),
            rb_set_enabled as *const c_void,
            1,
        );
        ob_define_singleton_method(
            m_native,
            c"install_fast_paths".as_ptr(),
            rb_install_fast_paths as *const c_void,
            0,
        );
        ob_define_singleton_method(
            m_native,
            c"install_message_allocator".as_ptr(),
            rb_install_message_allocator as *const c_void,
            1,
        );
        ob_define_singleton_method(
            m_native,
            c"set_class_slot_count".as_ptr(),
            rb_set_class_slot_count as *const c_void,
            2,
        );
        ob_define_singleton_method(
            m_native,
            c"define_slot_getter".as_ptr(),
            rb_define_slot_getter as *const c_void,
            3,
        );
        ob_define_singleton_method(
            m_native,
            c"define_slot_setter".as_ptr(),
            rb_define_slot_setter as *const c_void,
            3,
        );
        ob_define_singleton_method(
            m_native,
            c"reserve_schema".as_ptr(),
            rb_reserve_schema as *const c_void,
            1,
        );
        ob_define_singleton_method(
            m_native,
            c"define_schema_fields".as_ptr(),
            rb_define_schema_fields as *const c_void,
            2,
        );
        ob_define_singleton_method(
            m_native,
            c"encode_schema".as_ptr(),
            rb_encode_schema as *const c_void,
            3,
        );
        ob_define_singleton_method(
            m_native,
            c"encode_submsg_field".as_ptr(),
            rb_encode_submsg_field as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"encode_uint64_field".as_ptr(),
            rb_encode_uint64_field as *const c_void,
            2,
        );
        ob_define_singleton_method(
            m_native,
            c"decode_schema".as_ptr(),
            rb_decode_schema as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"decode_slice_schema".as_ptr(),
            rb_decode_slice_schema as *const c_void,
            6,
        );
        ob_define_singleton_method(
            m_native,
            c"decode_into_schema".as_ptr(),
            rb_decode_into_schema as *const c_void,
            6,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_string".as_ptr(),
            rb_opaque_get_string as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_bytes".as_ptr(),
            rb_opaque_get_bytes as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_uint64".as_ptr(),
            rb_opaque_get_uint64 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_uint32".as_ptr(),
            rb_opaque_get_uint32 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_sint64".as_ptr(),
            rb_opaque_get_sint64 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_sint32".as_ptr(),
            rb_opaque_get_sint32 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_bool".as_ptr(),
            rb_opaque_get_bool as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_fixed32".as_ptr(),
            rb_opaque_get_fixed32 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_sfixed32".as_ptr(),
            rb_opaque_get_sfixed32 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_fixed64".as_ptr(),
            rb_opaque_get_fixed64 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_sfixed64".as_ptr(),
            rb_opaque_get_sfixed64 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_float32".as_ptr(),
            rb_opaque_get_float32 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_get_float64".as_ptr(),
            rb_opaque_get_float64 as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_locate_submsg".as_ptr(),
            rb_opaque_locate_submsg as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"opaque_splice".as_ptr(),
            rb_opaque_splice as *const c_void,
            5,
        );
        ob_define_singleton_method(
            m_native,
            c"decode_blind".as_ptr(),
            rb_decode_blind as *const c_void,
            4,
        );
        ob_define_singleton_method(
            m_native,
            c"decode_blind_json".as_ptr(),
            rb_decode_blind_json as *const c_void,
            6,
        );
    }
}
