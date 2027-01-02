#include <ruby.h>
#include <ruby/encoding.h>
#include <stdint.h>
#include <string.h>

#if defined(__GNUC__) || defined(__clang__)
#define OB_ALWAYS_INLINE inline __attribute__((always_inline))
#define OB_COLD_NOINLINE __attribute__((noinline, cold))
#else
#define OB_ALWAYS_INLINE inline
#define OB_COLD_NOINLINE
#endif

static int ob_utf8_enc_idx = -1;
static int ob_usascii_enc_idx = -1;
static int ob_ascii8bit_enc_idx = -1;
static int ob_c_native_enabled = 1;

void ob_init_shim(void) {
    ob_utf8_enc_idx = rb_utf8_encindex();
    ob_usascii_enc_idx = rb_usascii_encindex();
    ob_ascii8bit_enc_idx = rb_ascii8bit_encindex();
}

void ob_set_native_enabled(int enabled) {
    ob_c_native_enabled = enabled ? 1 : 0;
}

VALUE ob_qnil(void) { return Qnil; }
VALUE ob_qfalse(void) { return Qfalse; }
VALUE ob_qtrue(void) { return Qtrue; }

int ob_nil_p(VALUE v) { return NIL_P(v) ? 1 : 0; }
int ob_test(VALUE v) { return RB_TEST(v) ? 1 : 0; }
int ob_string_p(VALUE v) { return RB_TYPE_P(v, T_STRING) ? 1 : 0; }
int ob_array_p(VALUE v) { return RB_TYPE_P(v, T_ARRAY) ? 1 : 0; }
int ob_hash_p(VALUE v) { return RB_TYPE_P(v, T_HASH) ? 1 : 0; }
int ob_symbol_p(VALUE v) { return RB_SYMBOL_P(v) ? 1 : 0; }

int ob_try_num2u64(VALUE v, uint64_t *out) {
    if (RB_FIXNUM_P(v)) {
        long x = FIX2LONG(v);
        if (x < 0) return 0;
        *out = (uint64_t)x;
        return 1;
    }
    if (!RB_TYPE_P(v, T_BIGNUM)) return 0;
    uint64_t mag = 0;
    int sign = rb_integer_pack(v, &mag, 1, sizeof(uint64_t), 0, INTEGER_PACK_NATIVE_BYTE_ORDER);
    if (sign == 0) {
        *out = 0;
        return 1;
    }
    if (sign == 1) {
        *out = mag;
        return 1;
    }
    return 0;
}

int ob_try_num2i64(VALUE v, int64_t *out) {
    if (RB_FIXNUM_P(v)) {
        *out = (int64_t)FIX2LONG(v);
        return 1;
    }
    if (!RB_TYPE_P(v, T_BIGNUM)) return 0;
    uint64_t mag = 0;
    int sign = rb_integer_pack(v, &mag, 1, sizeof(uint64_t), 0, INTEGER_PACK_NATIVE_BYTE_ORDER);
    if (sign == 0) {
        *out = 0;
        return 1;
    }
    if (sign == 1) {
        if (mag > (uint64_t)INT64_MAX) return 0;
        *out = (int64_t)mag;
        return 1;
    }
    if (sign == -1) {
        uint64_t min_mag = (uint64_t)INT64_MAX + 1ULL;
        if (mag > min_mag) return 0;
        if (mag == min_mag) {
            *out = INT64_MIN;
        } else {
            *out = -(int64_t)mag;
        }
        return 1;
    }
    return 0;
}

VALUE ob_i64_to_num(int64_t v) {
    if (FIXABLE(v)) {
        return LONG2FIX((long)v);
    }
    return rb_ll2inum(v);
}

VALUE ob_u64_to_num(uint64_t v) {
    if (POSFIXABLE(v)) {
        return LONG2FIX((long)v);
    }
    return rb_ull2inum(v);
}

typedef struct {
    VALUE v;
    double out;
} ob_num2dbl_arg;

static VALUE ob_num2dbl_protected(VALUE arg) {
    ob_num2dbl_arg *a = (ob_num2dbl_arg *)arg;
    a->out = rb_num2dbl(a->v);
    return Qnil;
}

int ob_try_num2dbl(VALUE v, double *out) {
    if (RB_FLOAT_TYPE_P(v)) {
        *out = RFLOAT_VALUE(v);
        return 1;
    }
    if (RB_FIXNUM_P(v)) {
        *out = (double)FIX2LONG(v);
        return 1;
    }
    if (RB_TYPE_P(v, T_BIGNUM)) {
        *out = rb_big2dbl(v);
        return 1;
    }
    if (rb_obj_is_kind_of(v, rb_cNumeric) != Qtrue) {
        return 0;
    }
    ob_num2dbl_arg arg = { v, 0.0 };
    int state = 0;
    rb_protect(ob_num2dbl_protected, (VALUE)&arg, &state);
    if (state != 0) {
        rb_set_errinfo(Qnil);
        return 0;
    }
    *out = arg.out;
    return 1;
}

VALUE ob_dbl2num(double v) {
    return DBL2NUM(v);
}

const uint8_t *ob_rstring_ptr(VALUE v) {
    return (const uint8_t *)RSTRING_PTR(v);
}

size_t ob_rstring_len(VALUE v) {
    return (size_t)RSTRING_LEN(v);
}

/* Single-call string inspection with zero external calls on the common 7BIT/VALID UTF-8 path. */
int ob_rstring_info(VALUE v, const uint8_t **ptr_out, size_t *len_out, int *utf8_ok_out) {
    if (!RB_TYPE_P(v, T_STRING)) return 0;
    *ptr_out = (const uint8_t *)RSTRING_PTR(v);
    size_t len = (size_t)RSTRING_LEN(v);
    *len_out = len;
    if (len == 0) {
        *utf8_ok_out = 1;
        return 1;
    }
    int cr = ENC_CODERANGE(v);
    if (cr == ENC_CODERANGE_7BIT) {
        *utf8_ok_out = 1;
        return 1;
    }
#ifdef RB_ENCODING_GET_INLINED
    int enc_idx = RB_ENCODING_GET_INLINED(v);
    if (enc_idx == RUBY_ENCODING_INLINE_MAX) {
        enc_idx = rb_enc_get_index(v);
    }
#else
    int enc_idx = rb_enc_get_index(v);
#endif
    if (enc_idx == ob_utf8_enc_idx || enc_idx == ob_usascii_enc_idx) {
        if (cr == ENC_CODERANGE_VALID) {
            *utf8_ok_out = 1;
            return 1;
        }
        if (cr == ENC_CODERANGE_UNKNOWN) {
            cr = rb_enc_str_coderange(v);
            *utf8_ok_out = (cr == ENC_CODERANGE_7BIT || cr == ENC_CODERANGE_VALID) ? 1 : 0;
            return 1;
        }
    }
    *utf8_ok_out = 0;
    return 1;
}

int ob_rstring_bytes_info(VALUE v, const uint8_t **ptr_out, size_t *len_out) {
    if (!RB_TYPE_P(v, T_STRING)) return 0;
    *ptr_out = (const uint8_t *)RSTRING_PTR(v);
    *len_out = (size_t)RSTRING_LEN(v);
    return 1;
}

int ob_rstring_is_binary(VALUE v) {
    if (!RB_TYPE_P(v, T_STRING)) return 0;
#ifdef RB_ENCODING_GET_INLINED
    int enc_idx = RB_ENCODING_GET_INLINED(v);
    if (enc_idx == RUBY_ENCODING_INLINE_MAX) {
        enc_idx = rb_enc_get_index(v);
    }
#else
    int enc_idx = rb_enc_get_index(v);
#endif
    return enc_idx == ob_ascii8bit_enc_idx ? 1 : 0;
}

VALUE ob_str_new_bin(const uint8_t *ptr, size_t len) {
    return rb_str_new((const char *)ptr, (long)len);
}

VALUE ob_str_new_bin_uninit(size_t len, uint8_t **ptr_out) {
    VALUE s = rb_str_new(NULL, (long)len);
    *ptr_out = (uint8_t *)RSTRING_PTR(s);
    return s;
}

VALUE ob_str_new_utf8_ascii(const uint8_t *ptr, size_t len) {
    VALUE s = rb_utf8_str_new((const char *)ptr, (long)len);
    ENC_CODERANGE_SET(s, ENC_CODERANGE_7BIT);
    return s;
}

VALUE ob_str_new_utf8_valid(const uint8_t *ptr, size_t len) {
    VALUE s = rb_utf8_str_new((const char *)ptr, (long)len);
    ENC_CODERANGE_SET(s, ENC_CODERANGE_VALID);
    return s;
}

int ob_rarray_info(VALUE v, const VALUE **ptr_out, size_t *len_out) {
    if (!RB_TYPE_P(v, T_ARRAY)) return 0;
    *ptr_out = RARRAY_CONST_PTR(v);
    *len_out = (size_t)RARRAY_LEN(v);
    return 1;
}

size_t ob_rarray_len(VALUE v) {
    return (size_t)RARRAY_LEN(v);
}

const VALUE *ob_rarray_const_ptr(VALUE v) {
    return RARRAY_CONST_PTR(v);
}

VALUE ob_ary_new_capa(size_t capa) {
    return rb_ary_new_capa((long)capa);
}

VALUE ob_ary_new_from_values(const VALUE *vals, size_t count) {
    return rb_ary_new_from_values((long)count, vals);
}

VALUE ob_ary_push(VALUE ary, VALUE elem) {
    return rb_ary_push(ary, elem);
}

void ob_ary_push_u64s(VALUE ary, const uint64_t *vals, size_t count) {
    for (size_t i = 0; i < count; i++) {
        uint64_t v = vals[i];
        rb_ary_push(ary, POSFIXABLE(v) ? LONG2FIX((long)v) : rb_ull2inum(v));
    }
}

size_t ob_hash_size(VALUE h) {
    return (size_t)RHASH_SIZE(h);
}

VALUE ob_hash_new_capa(size_t capa) {
    return rb_hash_new_capa((long)capa);
}

VALUE ob_hash_lookup(VALUE h, VALUE k) {
    return rb_hash_lookup(h, k);
}

VALUE ob_hash_aset(VALUE h, VALUE k, VALUE v) {
    return rb_hash_aset(h, k, v);
}

typedef int (*ob_hash_iter_fn)(VALUE key, VALUE val, VALUE arg);

void ob_hash_foreach(VALUE h, ob_hash_iter_fn fn, VALUE arg) {
    rb_hash_foreach(h, (int (*)(VALUE, VALUE, VALUE))fn, arg);
}

/* ============================================================================
 * ObMsg TypedData: Flat C-slot backing store for OmniBuf::Message instances
 * ============================================================================ */

typedef struct {
    size_t schema_id;
    uint32_t capacity;
    uint32_t heap_slots;
    VALUE oneof_cases;
    VALUE *slots;
} ObMsg;

static void ob_msg_mark(void *ptr) {
    ObMsg *m = (ObMsg *)ptr;
    if (!RB_SPECIAL_CONST_P(m->oneof_cases)) {
        rb_gc_mark_movable(m->oneof_cases);
    }
    VALUE *slots = m->slots;
    uint32_t cap = m->capacity;
    for (uint32_t i = 0; i < cap; i++) {
        VALUE v = slots[i];
        if (!RB_SPECIAL_CONST_P(v)) {
            rb_gc_mark_movable(v);
        }
    }
}

static void ob_msg_compact(void *ptr) {
    ObMsg *m = (ObMsg *)ptr;
    if (!RB_SPECIAL_CONST_P(m->oneof_cases)) {
        m->oneof_cases = rb_gc_location(m->oneof_cases);
    }
    VALUE *slots = m->slots;
    uint32_t cap = m->capacity;
    for (uint32_t i = 0; i < cap; i++) {
        VALUE v = slots[i];
        if (!RB_SPECIAL_CONST_P(v)) {
            slots[i] = rb_gc_location(v);
        }
    }
}

static void ob_msg_free(void *ptr) {
    ObMsg *m = (ObMsg *)ptr;
    if (m->heap_slots) {
        xfree(m->slots);
    }
    xfree(m);
}

static size_t ob_msg_memsize(const void *ptr) {
    const ObMsg *m = (const ObMsg *)ptr;
    return sizeof(ObMsg) + (size_t)m->capacity * sizeof(VALUE);
}

static const rb_data_type_t ob_msg_type = {
    "OmniBuf::MessageData",
    {
        ob_msg_mark,
        ob_msg_free,
        ob_msg_memsize,
        ob_msg_compact,
    },
    0,
    0,
    RUBY_TYPED_FREE_IMMEDIATELY | RUBY_TYPED_WB_PROTECTED,
};

static OB_ALWAYS_INLINE int ob_is_msg(VALUE obj) {
    return RB_TYPE_P(obj, T_DATA) && RTYPEDDATA_P(obj) && RTYPEDDATA_TYPE(obj) == &ob_msg_type;
}

static void ob_msg_grow(ObMsg *m, uint32_t min_cap) {
    uint32_t new_cap = m->capacity ? m->capacity * 2 : 8;
    while (new_cap < min_cap) {
        new_cap *= 2;
    }
    VALUE *new_slots = (VALUE *)xmalloc((size_t)new_cap * sizeof(VALUE));
    if (m->capacity > 0) {
        memcpy(new_slots, m->slots, (size_t)m->capacity * sizeof(VALUE));
    }
    for (uint32_t i = m->capacity; i < new_cap; i++) {
        new_slots[i] = Qnil;
    }
    if (m->heap_slots) {
        xfree(m->slots);
    }
    m->slots = new_slots;
    m->capacity = new_cap;
    m->heap_slots = 1;
}

static ObMsg *ob_msg_alloc_struct(uint32_t capacity, size_t schema_id) {
    size_t total = sizeof(ObMsg) + (size_t)capacity * sizeof(VALUE);
    ObMsg *m = (ObMsg *)xmalloc(total);
    m->schema_id = schema_id;
    m->capacity = capacity;
    m->heap_slots = 0;
    m->oneof_cases = Qnil;
    m->slots = (VALUE *)(m + 1);
    for (uint32_t i = 0; i < capacity; i++) {
        m->slots[i] = Qnil;
    }
    return m;
}

/* External Rust lookup for a Ruby Message class's registered slot count. */
extern uint32_t ob_rust_class_slot_count(VALUE klass);

static VALUE ob_msg_alloc_cb(VALUE klass) {
    uint32_t cap = ob_rust_class_slot_count(klass);
    ObMsg *m = ob_msg_alloc_struct(cap, SIZE_MAX);
    return TypedData_Wrap_Struct(klass, &ob_msg_type, m);
}

void ob_define_msg_alloc_func(VALUE klass) {
    rb_define_alloc_func(klass, ob_msg_alloc_cb);
}

VALUE ob_msg_alloc_raw(VALUE klass, uint32_t capacity, size_t schema_id) {
    ObMsg *m = ob_msg_alloc_struct(capacity, schema_id);
    return TypedData_Wrap_Struct(klass, &ob_msg_type, m);
}

VALUE ob_msg_alloc_with_slots(VALUE klass, uint32_t capacity, size_t schema_id, const VALUE *src_slots) {
    size_t total = sizeof(ObMsg) + (size_t)capacity * sizeof(VALUE);
    ObMsg *m = (ObMsg *)xmalloc(total);
    m->schema_id = schema_id;
    m->capacity = capacity;
    m->heap_slots = 0;
    m->oneof_cases = Qnil;
    m->slots = (VALUE *)(m + 1);
    if (capacity > 0) {
        memcpy(m->slots, src_slots, (size_t)capacity * sizeof(VALUE));
    }
    VALUE obj = TypedData_Wrap_Struct(klass, &ob_msg_type, m);
    for (uint32_t i = 0; i < capacity; i++) {
        RB_OBJ_WRITTEN(obj, Qundef, m->slots[i]);
    }
    return obj;
}

int ob_msg_inspect(VALUE obj, size_t *schema_id_out, const VALUE **slots_out, uint32_t *cap_out) {
    if (!ob_is_msg(obj)) return 0;
    ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(obj);
    *schema_id_out = m->schema_id;
    *slots_out = m->slots;
    *cap_out = m->capacity;
    return 1;
}

void ob_msg_set_schema_id(VALUE obj, size_t schema_id) {
    if (ob_is_msg(obj)) {
        ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(obj);
        m->schema_id = schema_id;
    }
}

VALUE ob_msg_get_slot(VALUE obj, uint32_t idx) {
    ObMsg *m;
    TypedData_Get_Struct(obj, ObMsg, &ob_msg_type, m);
    if (idx >= m->capacity) return Qnil;
    return m->slots[idx];
}

void ob_msg_set_slot(VALUE obj, uint32_t idx, VALUE val) {
    ObMsg *m;
    TypedData_Get_Struct(obj, ObMsg, &ob_msg_type, m);
    if (idx >= m->capacity) {
        ob_msg_grow(m, idx + 1);
    }
    RB_OBJ_WRITE(obj, &m->slots[idx], val);
}

VALUE ob_msg_get_oneof_cases(VALUE obj) {
    ObMsg *m;
    TypedData_Get_Struct(obj, ObMsg, &ob_msg_type, m);
    return m->oneof_cases;
}

void ob_msg_set_oneof_cases(VALUE obj, VALUE h) {
    ObMsg *m;
    TypedData_Get_Struct(obj, ObMsg, &ob_msg_type, m);
    RB_OBJ_WRITE(obj, &m->oneof_cases, h);
}

VALUE ob_msg_initialize_copy(VALUE copy, VALUE orig) {
    if (copy == orig) return copy;
    ObMsg *src_m;
    ObMsg *dst_m;
    TypedData_Get_Struct(orig, ObMsg, &ob_msg_type, src_m);
    TypedData_Get_Struct(copy, ObMsg, &ob_msg_type, dst_m);
    if (src_m->capacity > dst_m->capacity) {
        ob_msg_grow(dst_m, src_m->capacity);
    }
    dst_m->schema_id = src_m->schema_id;
    for (uint32_t i = 0; i < src_m->capacity; i++) {
        RB_OBJ_WRITE(copy, &dst_m->slots[i], src_m->slots[i]);
    }
    if (RB_TYPE_P(src_m->oneof_cases, T_HASH)) {
        VALUE dup_h = rb_hash_dup(src_m->oneof_cases);
        RB_OBJ_WRITE(copy, &dst_m->oneof_cases, dup_h);
    } else {
        dst_m->oneof_cases = src_m->oneof_cases;
    }
    return copy;
}

#define DEFINE_SLOT_ACCESSOR(N) \
static VALUE ob_slot_get_##N(VALUE self) { \
    if (RB_UNLIKELY(!ob_is_msg(self))) { \
        rb_raise(rb_eTypeError, "expected OmniBuf::Message"); \
    } \
    ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(self); \
    return ((uint32_t)(N) < m->capacity) ? m->slots[(N)] : Qnil; \
} \
static VALUE ob_slot_set_##N(VALUE self, VALUE val) { \
    if (RB_UNLIKELY(!ob_is_msg(self))) { \
        rb_raise(rb_eTypeError, "expected OmniBuf::Message"); \
    } \
    ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(self); \
    if ((uint32_t)(N) >= m->capacity) { \
        ob_msg_grow(m, (uint32_t)(N) + 1); \
    } \
    RB_OBJ_WRITE(self, &m->slots[(N)], val); \
    return val; \
}

DEFINE_SLOT_ACCESSOR(0)  DEFINE_SLOT_ACCESSOR(1)  DEFINE_SLOT_ACCESSOR(2)  DEFINE_SLOT_ACCESSOR(3)
DEFINE_SLOT_ACCESSOR(4)  DEFINE_SLOT_ACCESSOR(5)  DEFINE_SLOT_ACCESSOR(6)  DEFINE_SLOT_ACCESSOR(7)
DEFINE_SLOT_ACCESSOR(8)  DEFINE_SLOT_ACCESSOR(9)  DEFINE_SLOT_ACCESSOR(10) DEFINE_SLOT_ACCESSOR(11)
DEFINE_SLOT_ACCESSOR(12) DEFINE_SLOT_ACCESSOR(13) DEFINE_SLOT_ACCESSOR(14) DEFINE_SLOT_ACCESSOR(15)
DEFINE_SLOT_ACCESSOR(16) DEFINE_SLOT_ACCESSOR(17) DEFINE_SLOT_ACCESSOR(18) DEFINE_SLOT_ACCESSOR(19)
DEFINE_SLOT_ACCESSOR(20) DEFINE_SLOT_ACCESSOR(21) DEFINE_SLOT_ACCESSOR(22) DEFINE_SLOT_ACCESSOR(23)
DEFINE_SLOT_ACCESSOR(24) DEFINE_SLOT_ACCESSOR(25) DEFINE_SLOT_ACCESSOR(26) DEFINE_SLOT_ACCESSOR(27)
DEFINE_SLOT_ACCESSOR(28) DEFINE_SLOT_ACCESSOR(29) DEFINE_SLOT_ACCESSOR(30) DEFINE_SLOT_ACCESSOR(31)
DEFINE_SLOT_ACCESSOR(32) DEFINE_SLOT_ACCESSOR(33) DEFINE_SLOT_ACCESSOR(34) DEFINE_SLOT_ACCESSOR(35)
DEFINE_SLOT_ACCESSOR(36) DEFINE_SLOT_ACCESSOR(37) DEFINE_SLOT_ACCESSOR(38) DEFINE_SLOT_ACCESSOR(39)
DEFINE_SLOT_ACCESSOR(40) DEFINE_SLOT_ACCESSOR(41) DEFINE_SLOT_ACCESSOR(42) DEFINE_SLOT_ACCESSOR(43)
DEFINE_SLOT_ACCESSOR(44) DEFINE_SLOT_ACCESSOR(45) DEFINE_SLOT_ACCESSOR(46) DEFINE_SLOT_ACCESSOR(47)
DEFINE_SLOT_ACCESSOR(48) DEFINE_SLOT_ACCESSOR(49) DEFINE_SLOT_ACCESSOR(50) DEFINE_SLOT_ACCESSOR(51)
DEFINE_SLOT_ACCESSOR(52) DEFINE_SLOT_ACCESSOR(53) DEFINE_SLOT_ACCESSOR(54) DEFINE_SLOT_ACCESSOR(55)
DEFINE_SLOT_ACCESSOR(56) DEFINE_SLOT_ACCESSOR(57) DEFINE_SLOT_ACCESSOR(58) DEFINE_SLOT_ACCESSOR(59)
DEFINE_SLOT_ACCESSOR(60) DEFINE_SLOT_ACCESSOR(61) DEFINE_SLOT_ACCESSOR(62) DEFINE_SLOT_ACCESSOR(63)

typedef VALUE (*ob_getter_fn)(VALUE);
typedef VALUE (*ob_setter_fn)(VALUE, VALUE);

static const ob_getter_fn ob_slot_getters[64] = {
    ob_slot_get_0,  ob_slot_get_1,  ob_slot_get_2,  ob_slot_get_3,
    ob_slot_get_4,  ob_slot_get_5,  ob_slot_get_6,  ob_slot_get_7,
    ob_slot_get_8,  ob_slot_get_9,  ob_slot_get_10, ob_slot_get_11,
    ob_slot_get_12, ob_slot_get_13, ob_slot_get_14, ob_slot_get_15,
    ob_slot_get_16, ob_slot_get_17, ob_slot_get_18, ob_slot_get_19,
    ob_slot_get_20, ob_slot_get_21, ob_slot_get_22, ob_slot_get_23,
    ob_slot_get_24, ob_slot_get_25, ob_slot_get_26, ob_slot_get_27,
    ob_slot_get_28, ob_slot_get_29, ob_slot_get_30, ob_slot_get_31,
    ob_slot_get_32, ob_slot_get_33, ob_slot_get_34, ob_slot_get_35,
    ob_slot_get_36, ob_slot_get_37, ob_slot_get_38, ob_slot_get_39,
    ob_slot_get_40, ob_slot_get_41, ob_slot_get_42, ob_slot_get_43,
    ob_slot_get_44, ob_slot_get_45, ob_slot_get_46, ob_slot_get_47,
    ob_slot_get_48, ob_slot_get_49, ob_slot_get_50, ob_slot_get_51,
    ob_slot_get_52, ob_slot_get_53, ob_slot_get_54, ob_slot_get_55,
    ob_slot_get_56, ob_slot_get_57, ob_slot_get_58, ob_slot_get_59,
    ob_slot_get_60, ob_slot_get_61, ob_slot_get_62, ob_slot_get_63,
};

static const ob_setter_fn ob_slot_setters[64] = {
    ob_slot_set_0,  ob_slot_set_1,  ob_slot_set_2,  ob_slot_set_3,
    ob_slot_set_4,  ob_slot_set_5,  ob_slot_set_6,  ob_slot_set_7,
    ob_slot_set_8,  ob_slot_set_9,  ob_slot_set_10, ob_slot_set_11,
    ob_slot_set_12, ob_slot_set_13, ob_slot_set_14, ob_slot_set_15,
    ob_slot_set_16, ob_slot_set_17, ob_slot_set_18, ob_slot_set_19,
    ob_slot_set_20, ob_slot_set_21, ob_slot_set_22, ob_slot_set_23,
    ob_slot_set_24, ob_slot_set_25, ob_slot_set_26, ob_slot_set_27,
    ob_slot_set_28, ob_slot_set_29, ob_slot_set_30, ob_slot_set_31,
    ob_slot_set_32, ob_slot_set_33, ob_slot_set_34, ob_slot_set_35,
    ob_slot_set_36, ob_slot_set_37, ob_slot_set_38, ob_slot_set_39,
    ob_slot_set_40, ob_slot_set_41, ob_slot_set_42, ob_slot_set_43,
    ob_slot_set_44, ob_slot_set_45, ob_slot_set_46, ob_slot_set_47,
    ob_slot_set_48, ob_slot_set_49, ob_slot_set_50, ob_slot_set_51,
    ob_slot_set_52, ob_slot_set_53, ob_slot_set_54, ob_slot_set_55,
    ob_slot_set_56, ob_slot_set_57, ob_slot_set_58, ob_slot_set_59,
    ob_slot_set_60, ob_slot_set_61, ob_slot_set_62, ob_slot_set_63,
};

int ob_define_slot_getter(VALUE klass, const char *name, uint32_t slot) {
    if (slot >= 64) return 0;
    rb_define_method(klass, name, ob_slot_getters[slot], 0);
    return 1;
}

int ob_define_slot_setter(VALUE klass, const char *name, uint32_t slot) {
    if (slot >= 64) return 0;
    rb_define_method(klass, name, ob_slot_setters[slot], 1);
    return 1;
}

/* ============================================================================
 * Inlined C Fast-Path Encoder (zero Rust<->C FFI crossings on the hot path)
 * ============================================================================ */

enum {
    OB_CK_UINT32 = 0,
    OB_CK_UINT64 = 1,
    OB_CK_SINT32 = 2,
    OB_CK_SINT64 = 3,
    OB_CK_BOOL = 4,
    OB_CK_FIXED32 = 5,
    OB_CK_FIXED64 = 6,
    OB_CK_SFIXED32 = 7,
    OB_CK_SFIXED64 = 8,
    OB_CK_FLOAT32 = 9,
    OB_CK_FLOAT64 = 10,
    OB_CK_STRING = 11,
    OB_CK_BYTES = 12,
    OB_CK_SUBMSG = 13,
    OB_CK_ARRAY = 14,
    OB_CK_MAP = 15
};

typedef struct {
    uint16_t slot_idx;
    uint8_t kind;
    uint8_t elem_kind;
    uint8_t elem_wt;
    uint8_t omit_empty;
    uint8_t tag_len;
    uint8_t bool_true_tag_len;
    uint16_t tag_u16;
    uint16_t bool_true_tag_u16;
    uint8_t wire_type;
    uint8_t _pad;
    uint32_t field_num;
    uint32_t sub_schema_id;
} ObCField;

typedef struct {
    VALUE klass;
    uint32_t field_count;
    uint32_t min_cap;
    uint8_t fast_eligible;
    uint8_t is_leaf;
    uint8_t decode_fast_eligible;
    uint8_t decode_lookup[64];
    ObCField *fields; /* pre-reversed field order so hot loops iterate forward 0..field_count */
} ObCSchema;

static ObCSchema *ob_c_schemas = NULL;
static size_t ob_c_schemas_len = 0;
static size_t ob_c_schemas_cap = 0;
static VALUE ob_c_last_decode_klass = Qnil;
static size_t ob_c_last_decode_schema_id = SIZE_MAX;

void ob_c_schema_register(
    size_t schema_id,
    VALUE klass,
    uint8_t has_oneofs,
    uint8_t has_long_tag,
    uint32_t min_cap,
    const ObCField *fields,
    uint32_t field_count
) {
    if (schema_id >= ob_c_schemas_cap) {
        size_t new_cap = ob_c_schemas_cap ? ob_c_schemas_cap * 2 : 16;
        while (new_cap <= schema_id) new_cap *= 2;
        ObCSchema *next = (ObCSchema *)realloc(ob_c_schemas, new_cap * sizeof(ObCSchema));
        if (!next) return;
        for (size_t i = ob_c_schemas_cap; i < new_cap; i++) {
            next[i].klass = Qnil;
            next[i].field_count = 0;
            next[i].min_cap = 0;
            next[i].fast_eligible = 0;
            next[i].is_leaf = 0;
            next[i].decode_fast_eligible = 0;
            memset(next[i].decode_lookup, 0xFF, 64);
            next[i].fields = NULL;
        }
        ob_c_schemas = next;
        ob_c_schemas_cap = new_cap;
    }
    if (schema_id >= ob_c_schemas_len) {
        ob_c_schemas_len = schema_id + 1;
    }
    ObCSchema *s = &ob_c_schemas[schema_id];
    if (s->fields) {
        free(s->fields);
        s->fields = NULL;
    }
    s->klass = klass;
    s->field_count = field_count;
    s->min_cap = min_cap;
    uint8_t eligible = (has_oneofs || has_long_tag) ? 0 : 1;
    uint8_t is_leaf = eligible;
    uint8_t decode_eligible = (!has_oneofs && min_cap <= 32 && field_count <= 32) ? 1 : 0;
    memset(s->decode_lookup, 0xFF, 64);
    ob_c_last_decode_klass = Qnil;
    ob_c_last_decode_schema_id = SIZE_MAX;
    if (field_count > 0) {
        s->fields = (ObCField *)malloc((size_t)field_count * sizeof(ObCField));
        if (!s->fields) {
            s->field_count = 0;
            s->fast_eligible = 0;
            s->is_leaf = 0;
            s->decode_fast_eligible = 0;
            return;
        }
        for (uint32_t i = 0; i < field_count; i++) {
            ObCField f = fields[field_count - 1 - i];
            if (f.kind == OB_CK_MAP) {
                eligible = 0;
                is_leaf = 0;
                decode_eligible = 0;
            } else if (f.kind > OB_CK_BYTES) {
                is_leaf = 0;
            }
            if (f.field_num < 64) {
                s->decode_lookup[f.field_num] = (uint8_t)i;
            } else {
                decode_eligible = 0;
            }
            /* Pre-align 1-byte tags into the high byte of the 16-bit store for branchless tag writes. */
            if (f.tag_len == 1) {
                f.tag_u16 = (uint16_t)(f.tag_u16 << 8);
            }
            if (f.bool_true_tag_len == 1) {
                f.bool_true_tag_u16 = (uint16_t)(f.bool_true_tag_u16 << 8);
            }
            s->fields[i] = f;
        }
    }
    s->fast_eligible = eligible;
    s->is_leaf = is_leaf;
    s->decode_fast_eligible = decode_eligible;
}

#define OB_C_STACK_CAP 2048
#define OB_C_MAX_BLOBS 16
#define OB_C_LARGE_BLOB 2048

typedef struct {
    size_t buf_written_after;
    VALUE val;
    size_t len;
} ObCBlob;

typedef struct {
    uint8_t *start;
    uint8_t *end;
    size_t deferred_bytes;
    uint32_t blobs_len;
    ObCBlob blobs[OB_C_MAX_BLOBS];
} ObCRevBuf;

static OB_ALWAYS_INLINE void ob_fast_copy(
    uint8_t * __restrict dst,
    const uint8_t * __restrict src,
    size_t len
) {
    if (RB_LIKELY(len <= 64)) {
        if (len >= 16) {
            if (len >= 32) {
                memcpy(dst, src, 32);
                memcpy(dst + len - 32, src + len - 32, 32);
            } else {
                memcpy(dst, src, 16);
                memcpy(dst + len - 16, src + len - 16, 16);
            }
        } else if (len >= 8) {
            memcpy(dst, src, 8);
            memcpy(dst + len - 8, src + len - 8, 8);
        } else if (len >= 4) {
            memcpy(dst, src, 4);
            memcpy(dst + len - 4, src + len - 4, 4);
        } else if (len >= 2) {
            memcpy(dst, src, 2);
            memcpy(dst + len - 2, src + len - 2, 2);
        } else if (len == 1) {
            *dst = *src;
        }
        return;
    }
    memcpy(dst, src, len);
}

static OB_ALWAYS_INLINE uint8_t *ob_put_varint_rev(uint8_t *pos, uint64_t v) {
    if (v < 128) {
        *--pos = (uint8_t)((v << 1) | 1);
    } else if (v < 16384) {
        uint16_t enc = (uint16_t)((v << 2) | 2);
        pos -= 2;
        memcpy(pos, &enc, 2);
    } else if (v < 536870912) {
        uint32_t enc = (uint32_t)((v << 3) | 4);
        pos -= 4;
        memcpy(pos, &enc, 4);
    } else {
        pos -= 9;
        pos[0] = 0;
        memcpy(pos + 1, &v, 8);
    }
    return pos;
}

static OB_ALWAYS_INLINE uint8_t *ob_put_container_len_rev(uint8_t *pos, size_t body_len) {
    if (RB_LIKELY(body_len <= 16383)) {
        uint16_t enc = (uint16_t)((body_len << 2) | 2);
        pos -= 2;
        memcpy(pos, &enc, 2);
        return pos;
    }
    return ob_put_varint_rev(pos, (uint64_t)body_len);
}

/* Branchless 1- or 2-byte reverse tag write (requires >= 2 bytes available below pos). */
static OB_ALWAYS_INLINE uint8_t *ob_put_tag_u16_rev(uint8_t *pos, uint16_t tag_u16, uint8_t tag_len) {
    memcpy(pos - 2, &tag_u16, 2);
    return pos - tag_len;
}

static OB_ALWAYS_INLINE uint64_t ob_c_zigzag(int64_t n) {
    return (uint64_t)((n << 1) ^ (n >> 63));
}

static OB_ALWAYS_INLINE int ob_c_string_fast_utf8_ok(VALUE v) {
    int cr = ENC_CODERANGE(v);
    if (RB_LIKELY(cr == ENC_CODERANGE_7BIT)) return 1;
    if (cr == ENC_CODERANGE_VALID) {
#ifdef RB_ENCODING_GET_INLINED
        int enc_idx = RB_ENCODING_GET_INLINED(v);
        return (enc_idx == ob_utf8_enc_idx || enc_idx == ob_usascii_enc_idx) ? 1 : 0;
#else
        int enc_idx = rb_enc_get_index(v);
        return (enc_idx == ob_utf8_enc_idx || enc_idx == ob_usascii_enc_idx) ? 1 : 0;
#endif
    }
    return 0;
}

static OB_ALWAYS_INLINE uint8_t *ob_c_write_str_fast(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    VALUE v,
    int check_utf8,
    int omit_empty,
    size_t reserve,
    int *wrote_out
) {
    if (RB_UNLIKELY(!RB_TYPE_P(v, T_STRING))) return NULL;
    size_t len = (size_t)RSTRING_LEN(v);
    if (RB_UNLIKELY(len == 0)) {
        if (omit_empty) {
            *wrote_out = 0;
            return pos;
        }
        if (RB_UNLIKELY((size_t)(pos - start) < reserve)) return NULL;
        *wrote_out = 1;
        *--pos = 1; /* varint(0) = 0x01 */
        return pos;
    }
    if (check_utf8 && RB_UNLIKELY(!ob_c_string_fast_utf8_ok(v))) {
        return NULL;
    }
    *wrote_out = 1;
    if (RB_UNLIKELY(len >= OB_C_LARGE_BLOB)) {
        if (RB_LIKELY(rb->blobs_len < OB_C_MAX_BLOBS)) {
            if (RB_UNLIKELY((size_t)(pos - start) < reserve)) return NULL;
            ObCBlob *b = &rb->blobs[rb->blobs_len++];
            b->buf_written_after = (size_t)(end - pos);
            b->val = v;
            b->len = len;
            rb->deferred_bytes += len;
            return ob_put_varint_rev(pos, (uint64_t)len);
        }
        return NULL;
    }
    if (RB_UNLIKELY((size_t)(pos - start) < len + reserve)) return NULL;
    pos -= len;
    ob_fast_copy(pos, (const uint8_t *)RSTRING_PTR(v), len);
    if (RB_LIKELY(len < 128)) {
        *--pos = (uint8_t)((len << 1) | 1);
        return pos;
    }
    return ob_put_varint_rev(pos, (uint64_t)len);
}

static OB_ALWAYS_INLINE uint8_t *ob_c_encode_leaf_body(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    const ObCSchema *schema,
    const ObMsg *m
) {
    uint32_t n = schema->field_count;
    if (RB_UNLIKELY(m->capacity < schema->min_cap)) return NULL;
    if (RB_UNLIKELY((size_t)(pos - start) < (size_t)n * 12 + 32)) return NULL;

    const VALUE * __restrict slots = m->slots;
    const ObCField * __restrict fields = schema->fields;

    for (uint32_t i = 0; i < n; i++) {
        const ObCField *f = &fields[i];
        VALUE val = slots[f->slot_idx];
        if (NIL_P(val)) continue;
        int omit = f->omit_empty;

        switch (f->kind) {
        case OB_CK_BOOL: {
            int b = RB_TEST(val) ? 1 : 0;
            if (!b && omit) continue;
            uint16_t t = b ? f->bool_true_tag_u16 : f->tag_u16;
            uint8_t tlen = b ? f->bool_true_tag_len : f->tag_len;
            pos = ob_put_tag_u16_rev(pos, t, tlen);
            continue;
        }
        case OB_CK_UINT32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x & 0xFFFFFFFFULL;
            if (omit && u == 0) continue;
            pos = ob_put_varint_rev(pos, u);
            break;
        }
        case OB_CK_UINT64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x;
            if (omit && u == 0) continue;
            pos = ob_put_varint_rev(pos, u);
            break;
        }
        case OB_CK_SINT32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < INT32_MIN || x > INT32_MAX)) return NULL;
            int32_t n32 = (int32_t)x;
            if (omit && n32 == 0) continue;
            pos = ob_put_varint_rev(pos, ob_c_zigzag((int64_t)n32));
            break;
        }
        case OB_CK_SINT64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int64_t nv = (int64_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            pos = ob_put_varint_rev(pos, ob_c_zigzag(nv));
            break;
        }
        case OB_CK_FIXED32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint32_t u = (uint32_t)x;
            if (omit && u == 0) continue;
            pos -= 4;
            memcpy(pos, &u, 4);
            break;
        }
        case OB_CK_FIXED64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x;
            if (omit && u == 0) continue;
            pos -= 8;
            memcpy(pos, &u, 8);
            break;
        }
        case OB_CK_SFIXED32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int32_t nv = (int32_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            uint32_t u = (uint32_t)nv;
            pos -= 4;
            memcpy(pos, &u, 4);
            break;
        }
        case OB_CK_SFIXED64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int64_t nv = (int64_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            uint64_t u = (uint64_t)nv;
            pos -= 8;
            memcpy(pos, &u, 8);
            break;
        }
        case OB_CK_FLOAT32: {
            double d;
            if (RB_LIKELY(RB_FLOAT_TYPE_P(val))) d = RFLOAT_VALUE(val);
            else if (RB_FIXNUM_P(val)) d = (double)FIX2LONG(val);
            else return NULL;
            float fv = (float)d;
            uint32_t bits;
            memcpy(&bits, &fv, 4);
            if (omit && bits == 0) continue;
            pos -= 4;
            memcpy(pos, &bits, 4);
            break;
        }
        case OB_CK_FLOAT64: {
            double d;
            if (RB_LIKELY(RB_FLOAT_TYPE_P(val))) d = RFLOAT_VALUE(val);
            else if (RB_FIXNUM_P(val)) d = (double)FIX2LONG(val);
            else return NULL;
            uint64_t bits;
            memcpy(&bits, &d, 8);
            if (omit && bits == 0) continue;
            pos -= 8;
            memcpy(pos, &bits, 8);
            break;
        }
        case OB_CK_STRING: {
            int wrote = 0;
            size_t reserve = (size_t)(n - i) * 12 + 32;
            pos = ob_c_write_str_fast(rb, pos, start, end, val, 1, omit, reserve, &wrote);
            if (RB_UNLIKELY(!pos)) return NULL;
            if (!wrote) continue;
            break;
        }
        case OB_CK_BYTES: {
            int wrote = 0;
            size_t reserve = (size_t)(n - i) * 12 + 32;
            pos = ob_c_write_str_fast(rb, pos, start, end, val, 0, omit, reserve, &wrote);
            if (RB_UNLIKELY(!pos)) return NULL;
            if (!wrote) continue;
            break;
        }
        default:
            return NULL;
        }

        pos = ob_put_tag_u16_rev(pos, f->tag_u16, f->tag_len);
    }

    return pos;
}

static uint8_t *ob_c_encode_object_body(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    const ObCSchema *schema,
    const ObMsg *m,
    int depth
);

static OB_ALWAYS_INLINE uint8_t *ob_c_encode_subobj(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    size_t schema_id,
    VALUE obj,
    int depth
) {
    if (RB_UNLIKELY(depth > 64 || schema_id >= ob_c_schemas_len)) return NULL;
    const ObCSchema *schema = &ob_c_schemas[schema_id];
    if (RB_UNLIKELY(!schema->fast_eligible || !ob_is_msg(obj))) return NULL;
    ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(obj);
    if (RB_UNLIKELY(m->schema_id != schema_id)) {
        if (RBASIC_CLASS(obj) == schema->klass) {
            m->schema_id = schema_id;
        } else {
            return NULL;
        }
    }
    if (RB_LIKELY(schema->is_leaf)) {
        return ob_c_encode_leaf_body(rb, pos, start, end, schema, m);
    }
    return ob_c_encode_object_body(rb, pos, start, end, schema, m, depth);
}

static OB_ALWAYS_INLINE uint8_t *ob_c_write_scalar_payload_fast(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    uint8_t kind,
    VALUE v
) {
    if (RB_UNLIKELY((size_t)(pos - start) < 16)) return NULL;
    switch (kind) {
    case OB_CK_UINT32: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        long x = FIX2LONG(v);
        if (RB_UNLIKELY(x < 0)) return NULL;
        return ob_put_varint_rev(pos, (uint64_t)x & 0xFFFFFFFFULL);
    }
    case OB_CK_UINT64: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        long x = FIX2LONG(v);
        if (RB_UNLIKELY(x < 0)) return NULL;
        return ob_put_varint_rev(pos, (uint64_t)x);
    }
    case OB_CK_SINT32: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        long x = FIX2LONG(v);
        if (RB_UNLIKELY(x < INT32_MIN || x > INT32_MAX)) return NULL;
        return ob_put_varint_rev(pos, ob_c_zigzag((int64_t)(int32_t)x));
    }
    case OB_CK_SINT64: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        return ob_put_varint_rev(pos, ob_c_zigzag((int64_t)FIX2LONG(v)));
    }
    case OB_CK_BOOL:
        *--pos = RB_TEST(v) ? 1 : 0;
        return pos;
    case OB_CK_FIXED32: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        long x = FIX2LONG(v);
        if (RB_UNLIKELY(x < 0)) return NULL;
        uint32_t u = (uint32_t)x;
        pos -= 4;
        memcpy(pos, &u, 4);
        return pos;
    }
    case OB_CK_FIXED64: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        long x = FIX2LONG(v);
        if (RB_UNLIKELY(x < 0)) return NULL;
        uint64_t u = (uint64_t)x;
        pos -= 8;
        memcpy(pos, &u, 8);
        return pos;
    }
    case OB_CK_SFIXED32: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        uint32_t u = (uint32_t)(int32_t)FIX2LONG(v);
        pos -= 4;
        memcpy(pos, &u, 4);
        return pos;
    }
    case OB_CK_SFIXED64: {
        if (RB_UNLIKELY(!RB_FIXNUM_P(v))) return NULL;
        uint64_t u = (uint64_t)(int64_t)FIX2LONG(v);
        pos -= 8;
        memcpy(pos, &u, 8);
        return pos;
    }
    case OB_CK_FLOAT32: {
        double d;
        if (RB_LIKELY(RB_FLOAT_TYPE_P(v))) d = RFLOAT_VALUE(v);
        else if (RB_FIXNUM_P(v)) d = (double)FIX2LONG(v);
        else return NULL;
        float f = (float)d;
        pos -= 4;
        memcpy(pos, &f, 4);
        return pos;
    }
    case OB_CK_FLOAT64: {
        double d;
        if (RB_LIKELY(RB_FLOAT_TYPE_P(v))) d = RFLOAT_VALUE(v);
        else if (RB_FIXNUM_P(v)) d = (double)FIX2LONG(v);
        else return NULL;
        pos -= 8;
        memcpy(pos, &d, 8);
        return pos;
    }
    case OB_CK_STRING: {
        int wrote = 0;
        return ob_c_write_str_fast(rb, pos, start, end, v, 1, 0, 24, &wrote);
    }
    case OB_CK_BYTES: {
        int wrote = 0;
        return ob_c_write_str_fast(rb, pos, start, end, v, 0, 0, 24, &wrote);
    }
    default:
        return NULL;
    }
}

static uint8_t *ob_c_encode_object_body(
    ObCRevBuf * __restrict rb,
    uint8_t * __restrict pos,
    const uint8_t *start,
    const uint8_t *end,
    const ObCSchema *schema,
    const ObMsg *m,
    int depth
) {
    uint32_t n = schema->field_count;
    if (RB_UNLIKELY(m->capacity < schema->min_cap)) return NULL;
    if (RB_UNLIKELY((size_t)(pos - start) < (size_t)n * 12 + 32)) return NULL;

    const VALUE * __restrict slots = m->slots;
    const ObCField * __restrict fields = schema->fields;

    for (uint32_t i = 0; i < n; i++) {
        const ObCField *f = &fields[i];
        VALUE val = slots[f->slot_idx];
        if (NIL_P(val)) continue;
        int omit = f->omit_empty;

        switch (f->kind) {
        case OB_CK_BOOL: {
            int b = RB_TEST(val) ? 1 : 0;
            if (!b && omit) continue;
            uint16_t t = b ? f->bool_true_tag_u16 : f->tag_u16;
            uint8_t tlen = b ? f->bool_true_tag_len : f->tag_len;
            pos = ob_put_tag_u16_rev(pos, t, tlen);
            continue;
        }
        case OB_CK_UINT32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x & 0xFFFFFFFFULL;
            if (omit && u == 0) continue;
            pos = ob_put_varint_rev(pos, u);
            break;
        }
        case OB_CK_UINT64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x;
            if (omit && u == 0) continue;
            pos = ob_put_varint_rev(pos, u);
            break;
        }
        case OB_CK_SINT32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < INT32_MIN || x > INT32_MAX)) return NULL;
            int32_t n32 = (int32_t)x;
            if (omit && n32 == 0) continue;
            pos = ob_put_varint_rev(pos, ob_c_zigzag((int64_t)n32));
            break;
        }
        case OB_CK_SINT64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int64_t nv = (int64_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            pos = ob_put_varint_rev(pos, ob_c_zigzag(nv));
            break;
        }
        case OB_CK_FIXED32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint32_t u = (uint32_t)x;
            if (omit && u == 0) continue;
            pos -= 4;
            memcpy(pos, &u, 4);
            break;
        }
        case OB_CK_FIXED64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            long x = FIX2LONG(val);
            if (RB_UNLIKELY(x < 0)) return NULL;
            uint64_t u = (uint64_t)x;
            if (omit && u == 0) continue;
            pos -= 8;
            memcpy(pos, &u, 8);
            break;
        }
        case OB_CK_SFIXED32: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int32_t nv = (int32_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            uint32_t u = (uint32_t)nv;
            pos -= 4;
            memcpy(pos, &u, 4);
            break;
        }
        case OB_CK_SFIXED64: {
            if (RB_UNLIKELY(!RB_FIXNUM_P(val))) return NULL;
            int64_t nv = (int64_t)FIX2LONG(val);
            if (omit && nv == 0) continue;
            uint64_t u = (uint64_t)nv;
            pos -= 8;
            memcpy(pos, &u, 8);
            break;
        }
        case OB_CK_FLOAT32: {
            double d;
            if (RB_LIKELY(RB_FLOAT_TYPE_P(val))) d = RFLOAT_VALUE(val);
            else if (RB_FIXNUM_P(val)) d = (double)FIX2LONG(val);
            else return NULL;
            float fv = (float)d;
            uint32_t bits;
            memcpy(&bits, &fv, 4);
            if (omit && bits == 0) continue;
            pos -= 4;
            memcpy(pos, &bits, 4);
            break;
        }
        case OB_CK_FLOAT64: {
            double d;
            if (RB_LIKELY(RB_FLOAT_TYPE_P(val))) d = RFLOAT_VALUE(val);
            else if (RB_FIXNUM_P(val)) d = (double)FIX2LONG(val);
            else return NULL;
            uint64_t bits;
            memcpy(&bits, &d, 8);
            if (omit && bits == 0) continue;
            pos -= 8;
            memcpy(pos, &bits, 8);
            break;
        }
        case OB_CK_STRING: {
            int wrote = 0;
            size_t reserve = (size_t)(n - i) * 12 + 32;
            pos = ob_c_write_str_fast(rb, pos, start, end, val, 1, omit, reserve, &wrote);
            if (RB_UNLIKELY(!pos)) return NULL;
            if (!wrote) continue;
            break;
        }
        case OB_CK_BYTES: {
            int wrote = 0;
            size_t reserve = (size_t)(n - i) * 12 + 32;
            pos = ob_c_write_str_fast(rb, pos, start, end, val, 0, omit, reserve, &wrote);
            if (RB_UNLIKELY(!pos)) return NULL;
            if (!wrote) continue;
            break;
        }
        case OB_CK_SUBMSG: {
            uint8_t *pos_before = pos;
            size_t def_before = RB_UNLIKELY(rb->blobs_len != 0) ? rb->deferred_bytes : 0;
            pos = ob_c_encode_subobj(rb, pos, start, end, f->sub_schema_id, val, depth + 1);
            if (RB_UNLIKELY(!pos)) return NULL;
            if (RB_UNLIKELY((size_t)(pos - start) < (size_t)(n - i) * 12 + 32)) return NULL;
            size_t body_len = (size_t)(pos_before - pos);
            if (RB_UNLIKELY(rb->blobs_len != 0)) {
                body_len += rb->deferred_bytes - def_before;
            }
            pos = ob_put_container_len_rev(pos, body_len);
            break;
        }
        case OB_CK_ARRAY: {
            if (RB_UNLIKELY(!RB_TYPE_P(val, T_ARRAY))) return NULL;
            size_t len = (size_t)RARRAY_LEN(val);
            if (len == 0 && omit) continue;
            if (RB_UNLIKELY(depth + 1 > 64)) return NULL;
            const VALUE * __restrict items = RARRAY_CONST_PTR(val);
            uint8_t *pos_before = pos;
            size_t def_before = RB_UNLIKELY(rb->blobs_len != 0) ? rb->deferred_bytes : 0;
            uint8_t ek = f->elem_kind;
            if (ek == OB_CK_SUBMSG) {
                size_t sub_id = f->sub_schema_id;
                if (RB_UNLIKELY(depth + 2 > 64 || sub_id >= ob_c_schemas_len)) return NULL;
                const ObCSchema *sub_schema = &ob_c_schemas[sub_id];
                if (RB_UNLIKELY(!sub_schema->fast_eligible)) return NULL;
                if (RB_LIKELY(sub_schema->is_leaf)) {
                    for (size_t j = len; j > 0; j--) {
                        VALUE elem = items[j - 1];
                        if (RB_UNLIKELY(!ob_is_msg(elem))) return NULL;
                        ObMsg *em = (ObMsg *)RTYPEDDATA_DATA(elem);
                        if (RB_UNLIKELY(em->schema_id != sub_id)) {
                            if (RBASIC_CLASS(elem) == sub_schema->klass) {
                                em->schema_id = sub_id;
                            } else {
                                return NULL;
                            }
                        }
                        uint8_t *elem_pos_before = pos;
                        size_t elem_def_before = RB_UNLIKELY(rb->blobs_len != 0) ? rb->deferred_bytes : 0;
                        pos = ob_c_encode_leaf_body(rb, pos, start, end, sub_schema, em);
                        if (RB_UNLIKELY(!pos)) return NULL;
                        if (RB_UNLIKELY((size_t)(pos - start) < 12)) return NULL;
                        size_t elem_len = (size_t)(elem_pos_before - pos);
                        if (RB_UNLIKELY(rb->blobs_len != 0)) {
                            elem_len += rb->deferred_bytes - elem_def_before;
                        }
                        pos = ob_put_container_len_rev(pos, elem_len);
                    }
                } else {
                    for (size_t j = len; j > 0; j--) {
                        VALUE elem = items[j - 1];
                        if (RB_UNLIKELY(!ob_is_msg(elem))) return NULL;
                        ObMsg *em = (ObMsg *)RTYPEDDATA_DATA(elem);
                        if (RB_UNLIKELY(em->schema_id != sub_id)) {
                            if (RBASIC_CLASS(elem) == sub_schema->klass) {
                                em->schema_id = sub_id;
                            } else {
                                return NULL;
                            }
                        }
                        uint8_t *elem_pos_before = pos;
                        size_t elem_def_before = RB_UNLIKELY(rb->blobs_len != 0) ? rb->deferred_bytes : 0;
                        pos = ob_c_encode_object_body(rb, pos, start, end, sub_schema, em, depth + 2);
                        if (RB_UNLIKELY(!pos)) return NULL;
                        if (RB_UNLIKELY((size_t)(pos - start) < 12)) return NULL;
                        size_t elem_len = (size_t)(elem_pos_before - pos);
                        if (RB_UNLIKELY(rb->blobs_len != 0)) {
                            elem_len += rb->deferred_bytes - elem_def_before;
                        }
                        pos = ob_put_container_len_rev(pos, elem_len);
                    }
                }
            } else if (ek == OB_CK_STRING) {
                for (size_t j = len; j > 0; j--) {
                    int wrote = 0;
                    pos = ob_c_write_str_fast(rb, pos, start, end, items[j - 1], 1, 0, 24, &wrote);
                    if (RB_UNLIKELY(!pos)) return NULL;
                }
            } else if (ek == OB_CK_UINT32) {
                if (RB_UNLIKELY(len > OB_C_STACK_CAP || (size_t)(pos - start) < len * 9 + 24)) return NULL;
                for (size_t j = len; j > 0; j--) {
                    VALUE iv = items[j - 1];
                    if (RB_UNLIKELY(!RB_FIXNUM_P(iv))) return NULL;
                    long x = FIX2LONG(iv);
                    if (RB_UNLIKELY(x < 0)) return NULL;
                    pos = ob_put_varint_rev(pos, (uint64_t)x & 0xFFFFFFFFULL);
                }
            } else {
                for (size_t j = len; j > 0; j--) {
                    pos = ob_c_write_scalar_payload_fast(rb, pos, start, end, ek, items[j - 1]);
                    if (RB_UNLIKELY(!pos)) return NULL;
                }
            }
            if (RB_UNLIKELY((size_t)(pos - start) < (size_t)(n - i) * 12 + 32)) return NULL;
            pos = ob_put_varint_rev(pos, (uint64_t)len);
            *--pos = f->elem_wt;
            size_t body_len = (size_t)(pos_before - pos);
            if (RB_UNLIKELY(rb->blobs_len != 0)) {
                body_len += rb->deferred_bytes - def_before;
            }
            pos = ob_put_container_len_rev(pos, body_len);
            break;
        }
        default:
            return NULL;
        }

        pos = ob_put_tag_u16_rev(pos, f->tag_u16, f->tag_len);
    }

    return pos;
}

static OB_COLD_NOINLINE VALUE ob_crb_finish_with_blobs(
    const ObCRevBuf *rb,
    const uint8_t *pos,
    VALUE root_obj
) {
    size_t buf_len = (size_t)(rb->end - pos);
    size_t total_len = buf_len + rb->deferred_bytes;
    VALUE s = rb_str_new(NULL, (long)total_len);
    uint8_t *dst = (uint8_t *)RSTRING_PTR(s);
    const uint8_t *buf_slice = pos;
    size_t buf_cursor = 0;
    size_t dst_cursor = 0;

    for (uint32_t i = rb->blobs_len; i > 0; i--) {
        const ObCBlob *b = &rb->blobs[i - 1];
        size_t split = buf_len - b->buf_written_after;
        size_t prefix_chunk = split - buf_cursor;
        if (prefix_chunk > 0) {
            memcpy(dst + dst_cursor, buf_slice + buf_cursor, prefix_chunk);
            dst_cursor += prefix_chunk;
            buf_cursor = split;
        }
        const uint8_t *src_ptr = (const uint8_t *)RSTRING_PTR(b->val);
        memcpy(dst + dst_cursor, src_ptr, b->len);
        dst_cursor += b->len;
    }
    size_t rem = buf_len - buf_cursor;
    if (rem > 0) {
        memcpy(dst + dst_cursor, buf_slice + buf_cursor, rem);
    }
    RB_GC_GUARD(root_obj);
    for (uint32_t i = 0; i < rb->blobs_len; i++) {
        VALUE bv = rb->blobs[i].val;
        RB_GC_GUARD(bv);
    }
    return s;
}

static OB_ALWAYS_INLINE VALUE ob_crb_finish_to_str(
    const ObCRevBuf *rb,
    const uint8_t *pos,
    VALUE root_obj
) {
    if (RB_LIKELY(rb->blobs_len == 0)) {
        VALUE s = rb_str_new((const char *)pos, (long)(rb->end - pos));
        RB_GC_GUARD(root_obj);
        return s;
    }
    return ob_crb_finish_with_blobs(rb, pos, root_obj);
}

extern VALUE ob_rust_msg_to_omnibuf_fallback(int argc, const VALUE *argv, VALUE recv);

VALUE ob_c_fast_msg_to_omnibuf(int argc, const VALUE *argv, VALUE recv) {
    if (RB_LIKELY(argc == 0 && ob_c_native_enabled && ob_is_msg(recv))) {
        ObMsg *m = (ObMsg *)RTYPEDDATA_DATA(recv);
        size_t schema_id = m->schema_id;
        if (RB_LIKELY(schema_id < ob_c_schemas_len)) {
            const ObCSchema *schema = &ob_c_schemas[schema_id];
            if (RB_LIKELY(schema->fast_eligible)) {
                uint8_t stack[OB_C_STACK_CAP];
                uint8_t *const end = stack + OB_C_STACK_CAP;
                ObCRevBuf rb;
                rb.start = stack;
                rb.end = end;
                rb.deferred_bytes = 0;
                rb.blobs_len = 0;
                uint8_t *pos = ob_c_encode_object_body(&rb, end, stack, end, schema, m, 0);
                if (RB_LIKELY(pos != NULL)) {
                    return ob_crb_finish_to_str(&rb, pos, recv);
                }
            }
        }
    }
    return ob_rust_msg_to_omnibuf_fallback(argc, argv, recv);
}

VALUE ob_c_try_encode_submsg_field(int64_t field_num, size_t schema_id, VALUE obj) {
    if (RB_UNLIKELY(field_num <= 0 || field_num > 536870911 || schema_id >= ob_c_schemas_len)) {
        return Qundef;
    }
    uint8_t stack[OB_C_STACK_CAP];
    uint8_t *const end = stack + OB_C_STACK_CAP;
    ObCRevBuf rb;
    rb.start = stack;
    rb.end = end;
    rb.deferred_bytes = 0;
    rb.blobs_len = 0;
    uint8_t *pos = ob_c_encode_subobj(&rb, end, stack, end, schema_id, obj, 1);
    if (RB_UNLIKELY(!pos || (size_t)(pos - stack) < 20)) {
        return Qundef;
    }
    size_t body_len = (size_t)(end - pos);
    if (RB_UNLIKELY(rb.blobs_len != 0)) {
        body_len += rb.deferred_bytes;
    }
    pos = ob_put_container_len_rev(pos, body_len);
    uint64_t tag = ((uint64_t)field_num << 4) | 12ULL; /* WIRE_SUB_MSG = 12 */
    pos = ob_put_varint_rev(pos, tag);
    return ob_crb_finish_to_str(&rb, pos, obj);
}

/* ============================================================================
 * Fast C-level schema decoder (falls back to Rust on any edge case)
 * ============================================================================ */

extern VALUE ob_rust_msg_unmarshal_fallback(int argc, const VALUE *argv, VALUE klass);

#define OB_C_DECODE_MAX_DEPTH 32
#define OB_C_DECODE_MAX_ELEMENTS 1048576

static OB_ALWAYS_INLINE int ob_c_decode_varint(
    const uint8_t * __restrict p,
    const uint8_t * __restrict end,
    uint64_t * __restrict val_out,
    const uint8_t ** __restrict next_out
) {
    if (RB_UNLIKELY(p >= end)) return 0;
    uint8_t b = *p;
    if (RB_LIKELY((b & 1) != 0)) {
        *val_out = (uint64_t)(b >> 1);
        *next_out = p + 1;
        return 1;
    }
    if ((b & 2) != 0) {
        if (RB_UNLIKELY(p + 2 > end)) return 0;
        uint16_t u;
        memcpy(&u, p, 2);
        *val_out = (uint64_t)(u >> 2);
        *next_out = p + 2;
        return 1;
    }
    if ((b & 4) != 0) {
        if (RB_UNLIKELY(p + 4 > end)) return 0;
        uint32_t u;
        memcpy(&u, p, 4);
        *val_out = (uint64_t)(u >> 3);
        *next_out = p + 4;
        return 1;
    }
    if (b == 0) {
        if (RB_UNLIKELY(p + 9 > end)) return 0;
        uint64_t u;
        memcpy(&u, p + 1, 8);
        *val_out = u;
        *next_out = p + 9;
        return 1;
    }
    return 0;
}

static OB_ALWAYS_INLINE int64_t ob_c_decode_zigzag(uint64_t n) {
    return (int64_t)((n >> 1) ^ (uint64_t)(-(int64_t)(n & 1)));
}

static OB_ALWAYS_INLINE int ob_c_is_ascii(const uint8_t *p, size_t len) {
    size_t i = 0;
    while (i + 8 <= len) {
        uint64_t w;
        memcpy(&w, p + i, 8);
        if (RB_UNLIKELY((w & 0x8080808080808080ULL) != 0)) return 0;
        i += 8;
    }
    while (i < len) {
        if (RB_UNLIKELY(p[i] >= 0x80)) return 0;
        i++;
    }
    return 1;
}

static OB_ALWAYS_INLINE VALUE ob_c_default_value_for_field(uint8_t kind) {
    switch (kind) {
    case OB_CK_UINT32:
    case OB_CK_UINT64:
    case OB_CK_SINT32:
    case OB_CK_SINT64:
    case OB_CK_FIXED32:
    case OB_CK_FIXED64:
    case OB_CK_SFIXED32:
    case OB_CK_SFIXED64:
        return LONG2FIX(0);
    case OB_CK_BOOL:
        return Qfalse;
    case OB_CK_FLOAT32:
    case OB_CK_FLOAT64:
        return DBL2NUM(0.0);
    case OB_CK_STRING:
        return ob_str_new_utf8_ascii((const uint8_t *)"", 0);
    case OB_CK_BYTES:
        return rb_str_new("", 0);
    case OB_CK_SUBMSG:
        return Qnil;
    case OB_CK_ARRAY:
        return rb_ary_new_capa(0);
    default:
        return Qundef;
    }
}

static OB_ALWAYS_INLINE VALUE ob_c_read_scalar(
    const uint8_t ** __restrict pp,
    const uint8_t * __restrict end,
    uint8_t kind
) {
    const uint8_t *p = *pp;
    switch (kind) {
    case OB_CK_UINT32: {
        uint64_t v;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &v, &p))) return Qundef;
        *pp = p;
        v &= 0xFFFFFFFFULL;
        return LONG2FIX((long)v);
    }
    case OB_CK_UINT64: {
        uint64_t v;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &v, &p))) return Qundef;
        *pp = p;
        return RB_LIKELY(POSFIXABLE(v)) ? LONG2FIX((long)v) : rb_ull2inum(v);
    }
    case OB_CK_SINT32: {
        uint64_t raw;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &raw, &p))) return Qundef;
        *pp = p;
        int32_t v = (int32_t)ob_c_decode_zigzag(raw);
        return LONG2FIX((long)v);
    }
    case OB_CK_SINT64: {
        uint64_t raw;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &raw, &p))) return Qundef;
        *pp = p;
        int64_t v = ob_c_decode_zigzag(raw);
        return RB_LIKELY(FIXABLE(v)) ? LONG2FIX((long)v) : rb_ll2inum(v);
    }
    case OB_CK_BOOL: {
        if (RB_UNLIKELY(p >= end)) return Qundef;
        uint8_t b = *p++;
        if (RB_UNLIKELY(b > 1)) return Qundef;
        *pp = p;
        return b ? Qtrue : Qfalse;
    }
    case OB_CK_FIXED32: {
        if (RB_UNLIKELY(p + 4 > end)) return Qundef;
        uint32_t v;
        memcpy(&v, p, 4);
        *pp = p + 4;
        return LONG2FIX((long)v);
    }
    case OB_CK_FIXED64: {
        if (RB_UNLIKELY(p + 8 > end)) return Qundef;
        uint64_t v;
        memcpy(&v, p, 8);
        *pp = p + 8;
        return RB_LIKELY(POSFIXABLE(v)) ? LONG2FIX((long)v) : rb_ull2inum(v);
    }
    case OB_CK_SFIXED32: {
        if (RB_UNLIKELY(p + 4 > end)) return Qundef;
        int32_t v;
        memcpy(&v, p, 4);
        *pp = p + 4;
        return LONG2FIX((long)v);
    }
    case OB_CK_SFIXED64: {
        if (RB_UNLIKELY(p + 8 > end)) return Qundef;
        int64_t v;
        memcpy(&v, p, 8);
        *pp = p + 8;
        return RB_LIKELY(FIXABLE(v)) ? LONG2FIX((long)v) : rb_ll2inum(v);
    }
    case OB_CK_FLOAT32: {
        if (RB_UNLIKELY(p + 4 > end)) return Qundef;
        float fv;
        memcpy(&fv, p, 4);
        *pp = p + 4;
        return DBL2NUM((double)fv);
    }
    case OB_CK_FLOAT64: {
        if (RB_UNLIKELY(p + 8 > end)) return Qundef;
        double dv;
        memcpy(&dv, p, 8);
        *pp = p + 8;
        return DBL2NUM(dv);
    }
    case OB_CK_STRING: {
        uint64_t slen;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &slen, &p))) return Qundef;
        if (RB_UNLIKELY(slen > (uint64_t)(end - p))) return Qundef;
        if (RB_UNLIKELY(!ob_c_is_ascii(p, (size_t)slen))) return Qundef;
        *pp = p + (size_t)slen;
        VALUE s = rb_utf8_str_new((const char *)p, (long)slen);
        ENC_CODERANGE_SET(s, ENC_CODERANGE_7BIT);
        return s;
    }
    case OB_CK_BYTES: {
        uint64_t slen;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &slen, &p))) return Qundef;
        if (RB_UNLIKELY(slen > (uint64_t)(end - p))) return Qundef;
        *pp = p + (size_t)slen;
        return rb_str_new((const char *)p, (long)slen);
    }
    default:
        return Qundef;
    }
}

static VALUE ob_c_decode_new_object(
    const uint8_t * __restrict p,
    const uint8_t * __restrict end,
    size_t schema_id,
    int depth,
    size_t *elements_used
) {
    if (RB_UNLIKELY(depth > OB_C_DECODE_MAX_DEPTH || schema_id >= ob_c_schemas_len)) {
        return Qundef;
    }
    const ObCSchema *schema = &ob_c_schemas[schema_id];
    if (RB_UNLIKELY(!schema->decode_fast_eligible)) {
        return Qundef;
    }

    VALUE slots[32];
    for (uint32_t i = 0; i < schema->min_cap; i++) {
        slots[i] = Qnil;
    }
    uint32_t seen_mask = 0;

    while (p < end) {
        uint64_t tag;
        if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &tag, &p))) return Qundef;
        uint64_t field_num = tag >> 4;
        uint8_t wt = (uint8_t)(tag & 0x0FULL);
        if (RB_UNLIKELY(field_num == 0 || field_num >= 64)) return Qundef;
        uint8_t fidx = schema->decode_lookup[field_num];
        if (RB_UNLIKELY(fidx == 0xFF)) return Qundef;

        const ObCField *f = &schema->fields[fidx];
        uint32_t bit = 1u << fidx;

        if (f->kind == OB_CK_BOOL) {
            if (RB_UNLIKELY(wt != 2 && wt != 3)) return Qundef; /* WIRE_BOOL_FALSE=2, TRUE=3 */
            slots[f->slot_idx] = (wt == 3) ? Qtrue : Qfalse;
            seen_mask |= bit;
            continue;
        }

        if (RB_UNLIKELY(wt != f->wire_type)) return Qundef;

        if (f->kind <= OB_CK_BYTES) {
            VALUE v = ob_c_read_scalar(&p, end, f->kind);
            if (RB_UNLIKELY(v == Qundef)) return Qundef;
            slots[f->slot_idx] = v;
            seen_mask |= bit;
        } else if (f->kind == OB_CK_SUBMSG) {
            if (RB_UNLIKELY((seen_mask & bit) != 0)) return Qundef;
            uint64_t blen;
            if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &blen, &p))) return Qundef;
            if (RB_UNLIKELY(blen > (uint64_t)(end - p))) return Qundef;
            VALUE child = ob_c_decode_new_object(
                p, p + (size_t)blen, (size_t)f->sub_schema_id, depth + 1, elements_used
            );
            if (RB_UNLIKELY(child == Qundef)) return Qundef;
            p += (size_t)blen;
            slots[f->slot_idx] = child;
            seen_mask |= bit;
        } else if (f->kind == OB_CK_ARRAY) {
            if (RB_UNLIKELY((seen_mask & bit) != 0 || depth + 1 > OB_C_DECODE_MAX_DEPTH)) {
                return Qundef;
            }
            uint64_t blen;
            if (RB_UNLIKELY(!ob_c_decode_varint(p, end, &blen, &p))) return Qundef;
            if (RB_UNLIKELY(blen > (uint64_t)(end - p) || blen < 2)) return Qundef;
            const uint8_t *bp = p;
            const uint8_t *bend = p + (size_t)blen;
            p = bend;
            if (RB_UNLIKELY(*bp++ != f->elem_wt)) return Qundef;
            uint64_t count;
            if (RB_UNLIKELY(!ob_c_decode_varint(bp, bend, &count, &bp))) return Qundef;
            size_t rem = (size_t)(bend - bp);
            if (count == 0) {
                if (RB_UNLIKELY(rem != 0)) return Qundef;
                slots[f->slot_idx] = rb_ary_new_capa(0);
                seen_mask |= bit;
                continue;
            }
            if (RB_UNLIKELY(count > 32 || count > rem)) return Qundef;
            *elements_used += (size_t)count;
            if (RB_UNLIKELY(*elements_used > OB_C_DECODE_MAX_ELEMENTS)) return Qundef;

            VALUE vals[32];
            if (f->elem_kind == OB_CK_SUBMSG) {
                for (size_t i = 0; i < (size_t)count; i++) {
                    uint64_t clen;
                    if (RB_UNLIKELY(!ob_c_decode_varint(bp, bend, &clen, &bp))) return Qundef;
                    if (RB_UNLIKELY(clen > (uint64_t)(bend - bp))) return Qundef;
                    VALUE child = ob_c_decode_new_object(
                        bp, bp + (size_t)clen, (size_t)f->sub_schema_id, depth + 1, elements_used
                    );
                    if (RB_UNLIKELY(child == Qundef)) return Qundef;
                    bp += (size_t)clen;
                    vals[i] = child;
                }
            } else if (f->elem_kind == OB_CK_UINT32) {
                for (size_t i = 0; i < (size_t)count; i++) {
                    uint64_t uv;
                    if (RB_UNLIKELY(!ob_c_decode_varint(bp, bend, &uv, &bp))) return Qundef;
                    vals[i] = LONG2FIX((long)(uv & 0xFFFFFFFFULL));
                }
            } else if (f->elem_kind == OB_CK_UINT64) {
                for (size_t i = 0; i < (size_t)count; i++) {
                    uint64_t uv;
                    if (RB_UNLIKELY(!ob_c_decode_varint(bp, bend, &uv, &bp))) return Qundef;
                    vals[i] = RB_LIKELY(POSFIXABLE(uv)) ? LONG2FIX((long)uv) : rb_ull2inum(uv);
                }
            } else {
                for (size_t i = 0; i < (size_t)count; i++) {
                    VALUE v = ob_c_read_scalar(&bp, bend, f->elem_kind);
                    if (RB_UNLIKELY(v == Qundef)) return Qundef;
                    vals[i] = v;
                }
            }
            if (RB_UNLIKELY(bp != bend)) return Qundef;
            slots[f->slot_idx] = rb_ary_new_from_values((long)count, vals);
            seen_mask |= bit;
        } else {
            return Qundef;
        }
    }

    uint32_t field_count = schema->field_count;
    uint32_t all_mask = (field_count == 32) ? 0xFFFFFFFFu : ((1u << field_count) - 1u);
    uint32_t missing = (~seen_mask) & all_mask;
    while (missing != 0) {
        uint32_t idx = (uint32_t)__builtin_ctz(missing);
        missing &= missing - 1u;
        const ObCField *f = &schema->fields[idx];
        VALUE def_v = ob_c_default_value_for_field(f->kind);
        if (RB_UNLIKELY(def_v == Qundef)) return Qundef;
        slots[f->slot_idx] = def_v;
    }

    VALUE obj = ob_msg_alloc_with_slots(schema->klass, schema->min_cap, schema_id, slots);
    RB_GC_GUARD(obj);
    return obj;
}

VALUE ob_c_fast_msg_unmarshal(int argc, const VALUE *argv, VALUE klass) {
    if (RB_LIKELY(argc == 1 && ob_c_native_enabled && RB_TYPE_P(argv[0], T_STRING))) {
        size_t schema_id = SIZE_MAX;
        if (RB_LIKELY(klass == ob_c_last_decode_klass && ob_c_last_decode_schema_id < ob_c_schemas_len)) {
            schema_id = ob_c_last_decode_schema_id;
        } else {
            for (size_t i = 0; i < ob_c_schemas_len; i++) {
                if (ob_c_schemas[i].klass == klass) {
                    schema_id = i;
                    ob_c_last_decode_klass = klass;
                    ob_c_last_decode_schema_id = i;
                    break;
                }
            }
        }
        if (RB_LIKELY(schema_id != SIZE_MAX && ob_c_schemas[schema_id].decode_fast_eligible)) {
            VALUE raw_v = argv[0];
            size_t len = (size_t)RSTRING_LEN(raw_v);
            if (RB_LIKELY(len <= OB_C_STACK_CAP)) {
                uint8_t stack[OB_C_STACK_CAP];
                if (len > 0) {
                    memcpy(stack, RSTRING_PTR(raw_v), len);
                }
                RB_GC_GUARD(raw_v);
                size_t elements_used = 0;
                VALUE obj = ob_c_decode_new_object(stack, stack + len, schema_id, 0, &elements_used);
                if (RB_LIKELY(obj != Qundef)) {
                    return obj;
                }
            }
        }
    }
    return ob_rust_msg_unmarshal_fallback(argc, argv, klass);
}

/* ============================================================================
 * ObOpaque TypedData: Zero-ivar backing store for OmniBuf::Opaque views
 * ============================================================================ */

#define OB_OPAQUE_INLINE_REPS 4
#define OB_OPAQUE_INLINE_BYTES 24

typedef struct {
    uint64_t field_num;
    VALUE raw_str;
    uint8_t inline_bytes[OB_OPAQUE_INLINE_BYTES];
    uint8_t inline_len;
    uint8_t is_inline;
} ObOpaqueRep;

typedef struct {
    VALUE buf;
    size_t start_pos;
    size_t end_pos;
    VALUE overflow_reps;
    uint8_t inline_count;
    ObOpaqueRep inline_reps[OB_OPAQUE_INLINE_REPS];
} ObOpaque;

static void ob_opaque_mark(void *ptr) {
    ObOpaque *op = (ObOpaque *)ptr;
    if (!RB_SPECIAL_CONST_P(op->buf)) {
        rb_gc_mark_movable(op->buf);
    }
    if (!RB_SPECIAL_CONST_P(op->overflow_reps)) {
        rb_gc_mark_movable(op->overflow_reps);
    }
    for (uint8_t i = 0; i < op->inline_count; i++) {
        if (!op->inline_reps[i].is_inline && !RB_SPECIAL_CONST_P(op->inline_reps[i].raw_str)) {
            rb_gc_mark_movable(op->inline_reps[i].raw_str);
        }
    }
}

static void ob_opaque_compact(void *ptr) {
    ObOpaque *op = (ObOpaque *)ptr;
    if (!RB_SPECIAL_CONST_P(op->buf)) {
        op->buf = rb_gc_location(op->buf);
    }
    if (!RB_SPECIAL_CONST_P(op->overflow_reps)) {
        op->overflow_reps = rb_gc_location(op->overflow_reps);
    }
    for (uint8_t i = 0; i < op->inline_count; i++) {
        if (!op->inline_reps[i].is_inline && !RB_SPECIAL_CONST_P(op->inline_reps[i].raw_str)) {
            op->inline_reps[i].raw_str = rb_gc_location(op->inline_reps[i].raw_str);
        }
    }
}

static void ob_opaque_free(void *ptr) {
    xfree(ptr);
}

static size_t ob_opaque_memsize(const void *ptr) {
    (void)ptr;
    return sizeof(ObOpaque);
}

static const rb_data_type_t ob_opaque_type = {
    "OmniBuf::OpaqueData",
    {
        ob_opaque_mark,
        ob_opaque_free,
        ob_opaque_memsize,
        ob_opaque_compact,
    },
    0,
    0,
    RUBY_TYPED_FREE_IMMEDIATELY | RUBY_TYPED_WB_PROTECTED,
};

static inline int ob_is_opaque(VALUE obj) {
    return RB_TYPE_P(obj, T_DATA) && RTYPEDDATA_P(obj) && RTYPEDDATA_TYPE(obj) == &ob_opaque_type;
}

static VALUE ob_opaque_alloc_cb(VALUE klass) {
    ObOpaque *op = (ObOpaque *)xmalloc(sizeof(ObOpaque));
    op->buf = Qnil;
    op->start_pos = 0;
    op->end_pos = 0;
    op->overflow_reps = Qnil;
    op->inline_count = 0;
    return TypedData_Wrap_Struct(klass, &ob_opaque_type, op);
}

void ob_define_opaque_alloc_func(VALUE klass) {
    rb_define_alloc_func(klass, ob_opaque_alloc_cb);
}

VALUE ob_opaque_new_raw(VALUE klass, VALUE buf, size_t start_pos, size_t end_pos) {
    ObOpaque *op = (ObOpaque *)xmalloc(sizeof(ObOpaque));
    op->buf = buf;
    op->start_pos = start_pos;
    op->end_pos = end_pos;
    op->overflow_reps = Qnil;
    op->inline_count = 0;
    VALUE obj = TypedData_Wrap_Struct(klass, &ob_opaque_type, op);
    RB_OBJ_WRITTEN(obj, Qundef, buf);
    return obj;
}

void ob_opaque_init(VALUE obj, VALUE buf, size_t start_pos, size_t end_pos) {
    ObOpaque *op;
    TypedData_Get_Struct(obj, ObOpaque, &ob_opaque_type, op);
    RB_OBJ_WRITE(obj, &op->buf, buf);
    op->start_pos = start_pos;
    op->end_pos = end_pos;
    op->overflow_reps = Qnil;
    op->inline_count = 0;
}

VALUE ob_opaque_initialize_copy(VALUE copy, VALUE orig) {
    if (copy == orig) return copy;
    ObOpaque *src;
    ObOpaque *dst;
    TypedData_Get_Struct(orig, ObOpaque, &ob_opaque_type, src);
    TypedData_Get_Struct(copy, ObOpaque, &ob_opaque_type, dst);
    RB_OBJ_WRITE(copy, &dst->buf, src->buf);
    dst->start_pos = src->start_pos;
    dst->end_pos = src->end_pos;
    dst->inline_count = src->inline_count;
    for (uint8_t i = 0; i < src->inline_count; i++) {
        dst->inline_reps[i] = src->inline_reps[i];
        if (!dst->inline_reps[i].is_inline) {
            RB_OBJ_WRITTEN(copy, Qundef, dst->inline_reps[i].raw_str);
        }
    }
    if (RB_TYPE_P(src->overflow_reps, T_HASH)) {
        VALUE dup_h = rb_hash_dup(src->overflow_reps);
        RB_OBJ_WRITE(copy, &dst->overflow_reps, dup_h);
    } else {
        dst->overflow_reps = Qnil;
    }
    return copy;
}

int ob_opaque_inspect(VALUE obj, VALUE *buf_out, size_t *start_out, size_t *end_out, VALUE *overflow_out, uint8_t *inline_count_out) {
    if (!ob_is_opaque(obj)) return 0;
    ObOpaque *op = (ObOpaque *)RTYPEDDATA_DATA(obj);
    *buf_out = op->buf;
    *start_out = op->start_pos;
    *end_out = op->end_pos;
    *overflow_out = op->overflow_reps;
    *inline_count_out = op->inline_count;
    return 1;
}

int ob_opaque_has_inline_rep(VALUE obj, uint64_t field_num) {
    ObOpaque *op;
    TypedData_Get_Struct(obj, ObOpaque, &ob_opaque_type, op);
    for (uint8_t i = 0; i < op->inline_count; i++) {
        if (op->inline_reps[i].field_num == field_num) return 1;
    }
    return 0;
}

void ob_opaque_get_inline_rep_at(
    VALUE obj,
    uint8_t idx,
    uint64_t *field_num_out,
    uint8_t *is_inline_out,
    VALUE *raw_str_out,
    const uint8_t **inline_ptr_out,
    uint8_t *inline_len_out
) {
    ObOpaque *op = (ObOpaque *)RTYPEDDATA_DATA(obj);
    ObOpaqueRep *r = &op->inline_reps[idx];
    *field_num_out = r->field_num;
    *is_inline_out = r->is_inline;
    *raw_str_out = r->raw_str;
    *inline_ptr_out = r->inline_bytes;
    *inline_len_out = r->inline_len;
}

static VALUE ob_opaque_materialize_overflow(VALUE obj, ObOpaque *op) {
    if (RB_TYPE_P(op->overflow_reps, T_HASH)) {
        return op->overflow_reps;
    }
    VALUE h = rb_hash_new_capa(op->inline_count + 4);
    for (uint8_t i = 0; i < op->inline_count; i++) {
        ObOpaqueRep *r = &op->inline_reps[i];
        VALUE key = ob_u64_to_num(r->field_num);
        VALUE val = r->is_inline
            ? rb_str_new((const char *)r->inline_bytes, (long)r->inline_len)
            : r->raw_str;
        rb_hash_aset(h, key, val);
    }
    op->inline_count = 0;
    RB_OBJ_WRITE(obj, &op->overflow_reps, h);
    return h;
}

VALUE ob_opaque_reps_hash(VALUE obj) {
    ObOpaque *op;
    TypedData_Get_Struct(obj, ObOpaque, &ob_opaque_type, op);
    if (op->inline_count == 0 && NIL_P(op->overflow_reps)) {
        return Qnil;
    }
    return ob_opaque_materialize_overflow(obj, op);
}

void ob_opaque_set_rep_str(VALUE obj, uint64_t field_num, VALUE raw_str) {
    ObOpaque *op;
    TypedData_Get_Struct(obj, ObOpaque, &ob_opaque_type, op);
    if (RB_TYPE_P(op->overflow_reps, T_HASH)) {
        rb_hash_aset(op->overflow_reps, ob_u64_to_num(field_num), raw_str);
        return;
    }
    for (uint8_t i = 0; i < op->inline_count; i++) {
        if (op->inline_reps[i].field_num == field_num) {
            op->inline_reps[i].is_inline = 0;
            op->inline_reps[i].inline_len = 0;
            RB_OBJ_WRITE(obj, &op->inline_reps[i].raw_str, raw_str);
            return;
        }
    }
    if (op->inline_count < OB_OPAQUE_INLINE_REPS) {
        uint8_t idx = op->inline_count++;
        op->inline_reps[idx].field_num = field_num;
        op->inline_reps[idx].is_inline = 0;
        op->inline_reps[idx].inline_len = 0;
        op->inline_reps[idx].raw_str = Qnil;
        RB_OBJ_WRITE(obj, &op->inline_reps[idx].raw_str, raw_str);
        return;
    }
    VALUE h = ob_opaque_materialize_overflow(obj, op);
    rb_hash_aset(h, ob_u64_to_num(field_num), raw_str);
}

void ob_opaque_set_rep_inline(VALUE obj, uint64_t field_num, const uint8_t *bytes, uint8_t len) {
    ObOpaque *op;
    TypedData_Get_Struct(obj, ObOpaque, &ob_opaque_type, op);
    if (RB_TYPE_P(op->overflow_reps, T_HASH)) {
        VALUE s = rb_str_new((const char *)bytes, (long)len);
        rb_hash_aset(op->overflow_reps, ob_u64_to_num(field_num), s);
        return;
    }
    for (uint8_t i = 0; i < op->inline_count; i++) {
        if (op->inline_reps[i].field_num == field_num) {
            op->inline_reps[i].is_inline = 1;
            op->inline_reps[i].raw_str = Qnil;
            op->inline_reps[i].inline_len = len;
            if (len > 0) memcpy(op->inline_reps[i].inline_bytes, bytes, len);
            return;
        }
    }
    if (op->inline_count < OB_OPAQUE_INLINE_REPS) {
        uint8_t idx = op->inline_count++;
        op->inline_reps[idx].field_num = field_num;
        op->inline_reps[idx].is_inline = 1;
        op->inline_reps[idx].raw_str = Qnil;
        op->inline_reps[idx].inline_len = len;
        if (len > 0) memcpy(op->inline_reps[idx].inline_bytes, bytes, len);
        return;
    }
    VALUE h = ob_opaque_materialize_overflow(obj, op);
    VALUE s = rb_str_new((const char *)bytes, (long)len);
    rb_hash_aset(h, ob_u64_to_num(field_num), s);
}

VALUE ob_opaque_buf_getter(VALUE self) {
    ObOpaque *op;
    TypedData_Get_Struct(self, ObOpaque, &ob_opaque_type, op);
    return op->buf;
}

VALUE ob_opaque_start_pos_getter(VALUE self) {
    ObOpaque *op;
    TypedData_Get_Struct(self, ObOpaque, &ob_opaque_type, op);
    return ob_u64_to_num((uint64_t)op->start_pos);
}

VALUE ob_opaque_end_pos_getter(VALUE self) {
    ObOpaque *op;
    TypedData_Get_Struct(self, ObOpaque, &ob_opaque_type, op);
    return ob_u64_to_num((uint64_t)op->end_pos);
}

/* ============================================================================
 * Standard Ruby C-API helpers
 * ============================================================================ */

VALUE ob_obj_alloc(VALUE klass) {
    return rb_obj_alloc(klass);
}

VALUE ob_ivar_get(VALUE obj, ID id) {
    return rb_ivar_get(obj, id);
}

VALUE ob_ivar_set(VALUE obj, ID id, VALUE val) {
    return rb_ivar_set(obj, id, val);
}

void ob_read_ivars(VALUE obj, const ID *ids, VALUE *out, size_t count) {
    for (size_t i = 0; i < count; i++) {
        out[i] = rb_ivar_get(obj, ids[i]);
    }
}

VALUE ob_obj_class(VALUE obj) {
    return rb_obj_class(obj);
}

int ob_obj_is_kind_of(VALUE obj, VALUE klass) {
    return rb_obj_is_kind_of(obj, klass) == Qtrue ? 1 : 0;
}

ID ob_intern(const char *name) {
    return rb_intern(name);
}

VALUE ob_id2sym(ID id) {
    return ID2SYM(id);
}

void ob_gc_register_mark_object(VALUE obj) {
    rb_gc_register_mark_object(obj);
}

VALUE ob_define_module(const char *name) {
    return rb_define_module(name);
}

VALUE ob_define_module_under(VALUE outer, const char *name) {
    return rb_define_module_under(outer, name);
}

VALUE ob_const_get(VALUE mod, ID id) {
    return rb_const_get(mod, id);
}

void ob_define_singleton_method(VALUE obj, const char *name, VALUE (*func)(ANYARGS), int argc) {
    rb_define_singleton_method(obj, name, func, argc);
}

void ob_define_method(VALUE klass, const char *name, VALUE (*func)(ANYARGS), int argc) {
    rb_define_method(klass, name, func, argc);
}

VALUE ob_funcallv(VALUE recv, ID mid, int argc, const VALUE *argv) {
    return rb_funcallv(recv, mid, argc, argv);
}

VALUE ob_funcallv_kw(VALUE recv, ID mid, int argc, const VALUE *argv, int kw_splat) {
    return rb_funcallv_kw(recv, mid, argc, argv, kw_splat);
}

int ob_keyword_given_p(void) {
    return rb_keyword_given_p() ? 1 : 0;
}

void ob_raise(VALUE exc_class, const char *msg) {
    rb_raise(exc_class, "%s", msg);
}
