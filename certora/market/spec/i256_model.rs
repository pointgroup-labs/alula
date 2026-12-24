//! `I256` arithmetic the prover can follow, over the 64-bit pieces its host model implements: the unpatched
//! model's `obj_cmp` orders distinct objects arbitrarily, so `cmp` and `sign` compare pieces. The fixed-point
//! functions are `soroban-fixed-point-math` 1.5.0's with these comparisons and the remainder test below. `tests`
//! checks them against the SDK and the crate at corner values; no rule proves that agreement.

use core::cmp::Ordering;

use soroban_env_common::{Env as _, I256Object, I256Small};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Env, I256,
    unwrap::{UnwrapInfallible, UnwrapOptimized},
};

/// `I256::from_i128`.
pub fn from_i128(e: &Env, x: i128) -> I256 {
    let ext = if x < 0 { u64::MAX } else { 0 };
    I256::from_parts(e, ext as i64, ext, (x >> 64) as u64, x as u64)
}

/// `I256::to_i128`: `Some` exactly when the top half is the sign extension of the bottom one.
pub fn to_i128(e: &Env, v: &I256) -> Option<i128> {
    let (hi_hi, hi_lo, lo_hi, lo_lo) = pieces(e, v);
    let lo = (((lo_hi as u128) << 64) | lo_lo as u128) as i128;
    let ext = if lo < 0 { u64::MAX } else { 0 };
    (hi_hi == ext as i64 && hi_lo == ext).then_some(lo)
}

/// Big-endian 64-bit pieces of `v`, small or object: arithmetic results come back small when they fit.
pub fn pieces(e: &Env, v: &I256) -> (i64, u64, u64, u64) {
    let val = v.to_val_type();
    if let Ok(small) = I256Small::try_from(val) {
        let s = i64::from(small);
        let ext = if s < 0 { u64::MAX } else { 0 };
        return (ext as i64, ext, ext, s as u64);
    }
    let obj = I256Object::try_from(val).ok().unwrap_optimized();
    (
        e.obj_to_i256_hi_hi(obj).unwrap_infallible(),
        e.obj_to_i256_hi_lo(obj).unwrap_infallible(),
        e.obj_to_i256_lo_hi(obj).unwrap_infallible(),
        e.obj_to_i256_lo_lo(obj).unwrap_infallible(),
    )
}

/// `a.cmp(b)` by value: big-endian pieces compare lexicographically, the top one signed, exactly as
/// two's complement orders the whole.
pub fn cmp(e: &Env, a: &I256, b: &I256) -> Ordering {
    pieces(e, a).cmp(&pieces(e, b))
}

/// `v.cmp(&0)`.
pub fn sign(e: &Env, v: &I256) -> Ordering {
    pieces(e, v).cmp(&(0, 0, 0, 0))
}

/// `i256::mul_div_floor`, its remainder tested for zero, not for sign: the prover's `i256_rem_euclid` truncates,
/// so its sign can differ from the host's, yet it is zero exactly when the host's is.
pub fn mul_div_floor(e: &Env, x: &I256, y: &I256, z: &I256) -> I256 {
    let r = x.mul(y);
    let (rs, zs) = (sign(e, &r), sign(e, z));
    if (rs.is_lt() && zs.is_gt()) || (rs.is_gt() && zs.is_lt()) {
        let remainder = r.rem_euclid(z);
        let one = I256::from_i32(e, if sign(e, &remainder).is_eq() { 0 } else { 1 });
        r.div(z).sub(&one)
    } else {
        r.div(z)
    }
}

/// `i256::mul_div_ceil`, its remainder tested for zero as in `mul_div_floor`.
pub fn mul_div_ceil(e: &Env, x: &I256, y: &I256, z: &I256) -> I256 {
    let r = x.mul(y);
    let (rs, zs) = (sign(e, &r), sign(e, z));
    if rs.is_eq() || (rs.is_lt() && zs.is_gt()) || (rs.is_gt() && zs.is_lt()) {
        r.div(z)
    } else {
        let remainder = r.rem_euclid(z);
        let one = I256::from_i32(e, if sign(e, &remainder).is_eq() { 0 } else { 1 });
        r.div(z).add(&one)
    }
}

/// `<I256 as SorobanFixedPoint>::fixed_div_ceil`.
pub fn fixed_div_ceil(e: &Env, x: &I256, y: &I256, denominator: &I256) -> I256 {
    mul_div_ceil(e, x, denominator, y)
}

/// `<i128 as SorobanFixedPoint>::fixed_mul_floor`.
pub fn fixed_mul_floor(e: &Env, x: i128, y: i128, denominator: i128) -> i128 {
    match x.checked_mul(y) {
        Some(_) => x.fixed_mul_floor(y, denominator).unwrap_optimized(),
        None => {
            let (x, y, z) = (from_i128(e, x), from_i128(e, y), from_i128(e, denominator));
            to_i128(e, &mul_div_floor(e, &x, &y, &z)).unwrap_optimized()
        }
    }
}

/// `<i128 as SorobanFixedPoint>::fixed_mul_ceil`.
pub fn fixed_mul_ceil(e: &Env, x: i128, y: i128, denominator: i128) -> i128 {
    match x.checked_mul(y) {
        Some(_) => x.fixed_mul_ceil(y, denominator).unwrap_optimized(),
        None => {
            let (x, y, z) = (from_i128(e, x), from_i128(e, y), from_i128(e, denominator));
            to_i128(e, &mul_div_ceil(e, &x, &y, &z)).unwrap_optimized()
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::{panic::catch_unwind, vec::Vec};

    use soroban_fixed_point_math::SorobanFixedPoint;

    use super::*;

    fn corners() -> Vec<i128> {
        let mut out = Vec::new();
        for v in [0, 1, 3, 10_000, 1 << 63, 1 << 64, i128::MAX / 3, i128::MAX] {
            out.push(v);
            out.push(-v);
        }
        out.push(i128::MIN);
        out
    }

    /// Both answer the same, or both panic; each on a fresh host, since a failed host call poisons one.
    fn agree<T: PartialEq>(model: impl Fn(&Env) -> T, original: impl Fn(&Env) -> T) -> bool {
        let m = catch_unwind(core::panic::AssertUnwindSafe(|| model(&Env::default())));
        let o = catch_unwind(core::panic::AssertUnwindSafe(|| original(&Env::default())));
        match (m, o) {
            (Ok(m), Ok(o)) => m == o,
            (Err(_), Err(_)) => true,
            _ => false,
        }
    }

    #[test]
    fn conversions_and_sign_match_the_sdk() {
        let e = Env::default();
        for x in corners() {
            let v = I256::from_i128(&e, x);
            assert_eq!(from_i128(&e, x), v);
            assert_eq!(to_i128(&e, &v), Some(x));
            assert_eq!(sign(&e, &v), x.cmp(&0));
            for y in [i128::MAX, i128::MIN, 3] {
                let w = v.mul(&I256::from_i128(&e, y));
                assert_eq!(to_i128(&e, &w), w.to_i128());
                assert_eq!(sign(&e, &w), w.cmp(&I256::from_i32(&e, 0)));
                assert_eq!(cmp(&e, &v, &w), v.cmp(&w));
                assert_eq!(cmp(&e, &w, &v), w.cmp(&v));
            }
        }
    }

    #[test]
    fn fixed_point_matches_the_crate() {
        let loud = std::panic::take_hook();
        std::panic::set_hook(std::boxed::Box::new(|_| {}));
        let wide = |e: &Env, v: i128| I256::from_i128(e, v);
        let values = corners();
        let mut differ = Vec::new();
        for &x in &values {
            for &y in &values {
                for &z in &values {
                    let checks = [
                        agree(
                            |e| fixed_mul_floor(e, x, y, z),
                            |e| SorobanFixedPoint::fixed_mul_floor(&x, e, &y, &z),
                        ),
                        agree(
                            |e| fixed_mul_ceil(e, x, y, z),
                            |e| SorobanFixedPoint::fixed_mul_ceil(&x, e, &y, &z),
                        ),
                        agree(
                            |e| {
                                to_i128(
                                    e,
                                    &fixed_div_ceil(e, &wide(e, x), &wide(e, y), &wide(e, z)),
                                )
                            },
                            |e| wide(e, x).fixed_div_ceil(e, &wide(e, y), &wide(e, z)).to_i128(),
                        ),
                        agree(
                            |e| {
                                to_i128(e, &mul_div_floor(e, &wide(e, x), &wide(e, y), &wide(e, z)))
                            },
                            |e| wide(e, x).fixed_mul_floor(e, &wide(e, y), &wide(e, z)).to_i128(),
                        ),
                    ];
                    if let Some(which) = checks.iter().position(|ok| !ok) {
                        differ.push((which, x, y, z));
                    }
                }
            }
        }
        std::panic::set_hook(loud);
        assert!(
            differ.is_empty(),
            "{} disagreements, first {:?}",
            differ.len(),
            &differ[..differ.len().min(5)]
        );
    }
}
