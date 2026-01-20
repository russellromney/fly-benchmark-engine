//! Benchmark client, runner, and orchestrator module for multi-region support.
//!
//! This module provides three modes:
//!
//! - **Client mode** (Phase 2): Simple benchmark client that executes workloads
//!   when triggered by the orchestrator. Used for multi-region benchmarking.
//!
//! - **Runner mode** (Phase 2.5): Extended client that can accept binary deployments
//!   and manage child processes. Used for fast iteration without Docker rebuilds.
//!
//! - **Orchestrator mode** (Phase 2.5e): Runs benchmark orchestration on Fly.io itself,
//!   eliminating local-to-Fly latency by coordinating over the private network.

mod protocol;
mod server;

// Client mode (Phase 2)
pub use protocol::{RunRequest, RunResponse};
pub use server::run_client_server;

// Runner mode (Phase 2.5)
#[allow(unused_imports)]
pub use protocol::{
    DeployRequest, DeployResponse, DeployStatus, ProcessInfo, ProcessStatus, StatusResponse,
    StopRequest, StopResponse,
    ExecRequest, ExecResponse,  // For DST (Phase 2.7)
    PackageExecRequest, PackageExecResponse,  // For code package execution
};
pub use server::run_runner_server;

// Orchestrator mode (Phase 2.5e)
pub use protocol::{
    BenchmarkRequest, BenchmarkStartResponse, JobResultResponse, JobState,
    JobStatusResponse,
};

// Orchestrator mode V2 (Phase 2.6 - Run-Based Lease System)
pub use protocol::{
    GetRunResultResponse, GetRunStatusResponse, ListLeasesResponse, ListMachinesResponse,
    ListRunsResponse, SubmitRunRequest, SubmitRunResponse,
};
pub use server::run_orchestrator_server_v2;

// SSE Streaming (Phase 4.8)
pub use protocol::{StreamComplete, StreamEvent, StreamUpdate};
