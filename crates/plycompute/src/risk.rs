use crate::montecarlo;
use num_stats::Normal;

/// Historical Value at Risk.
/// Returns the alpha-quantile of the return distribution.
/// e.g. var_historical(&returns, 0.05) gives the 5% VaR.
pub fn var_historical(returns: &[f64], alpha: f64) -> f64 {
    let mut sorted = returns.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    // nearest-rank: ceil(q*n) rank (algo-stream contract); estate leaf, A2 absorb.
    let alpha = alpha.clamp(0.0, 1.0);
    *algo_stream::nearest_rank_fraction(&sorted, alpha).expect("non-empty sorted returns")
}

/// Expected Shortfall (Conditional VaR).
/// Mean of all returns below the VaR threshold.
pub fn expected_shortfall(returns: &[f64], alpha: f64) -> f64 {
    let var = var_historical(returns, alpha);
    let tail: Vec<f64> = returns.iter().filter(|&&r| r <= var).copied().collect();
    if tail.is_empty() {
        var
    } else {
        montecarlo::mean(&tail)
    }
}

/// Parametric VaR assuming normal distribution.
/// mean and std_dev are of the return series; alpha is the tail level
/// (e.g. 0.05 for 95% VaR).
pub fn var_parametric(mean: f64, std_dev: f64, alpha: f64) -> f64 {
    // num-stats is the estate's tested normal quantile kernel (A2
    // absorb of the hand-rolled rational that mixed its coefficient
    // sets). The clamp keeps the function total: alpha outside (0, 1)
    // pins to the extreme tail instead of returning None.
    let p = alpha.clamp(1e-12, 1.0 - 1e-12);
    match Normal::standard().quantile(p) {
        Some(z) => mean + z * std_dev,
        None => mean, // unreachable: p is clamped into (0, 1)
    }
}

/// Expected shortfall under normal assumption.
pub fn es_parametric(mean: f64, std_dev: f64, alpha: f64) -> f64 {
    let p = alpha.clamp(1e-12, 1.0 - 1e-12);
    let Some(z) = Normal::standard().quantile(p) else {
        return mean; // unreachable: p is clamped into (0, 1)
    };
    let phi_z = (-(z * z) / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt();
    mean - std_dev * phi_z / p
}

/// Maximum drawdown from a price series.
/// Returns (max_drawdown_fraction, peak_index, trough_index).
pub fn max_drawdown(prices: &[f64]) -> (f64, usize, usize) {
    let mut peak = prices[0];
    let mut peak_idx = 0;
    let mut max_dd = 0.0;
    let mut max_dd_peak = 0;
    let mut max_dd_trough = 0;

    for (i, &p) in prices.iter().enumerate() {
        if p > peak {
            peak = p;
            peak_idx = i;
        }
        let dd = (peak - p) / peak;
        if dd > max_dd {
            max_dd = dd;
            max_dd_peak = peak_idx;
            max_dd_trough = i;
        }
    }
    (max_dd, max_dd_peak, max_dd_trough)
}

/// Underwater curve: drawdown at each point in time.
pub fn drawdown_series(prices: &[f64]) -> Vec<f64> {
    let mut peak = prices[0];
    prices
        .iter()
        .map(|&p| {
            if p > peak {
                peak = p;
            }
            (peak - p) / peak
        })
        .collect()
}

/// Sharpe ratio (annualized).
pub fn sharpe_ratio(returns: &[f64], risk_free: f64, periods_per_year: u32) -> f64 {
    let excess: Vec<f64> = returns
        .iter()
        .map(|r| r - risk_free / periods_per_year as f64)
        .collect();
    let m = montecarlo::mean(&excess);
    let s = montecarlo::std_dev(&excess);
    if s > 0.0 {
        (m / s) * (periods_per_year as f64).sqrt()
    } else {
        0.0
    }
}

/// Sortino ratio (annualized, uses downside deviation only).
pub fn sortino_ratio(returns: &[f64], risk_free: f64, periods_per_year: u32) -> f64 {
    let rfp = risk_free / periods_per_year as f64;
    let excess: Vec<f64> = returns.iter().map(|r| r - rfp).collect();
    let m = montecarlo::mean(&excess);
    let downside: Vec<f64> = excess.iter().filter(|e| **e < 0.0).map(|e| e * e).collect();
    if downside.is_empty() {
        return 0.0;
    }
    let dd_std = (montecarlo::mean(&downside)).sqrt();
    if dd_std > 0.0 {
        (m / dd_std) * (periods_per_year as f64).sqrt()
    } else {
        0.0
    }
}

/// Histogram bins for a return series.
/// Returns (bin_edges, bin_counts).
pub fn histogram(data: &[f64], num_bins: usize) -> (Vec<f64>, Vec<usize>) {
    let min = data.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = data.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let range = max - min;
    if range <= 0.0 {
        return (vec![min, max], vec![data.len()]);
    }
    let bin_width = range / num_bins as f64;
    let edges: Vec<f64> = (0..=num_bins).map(|i| min + i as f64 * bin_width).collect();
    let mut counts = vec![0usize; num_bins];
    for &v in data {
        let bin = ((v - min) / bin_width * 0.9999) as usize;
        let bin = bin.min(num_bins - 1);
        counts[bin] += 1;
    }
    (edges, counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_var_basic() {
        let returns: Vec<f64> = (0..100).map(|i| (i as f64 - 50.0) / 100.0).collect();
        let var = var_historical(&returns, 0.05);
        assert!(var < -0.4, "5% VaR should be in the lower tail: {}", var);
    }

    #[test]
    fn test_es_less_than_var() {
        let returns: Vec<f64> = (0..100).map(|i| (i as f64 - 50.0) / 100.0).collect();
        let var = var_historical(&returns, 0.05);
        let es = expected_shortfall(&returns, 0.05);
        assert!(es <= var, "ES ({}) should be <= VaR ({})", es, var);
    }

    #[test]
    fn test_max_drawdown() {
        let prices = vec![100.0, 110.0, 90.0, 95.0];
        let (dd, peak, trough) = max_drawdown(&prices);
        assert!((dd - (110.0 - 90.0) / 110.0).abs() < 0.001);
        assert_eq!(peak, 1);
        assert_eq!(trough, 2);
    }

    #[test]
    fn test_sharpe_positive() {
        let returns = vec![0.001, 0.002, -0.001, 0.003, 0.001, 0.002, -0.001, 0.004];
        let s = sharpe_ratio(&returns, 0.04, 252);
        assert!(
            s > 0.0,
            "Sharpe should be positive for positive mean: {}",
            s
        );
    }

    #[test]
    fn test_sortino_gt_sharpe() {
        // With upside volatility, Sortino should be >= Sharpe
        let returns = vec![0.01, 0.05, -0.02, 0.03, 0.08, -0.01, 0.04, 0.06];
        let s = sharpe_ratio(&returns, 0.02, 252);
        let so = sortino_ratio(&returns, 0.02, 252);
        assert!(so >= s, "Sortino ({}) should be >= Sharpe ({})", so, s);
    }

    #[test]
    fn test_histogram() {
        let data = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let (_edges, counts) = histogram(&data, 5);
        assert_eq!(counts.len(), 5);
        assert_eq!(counts.iter().sum::<usize>(), 5);
    }
}
