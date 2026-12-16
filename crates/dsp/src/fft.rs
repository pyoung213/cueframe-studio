use std::f64::consts::TAU;

pub fn transform(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let sign = if inverse { 1.0 } else { -1.0 };
    butterflies(re, im, inverse, |span, offset| {
        (sign * TAU / (2 * span) as f64 * offset as f64).sin_cos()
    });
}

pub fn twiddles(size: usize) -> Vec<(f64, f64)> {
    (0..size / 2)
        .map(|index| (-TAU * index as f64 / size as f64).sin_cos())
        .collect()
}

pub fn transform_with(re: &mut [f64], im: &mut [f64], inverse: bool, twiddles: &[(f64, f64)]) {
    let size = re.len();
    let sign = if inverse { -1.0 } else { 1.0 };
    butterflies(re, im, inverse, |span, offset| {
        let (sin, cos) = twiddles[offset * (size / (2 * span))];
        (sign * sin, cos)
    });
}

fn butterflies(
    re: &mut [f64],
    im: &mut [f64],
    inverse: bool,
    twiddle: impl Fn(usize, usize) -> (f64, f64),
) {
    let size = re.len();
    let bits = size.trailing_zeros();
    for index in 0..size {
        let reversed = index.reverse_bits() >> (usize::BITS - bits);
        if reversed > index {
            re.swap(index, reversed);
            im.swap(index, reversed);
        }
    }
    let mut span = 1;
    while span < size {
        for start in (0..size).step_by(2 * span) {
            for offset in 0..span {
                let (sin, cos) = twiddle(span, offset);
                let (a, b) = (start + offset, start + offset + span);
                let twiddled_re = re[b] * cos - im[b] * sin;
                let twiddled_im = re[b] * sin + im[b] * cos;
                re[b] = re[a] - twiddled_re;
                im[b] = im[a] - twiddled_im;
                re[a] += twiddled_re;
                im[a] += twiddled_im;
            }
        }
        span *= 2;
    }
    if inverse {
        let scale = 1.0 / size as f64;
        re.iter_mut().for_each(|x| *x *= scale);
        im.iter_mut().for_each(|x| *x *= scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_transform_and_inverts() {
        let size = 1 << 14;
        let signal: Vec<f64> = (0..size)
            .map(|n| ((n * 7919) % 1013) as f64 / 1013.0 - 0.5)
            .collect();
        let (mut re, mut im) = (signal.clone(), vec![0.0; size]);
        transform(&mut re, &mut im, false);
        for k in [1, 37, 4096, size / 2, size - 3] {
            let (mut expected_re, mut expected_im) = (0.0, 0.0);
            for (n, &x) in signal.iter().enumerate() {
                let angle = -TAU * ((k * n) % size) as f64 / size as f64;
                expected_re += x * angle.cos();
                expected_im += x * angle.sin();
            }
            assert!((re[k] - expected_re).abs() < 1e-9, "bin {k}");
            assert!((im[k] - expected_im).abs() < 1e-9, "bin {k}");
        }
        transform(&mut re, &mut im, true);
        for (restored, original) in re.iter().zip(&signal) {
            assert!((restored - original).abs() < 1e-12);
        }
    }

    #[test]
    fn a_precomputed_table_matches_the_direct_transform_both_ways() {
        let size = 1 << 12;
        let table = twiddles(size);
        let signal: Vec<f64> = (0..size)
            .map(|n| ((n * 7919) % 1013) as f64 / 1013.0 - 0.5)
            .collect();
        for inverse in [false, true] {
            let (mut re, mut im) = (
                signal.clone(),
                signal.iter().map(|x| 0.3 * x).collect::<Vec<_>>(),
            );
            let (mut table_re, mut table_im) = (re.clone(), im.clone());
            transform(&mut re, &mut im, inverse);
            transform_with(&mut table_re, &mut table_im, inverse, &table);
            for index in 0..size {
                assert!(
                    (re[index] - table_re[index]).abs() < 1e-9,
                    "{inverse} {index}"
                );
                assert!(
                    (im[index] - table_im[index]).abs() < 1e-9,
                    "{inverse} {index}"
                );
            }
        }
    }
}
