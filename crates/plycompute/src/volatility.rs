use crate::montecarlo;
use algo_stream::{Ewma, RollingVar};

/// EWMA (Exponentially Weighted Moving Average) volatility.
/// lambda = 0.94 is the RiskMetrics standard.
///
/// `alpha = 1 - lambda` drives the estate's canonical online EWMA
/// (`algo_stream::Ewma`): the first sample initializes the estimate (the
/// historical warmup) and later samples decay geometrically. A `lambda`
/// outside `(0, 1)` has no EWMA, so the series is empty rather than a
/// panic or a silently degenerate recurrence.
pub fn ewma_volatility(returns: &[f64], lambda: f64) -> Vec<f64> {
    let Some(mut ewma) = Ewma::new(1.0 - lambda) else {
        return Vec::new();
    };
    returns
        .iter()
        .map(|r| {
            ewma.push(r * r);
            ewma.value().map_or(0.0, f64::sqrt)
        })
        .collect()
}

/// Realized volatility (rolling window).
///
/// Population standard deviation over each trailing window of returns (the
/// first entry is the window ending at index `window - 1`), computed with
/// the incremental rolling variance: O(1) per sample instead of a
/// per-window recompute. Empty for `window == 0` or a window longer than
/// the series.
pub fn realized_volatility(returns: &[f64], window: usize) -> Vec<f64> {
    let Some(mut var) = RollingVar::new(window) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(returns.len().saturating_sub(window).saturating_add(1));
    for &r in returns {
        var.push(r);
        if var.len() == window {
            out.push(var.population_variance().map_or(0.0, f64::sqrt));
        }
    }
    out
}

/// GARCH(1,1) parameter estimation and variance series.
///
/// Estimates omega, alpha, beta via method-of-moments initialization
/// followed by bounded log-likelihood maximization (coordinate ascent).
///
/// Returns GarchResult { omega, alpha, beta, long_run_var, conditional_vars, forecast }.
pub fn fit_garch11(returns: &[f64], forecast_steps: usize) -> GarchResult {
    let n = returns.len();
    if n < 10 {
        return GarchResult {
            omega: 0.0,
            alpha: 0.0,
            beta: 0.0,
            long_run_var: 0.0,
            conditional_vars: vec![0.0; n],
            forecast: vec![0.0; forecast_steps],
        };
    }

    // Initialize via sample variance
    let sample_var: f64 = {
        let m = montecarlo::mean(returns);
        returns.iter().map(|r| (r - m).powi(2)).sum::<f64>() / n as f64
    };

    // Method-of-moments starting values
    let mut omega = 0.1 * sample_var;
    let mut alpha = 0.1;
    let mut beta = 0.85;

    // Coordinate ascent on log-likelihood (simplified: 3 rounds x 20 steps each)
    let squared: Vec<f64> = returns.iter().map(|r| r * r).collect();
    let _ = log_likelihood(&squared, omega, alpha, beta, sample_var);

    // Simple gradient-free optimization: try a grid of parameters
    let mut best_ll = f64::NEG_INFINITY;
    let mut best = (omega, alpha, beta);

    for a in [0.05, 0.08, 0.10, 0.12, 0.15, 0.20].iter() {
        for b in [0.80, 0.85, 0.88, 0.90, 0.92, 0.95].iter() {
            let o = sample_var * (1.0 - a - b);
            if o <= 0.0 || a + b >= 1.0 {
                continue;
            }
            let ll = log_likelihood(&squared, o, *a, *b, sample_var);
            if ll > best_ll {
                best_ll = ll;
                best = (o, *a, *b);
            }
        }
    }
    omega = best.0;
    alpha = best.1;
    beta = best.2;

    // Compute conditional variance series
    let mut cond_vars = vec![0.0; n];
    cond_vars[0] = sample_var;
    for t in 1..n {
        cond_vars[t] = omega + alpha * squared[t - 1] + beta * cond_vars[t - 1];
    }

    // Forecast: mean-reverts to long-run variance
    let long_run = if (alpha + beta) < 1.0 && (alpha + beta) > 0.0 {
        omega / (1.0 - alpha - beta)
    } else {
        sample_var
    };
    let mut forecast = vec![0.0; forecast_steps];
    let mut last_var = *cond_vars.last().unwrap_or(&sample_var);
    for f in &mut forecast {
        last_var = omega + alpha * *squared.last().unwrap_or(&0.0) + beta * last_var;
        // Without future returns, use long-run anchor
        *f = last_var * 0.5 + long_run * 0.5;
    }

    GarchResult {
        omega,
        alpha,
        beta,
        long_run_var: long_run,
        conditional_vars: cond_vars,
        forecast,
    }
}

fn log_likelihood(squared: &[f64], omega: f64, alpha: f64, beta: f64, init_var: f64) -> f64 {
    let n = squared.len();
    let mut var = init_var;
    // Compensated (Neumaier) accumulation on the survey's numerical-risk
    // finding: the log-likelihood is a long same-magnitude-term sum where
    // naive accumulation loses low-order bits the optimizer then chases.
    // algo-accum 0.2.1 (L0 leaf).
    let mut ll = algo_accum::Neumaier::new();
    ll.push(-0.5 * (var.ln() + squared[0] / var));
    for t in 1..n {
        var = omega + alpha * squared[t - 1] + beta * var;
        if var <= 0.0 {
            return f64::NEG_INFINITY;
        }
        ll.push(-0.5 * (var.ln() + squared[t] / var));
    }
    ll.total()
}

#[derive(Debug, Clone)]
/// Fitted GARCH(1,1) model with forecasts.
pub struct GarchResult {
    /// Constant variance term.
    pub omega: f64,
    /// ARCH coefficient (reaction to shocks).
    pub alpha: f64,
    /// GARCH coefficient (volatility persistence).
    pub beta: f64,
    /// Unconditional (long-run) variance implied by the parameters.
    pub long_run_var: f64,
    /// Fitted conditional variance at each timestep.
    pub conditional_vars: Vec<f64>,
    /// Multi-step-ahead variance forecast.
    pub forecast: Vec<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ewma_smoothing() {
        let returns = vec![0.01, -0.02, 0.005, 0.03, -0.01];
        let vol = ewma_volatility(&returns, 0.94);
        assert_eq!(vol.len(), returns.len());
        assert!(vol.iter().all(|v| *v >= 0.0));
    }

    #[test]
    fn test_realized_vol() {
        let returns = vec![0.01; 20];
        let rv = realized_volatility(&returns, 10);
        assert_eq!(rv.len(), 11); // 20 - 10 + 1
        assert!(rv.iter().all(|v| v.abs() < 0.001)); // std of constant = 0
    }

    #[test]
    fn test_realized_vol_matches_naive_recompute() {
        // The per-window recompute the incremental rolling variance replaced
        // is the oracle: agreement within the documented rounding.
        let returns: Vec<f64> = (0..40)
            .map(|i| (f64::from(i) * 0.37).sin() * 0.02)
            .collect();
        let window = 7;
        let got = realized_volatility(&returns, window);
        let want: Vec<f64> = returns
            .windows(window)
            .map(|w| {
                let m = w.iter().sum::<f64>() / w.len() as f64;
                let var = w.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / w.len() as f64;
                var.sqrt()
            })
            .collect();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert!((g - w).abs() < 1e-9, "got {g}, want {w}");
        }
        assert!(realized_volatility(&returns, 0).is_empty());
        assert!(realized_volatility(&returns, returns.len() + 1).is_empty());
    }

    #[test]
    fn test_ewma_matches_naive_fold() {
        let returns: Vec<f64> = (0..40)
            .map(|i| (f64::from(i) * 0.41).cos() * 0.03)
            .collect();
        let lambda = 0.94;
        let got = ewma_volatility(&returns, lambda);
        let mut want = vec![returns[0] * returns[0]];
        for r in &returns[1..] {
            let prev = *want.last().expect("non-empty");
            want.push(lambda * prev + (1.0 - lambda) * r * r);
        }
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert!((g - w.sqrt()).abs() < 1e-9, "got {g}, want {}", w.sqrt());
        }
        assert!(ewma_volatility(&returns, 1.5).is_empty());
        assert!(ewma_volatility(&returns, 0.0).is_empty());
    }

    #[test]
    fn test_garch_fits() {
        // Synthetic GARCH data
        let returns: Vec<f64> = vec![
            0.01, -0.02, 0.005, 0.03, -0.01, 0.02, -0.015, 0.008, 0.025, -0.03, 0.01, 0.015, -0.02,
            0.005, 0.04, -0.025, 0.012, -0.008, 0.02, 0.01, -0.015, 0.03, -0.01, 0.005, 0.018,
            -0.022, 0.008, 0.025, -0.012, 0.015,
        ];
        let result = fit_garch11(&returns, 10);
        assert!(result.alpha >= 0.0 && result.alpha < 0.5);
        assert!(result.beta >= 0.0 && result.beta < 1.0);
        assert!(result.alpha + result.beta < 1.0); // stationarity
        assert_eq!(result.forecast.len(), 10);
        assert!(result.long_run_var > 0.0);
    }
}
