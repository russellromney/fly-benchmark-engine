//! Pool management for pre-provisioned machine pools.
//!
//! This module provides functionality for creating and managing pools of
//! Fly.io machines for fast benchmark iteration. Instead of creating and
//! destroying machines for each benchmark run, pools allow reusing
//! pre-provisioned machines.
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────────────┐
//! │                         Machine Pool (fly-bench-pool app)               │
//! │                                                                         │
//! │   ┌──────────────┐  ┌──────────────┐  ┌──────────────┐                 │
//! │   │  iad-node-1  │  │  fra-node-1  │  │  nrt-node-1  │   (stopped)     │
//! │   │  runner:4444 │  │  runner:4444 │  │  runner:4444 │                 │
//! │   └──────────────┘  └──────────────┘  └──────────────┘                 │
//! └─────────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! # Usage
//!
//! ```bash
//! # Create a pool
//! fly-bench pool create --config pool.yaml
//!
//! # List pool status
//! fly-bench pool list --app my-pool-app
//!
//! # Destroy pool
//! fly-bench pool destroy --app my-pool-app
//! ```

mod config;
mod database;
mod lease;
mod manager;
mod run_queue;
mod state;

pub use config::PoolConfig;
pub use database::Database;
pub use lease::LeaseManager;
pub use manager::{print_pool_status, PoolManager};
pub use run_queue::{RunConfig, RunQueue, RunState};
