mod blind;
mod decode;
mod encode;
mod opaque;
mod ruby_ffi;
mod schema;
mod simd;

use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use omnibuf_core::wire::MAX_NESTING_DEPTH;
use ruby_ffi::{
    ID, RB_PASS_KEYWORDS, VALUE, intern_cstr, ob_const_get, ob_define_method, ob_define_module,
    ob_define_module_under, ob_define_singleton_method, ob_funcallv, ob_funcallv_kw, ob_hash_aref,
    ob_hash_p, ob_ivar_get, ob_keyword_given_p, ob_nil_p, ob_num2i64, ob_obj_class, ob_qnil,
    ob_raise, ob_string_p, ob_test, ob_try_num2u64, ob_u64_to_num, rstring_bytes,
};

const DEFAULT_MAX_ELEMENTS: usize = 1_048_576;

pub enum NativeError {
    Decode(String),
    Encode(String),
}

static NATIVE_ENABLED: AtomicBool = AtomicBool::new(true);
static DECODE_ERR_CLASS: AtomicUsize = AtomicUsize::new(0);
static ENCODE_ERR_CLASS: AtomicUsize = AtomicUsize::new(0);
static OPAQUE_CLASS: AtomicUsize = AtomicUsize::new(0);

static IVAR_BUF: AtomicUsize = AtomicUsize::new(0);
static IVAR_START: AtomicUsize = AtomicUsize::new(0);
static IVAR_END: AtomicUsize = AtomicUsize::new(0);
static IVAR_REPS: AtomicUsize = AtomicUsize::new(0);

static MID_TO_OMNIBUF_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_UNMARSHAL_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_SUBMSG_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_STRING_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_UINT64_RUBY: AtomicUsize = AtomicUsize::new(0);
static MID_OPAQUE_GET_SUBMSG_RUBY: AtomicUsize = AtomicUsize::new(0);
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
fn require_string<'a>(v: VALUE) -> Result<&'a [u8], NativeError> {
    if unsafe { ob_string_p(v) } == 0 {
        return Err(NativeError::Decode("omnibuf: expected String".into()));
    }
    Ok(unsafe { rstring_bytes(v) })
}

#[inline(always)]
fn opaque_has_replacement(reps: VALUE, field_num_v: VALUE) -> bool {
    if unsafe { ob_nil_p(reps) } != 0 {
        return false;
    }
    if unsafe { ob_hash_p(reps) } == 0 {
        return false;
    }
    unsafe { ob_nil_p(ob_hash_aref(reps, field_num_v)) == 0 }
}

// ============================================================================
// Direct C-API Fast-Path Instance / Class Methods
// ============================================================================

unsafe extern "C" fn rb_fast_msg_to_omnibuf(argc: c_int, argv: *const VALUE, recv: VALUE) -> VALUE {
    if argc == 0 && NATIVE_ENABLED.load(Ordering::Relaxed) {
        let klass = unsafe { ob_obj_class(recv) };
        if let Some(schema_id) = schema::lookup_schema_by_class(klass) {
            return unwrap_or_raise(encode::encode_with_schema(schema_id, recv, true));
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

unsafe extern "C" fn rb_fast_msg_unmarshal(argc: c_int, argv: *const VALUE, klass: VALUE) -> VALUE {
    if argc == 1
        && unsafe { ob_keyword_given_p() } == 0
        && NATIVE_ENABLED.load(Ordering::Relaxed)
        && let Some(schema_id) = schema::lookup_schema_by_class(klass)
    {
        let raw_v = unsafe { *argv };
        let res = require_string(raw_v).and_then(|raw| {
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

unsafe extern "C" fn rb_fast_opaque_submessage(recv: VALUE, field_num_v: VALUE) -> VALUE {
    if NATIVE_ENABLED.load(Ordering::Relaxed) {
        let ivar_reps = IVAR_REPS.load(Ordering::Relaxed);
        let reps = unsafe { ob_ivar_get(recv, ivar_reps) };
        if !opaque_has_replacement(reps, field_num_v) {
            let ivar_buf = IVAR_BUF.load(Ordering::Relaxed);
            let ivar_start = IVAR_START.load(Ordering::Relaxed);
            let ivar_end = IVAR_END.load(Ordering::Relaxed);
            let buf_v = unsafe { ob_ivar_get(recv, ivar_buf) };
            let start = unsafe { ob_num2i64(ob_ivar_get(recv, ivar_start)) };
            let end = unsafe { ob_num2i64(ob_ivar_get(recv, ivar_end)) };
            let field_num = unsafe { ob_num2i64(field_num_v) };
            let res = require_string(buf_v).and_then(|raw| {
                opaque::opaque_submsg_obj(
                    OPAQUE_CLASS.load(Ordering::Relaxed),
                    buf_v,
                    raw,
                    start,
                    end,
                    field_num,
                    opaque::OpaqueIvars {
                        buf: ivar_buf,
                        start: ivar_start,
                        end: ivar_end,
                        reps: ivar_reps,
                    },
                )
            });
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
        let reps = unsafe { ob_ivar_get(recv, IVAR_REPS.load(Ordering::Relaxed)) };
        if !opaque_has_replacement(reps, field_num_v) {
            let buf_v = unsafe { ob_ivar_get(recv, IVAR_BUF.load(Ordering::Relaxed)) };
            let start =
                unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_START.load(Ordering::Relaxed))) };
            let end = unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_END.load(Ordering::Relaxed))) };
            let field_num = unsafe { ob_num2i64(field_num_v) };
            let res = require_string(buf_v)
                .and_then(|raw| opaque::get_string(raw, start, end, field_num));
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
        let reps = unsafe { ob_ivar_get(recv, IVAR_REPS.load(Ordering::Relaxed)) };
        if !opaque_has_replacement(reps, field_num_v) {
            let buf_v = unsafe { ob_ivar_get(recv, IVAR_BUF.load(Ordering::Relaxed)) };
            let start =
                unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_START.load(Ordering::Relaxed))) };
            let end = unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_END.load(Ordering::Relaxed))) };
            let field_num = unsafe { ob_num2i64(field_num_v) };
            let res = require_string(buf_v)
                .and_then(|raw| opaque::get_uint64(raw, start, end, field_num));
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
        let reps = unsafe { ob_ivar_get(recv, IVAR_REPS.load(Ordering::Relaxed)) };
        if !opaque_has_replacement(reps, field_num_v)
            && let Some(schema_id) = schema::lookup_schema_by_class(msg_klass)
        {
            let buf_v = unsafe { ob_ivar_get(recv, IVAR_BUF.load(Ordering::Relaxed)) };
            let start =
                unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_START.load(Ordering::Relaxed))) };
            let end = unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_END.load(Ordering::Relaxed))) };
            let field_num = unsafe { ob_num2i64(field_num_v) };
            let res = require_string(buf_v).and_then(|raw| {
                opaque::decode_submsg(
                    raw,
                    start,
                    end,
                    field_num,
                    schema_id,
                    MAX_NESTING_DEPTH,
                    DEFAULT_MAX_ELEMENTS,
                )
            });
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

unsafe extern "C" fn rb_fast_opaque_marshal(argc: c_int, argv: *const VALUE, recv: VALUE) -> VALUE {
    if argc == 0 && NATIVE_ENABLED.load(Ordering::Relaxed) {
        let buf_v = unsafe { ob_ivar_get(recv, IVAR_BUF.load(Ordering::Relaxed)) };
        let start = unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_START.load(Ordering::Relaxed))) };
        let end = unsafe { ob_num2i64(ob_ivar_get(recv, IVAR_END.load(Ordering::Relaxed))) };
        let reps = unsafe { ob_ivar_get(recv, IVAR_REPS.load(Ordering::Relaxed)) };
        if unsafe { ob_nil_p(reps) } != 0 {
            let empty_h = unsafe { ruby_ffi::ob_hash_new_capa(0) };
            let res =
                require_string(buf_v).and_then(|raw| opaque::splice(b"", raw, start, end, empty_h));
            return unwrap_or_raise(res);
        }
        let res = require_string(buf_v).and_then(|raw| opaque::splice(b"", raw, start, end, reps));
        return unwrap_or_raise(res);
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
    NATIVE_ENABLED.store(unsafe { ob_test(enabled_v) } != 0, Ordering::Relaxed);
    unsafe { ob_qnil() }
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
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let res = if schema_id < 0 {
        Err(NativeError::Encode("omnibuf: invalid schema_id".into()))
    } else {
        schema::define_schema_fields(schema_id as usize, fields_ary).map(|()| unsafe { ob_qnil() })
    };
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    obj: VALUE,
    det_v: VALUE,
) -> VALUE {
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let det = unsafe { ob_test(det_v) } != 0;
    let res = if schema_id < 0 {
        Err(NativeError::Encode("omnibuf: invalid schema_id".into()))
    } else {
        encode::encode_with_schema(schema_id as usize, obj, det)
    };
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_submsg_field(
    _self: VALUE,
    field_num_v: VALUE,
    schema_id_v: VALUE,
    obj: VALUE,
    det_v: VALUE,
) -> VALUE {
    let field_num = unsafe { ob_num2i64(field_num_v) };
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let det = unsafe { ob_test(det_v) } != 0;
    let res = if schema_id < 0 {
        Err(NativeError::Encode("omnibuf: invalid schema_id".into()))
    } else {
        encode::encode_submsg_field(field_num, schema_id as usize, obj, det)
    };
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_encode_uint64_field(
    _self: VALUE,
    field_num_v: VALUE,
    val_v: VALUE,
) -> VALUE {
    let field_num = unsafe { ob_num2i64(field_num_v) };
    let mut u: u64 = 0;
    let res = if unsafe { ob_try_num2u64(val_v, &raw mut u) } == 0 {
        Err(NativeError::Encode(
            "omnibuf: expected non-negative Integer in uint64 range".into(),
        ))
    } else {
        encode::encode_uint64_field(field_num, u)
    };
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_decode_schema(
    _self: VALUE,
    schema_id_v: VALUE,
    raw_v: VALUE,
    max_depth_v: VALUE,
    max_elements_v: VALUE,
) -> VALUE {
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let max_depth = unsafe { ob_num2i64(max_depth_v) };
    let max_elements = unsafe { ob_num2i64(max_elements_v) };
    let res = if schema_id < 0 || max_depth < 0 || max_elements < 0 {
        Err(NativeError::Decode(
            "omnibuf: invalid decode arguments".into(),
        ))
    } else {
        require_string(raw_v).and_then(|raw| {
            decode::decode_with_schema(
                schema_id as usize,
                raw,
                max_depth as usize,
                max_elements as usize,
            )
        })
    };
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
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let start = unsafe { ob_num2i64(start_v) };
    let end = unsafe { ob_num2i64(end_v) };
    let max_depth = unsafe { ob_num2i64(max_depth_v) };
    let max_elements = unsafe { ob_num2i64(max_elements_v) };
    let res = if schema_id < 0 || start < 0 || end < 0 || max_depth < 0 || max_elements < 0 {
        Err(NativeError::Decode(
            "omnibuf: invalid decode arguments".into(),
        ))
    } else {
        require_string(raw_v).and_then(|raw| {
            decode::decode_slice_with_schema(
                schema_id as usize,
                raw,
                start as usize,
                end as usize,
                max_depth as usize,
                max_elements as usize,
            )
        })
    };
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
    let schema_id = unsafe { ob_num2i64(schema_id_v) };
    let merge = unsafe { ob_test(merge_v) } != 0;
    let max_depth = unsafe { ob_num2i64(max_depth_v) };
    let max_elements = unsafe { ob_num2i64(max_elements_v) };
    let res = if schema_id < 0 || max_depth < 0 || max_elements < 0 {
        Err(NativeError::Decode(
            "omnibuf: invalid decode arguments".into(),
        ))
    } else {
        require_string(raw_v).and_then(|raw| {
            decode::decode_into_with_schema(
                schema_id as usize,
                target,
                raw,
                merge,
                max_depth as usize,
                max_elements as usize,
            )
        })
    };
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
            let start = unsafe { ob_num2i64(start_v) };
            let end = unsafe { ob_num2i64(end_v) };
            let field_num = unsafe { ob_num2i64(field_num_v) };
            let res = require_string(raw_v).and_then(|raw| $target(raw, start, end, field_num));
            unwrap_or_raise(res)
        }
    };
}

opaque_getter_fn!(rb_opaque_get_string, opaque::get_string);
opaque_getter_fn!(rb_opaque_get_bytes, opaque::get_bytes);
opaque_getter_fn!(rb_opaque_get_uint64, opaque::get_uint64);
opaque_getter_fn!(rb_opaque_get_uint32, opaque::get_uint32);
opaque_getter_fn!(rb_opaque_get_sint64, opaque::get_sint64);
opaque_getter_fn!(rb_opaque_get_sint32, opaque::get_sint32);
opaque_getter_fn!(rb_opaque_get_bool, opaque::get_bool);
opaque_getter_fn!(rb_opaque_get_fixed32, opaque::get_fixed32);
opaque_getter_fn!(rb_opaque_get_sfixed32, opaque::get_sfixed32);
opaque_getter_fn!(rb_opaque_get_fixed64, opaque::get_fixed64);
opaque_getter_fn!(rb_opaque_get_sfixed64, opaque::get_sfixed64);
opaque_getter_fn!(rb_opaque_get_float32, opaque::get_float32);
opaque_getter_fn!(rb_opaque_get_float64, opaque::get_float64);
opaque_getter_fn!(rb_opaque_locate_submsg, opaque::locate_submsg);

unsafe extern "C" fn rb_opaque_splice(
    _self: VALUE,
    prefix_v: VALUE,
    raw_v: VALUE,
    start_v: VALUE,
    end_v: VALUE,
    replacements_v: VALUE,
) -> VALUE {
    let start = unsafe { ob_num2i64(start_v) };
    let end = unsafe { ob_num2i64(end_v) };
    let res = require_string(prefix_v).and_then(|prefix| {
        require_string(raw_v)
            .and_then(|raw| opaque::splice(prefix, raw, start, end, replacements_v))
    });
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
    let max_depth = unsafe { ob_num2i64(max_depth_v) };
    let max_elements = unsafe { ob_num2i64(max_elements_v) };
    let res = if max_depth < 0 || max_elements < 0 {
        Err(NativeError::Decode(
            "omnibuf: invalid blind decode options".into(),
        ))
    } else {
        require_string(raw_v).and_then(|raw| {
            blind::decode_blind(raw, bytes_b64, max_depth as usize, max_elements as usize)
        })
    };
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
    let indent = unsafe { ob_num2i64(indent_v) };
    let max_depth = unsafe { ob_num2i64(max_depth_v) };
    let max_elements = unsafe { ob_num2i64(max_elements_v) };
    let res = if indent < 0 || max_depth < 0 || max_elements < 0 {
        Err(NativeError::Decode(
            "omnibuf: invalid blind JSON options".into(),
        ))
    } else {
        require_string(raw_v).and_then(|raw| {
            blind::decode_blind_json(
                raw,
                allow_nan,
                fallback,
                indent as usize,
                max_depth as usize,
                max_elements as usize,
            )
        })
    };
    unwrap_or_raise(res)
}

unsafe extern "C" fn rb_install_fast_paths(_self: VALUE) -> VALUE {
    unsafe {
        let m_omnibuf = ob_define_module(c"OmniBuf".as_ptr());
        let m_msg = ob_const_get(m_omnibuf, intern_cstr(c"Message"));
        let m_msg_cm = ob_const_get(m_msg, intern_cstr(c"ClassMethods"));
        let c_opaque = ob_const_get(m_omnibuf, intern_cstr(c"Opaque"));
        OPAQUE_CLASS.store(c_opaque, Ordering::Relaxed);

        ob_define_method(
            m_msg,
            c"to_omnibuf".as_ptr(),
            rb_fast_msg_to_omnibuf as *const c_void,
            -1,
        );
        ob_define_method(
            m_msg,
            c"marshal".as_ptr(),
            rb_fast_msg_to_omnibuf as *const c_void,
            -1,
        );
        ob_define_method(
            m_msg_cm,
            c"unmarshal".as_ptr(),
            rb_fast_msg_unmarshal as *const c_void,
            -1,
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
        DECODE_ERR_CLASS.store(decode_err, Ordering::Relaxed);
        ENCODE_ERR_CLASS.store(encode_err, Ordering::Relaxed);

        IVAR_BUF.store(intern_cstr(c"@buf") as ID, Ordering::Relaxed);
        IVAR_START.store(intern_cstr(c"@start_pos") as ID, Ordering::Relaxed);
        IVAR_END.store(intern_cstr(c"@end_pos") as ID, Ordering::Relaxed);
        IVAR_REPS.store(intern_cstr(c"@replacements") as ID, Ordering::Relaxed);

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
