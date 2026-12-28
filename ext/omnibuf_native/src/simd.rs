//! NEON (aarch64), SSE2 (x86_64), and SWAR fast paths for ASCII checks,
//! canonical bool array validation, and 1-byte varint prefix scanning.

#[inline(always)]
pub fn is_ascii_simd(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        is_ascii_neon(bytes)
    }
    #[cfg(target_arch = "x86_64")]
    {
        is_ascii_sse2(bytes)
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        is_ascii_swar(bytes)
    }
}

#[inline(always)]
pub fn valid_bool_bytes_simd(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        valid_bool_bytes_neon(bytes)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        valid_bool_bytes_swar(bytes)
    }
}

#[inline(always)]
#[allow(dead_code)]
fn is_ascii_swar(bytes: &[u8]) -> bool {
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    let mut i = 0usize;
    let n = bytes.len();
    let ptr = bytes.as_ptr();
    while i + 8 <= n {
        let w = unsafe { ptr.add(i).cast::<u64>().read_unaligned() };
        if (w & HIGH_BITS) != 0 {
            return false;
        }
        i += 8;
    }
    while i < n {
        if unsafe { *ptr.add(i) } >= 0x80 {
            return false;
        }
        i += 1;
    }
    true
}

#[inline(always)]
#[allow(dead_code)]
fn valid_bool_bytes_swar(bytes: &[u8]) -> bool {
    const NON_BOOL_MASK: u64 = 0xFEFE_FEFE_FEFE_FEFE;
    let mut i = 0usize;
    let n = bytes.len();
    let ptr = bytes.as_ptr();
    while i + 8 <= n {
        let w = unsafe { ptr.add(i).cast::<u64>().read_unaligned() };
        if (w & NON_BOOL_MASK) != 0 {
            return false;
        }
        i += 8;
    }
    while i < n {
        if unsafe { *ptr.add(i) } > 1 {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn is_ascii_neon(bytes: &[u8]) -> bool {
    use core::arch::aarch64::{vdupq_n_u8, vld1q_u8, vmaxvq_u8, vorrq_u8};

    let n = bytes.len();
    if n < 16 {
        return is_ascii_swar(bytes);
    }
    let ptr = bytes.as_ptr();
    let mut i = 0usize;
    unsafe {
        let mut acc = vdupq_n_u8(0);
        while i + 64 <= n {
            let v0 = vld1q_u8(ptr.add(i));
            let v1 = vld1q_u8(ptr.add(i + 16));
            let v2 = vld1q_u8(ptr.add(i + 32));
            let v3 = vld1q_u8(ptr.add(i + 48));
            let chunk = vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3));
            if vmaxvq_u8(chunk) >= 0x80 {
                return false;
            }
            i += 64;
        }
        while i + 16 <= n {
            acc = vorrq_u8(acc, vld1q_u8(ptr.add(i)));
            i += 16;
        }
        if i < n {
            acc = vorrq_u8(acc, vld1q_u8(ptr.add(n - 16)));
        }
        vmaxvq_u8(acc) < 0x80
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn valid_bool_bytes_neon(bytes: &[u8]) -> bool {
    use core::arch::aarch64::{vdupq_n_u8, vld1q_u8, vmaxvq_u8, vorrq_u8};

    let n = bytes.len();
    if n < 16 {
        return valid_bool_bytes_swar(bytes);
    }
    let ptr = bytes.as_ptr();
    let mut i = 0usize;
    unsafe {
        let mut acc = vdupq_n_u8(0);
        while i + 64 <= n {
            let v0 = vld1q_u8(ptr.add(i));
            let v1 = vld1q_u8(ptr.add(i + 16));
            let v2 = vld1q_u8(ptr.add(i + 32));
            let v3 = vld1q_u8(ptr.add(i + 48));
            let chunk = vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3));
            if vmaxvq_u8(chunk) > 1 {
                return false;
            }
            i += 64;
        }
        while i + 16 <= n {
            acc = vorrq_u8(acc, vld1q_u8(ptr.add(i)));
            i += 16;
        }
        if i < n {
            acc = vorrq_u8(acc, vld1q_u8(ptr.add(n - 16)));
        }
        vmaxvq_u8(acc) <= 1
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn is_ascii_sse2(bytes: &[u8]) -> bool {
    use core::arch::x86_64::{_mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_setzero_si128};

    let n = bytes.len();
    if n < 16 {
        return is_ascii_swar(bytes);
    }
    let ptr = bytes.as_ptr();
    let mut i = 0usize;
    unsafe {
        let mut acc = _mm_setzero_si128();
        while i + 64 <= n {
            let v0 = _mm_loadu_si128(ptr.add(i).cast());
            let v1 = _mm_loadu_si128(ptr.add(i + 16).cast());
            let v2 = _mm_loadu_si128(ptr.add(i + 32).cast());
            let v3 = _mm_loadu_si128(ptr.add(i + 48).cast());
            let chunk = _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3));
            if _mm_movemask_epi8(chunk) != 0 {
                return false;
            }
            i += 64;
        }
        while i + 16 <= n {
            acc = _mm_or_si128(acc, _mm_loadu_si128(ptr.add(i).cast()));
            i += 16;
        }
        if i < n {
            acc = _mm_or_si128(acc, _mm_loadu_si128(ptr.add(n - 16).cast()));
        }
        _mm_movemask_epi8(acc) == 0
    }
}
