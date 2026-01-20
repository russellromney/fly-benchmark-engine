//! fly-benchmark-engine - Distributed benchmarking framework
//!
//! Deploy any system to Fly.io, run benchmarks under real network conditions.

pub mod client;
pub mod config;
pub mod fly;
pub mod metrics;
pub mod pool;
pub mod storage;
pub mod tui;
pub mod workload;

pub use client::{RunRequest, RunResponse};
pub use config::{SystemConfig, TopologyConfig, WorkloadConfig};
pub use fly::FlyClient;
pub use metrics::BenchmarkResult;
pub use pool::{PoolConfig, PoolManager};
pub use storage::TigrisClient;
pub use workload::{WorkloadDriver, WorkloadMetrics};
