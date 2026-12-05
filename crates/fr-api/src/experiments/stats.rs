//! The statistics behind experiment results, ported from `packages/core/src/experiments/stats.ts`.
//!
//! Everything is 95% two-sided unless a `z` is given.
//! - Rates: Wilson score interval; chance to beat the control from Beta(k+1, n−k+1) posteriors
//!   (uniform prior), exact by Evan Miller's closed form, with a normal approximation when the sum
//!   would be long.
//! - Per-customer means (revenue, MRR): normal interval from the sample standard deviation; chance to
//!   beat the control from the normal approximation of the difference of means.
//! - Lift (variant ÷ control − 1): delta method on the log of the ratio, so the interval is
//!   asymmetric and above −100%.
//! - Sample size: customers per variant to detect a relative lift at 95% confidence and 80% power.

/// `Z95`.
pub const Z95: f64 = 1.959963984540054;
/// `Z80`.
pub const Z80: f64 = 0.8416212335729143;

/// `normalCdf`: the standard normal CDF via `erfc` (W. J. Cody's rational approximations).
pub fn normal_cdf(z: f64) -> f64 {
    if z.is_nan() {
        return f64::NAN;
    }
    if !z.is_finite() {
        return if z > 0.0 { 1.0 } else { 0.0 };
    }
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.5 * x);
    let erfc = t
        * (-x * x - 1.26551223
            + t * (1.00002368
                + t * (0.37409196
                    + t * (0.09678418
                        + t * (-0.18628806
                            + t * (0.27886807
                                + t * (-1.13520398
                                    + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277)))))))))
            .exp();
    if z >= 0.0 {
        1.0 - erfc / 2.0
    } else {
        erfc / 2.0
    }
}

/// `logGamma` for x > 0 (Lanczos, g = 7, n = 9).
pub fn log_gamma(x: f64) -> f64 {
    if x < 0.5 {
        return (std::f64::consts::PI / (std::f64::consts::PI * x).sin()).ln() - log_gamma(1.0 - x);
    }
    const G: f64 = 7.0;
    #[allow(clippy::excessive_precision)] // Copied verbatim from the TypeScript.
    const COEF: [f64; 9] = [
        0.99999999999980993,
        676.5203681218851,
        -1259.1392167224028,
        771.32342877765313,
        -176.61502916214059,
        12.507343278686905,
        -0.13857109526572012,
        9.9843695780195716e-6,
        1.5056327351493116e-7,
    ];
    let y = x - 1.0;
    let mut a = COEF[0];
    let t = y + G + 0.5;
    for (index, coefficient) in COEF.iter().enumerate().skip(1) {
        a += coefficient / (y + index as f64);
    }
    0.5 * (2.0 * std::f64::consts::PI).ln() + (y + 0.5) * t.ln() - t + a.ln()
}

/// `logBeta`.
pub fn log_beta(a: f64, b: f64) -> f64 {
    log_gamma(a) + log_gamma(b) - log_gamma(a + b)
}

/// An interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    pub lower: f64,
    pub upper: f64,
}

/// `wilson`: the Wilson score interval for k successes in n trials.
pub fn wilson(k: i64, n: i64, z: f64) -> Option<Interval> {
    if n <= 0 {
        return None;
    }
    let k = k as f64;
    let n = n as f64;
    let p = k / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denom;
    let half = (z / denom) * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt();
    Some(Interval {
        lower: 0.0f64.max(center - half),
        upper: 1.0f64.min(center + half),
    })
}

/// The exact P(X_b > X_a) for Beta(aA, bA) and Beta(aB, bB), aB a positive integer (Evan Miller).
fn beta_win_exact(a_a: f64, b_a: f64, a_b: i64, b_b: f64) -> f64 {
    let mut total = 0.0;
    let base = log_beta(a_a, b_a);
    for i in 0..a_b {
        let i = i as f64;
        total +=
            (log_beta(a_a + i, b_a + b_b) - (b_b + i).ln() - log_beta(1.0 + i, b_b) - base).exp();
    }
    total
}

const EXACT_TERMS: i64 = 20_000;

/// `chanceRateBeats`: P(rate of b > rate of a) with uniform priors.
pub fn chance_rate_beats(k_b: i64, n_b: i64, k_a: i64, n_a: i64) -> f64 {
    let a_a = (k_a + 1) as f64;
    let b_a = (n_a - k_a + 1) as f64;
    let a_b = k_b + 1;
    let b_b = (n_b - k_b + 1) as f64;
    let p = if a_a.min(a_b as f64) <= EXACT_TERMS as f64 {
        // The sum runs over the first argument's alpha; swap when the other is shorter.
        if a_b as f64 <= a_a {
            beta_win_exact(a_a, b_a, a_b, b_b)
        } else {
            1.0 - beta_win_exact(a_b as f64, b_b, a_a as i64, b_a)
        }
    } else if b_a.min(b_b) <= EXACT_TERMS as f64 {
        // Rates near 100%: the same sum over failures.
        if b_a <= b_b {
            beta_win_exact(b_b, a_b as f64, b_a as i64, a_a)
        } else {
            1.0 - beta_win_exact(b_a, a_a, b_b as i64, a_b as f64)
        }
    } else {
        let m = |a: f64, b: f64| a / (a + b);
        let v = |a: f64, b: f64| (a * b) / ((a + b).powi(2) * (a + b + 1.0));
        normal_cdf((m(a_b as f64, b_b) - m(a_a, b_a)) / (v(a_a, b_a) + v(a_b as f64, b_b)).sqrt())
    };
    1.0f64.min(0.0f64.max(p))
}

/// `Summary`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub n: i64,
    pub mean: f64,
    pub sd: f64,
    pub se: f64,
}

/// `summarize`: mean, sample standard deviation and standard error of `values` plus `zeros` more
/// values of 0.
pub fn summarize(values: &[f64], zeros: i64) -> Summary {
    let n = values.len() as i64 + zeros;
    if n == 0 {
        return Summary {
            n: 0,
            mean: 0.0,
            sd: 0.0,
            se: 0.0,
        };
    }
    let mut sum = 0.0;
    for value in values {
        sum += value;
    }
    let nf = n as f64;
    let mean = sum / nf;
    let mut ss = zeros as f64 * mean * mean;
    for value in values {
        ss += (value - mean).powi(2);
    }
    let sd = if n > 1 { (ss / (nf - 1.0)).sqrt() } else { 0.0 };
    Summary {
        n,
        mean,
        sd,
        se: sd / nf.sqrt(),
    }
}

/// `meanInterval`: the normal interval for a mean, from two customers on.
pub fn mean_interval(s: Summary, z: f64, floor_at_zero: bool) -> Option<Interval> {
    if s.n < 2 {
        return None;
    }
    let lower = s.mean - z * s.se;
    Some(Interval {
        lower: if floor_at_zero && s.mean >= 0.0 {
            0.0f64.max(lower)
        } else {
            lower
        },
        upper: s.mean + z * s.se,
    })
}

/// `chanceMeanBeats`: P(mean of b > mean of a) with the normal approximation.
pub fn chance_mean_beats(b: Summary, a: Summary) -> Option<f64> {
    if a.n < 2 || b.n < 2 {
        return None;
    }
    let se = (a.se.powi(2) + b.se.powi(2)).sqrt();
    if se == 0.0 {
        return Some(if b.mean > a.mean {
            1.0
        } else if b.mean < a.mean {
            0.0
        } else {
            0.5
        });
    }
    Some(normal_cdf((b.mean - a.mean) / se))
}

/// A lift and its interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lift {
    pub lift: f64,
    pub lower: f64,
    pub upper: f64,
}

/// `liftInterval`: the delta method on log(b/a); null when either value is 0.
#[allow(clippy::neg_cmp_op_on_partial_ord)] // `!(x > 0)` is also true for NaN, like the TypeScript.
pub fn lift_interval(b: (f64, f64), a: (f64, f64), z: f64) -> Option<Lift> {
    let (b_value, b_se) = b;
    let (a_value, a_se) = a;
    if !(a_value > 0.0) || !(b_value > 0.0) {
        return None;
    }
    let lr = (b_value / a_value).ln();
    let v = (b_se / b_value).powi(2) + (a_se / a_value).powi(2);
    let h = z * v.sqrt();
    Some(Lift {
        lift: b_value / a_value - 1.0,
        lower: (lr - h).exp() - 1.0,
        upper: (lr + h).exp() - 1.0,
    })
}

/// `rateSe`.
#[allow(dead_code)] // Exported by the TypeScript module; the results engine does not read it.
pub fn rate_se(k: i64, n: i64) -> f64 {
    if n > 0 {
        let p = k as f64 / n as f64;
        ((p * (1.0 - p)) / n as f64).sqrt()
    } else {
        0.0
    }
}

/// `rateLift`: the relative lift of kB/nB over kA/nA with Katz's log interval; counts of 0 or all of
/// n get Haldane's half success and half failure.
pub fn rate_lift(k_b: i64, n_b: i64, k_a: i64, n_a: i64, z: f64) -> Option<Lift> {
    if n_a <= 0 || n_b <= 0 || k_a <= 0 {
        return None;
    }
    let lift = k_b as f64 / n_b as f64 / (k_a as f64 / n_a as f64) - 1.0;
    let fix = k_b == 0 || k_b == n_b || k_a == n_a;
    let a = if fix { k_b as f64 + 0.5 } else { k_b as f64 };
    let n1 = if fix { n_b as f64 + 1.0 } else { n_b as f64 };
    let c = if fix { k_a as f64 + 0.5 } else { k_a as f64 };
    let n2 = if fix { n_a as f64 + 1.0 } else { n_a as f64 };
    let lr = (a / n1 / (c / n2)).ln();
    let h = z * (0.0f64.max(1.0 / a - 1.0 / n1 + 1.0 / c - 1.0 / n2)).sqrt();
    Some(Lift {
        lift,
        lower: lift.min((lr - h).exp() - 1.0),
        upper: lift.max((lr + h).exp() - 1.0),
    })
}

/// `sampleSizeRate`: customers per variant to detect `mde` on a rate `p`.
#[allow(clippy::neg_cmp_op_on_partial_ord)] // `!(x > 0)` is also true for NaN, like the TypeScript.
pub fn sample_size_rate(p: f64, mde: f64) -> Option<i64> {
    let p2 = p * (1.0 + mde);
    if !(p > 0.0) || p2 >= 1.0 {
        // `!(p > 0)` keeps the TypeScript's NaN handling.
        return None;
    }
    let n = ((Z95 + Z80).powi(2) * (p * (1.0 - p) + p2 * (1.0 - p2))) / (p2 - p).powi(2);
    Some(js_ceil(n))
}

/// `sampleSizeMean`: customers per variant to detect `mde` on a mean with standard deviation `sd`.
#[allow(clippy::neg_cmp_op_on_partial_ord)] // `!(x > 0)` is also true for NaN, like the TypeScript.
pub fn sample_size_mean(mean: f64, sd: f64, mde: f64) -> Option<i64> {
    let delta = mean * mde;
    if !(delta > 0.0) || !(sd > 0.0) {
        return None;
    }
    let n = (2.0 * (Z95 + Z80).powi(2) * sd * sd) / (delta * delta);
    Some(js_ceil(n))
}

/// `Math.ceil` as an integer (the values here are far below 2^53).
fn js_ceil(value: f64) -> i64 {
    value.ceil() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} != {expected}"
        );
    }

    #[test]
    fn intervals_match_the_typescript() {
        // Golden values computed with `node` against packages/core/src/experiments/stats.ts.
        let interval = wilson(20, 100, Z95).expect("n > 0");
        close(interval.lower, 0.13336693333103253, 1e-15);
        close(interval.upper, 0.28882916559315885, 1e-15);
        let interval = wilson(0, 10, Z95).expect("n > 0");
        assert_eq!(interval.lower, 0.0);
        close(interval.upper, 0.2775327998628892, 1e-15);
        let interval = wilson(10, 10, Z95).expect("n > 0");
        close(interval.lower, 0.7224672001371107, 1e-15);
        assert_eq!(wilson(3, 0, Z95), None);
    }

    #[test]
    fn chances_match_the_typescript() {
        close(
            chance_rate_beats(25, 100, 20, 100),
            0.7991451224393391,
            1e-14,
        );
        close(
            chance_rate_beats(60, 300, 50, 300),
            0.8533777662779556,
            1e-14,
        );
        close(chance_rate_beats(3, 3, 2, 2), 0.5714285714285722, 1e-14);
        close(
            chance_rate_beats(0, 100, 20, 100),
            1.495585475286369e-7,
            1e-14,
        );
        close(
            chance_rate_beats(100, 100, 90, 100),
            0.999633666721445,
            1e-14,
        );
        close(
            chance_rate_beats(25_000, 100_000, 24_000, 100_000),
            0.9999999000295718,
            1e-14,
        );
        close(normal_cdf(0.0), 0.49999998499999976, 1e-15);
        close(normal_cdf(1.96), 0.9750021070359539, 1e-15);
        close(normal_cdf(-1.96), 0.02499789296404612, 1e-15);
        assert!(normal_cdf(f64::NAN).is_nan());
        assert_eq!(normal_cdf(f64::INFINITY), 1.0);
        close(log_gamma(0.5), 0.5723649429246995, 1e-14);
        close(log_gamma(5.0), 3.178053830347944, 1e-14);
    }

    #[test]
    fn summaries_and_lifts_match_the_typescript() {
        let summary = summarize(&[1.0, 2.0, 3.0], 0);
        assert_eq!(summary.n, 3);
        close(summary.mean, 2.0, 1e-15);
        close(summary.sd, 1.0, 1e-15);
        close(summary.se, 0.5773502691896258, 1e-15);
        let summary = summarize(&[], 5);
        assert_eq!(
            (summary.n, summary.mean, summary.sd, summary.se),
            (5, 0.0, 0.0, 0.0)
        );
        let summary = summarize(&[2.0, 4.0], 2);
        close(summary.mean, 1.5, 1e-15);
        close(summary.sd, 1.9148542155126762, 1e-15);
        close(summary.se, 0.9574271077563381, 1e-15);

        let interval = mean_interval(summarize(&[1.0, 2.0, 3.0], 0), Z95, true).expect("n >= 2");
        close(interval.lower, 0.8684142659238281, 1e-15);
        close(interval.upper, 3.1315857340761717, 1e-15);
        assert_eq!(mean_interval(summarize(&[1.0], 0), Z95, true), None);
        close(
            chance_mean_beats(
                summarize(&[4.0, 5.0, 6.0], 0),
                summarize(&[1.0, 2.0, 3.0], 0),
            )
            .expect("both sides"),
            0.9998807182624498,
            1e-15,
        );
        close(
            chance_mean_beats(summarize(&[2.0, 2.0], 0), summarize(&[2.0, 2.0], 0)).expect("both"),
            0.5,
            1e-15,
        );

        let se_a = (0.2f64 * 0.8 / 100.0).sqrt();
        let se_b = (0.25f64 * 0.75 / 100.0).sqrt();
        let lift = lift_interval((0.25, se_b), (0.2, se_a), Z95).expect("positive");
        close(lift.lift, 0.25, 1e-15);
        close(lift.lower, -0.25577671643814237, 1e-14);
        close(lift.upper, 1.0995043215012896, 1e-14);
        assert_eq!(lift_interval((0.0, 0.1), (0.2, 0.1), Z95), None);

        let lift = rate_lift(25, 100, 20, 100, Z95).expect("kA > 0");
        close(lift.lift, 0.25, 1e-15);
        close(lift.lower, -0.25577671643814237, 1e-14);
        close(lift.upper, 1.09950432150129, 1e-14);
        let lift = rate_lift(0, 100, 20, 100, Z95).expect("kA > 0");
        assert_eq!(lift.lift, -1.0);
        assert_eq!(lift.lower, -1.0);
        close(lift.upper, -0.6021801133132936, 1e-14);
        let lift = rate_lift(3, 3, 2, 2, Z95).expect("kA > 0");
        close(lift.lift, 0.0, 1e-15);
        close(lift.lower, -0.439171416780211, 1e-14);
        close(lift.upper, 0.9658413158445058, 1e-14);
        assert_eq!(rate_lift(0, 100, 0, 100, Z95), None);
    }

    #[test]
    fn sample_sizes_match_the_typescript() {
        assert_eq!(sample_size_rate(0.2, 0.2), Some(1_680));
        assert_eq!(sample_size_rate(0.05, 0.2), Some(8_155));
        assert_eq!(sample_size_rate(0.0, 0.2), None);
        assert_eq!(sample_size_mean(3.0, 1.0, 0.2), Some(44));
        assert_eq!(sample_size_mean(0.0, 1.0, 0.2), None);
    }
}
