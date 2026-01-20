//! Comparison logic for benchmark results.

use serde::{Deserialize, Serialize};
use crate::metrics::{AggregateMetrics, BenchmarkResult};

/// Comparison of a single metric.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricComparison {
    pub name: String,
    pub baseline: f64,
    pub candidate: f64,
    pub absolute_diff: f64,
    pub percent_change: f64,
    /// True if improvement (lower is better for latency, higher for throughput)
    pub is_improvement: bool,
}

impl MetricComparison {
    /// Create a comparison where lower is better (latency metrics).
    pub fn lower_is_better(name: &str, baseline: f64, candidate: f64) -> Self {
        let absolute_diff = candidate - baseline;
        let percent_change = if baseline != 0.0 {
            (absolute_diff / baseline) * 100.0
        } else {
            0.0
        };

        Self {
            name: name.to_string(),
            baseline,
            candidate,
            absolute_diff,
            percent_change,
            is_improvement: candidate < baseline,
        }
    }

    /// Create a comparison where higher is better (throughput, success rate).
    pub fn higher_is_better(name: &str, baseline: f64, candidate: f64) -> Self {
        let absolute_diff = candidate - baseline;
        let percent_change = if baseline != 0.0 {
            (absolute_diff / baseline) * 100.0
        } else {
            0.0
        };

        Self {
            name: name.to_string(),
            baseline,
            candidate,
            absolute_diff,
            percent_change,
            is_improvement: candidate > baseline,
        }
    }
}

/// Full comparison result between two benchmarks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComparisonResult {
    pub baseline_id: String,
    pub candidate_id: String,
    pub metrics: Vec<MetricComparison>,
}

impl ComparisonResult {
    /// Compare two benchmark results.
    pub fn compare(baseline: &BenchmarkResult, candidate: &BenchmarkResult) -> Self {
        let metrics = compare_aggregate_metrics(&baseline.aggregate, &candidate.aggregate);

        Self {
            baseline_id: baseline.benchmark_id.clone(),
            candidate_id: candidate.benchmark_id.clone(),
            metrics,
        }
    }
}

/// Compare two aggregate metrics structs.
fn compare_aggregate_metrics(
    baseline: &AggregateMetrics,
    candidate: &AggregateMetrics,
) -> Vec<MetricComparison> {
    vec![
        MetricComparison::higher_is_better(
            "Throughput (ops/sec)",
            baseline.throughput_ops_sec,
            candidate.throughput_ops_sec,
        ),
        MetricComparison::lower_is_better(
            "Latency p50 (ms)",
            baseline.latency_p50_ms,
            candidate.latency_p50_ms,
        ),
        MetricComparison::lower_is_better(
            "Latency p95 (ms)",
            baseline.latency_p95_ms,
            candidate.latency_p95_ms,
        ),
        MetricComparison::lower_is_better(
            "Latency p99 (ms)",
            baseline.latency_p99_ms,
            candidate.latency_p99_ms,
        ),
        MetricComparison::higher_is_better(
            "Success Rate (%)",
            baseline.success_rate * 100.0,
            candidate.success_rate * 100.0,
        ),
        MetricComparison::higher_is_better(
            "Total Operations",
            baseline.total_operations as f64,
            candidate.total_operations as f64,
        ),
    ]
}
