use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[allow(clippy::upper_case_acronyms)]
pub type VALUE = usize;
pub type ID = usize;

pub static QNIL_VAL: AtomicUsize = AtomicUsize::new(0);
pub static QFALSE_VAL: AtomicUsize = AtomicUsize::new(0);
pub static QTRUE_VAL: AtomicUsize = AtomicUsize::new(0);
pub static FAST_FIXNUM: AtomicBool = AtomicBool::new(false);

pub const FIXNUM_MIN: i64 = -(1i64 << 62);
pub const FIXNUM_MAX: i64 = (1i64 << 62) - 1;
pub const POSFIXNUM_MAX: u64 = (1u64 << 62) - 1;

pub fn init_ruby_constants() {
    unsafe {
        ob_init_shim();
        QNIL_VAL.store(ob_qnil(), Ordering::Relaxed);
        QFALSE_VAL.store(ob_qfalse(), Ordering::Relaxed);
        QTRUE_VAL.store(ob_qtrue(), Ordering::Relaxed);
        // Verify CRuby 64-bit tagged Fixnum layout at runtime before enabling inline fast path.
        let ok = ob_i64_to_num(0) == 1
            && ob_i64_to_num(42) == ((42usize << 1) | 1)
            && ob_i64_to_num(-1) == usize::MAX;
        FAST_FIXNUM.store(ok, Ordering::Relaxed);
    }
}

#[inline(always)]
pub fn is_nil(v: VALUE) -> bool {
    v == QNIL_VAL.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn is_truthy(v: VALUE) -> bool {
    v != QFALSE_VAL.load(Ordering::Relaxed) && v != QNIL_VAL.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn fast_qnil() -> VALUE {
    QNIL_VAL.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn fast_qfalse() -> VALUE {
    QFALSE_VAL.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn fast_qtrue() -> VALUE {
    QTRUE_VAL.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn fast_i64_to_num(v: i64) -> VALUE {
    if FAST_FIXNUM.load(Ordering::Relaxed) && (FIXNUM_MIN..=FIXNUM_MAX).contains(&v) {
        (((v as isize) << 1) | 1) as VALUE
    } else {
        unsafe { ob_i64_to_num(v) }
    }
}

#[inline(always)]
pub fn fast_u64_to_num(v: u64) -> VALUE {
    if FAST_FIXNUM.load(Ordering::Relaxed) && v <= POSFIXNUM_MAX {
        (((v as usize) << 1) | 1) as VALUE
    } else {
        unsafe { ob_u64_to_num(v) }
    }
}

#[inline(always)]
pub fn fast_try_num2u64(v: VALUE) -> Option<u64> {
    if FAST_FIXNUM.load(Ordering::Relaxed) && (v & 1) == 1 {
        let x = (v as isize) >> 1;
        return if x >= 0 { Some(x as u64) } else { None };
    }
    let mut out: u64 = 0;
    if unsafe { ob_try_num2u64(v, &raw mut out) } != 0 {
        Some(out)
    } else {
        None
    }
}

#[inline(always)]
pub fn fast_try_num2i64(v: VALUE) -> Option<i64> {
    if FAST_FIXNUM.load(Ordering::Relaxed) && (v & 1) == 1 {
        return Some(((v as isize) >> 1) as i64);
    }
    let mut out: i64 = 0;
    if unsafe { ob_try_num2i64(v, &raw mut out) } != 0 {
        Some(out)
    } else {
        None
    }
}

#[inline(always)]
pub fn fast_try_num2dbl(v: VALUE) -> Option<f64> {
    let mut out: f64 = 0.0;
    if unsafe { ob_try_num2dbl(v, &raw mut out) } != 0 {
        Some(out)
    } else {
        None
    }
}

#[inline(always)]
pub fn gc_guard(v: VALUE) {
    std::hint::black_box(v);
}

pub type HashIterFn = unsafe extern "C" fn(key: VALUE, val: VALUE, arg: VALUE) -> c_int;

pub const ST_CONTINUE: c_int = 0;
pub const ST_STOP: c_int = 1;
pub const RB_PASS_KEYWORDS: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ObCField {
    pub slot_idx: u16,
    pub kind: u8,
    pub elem_kind: u8,
    pub elem_wt: u8,
    pub omit_empty: u8,
    pub tag_len: u8,
    pub bool_true_tag_len: u8,
    pub tag_u16: u16,
    pub bool_true_tag_u16: u16,
    pub wire_type: u8,
    pub _pad: u8,
    pub field_num: u32,
    pub sub_schema_id: u32,
}

unsafe extern "C" {
    pub fn ob_init_shim();
    pub fn ob_set_native_enabled(enabled: c_int);
    pub fn ob_c_schema_register(
        schema_id: usize,
        klass: VALUE,
        has_oneofs: u8,
        has_long_tag: u8,
        min_cap: u32,
        fields: *const ObCField,
        field_count: u32,
    );
    pub fn ob_c_fast_msg_to_omnibuf(argc: c_int, argv: *const VALUE, recv: VALUE) -> VALUE;
    pub fn ob_c_fast_msg_unmarshal(argc: c_int, argv: *const VALUE, klass: VALUE) -> VALUE;
    pub fn ob_c_try_encode_submsg_field(field_num: i64, schema_id: usize, obj: VALUE) -> VALUE;

    pub fn ob_qnil() -> VALUE;
    pub fn ob_qfalse() -> VALUE;
    pub fn ob_qtrue() -> VALUE;

    pub fn ob_nil_p(v: VALUE) -> c_int;
    pub fn ob_test(v: VALUE) -> c_int;
    pub fn ob_string_p(v: VALUE) -> c_int;
    pub fn ob_array_p(v: VALUE) -> c_int;
    pub fn ob_hash_p(v: VALUE) -> c_int;
    pub fn ob_symbol_p(v: VALUE) -> c_int;

    pub fn ob_try_num2u64(v: VALUE, out: *mut u64) -> c_int;
    pub fn ob_try_num2i64(v: VALUE, out: *mut i64) -> c_int;
    pub fn ob_i64_to_num(v: i64) -> VALUE;
    pub fn ob_u64_to_num(v: u64) -> VALUE;
    pub fn ob_try_num2dbl(v: VALUE, out: *mut f64) -> c_int;
    pub fn ob_dbl2num(v: f64) -> VALUE;

    pub fn ob_rstring_ptr(v: VALUE) -> *const u8;
    pub fn ob_rstring_len(v: VALUE) -> usize;
    pub fn ob_rstring_info(
        v: VALUE,
        ptr_out: *mut *const u8,
        len_out: *mut usize,
        utf8_ok_out: *mut c_int,
    ) -> c_int;
    pub fn ob_rstring_bytes_info(v: VALUE, ptr_out: *mut *const u8, len_out: *mut usize) -> c_int;
    pub fn ob_rstring_is_binary(v: VALUE) -> c_int;
    pub fn ob_str_new_bin(ptr: *const u8, len: usize) -> VALUE;
    pub fn ob_str_new_bin_uninit(len: usize, ptr_out: *mut *mut u8) -> VALUE;
    pub fn ob_str_new_utf8_ascii(ptr: *const u8, len: usize) -> VALUE;
    pub fn ob_str_new_utf8_valid(ptr: *const u8, len: usize) -> VALUE;

    pub fn ob_rarray_info(v: VALUE, ptr_out: *mut *const VALUE, len_out: *mut usize) -> c_int;
    pub fn ob_rarray_len(v: VALUE) -> usize;
    pub fn ob_rarray_const_ptr(v: VALUE) -> *const VALUE;
    pub fn ob_ary_new_capa(capa: usize) -> VALUE;
    pub fn ob_ary_new_from_values(vals: *const VALUE, count: usize) -> VALUE;
    pub fn ob_ary_push(ary: VALUE, elem: VALUE) -> VALUE;
    pub fn ob_ary_push_u64s(ary: VALUE, vals: *const u64, count: usize);

    pub fn ob_hash_size(h: VALUE) -> usize;
    pub fn ob_hash_new_capa(capa: usize) -> VALUE;
    pub fn ob_hash_lookup(h: VALUE, k: VALUE) -> VALUE;
    pub fn ob_hash_aset(h: VALUE, k: VALUE, v: VALUE) -> VALUE;
    pub fn ob_hash_foreach(h: VALUE, func: HashIterFn, arg: VALUE);

    // ObMsg TypedData helpers
    pub fn ob_define_msg_alloc_func(klass: VALUE);
    pub fn ob_msg_alloc_raw(klass: VALUE, capacity: u32, schema_id: usize) -> VALUE;
    pub fn ob_msg_alloc_with_slots(
        klass: VALUE,
        capacity: u32,
        schema_id: usize,
        src_slots: *const VALUE,
    ) -> VALUE;
    pub fn ob_msg_inspect(
        obj: VALUE,
        schema_id_out: *mut usize,
        slots_out: *mut *const VALUE,
        cap_out: *mut u32,
    ) -> c_int;
    pub fn ob_msg_set_schema_id(obj: VALUE, schema_id: usize);
    pub fn ob_msg_get_slot(obj: VALUE, idx: u32) -> VALUE;
    pub fn ob_msg_set_slot(obj: VALUE, idx: u32, val: VALUE);
    pub fn ob_msg_get_oneof_cases(obj: VALUE) -> VALUE;
    pub fn ob_msg_set_oneof_cases(obj: VALUE, h: VALUE);
    pub fn ob_msg_initialize_copy(copy: VALUE, orig: VALUE) -> VALUE;
    pub fn ob_define_slot_getter(klass: VALUE, name: *const c_char, slot: u32) -> c_int;
    pub fn ob_define_slot_setter(klass: VALUE, name: *const c_char, slot: u32) -> c_int;

    // ObOpaque TypedData helpers
    pub fn ob_define_opaque_alloc_func(klass: VALUE);
    pub fn ob_opaque_new_raw(klass: VALUE, buf: VALUE, start_pos: usize, end_pos: usize) -> VALUE;
    pub fn ob_opaque_init(obj: VALUE, buf: VALUE, start_pos: usize, end_pos: usize);
    pub fn ob_opaque_initialize_copy(copy: VALUE, orig: VALUE) -> VALUE;
    pub fn ob_opaque_inspect(
        obj: VALUE,
        buf_out: *mut VALUE,
        start_out: *mut usize,
        end_out: *mut usize,
        overflow_out: *mut VALUE,
        inline_count_out: *mut u8,
    ) -> c_int;
    pub fn ob_opaque_has_inline_rep(obj: VALUE, field_num: u64) -> c_int;
    pub fn ob_opaque_get_inline_rep_at(
        obj: VALUE,
        idx: u8,
        field_num_out: *mut u64,
        is_inline_out: *mut u8,
        raw_str_out: *mut VALUE,
        inline_ptr_out: *mut *const u8,
        inline_len_out: *mut u8,
    );
    pub fn ob_opaque_reps_hash(obj: VALUE) -> VALUE;
    pub fn ob_opaque_set_rep_str(obj: VALUE, field_num: u64, raw_str: VALUE);
    pub fn ob_opaque_set_rep_inline(obj: VALUE, field_num: u64, bytes: *const u8, len: u8);
    pub fn ob_opaque_buf_getter(self_v: VALUE) -> VALUE;
    pub fn ob_opaque_start_pos_getter(self_v: VALUE) -> VALUE;
    pub fn ob_opaque_end_pos_getter(self_v: VALUE) -> VALUE;

    pub fn ob_obj_class(obj: VALUE) -> VALUE;
    pub fn ob_obj_is_kind_of(obj: VALUE, klass: VALUE) -> c_int;

    pub fn ob_intern(name: *const c_char) -> ID;
    pub fn ob_id2sym(id: ID) -> VALUE;

    pub fn ob_gc_register_mark_object(obj: VALUE);

    pub fn ob_define_module(name: *const c_char) -> VALUE;
    pub fn ob_define_module_under(outer: VALUE, name: *const c_char) -> VALUE;
    pub fn ob_const_get(mod_val: VALUE, id: ID) -> VALUE;
    pub fn ob_define_singleton_method(
        obj: VALUE,
        name: *const c_char,
        func: *const std::ffi::c_void,
        argc: c_int,
    );
    pub fn ob_define_method(
        klass: VALUE,
        name: *const c_char,
        func: *const std::ffi::c_void,
        argc: c_int,
    );
    pub fn ob_funcallv(recv: VALUE, mid: ID, argc: c_int, argv: *const VALUE) -> VALUE;
    pub fn ob_funcallv_kw(
        recv: VALUE,
        mid: ID,
        argc: c_int,
        argv: *const VALUE,
        kw_splat: c_int,
    ) -> VALUE;
    pub fn ob_keyword_given_p() -> c_int;
    pub fn ob_raise(exc_class: VALUE, msg: *const c_char) -> !;
}

#[inline(always)]
pub unsafe fn rstring_bytes<'a>(v: VALUE) -> &'a [u8] {
    let ptr = unsafe { ob_rstring_ptr(v) };
    let len = unsafe { ob_rstring_len(v) };
    if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[inline(always)]
pub unsafe fn rarray_slice<'a>(v: VALUE) -> &'a [VALUE] {
    let len = unsafe { ob_rarray_len(v) };
    if len == 0 {
        &[]
    } else {
        let ptr = unsafe { ob_rarray_const_ptr(v) };
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[inline(always)]
pub fn intern_str(name: &str) -> ID {
    let cstr = CString::new(name).expect("intern name contains NUL");
    unsafe { ob_intern(cstr.as_ptr()) }
}

#[inline(always)]
pub fn intern_cstr(name: &CStr) -> ID {
    unsafe { ob_intern(name.as_ptr()) }
}

#[inline(always)]
pub fn make_bin_str(bytes: &[u8]) -> VALUE {
    unsafe { ob_str_new_bin(bytes.as_ptr(), bytes.len()) }
}

#[inline(always)]
pub fn make_bin_str_uninit(len: usize) -> (VALUE, *mut u8) {
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let val = unsafe { ob_str_new_bin_uninit(len, &raw mut ptr) };
    (val, ptr)
}

#[inline(always)]
pub fn make_utf8_str_checked(bytes: &[u8]) -> Result<VALUE, &'static str> {
    if crate::simd::is_ascii_simd(bytes) {
        Ok(unsafe { ob_str_new_utf8_ascii(bytes.as_ptr(), bytes.len()) })
    } else if std::str::from_utf8(bytes).is_ok() {
        Ok(unsafe { ob_str_new_utf8_valid(bytes.as_ptr(), bytes.len()) })
    } else {
        Err("omnibuf: invalid UTF-8 string")
    }
}

#[inline(always)]
pub fn make_utf8_str_already_valid(s: &str) -> VALUE {
    let bytes = s.as_bytes();
    if crate::simd::is_ascii_simd(bytes) {
        unsafe { ob_str_new_utf8_ascii(bytes.as_ptr(), bytes.len()) }
    } else {
        unsafe { ob_str_new_utf8_valid(bytes.as_ptr(), bytes.len()) }
    }
}
