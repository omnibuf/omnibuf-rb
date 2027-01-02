use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use omnibuf_core::wire::{
    MAX_FIELD_NUMBER, WIRE_ARRAY, WIRE_BOOL_FALSE, WIRE_BOOL_TRUE, WIRE_BYTES, WIRE_FIXED32,
    WIRE_FIXED64, WIRE_FLOAT32, WIRE_FLOAT64, WIRE_MAP, WIRE_SFIXED32, WIRE_SFIXED64, WIRE_SINT,
    WIRE_STRING, WIRE_SUB_MSG, WIRE_UINT, append_varint,
};

use crate::NativeError;
use crate::ruby_ffi::{
    ObCField, VALUE, fast_try_num2i64, gc_guard, intern_str, ob_array_p, ob_c_schema_register,
    ob_gc_register_mark_object, ob_hash_lookup, ob_hash_p, ob_id2sym, ob_nil_p, ob_string_p,
    ob_symbol_p, ob_test, rarray_slice, rstring_bytes,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    Uint32,
    Uint64,
    Sint32,
    Sint64,
    Bool,
    Fixed32,
    Fixed64,
    Sfixed32,
    Sfixed64,
    Float32,
    Float64,
    String,
    Bytes,
}

impl ScalarKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "uint32" => Some(Self::Uint32),
            "uint64" => Some(Self::Uint64),
            "sint32" => Some(Self::Sint32),
            "sint64" => Some(Self::Sint64),
            "bool" => Some(Self::Bool),
            "fixed32" => Some(Self::Fixed32),
            "fixed64" => Some(Self::Fixed64),
            "sfixed32" => Some(Self::Sfixed32),
            "sfixed64" => Some(Self::Sfixed64),
            "float32" => Some(Self::Float32),
            "float64" => Some(Self::Float64),
            "string" => Some(Self::String),
            "bytes" => Some(Self::Bytes),
            _ => None,
        }
    }

    #[inline(always)]
    pub fn wire_type(self) -> u8 {
        match self {
            Self::Uint32 | Self::Uint64 => WIRE_UINT,
            Self::Sint32 | Self::Sint64 => WIRE_SINT,
            Self::Bool => WIRE_BOOL_FALSE,
            Self::Fixed32 => WIRE_FIXED32,
            Self::Fixed64 => WIRE_FIXED64,
            Self::Sfixed32 => WIRE_SFIXED32,
            Self::Sfixed64 => WIRE_SFIXED64,
            Self::Float32 => WIRE_FLOAT32,
            Self::Float64 => WIRE_FLOAT64,
            Self::String => WIRE_STRING,
            Self::Bytes => WIRE_BYTES,
        }
    }

    #[inline(always)]
    pub fn to_c_kind(self) -> u8 {
        match self {
            Self::Uint32 => 0,
            Self::Uint64 => 1,
            Self::Sint32 => 2,
            Self::Sint64 => 3,
            Self::Bool => 4,
            Self::Fixed32 => 5,
            Self::Fixed64 => 6,
            Self::Sfixed32 => 7,
            Self::Sfixed64 => 8,
            Self::Float32 => 9,
            Self::Float64 => 10,
            Self::String => 11,
            Self::Bytes => 12,
        }
    }

    pub fn is_valid_map_key(self) -> bool {
        matches!(
            self,
            Self::Uint32
                | Self::Uint64
                | Self::Sint32
                | Self::Sint64
                | Self::Bool
                | Self::Fixed32
                | Self::Fixed64
                | Self::Sfixed32
                | Self::Sfixed64
                | Self::String
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElemKind {
    Scalar(ScalarKind),
    SubMsg(usize),
}

impl ElemKind {
    #[inline(always)]
    pub fn wire_type(self) -> u8 {
        match self {
            Self::Scalar(s) => s.wire_type(),
            Self::SubMsg(_) => WIRE_SUB_MSG,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Scalar(ScalarKind),
    SubMsg(usize),
    Array(ElemKind),
    Map { key: ScalarKind, val: ElemKind },
}

impl FieldKind {
    #[inline(always)]
    pub fn wire_type(self) -> u8 {
        match self {
            Self::Scalar(s) => s.wire_type(),
            Self::SubMsg(_) => WIRE_SUB_MSG,
            Self::Array(_) => WIRE_ARRAY,
            Self::Map { .. } => WIRE_MAP,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub field_num: u32,
    pub slot_idx: u32,
    pub attr_sym: VALUE,
    pub oneof_sym: Option<VALUE>,
    pub kind: FieldKind,
    pub omit_empty: bool,
    pub tag_bytes: [u8; 9],
    pub tag_len: u8,
    pub bool_true_tag_bytes: [u8; 9],
    pub bool_true_tag_len: u8,
}

#[derive(Clone, Debug)]
pub struct SchemaDef {
    pub klass: VALUE,
    pub slot_count: u32,
    pub fields: Vec<FieldDef>,
    pub fast_lookup: [u16; 64],
    pub overflow_lookup: HashMap<u32, usize>,
    pub has_oneofs: bool,
    pub oneof_groups: HashMap<VALUE, Vec<usize>>,
}

impl SchemaDef {
    #[inline(always)]
    pub fn field_index(&self, field_num: u32) -> Option<usize> {
        if (field_num as usize) < 64 {
            let idx = self.fast_lookup[field_num as usize];
            if idx == u16::MAX {
                None
            } else {
                Some(idx as usize)
            }
        } else {
            self.overflow_lookup.get(&field_num).copied()
        }
    }
}

thread_local! {
    static SCHEMAS: RefCell<Vec<SchemaDef>> = const { RefCell::new(Vec::new()) };
    static CLASS_TO_SCHEMA: RefCell<Vec<(VALUE, usize)>> = const { RefCell::new(Vec::new()) };
    static LAST_SCHEMA: Cell<(VALUE, usize)> = const { Cell::new((0, usize::MAX)) };
    static CLASS_SLOTS: RefCell<Vec<(VALUE, u32)>> = const { RefCell::new(Vec::new()) };
    static LAST_SLOT_COUNT: Cell<(VALUE, u32)> = const { Cell::new((0, 0)) };
}

#[inline(always)]
pub fn with_schemas<R>(f: impl FnOnce(&[SchemaDef]) -> R) -> R {
    SCHEMAS.with(|cell| f(&cell.borrow()))
}

#[inline(always)]
pub fn lookup_schema_by_class(klass: VALUE) -> Option<usize> {
    let (cached_k, cached_id) = LAST_SCHEMA.with(Cell::get);
    if cached_k == klass && cached_id != usize::MAX {
        return Some(cached_id);
    }
    let found = CLASS_TO_SCHEMA.with(|cell| {
        cell.borrow()
            .iter()
            .find_map(|&(k, id)| if k == klass { Some(id) } else { None })
    });
    if let Some(id) = found {
        LAST_SCHEMA.with(|c| c.set((klass, id)));
    }
    found
}

pub fn set_class_slot_count(klass: VALUE, slot_count: u32) {
    unsafe { ob_gc_register_mark_object(klass) };
    CLASS_SLOTS.with(|cell| {
        let mut list = cell.borrow_mut();
        if let Some(entry) = list.iter_mut().find(|(k, _)| *k == klass) {
            entry.1 = slot_count;
        } else {
            list.push((klass, slot_count));
        }
    });
    LAST_SLOT_COUNT.with(|c| c.set((klass, slot_count)));
}

#[unsafe(no_mangle)]
pub extern "C" fn ob_rust_class_slot_count(klass: VALUE) -> u32 {
    let (cached_k, cached_n) = LAST_SLOT_COUNT.with(Cell::get);
    if cached_k == klass && cached_k != 0 {
        return cached_n;
    }
    let found = CLASS_SLOTS.with(|cell| {
        cell.borrow()
            .iter()
            .find_map(|&(k, n)| if k == klass { Some(n) } else { None })
    });
    if let Some(n) = found {
        LAST_SLOT_COUNT.with(|c| c.set((klass, n)));
        n
    } else {
        0
    }
}

fn precompute_tag(number: u32, wt: u8) -> ([u8; 9], u8) {
    let mut tmp = Vec::with_capacity(9);
    let tag = (u64::from(number) << 4) | u64::from(wt & 0x0F);
    append_varint(&mut tmp, tag);
    let mut arr = [0u8; 9];
    arr[..tmp.len()].copy_from_slice(&tmp);
    (arr, tmp.len() as u8)
}

pub fn reserve_schema(klass: VALUE) -> usize {
    if let Some(existing_id) = lookup_schema_by_class(klass) {
        return existing_id;
    }
    unsafe { ob_gc_register_mark_object(klass) };
    let id = SCHEMAS.with(|cell| {
        let mut list = cell.borrow_mut();
        let id = list.len();
        list.push(SchemaDef {
            klass,
            slot_count: 0,
            fields: Vec::new(),
            fast_lookup: [u16::MAX; 64],
            overflow_lookup: HashMap::new(),
            has_oneofs: false,
            oneof_groups: HashMap::new(),
        });
        id
    });
    CLASS_TO_SCHEMA.with(|cell| {
        cell.borrow_mut().push((klass, id));
    });
    LAST_SCHEMA.with(|c| c.set((klass, id)));
    id
}

fn hash_get_str(h: VALUE, key_sym: VALUE) -> Option<String> {
    let v = unsafe { ob_hash_lookup(h, key_sym) };
    if unsafe { ob_string_p(v) } == 0 {
        return None;
    }
    let bytes = unsafe { rstring_bytes(v) };
    let res = std::str::from_utf8(bytes).ok().map(ToOwned::to_owned);
    gc_guard(v);
    res
}

fn parse_elem_kind(
    name: &str,
    sub_id: Option<usize>,
    schema_count: usize,
) -> Result<ElemKind, NativeError> {
    if name == "message" {
        let id = sub_id.ok_or_else(|| {
            NativeError::Encode(
                "omnibuf: message field/element requires valid sub_schema_id".into(),
            )
        })?;
        if id >= schema_count {
            return Err(NativeError::Encode("omnibuf: invalid sub_schema_id".into()));
        }
        return Ok(ElemKind::SubMsg(id));
    }
    let scalar = ScalarKind::from_name(name)
        .ok_or_else(|| NativeError::Encode(format!("omnibuf: unsupported wire kind '{name}'")))?;
    Ok(ElemKind::Scalar(scalar))
}

pub fn define_schema_fields(schema_id: usize, fields_ary: VALUE) -> Result<(), NativeError> {
    if unsafe { ob_array_p(fields_ary) } == 0 {
        return Err(NativeError::Encode(
            "omnibuf: fields spec must be an Array".into(),
        ));
    }

    let k_number = unsafe { ob_id2sym(intern_str("number")) };
    let k_attr = unsafe { ob_id2sym(intern_str("attr")) };
    let k_slot = unsafe { ob_id2sym(intern_str("slot")) };
    let k_kind = unsafe { ob_id2sym(intern_str("kind")) };
    let k_omit = unsafe { ob_id2sym(intern_str("omit_empty")) };
    let k_elem = unsafe { ob_id2sym(intern_str("elem_kind")) };
    let k_key = unsafe { ob_id2sym(intern_str("key_kind")) };
    let k_val = unsafe { ob_id2sym(intern_str("val_kind")) };
    let k_sub = unsafe { ob_id2sym(intern_str("sub_schema_id")) };
    let k_oneof = unsafe { ob_id2sym(intern_str("oneof")) };

    let schema_count = SCHEMAS.with(|cell| cell.borrow().len());
    if schema_id >= schema_count {
        return Err(NativeError::Encode("omnibuf: invalid schema_id".into()));
    }

    let rows: Vec<VALUE> = unsafe { rarray_slice(fields_ary) }.to_vec();
    gc_guard(fields_ary);
    let mut fields = Vec::with_capacity(rows.len());
    let mut fast_lookup = [u16::MAX; 64];
    let mut overflow_lookup = HashMap::new();
    let mut has_oneofs = false;
    let mut oneof_groups: HashMap<VALUE, Vec<usize>> = HashMap::new();
    let mut max_slot_plus_one: u32 = 0;

    for (row_idx, &row) in rows.iter().enumerate() {
        if unsafe { ob_hash_p(row) } == 0 {
            return Err(NativeError::Encode(
                "omnibuf: field spec entry must be a Hash".into(),
            ));
        }
        let num_val = unsafe { ob_hash_lookup(row, k_number) };
        let Some(num_raw) = fast_try_num2i64(num_val) else {
            return Err(NativeError::Encode(
                "omnibuf: field number must be an Integer".into(),
            ));
        };
        if num_raw <= 0 || num_raw > MAX_FIELD_NUMBER as i64 {
            return Err(NativeError::Encode(
                "omnibuf: field number out of valid range".into(),
            ));
        }
        let number = num_raw as u32;

        let attr_str = hash_get_str(row, k_attr)
            .ok_or_else(|| NativeError::Encode("omnibuf: field spec missing 'attr'".into()))?;
        let attr_sym = unsafe { ob_id2sym(intern_str(&attr_str)) };

        let slot_val = unsafe { ob_hash_lookup(row, k_slot) };
        let slot_idx: u32 = if unsafe { ob_nil_p(slot_val) } == 0 {
            let Some(sv) = fast_try_num2i64(slot_val) else {
                return Err(NativeError::Encode(
                    "omnibuf: field slot must be an Integer".into(),
                ));
            };
            u32::try_from(sv)
                .map_err(|_| NativeError::Encode("omnibuf: invalid field slot".into()))?
        } else {
            row_idx as u32
        };
        max_slot_plus_one = max_slot_plus_one.max(slot_idx + 1);

        let kind_str = hash_get_str(row, k_kind)
            .ok_or_else(|| NativeError::Encode("omnibuf: field spec missing 'kind'".into()))?;

        let omit_empty = unsafe { ob_test(ob_hash_lookup(row, k_omit)) } != 0;

        let sub_val = unsafe { ob_hash_lookup(row, k_sub) };
        let sub_id = if unsafe { ob_nil_p(sub_val) } == 0 {
            let Some(v) = fast_try_num2i64(sub_val) else {
                return Err(NativeError::Encode(
                    "omnibuf: sub_schema_id must be an Integer".into(),
                ));
            };
            usize::try_from(v).ok()
        } else {
            None
        };

        let oneof_val = unsafe { ob_hash_lookup(row, k_oneof) };
        let oneof_sym = if unsafe { ob_symbol_p(oneof_val) } != 0 {
            has_oneofs = true;
            Some(oneof_val)
        } else {
            None
        };

        let kind = match kind_str.as_str() {
            "message" => {
                let id = sub_id.ok_or_else(|| {
                    NativeError::Encode(
                        "omnibuf: message field requires valid sub_schema_id".into(),
                    )
                })?;
                if id >= schema_count {
                    return Err(NativeError::Encode("omnibuf: invalid sub_schema_id".into()));
                }
                FieldKind::SubMsg(id)
            }
            "array" => {
                let ek_str = hash_get_str(row, k_elem).ok_or_else(|| {
                    NativeError::Encode("omnibuf: array field missing 'elem_kind'".into())
                })?;
                let ek = parse_elem_kind(&ek_str, sub_id, schema_count)?;
                FieldKind::Array(ek)
            }
            "map" => {
                let kk_str = hash_get_str(row, k_key).ok_or_else(|| {
                    NativeError::Encode("omnibuf: map field missing 'key_kind'".into())
                })?;
                let vk_str = hash_get_str(row, k_val).ok_or_else(|| {
                    NativeError::Encode("omnibuf: map field missing 'val_kind'".into())
                })?;
                let key = ScalarKind::from_name(&kk_str).ok_or_else(|| {
                    NativeError::Encode(format!("omnibuf: invalid map key kind '{kk_str}'"))
                })?;
                if !key.is_valid_map_key() {
                    return Err(NativeError::Encode(
                        "omnibuf: unsupported map key wire type".into(),
                    ));
                }
                let val = parse_elem_kind(&vk_str, sub_id, schema_count)?;
                FieldKind::Map { key, val }
            }
            other => {
                let scalar = ScalarKind::from_name(other).ok_or_else(|| {
                    NativeError::Encode(format!("omnibuf: unsupported wire kind '{other}'"))
                })?;
                FieldKind::Scalar(scalar)
            }
        };

        let (tag_bytes, tag_len) = precompute_tag(number, kind.wire_type());
        let (bool_true_tag_bytes, bool_true_tag_len) =
            if matches!(kind, FieldKind::Scalar(ScalarKind::Bool)) {
                precompute_tag(number, WIRE_BOOL_TRUE)
            } else {
                ([0u8; 9], 0)
            };

        let idx = fields.len();
        if (number as usize) < 64 {
            fast_lookup[number as usize] = idx as u16;
        } else {
            overflow_lookup.insert(number, idx);
        }
        if let Some(group_sym) = oneof_sym {
            oneof_groups.entry(group_sym).or_default().push(idx);
        }

        fields.push(FieldDef {
            field_num: number,
            slot_idx,
            attr_sym,
            oneof_sym,
            kind,
            omit_empty,
            tag_bytes,
            tag_len,
            bool_true_tag_bytes,
            bool_true_tag_len,
        });
    }

    let mut has_long_tag = max_slot_plus_one > u32::from(u16::MAX);
    let c_fields: Vec<ObCField> = fields
        .iter()
        .map(|f| {
            if f.tag_len > 2 || f.bool_true_tag_len > 2 {
                has_long_tag = true;
            }
            let (kind, elem_kind, elem_wt, sub_schema_id) = match f.kind {
                FieldKind::Scalar(s) => (s.to_c_kind(), 0u8, 0u8, u32::MAX),
                FieldKind::SubMsg(sid) => (13u8, 0u8, 0u8, sid as u32),
                FieldKind::Array(ElemKind::Scalar(s)) => {
                    (14u8, s.to_c_kind(), s.wire_type(), u32::MAX)
                }
                FieldKind::Array(ElemKind::SubMsg(sid)) => (14u8, 13u8, WIRE_SUB_MSG, sid as u32),
                FieldKind::Map { .. } => (15u8, 0u8, 0u8, u32::MAX),
            };
            let tag_u16 = u16::from_le_bytes([f.tag_bytes[0], f.tag_bytes[1]]);
            let bool_true_tag_u16 =
                u16::from_le_bytes([f.bool_true_tag_bytes[0], f.bool_true_tag_bytes[1]]);
            ObCField {
                slot_idx: f.slot_idx as u16,
                kind,
                elem_kind,
                elem_wt,
                omit_empty: u8::from(f.omit_empty),
                tag_len: f.tag_len,
                bool_true_tag_len: f.bool_true_tag_len,
                tag_u16,
                bool_true_tag_u16,
                wire_type: f.kind.wire_type(),
                _pad: 0,
                field_num: f.field_num,
                sub_schema_id,
            }
        })
        .collect();

    let schema_klass = SCHEMAS.with(|cell| {
        let mut list = cell.borrow_mut();
        let def = &mut list[schema_id];
        def.slot_count = max_slot_plus_one;
        def.fields = fields;
        def.fast_lookup = fast_lookup;
        def.overflow_lookup = overflow_lookup;
        def.has_oneofs = has_oneofs;
        def.oneof_groups = oneof_groups;
        def.klass
    });

    unsafe {
        ob_c_schema_register(
            schema_id,
            schema_klass,
            u8::from(has_oneofs),
            u8::from(has_long_tag),
            max_slot_plus_one,
            c_fields.as_ptr(),
            c_fields.len() as u32,
        );
    }

    Ok(())
}
