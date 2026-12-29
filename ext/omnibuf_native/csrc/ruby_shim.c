#include <ruby.h>
#include <ruby/encoding.h>
#include <stdint.h>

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

/* Single-call string inspection: extracts ptr, len, and cached UTF-8 validity.
 * Uses rb_enc_str_coderange so Ruby caches 7BIT/VALID in the string header once. */
int ob_rstring_info(VALUE v, const uint8_t **ptr_out, size_t *len_out, int *utf8_ok_out) {
    if (!RB_TYPE_P(v, T_STRING)) return 0;
    *ptr_out = (const uint8_t *)RSTRING_PTR(v);
    size_t len = (size_t)RSTRING_LEN(v);
    *len_out = len;
    if (len == 0) {
        *utf8_ok_out = 1;
        return 1;
    }
    int enc_idx = rb_enc_get_index(v);
    if (enc_idx == rb_utf8_encindex() || enc_idx == rb_usascii_encindex()) {
        int cr = rb_enc_str_coderange(v);
        *utf8_ok_out = (cr == ENC_CODERANGE_7BIT || cr == ENC_CODERANGE_VALID) ? 1 : 0;
    } else {
        int cr = ENC_CODERANGE(v);
        *utf8_ok_out = (cr == ENC_CODERANGE_7BIT) ? 1 : 0;
    }
    return 1;
}

int ob_rstring_bytes_info(VALUE v, const uint8_t **ptr_out, size_t *len_out) {
    if (!RB_TYPE_P(v, T_STRING)) return 0;
    *ptr_out = (const uint8_t *)RSTRING_PTR(v);
    *len_out = (size_t)RSTRING_LEN(v);
    return 1;
}

VALUE ob_str_new_bin(const uint8_t *ptr, size_t len) {
    return rb_str_new((const char *)ptr, (long)len);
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
