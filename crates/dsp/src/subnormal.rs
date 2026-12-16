pub fn flush_subnormal(sample: f32) -> f32 {
    if sample.is_subnormal() {
        0.0_f32.copysign(sample)
    } else {
        sample
    }
}

pub(crate) fn flush_state(sample: f64) -> f64 {
    if sample.abs() < f64::from(f32::MIN_POSITIVE) {
        0.0_f64.copysign(sample)
    } else {
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flushing_preserves_sign_and_the_smallest_normal() {
        for sign in [0_u32, 1 << 31] {
            assert_eq!(flush_subnormal(f32::from_bits(sign | 1)).to_bits(), sign);
            assert_eq!(
                flush_subnormal(f32::from_bits(sign | f32::MIN_POSITIVE.to_bits())),
                f32::from_bits(sign | f32::MIN_POSITIVE.to_bits())
            );
        }
    }
}
