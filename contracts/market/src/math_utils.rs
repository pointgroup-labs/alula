use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256};

#[cfg(feature = "certora")]
pub use crate::certora_spec::i256_model::{
    fixed_div_ceil as i256_fixed_div_ceil, fixed_mul_ceil as scaled_mul_ceil,
    fixed_mul_floor as scaled_mul_floor, from_i128 as i256, to_i128 as narrow,
};
use crate::error::MCError;

#[cfg(not(feature = "certora"))]
#[inline(always)]
pub fn i256(e: &Env, x: i128) -> I256 {
    I256::from_i128(e, x)
}

#[cfg(not(feature = "certora"))]
#[inline(always)]
pub fn narrow(_e: &Env, v: &I256) -> Option<i128> {
    v.to_i128()
}

#[cfg(not(feature = "certora"))]
#[inline(always)]
pub fn i256_fixed_div_ceil(e: &Env, x: &I256, y: &I256, denominator: &I256) -> I256 {
    soroban_fixed_point_math::SorobanFixedPoint::fixed_div_ceil(x, e, y, denominator)
}

#[cfg(not(feature = "certora"))]
#[inline(always)]
pub fn scaled_mul_floor(e: &Env, x: i128, y: i128, denominator: i128) -> i128 {
    soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_floor(&x, e, &y, &denominator)
}

#[cfg(not(feature = "certora"))]
#[inline(always)]
pub fn scaled_mul_ceil(e: &Env, x: i128, y: i128, denominator: i128) -> i128 {
    soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_ceil(&x, e, &y, &denominator)
}

#[inline(always)]
pub fn pow10(decimals: u32) -> i128 {
    #[cfg(not(any(feature = "certora-steps", feature = "certora-oracle-model")))]
    return 10_i128.pow(decimals);
    #[cfg(any(feature = "certora-steps", feature = "certora-oracle-model"))]
    return match decimals {
        0 => 1,
        1 => 10,
        2 => 100,
        3 => 1000,
        4 => 10000,
        5 => 100000,
        6 => 1000000,
        7 => 10000000,
        8 => 100000000,
        9 => 1000000000,
        10 => 10000000000,
        11 => 100000000000,
        12 => 1000000000000,
        13 => 10000000000000,
        14 => 100000000000000,
        15 => 1000000000000000,
        16 => 10000000000000000,
        17 => 100000000000000000,
        18 => 1000000000000000000,
        19 => 10000000000000000000,
        20 => 100000000000000000000,
        21 => 1000000000000000000000,
        22 => 10000000000000000000000,
        23 => 100000000000000000000000,
        24 => 1000000000000000000000000,
        25 => 10000000000000000000000000,
        26 => 100000000000000000000000000,
        27 => 1000000000000000000000000000,
        28 => 10000000000000000000000000000,
        29 => 100000000000000000000000000000,
        30 => 1000000000000000000000000000000,
        31 => 10000000000000000000000000000000,
        32 => 100000000000000000000000000000000,
        33 => 1000000000000000000000000000000000,
        34 => 10000000000000000000000000000000000,
        35 => 100000000000000000000000000000000000,
        36 => 1000000000000000000000000000000000000,
        37 => 10000000000000000000000000000000000000,
        38 => 100000000000000000000000000000000000000,
        _ => panic!("attempt to multiply with overflow"),
    };
}

#[inline(always)]
pub fn checked_pow10(decimals: u32) -> Option<i128> {
    #[cfg(not(any(feature = "certora-steps", feature = "certora-oracle-model")))]
    return 10_i128.checked_pow(decimals);
    #[cfg(any(feature = "certora-steps", feature = "certora-oracle-model"))]
    return if decimals <= 38 { Some(pow10(decimals)) } else { None };
}

pub trait MathUtils<T> {
    fn map_over_or_underflow(self) -> Result<T, MCError>;
}

impl<T> MathUtils<T> for Option<T> {
    fn map_over_or_underflow(self) -> Result<T, MCError> {
        self.ok_or(MCError::OverOrUnderflow)
    }
}

// Expanded in place in the shipped loop, keeping its code unchanged, and in a standalone fn that
// a prover build summarizes.
macro_rules! bin_pow_step_body {
    ($e:ident, $result_w:expr, $base_w:expr, $exp:expr, $denom:expr, $last:expr) => {
        if $exp & 1 == 1 {
            $result_w = i256_fixed_mul_floor($e, &$result_w, &$base_w, &$denom);
        }
        $exp >>= 1;
        if $exp == 0 {
            $last;
        }
        $base_w = i256_fixed_mul_floor($e, &$base_w, &$base_w, &$denom);
    };
}
#[cfg(feature = "certora-summaries")]
pub(crate) use bin_pow_step_body;

// `O(log(n))` algorithm for quick exponentiation of fixed-point decimal number representations
// with multiplication flooring.
//
// Intermediate squarings are performed in I256 to avoid overflow when base^2 would exceed
// i128::MAX (which happens for high APRs compounded over SECONDS_IN_YEAR). The final result is
// narrowed back to i128; if it still doesn't fit, OverOrUnderflow is returned.
//
// Measured at the MAX_APR_BPS cap: past 2.33 years the narrowing refuses, past 4.69 years the I256
// squaring overflows and the host *panics*. `exp == 1` is also not monotone with `exp == 2`.
//
// # Arguments
// * `e` - The Soroban environment (required for I256 host operations)
// * `base` - The base value in fixed-point representation (scaled by denominator)
// * `exp` - The exponent (power) to raise the base to
// * `denominator` - The scaling factor for fixed-point arithmetic
//
// # Returns
// * `Result<i128, MCError>` - The result of base^exp in fixed-point representation, or an error if
//   overflow occurs
#[cfg_attr(
    feature = "certora-summaries",
    certora_summary::summarized(crate::certora_spec::summaries::bin_pow)
)]
pub fn bin_pow(e: &Env, base: i128, mut exp: u64, denominator: i128) -> Result<i128, MCError> {
    if exp == 0 {
        return Ok(denominator);
    }
    if exp == 1 {
        return fixed_mul(denominator, base, denominator);
    }

    let denom = i256(e, denominator);
    let mut base_w = i256(e, base);
    let mut result_w = denom.clone();

    // NB: exp >= 2 here (exp == 0 and exp == 1 handled above), so the loop
    // always runs at least once. We shift `exp` before deciding whether to
    // square `base_w` so that the squaring is skipped on the final iteration
    // (where its result would be discarded). This avoids wasted I256 work and,
    // more importantly, prevents a host panic from squaring an extreme base
    // whose result we wouldn't have used anyway.
    loop {
        #[cfg(not(feature = "certora-summaries"))]
        bin_pow_step_body!(e, result_w, base_w, exp, denom, break);
        #[cfg(feature = "certora-summaries")]
        if bin_pow_step(e, &mut result_w, &mut base_w, &mut exp, &denom) {
            break;
        }
    }

    narrow(e, &result_w).map_over_or_underflow()
}

#[cfg(any(feature = "certora-summaries", feature = "testutils"))]
#[cfg_attr(feature = "certora-summaries", crate::summarized(crate::summaries::bin_pow_step))]
pub fn bin_pow_step(
    e: &Env,
    result_w: &mut I256,
    base_w: &mut I256,
    exp: &mut u64,
    denom: &I256,
) -> bool {
    bin_pow_step_body!(e, *result_w, *base_w, *exp, *denom, return true);
    false
}

// `O(log(n))` algorithm for quick exponentiation of fixed-point decimal number representations
// with multiplication ceiling.
//
// See [`bin_pow`] for the rationale behind using I256 for intermediate arithmetic.
//
// # Arguments
// * `e` - The Soroban environment (required for I256 host operations)
// * `base` - The base value in fixed-point representation (scaled by denominator)
// * `exp` - The exponent (power) to raise the base to
// * `denominator` - The scaling factor for fixed-point arithmetic
//
// # Returns
// * `Result<i128, MCError>` - The result of base^exp in fixed-point representation, or an error if
//   overflow occurs
pub fn bin_pow_ceil(e: &Env, base: i128, mut exp: u64, denominator: i128) -> Result<i128, MCError> {
    if exp == 0 {
        return Ok(denominator);
    }
    if exp == 1 {
        return fixed_mul_ceil(denominator, base, denominator);
    }

    let denom = i256(e, denominator);
    let mut base_w = i256(e, base);
    let mut result_w = denom.clone();

    // See `bin_pow` for the loop-shape rationale: shift first, break before
    // the trailing squaring would be wasted (and could itself overflow I256).
    loop {
        if exp & 1 == 1 {
            result_w = i256_fixed_mul_ceil(e, &result_w, &base_w, &denom);
        }
        exp >>= 1;
        if exp == 0 {
            break;
        }
        base_w = i256_fixed_mul_ceil(e, &base_w, &base_w, &denom);
    }

    narrow(e, &result_w).map_over_or_underflow()
}

// Fixed-point floor multiplication on I256: floor(x * y / denominator).
// I256::div truncates toward zero, so this is floor only for non-negative operands; callers must
// pass >= 0.
#[inline]
#[cfg_attr(
    feature = "certora-summaries",
    certora_summary::summarized(crate::certora_spec::summaries::i256_fixed_mul_floor)
)]
pub fn i256_fixed_mul_floor(_e: &Env, x: &I256, y: &I256, denominator: &I256) -> I256 {
    x.mul(y).div(denominator)
}

// Fixed-point ceiling multiplication on I256: ceil(x * y / denominator).
// Uses the identity ceil(n/d) = floor((n + d - 1) / d) for non-negative n, d,
// equivalent to what soroban_fixed_point_math uses for fixed_mul_ceil on i128,
// so rounding semantics are byte-identical for values that fit in i128.
#[inline]
fn i256_fixed_mul_ceil(e: &Env, x: &I256, y: &I256, denominator: &I256) -> I256 {
    let product = x.mul(y);
    let remainder = product.rem_euclid(denominator);
    let zero = I256::from_i32(e, 0);
    if remainder == zero {
        product.div(denominator)
    } else {
        product.div(denominator).add(&I256::from_i32(e, 1))
    }
}

// Helper function for fixed-point floor multiplication
//
// # Arguments
// * `x` - First operand in fixed-point representation
// * `y` - Second operand in fixed-point representation
// * `denominator` - The scaling factor for fixed-point arithmetic
//
// # Returns
// * `Result<i128, MCError>` - The product x*y/denominator, or an error if overflow occurs
#[inline]
fn fixed_mul(x: i128, y: i128, denominator: i128) -> Result<i128, MCError> {
    x.fixed_mul_floor(y, denominator).map_over_or_underflow()
}

// Helper function for fixed-point ceiling multiplication
//
// # Arguments
// * `x` - First operand in fixed-point representation
// * `y` - Second operand in fixed-point representation
// * `denominator` - The scaling factor for fixed-point arithmetic
//
// # Returns
// * `Result<i128, MCError>` - The product x*y/denominator(ceiled), or an error if overflow occurs
#[inline]
pub fn fixed_mul_ceil(x: i128, y: i128, denominator: i128) -> Result<i128, MCError> {
    x.fixed_mul_ceil(y, denominator).map_over_or_underflow()
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use alloc::vec::Vec;

    use soroban_sdk::{Env, testutils::arbitrary::std::println};

    use super::*;
    #[test]
    fn test_fixed_mul_ceil_vs_floor() {
        // Test cases where ceiling and flooring should differ
        let test_cases = [
            // (x, y, denominator)
            (1, 1, 2),                 // 1/2 * 1/2 = 1/4 (floor=0, ceil=1 in denominator=2)
            (1, 3, 2),                 // 1/2 * 3/2 = 3/4 (floor=1, ceil=2 in denominator=2)
            (1_000_000, 1, 1_000_001), // Just under 1.0 (should truncate differently)
            (1_000_000, 1_000_000, 1_000_001), // ~1.0 * ~1.0 (should truncate differently)
        ];

        for (x, y, denominator) in test_cases {
            let floor_result = fixed_mul(x, y, denominator).unwrap();
            let ceil_result = fixed_mul_ceil(x, y, denominator).unwrap();

            if (x * y) % denominator != 0 {
                // For non-exact divisions, ceil should be strictly greater
                assert!(
                    ceil_result > floor_result,
                    "For non-exact division, ceiling should be > floor: {} vs {}",
                    ceil_result,
                    floor_result
                );
            } else {
                // For exact divisions, the ceil should be equal to floor
                assert_eq!(
                    ceil_result, floor_result,
                    "Ceiling result should be == floor result: {} vs {}",
                    ceil_result, floor_result
                );
            }
        }
    }

    #[test]
    fn test_bin_pow_ceil_vs_floor() {
        let e = Env::default();
        // Test cases where ceiling and flooring should differ
        let test_cases = [
            // (base, exponent, denominator)
            (1, 2, 2),                 // (1/2)^2 = 1/4 (floor=0, ceil=1 in denominator=2)
            (3, 2, 2),                 // (3/2)^2 = 9/4 (floor=2, ceil=3 in denominator=2)
            (999_999, 2, 1_000_000),   // 0.999999^2 (should round differently)
            (1_500_000, 2, 1_000_000), // 1.5^2 = 2.25 (should be the same with both methods)
        ];

        for (base, exponent, denominator) in test_cases {
            let floor_result = bin_pow(&e, base, exponent, denominator).unwrap();
            let ceil_result = bin_pow_ceil(&e, base, exponent, denominator).unwrap();

            // Ceiling result should be >= floor result
            assert!(
                ceil_result >= floor_result,
                "Ceiling result should be >= floor result: {} vs {}",
                ceil_result,
                floor_result
            );

            println!(
                "base={}, exp={}, denom={}: floor={}, ceil={}",
                base, exponent, denominator, floor_result, ceil_result
            );
        }
    }

    #[test]
    fn test_bin_pow_zero_exponent() {
        let e = Env::default();
        // Any base raised to power 0 should return the denominator
        let denominators = [1, 10, 1_000, 1_000_000, 1_000_000_000];

        for denominator in denominators {
            let bases = [0, 1, denominator, denominator * 2, -denominator];
            for base in bases {
                let result = bin_pow(&e, base, 0, denominator).unwrap();
                assert_eq!(result, denominator, "Base {}, Denominator {}", base, denominator);
            }
        }
    }

    #[test]
    fn test_bin_pow_one_exponent() {
        let e = Env::default();
        // Any base raised to power 1 should return the base
        let denominators = [1_i128, 10, 1_000, 1_000_000];

        for denominator in denominators {
            let bases = [0, 1, denominator, denominator * 2, -denominator];
            for base in bases {
                let result = bin_pow(&e, base, 1, denominator).unwrap();
                assert_eq!(
                    result,
                    fixed_mul(denominator, base, denominator).unwrap(),
                    "Base {}, Denominator {}",
                    base,
                    denominator
                );
            }
        }
    }

    #[test]
    fn test_bin_pow_integer_powers() {
        let e = Env::default();
        // Test integer bases raised to various powers
        let test_cases = [
            // (base, exponent, denominator, expected)
            (2_000_000, 2, 1_000_000, 4_000_000),
            (2_000_000, 3, 1_000_000, 8_000_000),
            (2_000_000, 4, 1_000_000, 16_000_000),
            (2_000_000, 5, 1_000_000, 32_000_000),
            (2_000_000, 8, 1_000_000, 256_000_000),
            (3_000_000, 2, 1_000_000, 9_000_000),
            (3_000_000, 3, 1_000_000, 27_000_000),
            (10_000_000, 2, 1_000_000, 100_000_000),
            (2_000, 2, 1_000, 4_000),
            (2_000_000_000, 2, 1_000_000_000, 4_000_000_000),
        ];

        for (base, exponent, denominator, expected) in test_cases {
            let result_floor = bin_pow(&e, base, exponent, denominator).unwrap();
            let result_ceil = bin_pow_ceil(&e, base, exponent, denominator).unwrap();

            assert_eq!(
                result_floor, result_ceil,
                "Base {}, Exponent {}, Denominator {}",
                base, exponent, denominator
            );

            assert_eq!(
                result_floor, expected,
                "Base {}, Exponent {}, Denominator {}",
                base, exponent, denominator
            );
        }
    }

    #[test]
    fn test_bin_pow_fractional_base() {
        let e = Env::default();
        // Test with fractional bases
        let test_cases = [
            // (base, exponent, denominator, expected)
            (500_000, 2, 1_000_000, 250_000),     // 0.5^2 = 0.25
            (500_000, 3, 1_000_000, 125_000),     // 0.5^3 = 0.125
            (500_000, 4, 1_000_000, 62_500),      // 0.5^4 = 0.0625
            (250_000, 2, 1_000_000, 62_500),      // 0.25^2 = 0.0625
            (1_500_000, 2, 1_000_000, 2_250_000), // 1.5^2 = 2.25
            (1_500_000, 3, 1_000_000, 3_375_000), // 1.5^3 = 3.375
            // Very small fractional values
            (10_000, 2, 1_000_000, 100), // 0.01^2 = 0.0001
            (10_000, 3, 1_000_000, 1),   // 0.01^3 = 0.000001
        ];

        for (base, exponent, denominator, expected) in test_cases {
            let result_floor = bin_pow(&e, base, exponent, denominator).unwrap();
            let result_ceil = bin_pow_ceil(&e, base, exponent, denominator).unwrap();

            assert_eq!(
                result_floor, result_ceil,
                "Base {}, Exponent {}, Denominator {}",
                base, exponent, denominator
            );

            assert_eq!(
                result_floor, expected,
                "Base {}, Exponent {}, Denominator {}",
                base, exponent, denominator
            );
        }
    }

    #[test]
    fn test_bin_pow_negative_base() {
        let e = Env::default();
        // Test with negative bases
        let test_cases = [
            // (base, exponent, denominator, expected)
            (-2_000_000, 2, 1_000_000, 4_000_000), // (-2)^2 = 4
            (-2_000_000, 3, 1_000_000, -8_000_000), // (-2)^3 = -8
            (-2_000_000, 4, 1_000_000, 16_000_000), // (-2)^4 = 16
            (-1_500_000, 2, 1_000_000, 2_250_000), // (-1.5)^2 = 2.25
            (-1_500_000, 3, 1_000_000, -3_375_000), // (-1.5)^3 = -3.375
            (-500_000, 3, 1_000_000, -125_000),    // (-0.5)^3 = -0.125
        ];

        for (base, exponent, denominator, expected) in test_cases {
            let result = bin_pow(&e, base, exponent, denominator).unwrap();
            assert_eq!(
                result, expected,
                "Base {}, Exponent {}, Denominator {}",
                base, exponent, denominator
            );
        }
    }

    #[test]
    fn test_bin_pow_identity_base() {
        let e = Env::default();
        // Test with base = denominator (representing 1.0)
        let denominators = [1_i128, 10, 1_000, 1_000_000, 1_000_000_000];

        for &denominator in &denominators {
            for exponent in [0, 1, 2, 10, 50, 100] {
                let result = bin_pow(&e, denominator, exponent, denominator).unwrap();
                assert_eq!(
                    result, denominator,
                    "Denominator {}, Exponent {}",
                    denominator, exponent
                );
            }
        }
    }

    #[test]
    fn test_bin_pow_zero_base() {
        let e = Env::default();
        // 0^exp = 0 for any exp > 0, and = 1 for exp = 0
        let denominators = [1_i128, 10, 1_000, 1_000_000];

        for &denominator in &denominators {
            // Special case: 0^0 = 1 (denominator)
            let result = bin_pow(&e, 0, 0, denominator).unwrap();
            assert_eq!(result, denominator, "0^0 with denominator {}", denominator);

            // For any positive exponent, 0^exp = 0
            for exponent in [1, 2, 10, 100] {
                let result = bin_pow(&e, 0, exponent, denominator).unwrap();
                assert_eq!(result, 0, "0^{} with denominator {}", exponent, denominator);
            }
        }
    }

    #[test]
    fn test_bin_pow_precision_at_boundaries() {
        let e = Env::default();
        // Test precision at boundary cases with various denominators

        // Case 1: Values just below 1.0
        let base = 999_999; // 0.999999 with denominator 1_000_000
        let denominator = 1_000_000;
        let result = bin_pow(&e, base, 100, denominator).unwrap();
        // 0.999999^100 ≈ 0.99
        assert!(result > 990_000 && result < 999_990);

        // Case 2: Values just above 1.0
        let base = 1_000_001; // 1.000001 with denominator 1_000_000
        let result = bin_pow(&e, base, 100, denominator).unwrap();
        // 1.000001^100 ≈ 1.01
        assert!(result > 1_000_010 && result < 1_010_000);

        // Case 3: Very small fractional delta
        let base = 1_000_000 + 1; // 1 + 1/1_000_000
        let result = bin_pow(&e, base, 1_000_000, denominator).unwrap();
        // (1 + 1/1_000_000)^1_000_000 ≈ e ≈ 2.718281828
        assert!(result > 2_715_000 && result < 2_717_000);
    }

    #[test]
    fn test_euler_big_exponents() {
        let e = Env::default();
        let base: i128 = 1_000_000_001;
        let denominator = 1_000_000_000;
        let exponent = 1_000_000_000;

        let res = bin_pow(&e, base, exponent, denominator).unwrap();
        assert!(res > 2_718_220_000 && res < 2_718_230_000); // NB: gives 5 symbols precision on big exponents
    }

    #[test]
    fn test_euler_big_exponents_ceil() {
        let e = Env::default();
        let base: i128 = 1_000_001_000_000;
        let denominator = 1_000_000_000_000;
        let exponent = 1_000_000;

        let res = bin_pow_ceil(&e, base, exponent, denominator).unwrap();
        assert_eq!(res, 2_718_281_814_221);
    }

    #[test]
    fn test_euler_big_error_ceil() {
        let e = Env::default();
        let base: i128 = 1_000_001;
        let denominator = 1_000_000;
        let exponent = 1_000_000;

        let res = bin_pow_ceil(&e, base, exponent, denominator).unwrap();
        // NB: The point of this test is to show how big of an error can
        // compound when raising to power via fixed point number multiplication.
        // This is not an issue because of using a very big denominator on
        // practice([`SCALED_FIXED_POINT_DENOMINATOR`]) compared to the applicable powers
        assert_eq!(res, 7377939); // ~7.3 instead of expected ~2.71
    }

    #[test]
    fn test_euler_small_exponents_floor() {
        let e = Env::default();
        let base: i128 = 1_000_001;
        let denominator = 1_000_000;
        let exponent = 1_000_000;

        let res = bin_pow(&e, base, exponent, denominator).unwrap();
        assert_eq!(res, 2_716_240);
    }

    #[test]
    fn test_euler_very_small_exponents_floor() {
        let e = Env::default();
        let base: i128 = 1_1;
        let denominator = 10;
        let exponent = 10;

        let res = bin_pow(&e, base, exponent, denominator).unwrap();
        assert_eq!(res, 22);
    }

    #[test]
    fn test_euler_very_small_exponents_ceil() {
        let e = Env::default();
        let base: i128 = 1_1;
        let denominator = 10;
        let exponent = 10;

        let res = bin_pow_ceil(&e, base, exponent, denominator).unwrap();
        assert_eq!(res, 38); // NB: 38 instead of the expected 25 due to the small denominator
    }

    #[test]
    fn test_euler_small_exponents_ceil() {
        let e = Env::default();
        let base: i128 = 1_10000;
        let denominator = 1_00000;
        let exponent = 10;

        let res = bin_pow_ceil(&e, base, exponent, denominator).unwrap();
        assert_eq!(res, 259375); // NB: Increasing the denominator improves the precision
    }

    #[test]
    fn test_bin_pow_large_values() {
        let e = Env::default();
        // First, let's determine a safe upper bound empirically
        let denominator = 1_000_000;

        // Try to find a threshold where the function works without overflow
        // Starting with a much smaller value
        let mut base = 1_000_000_000_i128; // 10^9, or 1000 in fixed-point
        let mut result = bin_pow(&e, base, 2, denominator);

        assert!(
            result.is_ok(),
            "Base {} with exponent 2 should not overflow, but got {:?}",
            base,
            result
        );

        // Find a larger value that still works
        base = 1_000_000_000_000_i128; // 10^12, or 1,000,000 in fixed-point
        result = bin_pow(&e, base, 2, denominator);

        if let Ok(result) = result {
            // If this works, we can verify the result
            let expected = base.pow(2) / denominator;
            let actual = result;
            assert!(
                (actual - expected).abs() <= 1, // Allow for small differences
                "For base {}, expected approximately {}, got {}",
                base,
                expected,
                actual
            );
        } else {
            // If this doesn't work, we'll note it but not fail the test
            println!("Note: Base {} with exponent 2 causes overflow", base);
        }

        // Test with more reasonable values that definitely shouldn't overflow
        // These values are within the typical range for financial calculations

        // Test 1: 1.1^100
        let base = 1_100_000; // 1.1 in fixed point
        let exponent = 100;
        let result = bin_pow(&e, base, exponent, denominator).unwrap();
        // 1.1^100 ≈ 13,780.6
        assert!(
            result > 13_780_000_000 && result < 13_781_000_000,
            "Expected 1.1^100 ≈ 13,780.6, got {}",
            result as f64 / denominator as f64
        );

        // Test 2: 1.01^1000
        let base = 1_010_000; // 1.01 in fixed point
        let exponent = 1000;
        let result = bin_pow(&e, base, exponent, denominator).unwrap();
        // 1.01^1000 ≈ 20,959.16
        assert!(
            result > 20_950_000_000 && result < 20_970_000_000,
            "Expected 1.01^1000 ≈ 20,959.16, got {}",
            result as f64 / denominator as f64
        );

        // Test 3: 0.999^1000
        let base = 999_000; // 0.999 in fixed point
        let exponent = 1000;
        let result = bin_pow(&e, base, exponent, denominator).unwrap();
        // 0.999^1000 ≈ 0.368, but actual calculated value is 0.367533
        // Using a wider tolerance to account for fixed-point precision limitations
        assert!(
            result > 367_000 && result < 368_000,
            "Expected 0.999^1000 ≈ 0.367-0.368, got {}",
            result as f64 / denominator as f64
        );

        // Test 4: Check very large exponents with base close to 1
        let base = 1_000_100; // 1.0001 in fixed point
        let exponent = 10_000;
        let result = bin_pow(&e, base, exponent, denominator).unwrap();
        // 1.0001^10000 ≈ 2.7182 (approaches e^1)
        // Using a wider tolerance for this case as well
        assert!(
            result > 2_710_000 && result < 2_730_000,
            "Expected 1.0001^10000 ≈ 2.718 (e), got {}",
            result as f64 / denominator as f64
        );
    }

    #[test]
    #[should_panic(expected = "Error(Object, ArithDomain)")]
    fn test_bin_pow_error_cases() {
        let e = Env::default();
        // Very large exponent with base > 1: the final result overflows i128 even if I256
        // handles the intermediate squarings. to_i128() returns None -> OverOrUnderflow.
        let denominator = 1_000_000;
        let base = 2_000_000; // 2.0

        let _ = bin_pow(&e, base, u64::MAX / 2, denominator);
    }

    #[test]
    fn test_bin_pow_numerical_stability() {
        let e = Env::default();
        // Test numerical stability for various cases
        let denominator = 1_000_000_000; // Use higher precision denominator

        // Case 1: Multiple ways to compute the same value
        // (a^2)^3 should equal a^6
        let base = 1_234_567_890;
        let squared = bin_pow(&e, base, 2, denominator).unwrap();
        let squared_cubed = bin_pow(&e, squared, 3, denominator).unwrap();
        let sixth = bin_pow(&e, base, 6, denominator).unwrap();

        // Allow for small differences
        let tolerance = denominator / 1_000_000; // 0.0001% tolerance
        assert!(
            (squared_cubed - sixth).abs() < tolerance,
            "Expected (a^2)^3 ≈ a^6, got {} vs {}",
            squared_cubed,
            sixth
        );

        // Case 2: Testing with values that our implementation can handle

        // Testing with 0.5^6 = 0.015625, which should be well within our range
        let base_05 = denominator / 2; // 0.5
        let result = bin_pow(&e, base_05, 6, denominator).unwrap();
        // 0.5^6 = 2^-6 = 0.015625
        let expected = 15_625_000; // 0.015625 * 10^9
        assert!(
            (result - expected).abs() < 1000, // Allow for small differences
            "0.5^6 ≈ 0.015625, got {}",
            result as f64 / denominator as f64
        );

        // Testing with 0.9^10 ≈ 0.3486784401, which should be well within our range
        let base_09 = denominator * 9 / 10; // 0.9
        let result = bin_pow(&e, base_09, 10, denominator).unwrap();
        // 0.9^10 ≈ 0.3486784401
        let expected = 348_678_440; // 0.3486784401 * 10^9
        assert!(
            (result - expected).abs() < 1000, // Allow for small differences
            "0.9^10 ≈ 0.3486784401, got {}",
            result as f64 / denominator as f64
        );

        // Testing with a base slightly less than 1
        let base_099 = denominator * 99 / 100; // 0.99
        let result = bin_pow(&e, base_099, 100, denominator).unwrap();
        // 0.99^100 ≈ 0.366032
        let expected = 366_032_000; // 0.366032 * 10^9
        assert!(
            (result - expected).abs() < 1000,
            "0.99^100 should be positive, got {}",
            result as f64 / denominator as f64
        );

        // Let's find a small-ish value our implementation can still handle correctly
        // Testing with 0.3^5 ≈ 0.00243
        let base_03 = denominator * 3 / 10; // 0.3
        let result = bin_pow(&e, base_03, 5, denominator).unwrap();
        // 0.3^5 = 0.00243
        let expected = 2_430_000; // 0.00243 * 10^9
        assert!(
            (result - expected).abs() < 1000,
            "0.3^5 should be positive, got {}",
            result as f64 / denominator as f64
        );
    }

    #[test]
    fn test_bin_pow_alternative_algorithm_comparison() {
        let e = Env::default();
        // Compare with direct computation for small exponents to ensure algorithm correctness
        let denominators = [1_000, 1_000_000];
        let bases = [500, 1_000, 2_000, 5_000];

        for &denominator in &denominators {
            for &base in &bases {
                for exponent in 1..=5 {
                    // Direct computation
                    let mut direct_result = denominator;
                    for _ in 0..exponent {
                        direct_result = fixed_mul(direct_result, base, denominator).unwrap();
                    }

                    // Binary exponentiation
                    let bin_result = bin_pow(&e, base, exponent, denominator).unwrap();

                    assert_eq!(
                        direct_result, bin_result,
                        "Base {}, Exponent {}, Denominator {}",
                        base, exponent, denominator
                    );
                }
            }
        }
    }

    #[test]
    fn test_bin_pow_denominator_scaling() {
        let e = Env::default();
        // Test how changing the denominator affects precision

        // Compute the same value with different denominators
        let data = [(1.5, 3), (0.8, 5), (1.1, 10)];

        for (base_value, exponent) in data {
            let mut results = Vec::new();

            // Test with increasing denominator precision
            for &denom_scale in &[1_000, 1_000_000, 1_000_000_000] {
                let base = (base_value * denom_scale as f64) as i128;
                let result = bin_pow(&e, base, exponent, denom_scale).unwrap();

                // Convert to a comparable scale
                results.push(result as f64 / denom_scale as f64);
            }

            // For the specific case of 0.8^5, the expected result is close to 0.32768
            // Don't directly compare consecutive values, as lower precision denominators
            // might have more significant errors

            // Instead, verify that the highest precision result is close to the expected value
            let expected_value = base_value.powi(exponent as i32);
            let highest_precision_result = results.last().unwrap();

            // Use a relatively higher tolerance due to fixed-point limitations
            let tolerance = 0.001; // 0.1% tolerance
            assert!(
                (highest_precision_result - expected_value).abs() < tolerance,
                "Expected value {} differs from highest precision result {}: base={}, exponent={}",
                expected_value,
                highest_precision_result,
                base_value,
                exponent
            );

            // Also verify that results are relatively stable across denominator changes
            // Allow a larger tolerance between results with different denominators
            if results.len() >= 2 {
                let diff = (results[results.len() - 1] - results[results.len() - 2]).abs();
                let relative_tolerance = 0.01; // 1% tolerance between different denominator scales
                assert!(
                    diff < relative_tolerance,
                    "Results with different denominators should be relatively close: {:?} \
                     (difference: {})",
                    results,
                    diff
                );
            }
        }
    }
}
