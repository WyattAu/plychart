use std::cell::Cell;

thread_local! {
    /// The generator is the estate canonical (algo-rng 0.2.0, A2 absorb):
    /// this module keeps the process-global surface the crate's call
    /// sites expect, not the algorithm.
    static STATE: Cell<Option<algo_rng::Xorshift128Plus>> = const { Cell::new(None) };
}

/// Seed the PRNG. An all-zero `(s0, s1)` is the one state xorshift128+
/// cannot use (it stays zero forever), so it maps to the documented
/// fallback seed rather than a degenerate stream.
pub fn seed(s0: u64, s1: u64) {
    let generator = algo_rng::Xorshift128Plus::new([s0, s1])
        .unwrap_or_else(|| algo_rng::Xorshift128Plus::new([s0, 1]).expect("non-zero"));
    STATE.with(|c| c.set(Some(generator)));
}

/// Take the thread's generator, re-seeding from the documented defaults
/// if the caller never called [`seed`].
fn take_generator() -> algo_rng::Xorshift128Plus {
    STATE.with(|c| {
        c.take().unwrap_or_else(|| {
            algo_rng::Xorshift128Plus::new([0x9E37_79B9_7F4A_7C15, 0xBF58_476D_1CE4_E5B9])
                .expect("non-zero state")
        })
    })
}

/// xorshift128+ PRNG (Vigna 2014, canonical form via algo-rng). Returns a u64.
pub fn next_u64() -> u64 {
    let mut current = take_generator();
    let v = current.next_u64();
    STATE.with(|c| c.set(Some(current)));
    v
}

/// Uniform random in [0, 1).
pub fn uniform() -> f64 {
    (next_u64() >> 11) as f64 * (1.0 / 9007199254740992.0)
}

/// Standard normal via Box-Muller transform.
pub fn standard_normal_pair() -> (f64, f64) {
    let u1 = uniform().max(1e-300);
    let u2 = uniform();
    let r = (-2.0 * u1.ln()).sqrt();
    let theta = 2.0 * std::f64::consts::PI * u2;
    (r * theta.cos(), r * theta.sin())
}

/// Single standard normal draw.
pub fn standard_normal() -> f64 {
    standard_normal_pair().0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uniform_range() {
        for _ in 0..10000 {
            let u = uniform();
            assert!((0.0..1.0).contains(&u), "uniform out of range: {}", u);
        }
    }

    #[test]
    fn test_normal_mean_variance() {
        let n = 200_000;
        let mut sum = 0.0;
        let mut sum_sq = 0.0;
        for _ in 0..n {
            let z = standard_normal();
            sum += z;
            sum_sq += z * z;
        }
        let mean = sum / n as f64;
        let var = sum_sq / n as f64 - mean * mean;
        assert!((mean.abs()) < 0.01, "mean too far from 0: {}", mean);
        assert!((var - 1.0).abs() < 0.02, "variance too far from 1: {}", var);
    }

    #[test]
    fn test_deterministic_seed() {
        seed(42, 12345);
        let a1 = next_u64();
        let a2 = next_u64();
        seed(42, 12345);
        let b1 = next_u64();
        let b2 = next_u64();
        assert_eq!(a1, b1);
        assert_eq!(a2, b2);
    }
}
