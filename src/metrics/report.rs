use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkResult {
    pub benchmark_id: String,
    pub system: String,
    pub topology: String,
    pub duration_seconds: u64,
    pub aggregate: AggregateMetrics,
    pub by_region: HashMap<String, RegionalMetrics>,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregateMetrics {
    pub total_operations: u64,
    pub throughput_ops_sec: f64,
    pub success_rate: f64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionalMetrics {
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub throughput_ops_sec: f64,
    pub total_operations: u64,
    pub success_rate: f64,
}

impl BenchmarkResult {
    #[allow(dead_code)]
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();

        md.push_str(&format!("# Benchmark Results: {}\n\n", self.benchmark_id));
        md.push_str(&format!("**System:** {}\n", self.system));
        md.push_str(&format!("**Topology:** {}\n", self.topology));
        md.push_str(&format!("**Duration:** {} seconds\n", self.duration_seconds));
        md.push_str(&format!("**Estimated Cost:** ${:.4}\n\n", self.cost_usd));

        md.push_str("## Aggregate Metrics\n\n");
        md.push_str("| Metric | Value |\n");
        md.push_str("|--------|-------|\n");
        md.push_str(&format!(
            "| Total Operations | {} |\n",
            self.aggregate.total_operations
        ));
        md.push_str(&format!(
            "| Throughput | {:.2} ops/sec |\n",
            self.aggregate.throughput_ops_sec
        ));
        md.push_str(&format!(
            "| Success Rate | {:.2}% |\n",
            self.aggregate.success_rate * 100.0
        ));
        md.push_str(&format!(
            "| Latency p50 | {:.2} ms |\n",
            self.aggregate.latency_p50_ms
        ));
        md.push_str(&format!(
            "| Latency p95 | {:.2} ms |\n",
            self.aggregate.latency_p95_ms
        ));
        md.push_str(&format!(
            "| Latency p99 | {:.2} ms |\n",
            self.aggregate.latency_p99_ms
        ));

        if !self.by_region.is_empty() {
            md.push_str("\n## By Region\n\n");
            md.push_str("| Region | p50 (ms) | p95 (ms) | p99 (ms) | Throughput | Success Rate |\n");
            md.push_str("|--------|----------|----------|----------|------------|-------------|\n");

            for (region, metrics) in &self.by_region {
                md.push_str(&format!(
                    "| {} | {:.2} | {:.2} | {:.2} | {:.2} ops/s | {:.2}% |\n",
                    region,
                    metrics.latency_p50_ms,
                    metrics.latency_p95_ms,
                    metrics.latency_p99_ms,
                    metrics.throughput_ops_sec,
                    metrics.success_rate * 100.0
                ));
            }
        }

        md
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_serialize_benchmark_result() {
        let result = BenchmarkResult {
            benchmark_id: "bench_abc123".to_string(),
            system: "nginx:latest".to_string(),
            topology: "single-region".to_string(),
            duration_seconds: 60,
            aggregate: AggregateMetrics {
                total_operations: 5000,
                throughput_ops_sec: 83.33,
                success_rate: 0.995,
                latency_p50_ms: 2.5,
                latency_p95_ms: 8.0,
                latency_p99_ms: 15.0,
            },
            by_region: HashMap::from([(
                "iad".to_string(),
                RegionalMetrics {
                    latency_p50_ms: 2.5,
                    latency_p95_ms: 8.0,
                    latency_p99_ms: 15.0,
                    throughput_ops_sec: 83.33,
                    total_operations: 5000,
                    success_rate: 0.995,
                },
            )]),
            cost_usd: 0.05,
        };

        let json = serde_json::to_string_pretty(&result).unwrap();
        assert!(json.contains("bench_abc123"));
        assert!(json.contains("nginx:latest"));

        // Test roundtrip
        let parsed: BenchmarkResult = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.benchmark_id, result.benchmark_id);
    }

    #[test]
    fn test_to_markdown() {
        let result = BenchmarkResult {
            benchmark_id: "bench_test".to_string(),
            system: "test-app".to_string(),
            topology: "test-topo".to_string(),
            duration_seconds: 30,
            aggregate: AggregateMetrics {
                total_operations: 1000,
                throughput_ops_sec: 33.33,
                success_rate: 1.0,
                latency_p50_ms: 1.0,
                latency_p95_ms: 2.0,
                latency_p99_ms: 3.0,
            },
            by_region: HashMap::new(),
            cost_usd: 0.01,
        };

        let md = result.to_markdown();
        assert!(md.contains("# Benchmark Results"));
        assert!(md.contains("test-app"));
        assert!(md.contains("| Throughput |"));
    }
}
