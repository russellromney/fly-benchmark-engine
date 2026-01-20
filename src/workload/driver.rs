use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::config::WorkloadConfig;

#[async_trait]
pub trait WorkloadDriver: Send + Sync {
    async fn run(&self, target: &str, config: &WorkloadConfig) -> Result<WorkloadMetrics>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadMetrics {
    pub total_operations: u64,
    pub successful_operations: u64,
    pub failed_operations: u64,
    pub throughput_ops_sec: f64,
    pub success_rate: f64,
    pub latency_min_ms: f64,
    pub latency_max_ms: f64,
    pub latency_mean_ms: f64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
}

impl Default for WorkloadMetrics {
    fn default() -> Self {
        Self {
            total_operations: 0,
            successful_operations: 0,
            failed_operations: 0,
            throughput_ops_sec: 0.0,
            success_rate: 0.0,
            latency_min_ms: 0.0,
            latency_max_ms: 0.0,
            latency_mean_ms: 0.0,
            latency_p50_ms: 0.0,
            latency_p95_ms: 0.0,
            latency_p99_ms: 0.0,
        }
    }
}

// We need to add async_trait to Cargo.toml
