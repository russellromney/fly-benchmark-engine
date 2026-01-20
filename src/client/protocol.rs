//! Client-server protocol types for multi-region benchmarking.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::config::WorkloadConfig;
use crate::workload::WorkloadMetrics;

/// Request sent from orchestrator to client to run a workload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRequest {
    /// Target URL to benchmark (server's public URL)
    pub target: String,
    /// Workload configuration
    pub workload: WorkloadConfig,
}

/// Response from client containing workload metrics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResponse {
    /// Metrics collected during the workload run
    pub metrics: Option<WorkloadMetrics>,
    /// Region this client is running in
    pub region: String,
    /// Client machine name
    pub client_name: String,
    /// Error message if the workload failed
    pub error: Option<String>,
}

impl RunResponse {
    /// Create a successful response with metrics.
    pub fn success(metrics: WorkloadMetrics, region: String, client_name: String) -> Self {
        Self {
            metrics: Some(metrics),
            region,
            client_name,
            error: None,
        }
    }

    /// Create an error response.
    pub fn error(error: String, region: String, client_name: String) -> Self {
        Self {
            metrics: None,
            region,
            client_name,
            error: Some(error),
        }
    }
}

// ============================================================================
// Runner Mode Protocol Types (Phase 2.5)
// ============================================================================

/// Request to deploy a binary to the runner.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployRequest {
    /// Binary as base64 (for small binaries <10MB)
    #[serde(default)]
    pub binary_data: Option<String>,
    /// URL to download binary (for larger binaries)
    #[serde(default)]
    pub binary_url: Option<String>,
    /// Filename for the binary
    pub binary_name: String,
    /// Port the binary will listen on
    pub port: u16,
    /// Environment variables
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Command-line arguments
    #[serde(default)]
    pub args: Vec<String>,
    /// Health check path (e.g., "/health")
    #[serde(default)]
    pub health_path: Option<String>,
    /// Health check timeout in seconds (default: 30)
    #[serde(default)]
    pub health_timeout_secs: Option<u32>,
}

/// Response from a deploy request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployResponse {
    /// Deployment status
    pub status: DeployStatus,
    /// Process ID if started
    pub pid: Option<u32>,
    /// Time taken to start in milliseconds
    pub startup_ms: u64,
    /// Whether health check passed
    pub health_check_passed: bool,
    /// Error message if deployment failed
    #[serde(default)]
    pub error: Option<String>,
}

impl DeployResponse {
    /// Create a successful deploy response.
    pub fn ready(pid: u32, startup_ms: u64, health_check_passed: bool) -> Self {
        Self {
            status: DeployStatus::Ready,
            pid: Some(pid),
            startup_ms,
            health_check_passed,
            error: None,
        }
    }

    /// Create a failed deploy response.
    pub fn failed(error: String, startup_ms: u64) -> Self {
        Self {
            status: DeployStatus::Failed,
            pid: None,
            startup_ms,
            health_check_passed: false,
            error: Some(error),
        }
    }
}

/// Status of a deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeployStatus {
    /// Process running and healthy
    Ready,
    /// Process is starting
    Starting,
    /// Failed to start or health check failed
    Failed,
}

/// Response from the status endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    /// Runner version
    pub runner_version: String,
    /// Region this runner is in
    pub region: String,
    /// Fly machine ID
    pub machine_id: String,
    /// Machine name (if set)
    pub machine_name: String,
    /// Currently running process info
    pub current_process: Option<ProcessInfo>,
    /// Runner uptime in seconds
    pub uptime_secs: u64,
}

/// Information about a running process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    /// Name of the binary
    pub binary_name: String,
    /// Process ID
    pub pid: u32,
    /// Port the process is listening on
    pub port: u16,
    /// When the process was started
    pub started_at: DateTime<Utc>,
    /// Current status
    pub status: ProcessStatus,
}

/// Status of a managed process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessStatus {
    /// Process is running
    Running,
    /// Process has stopped
    Stopped,
    /// Process crashed with exit code
    Crashed { exit_code: i32 },
}

/// Request to stop the current process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopRequest {
    /// Timeout in seconds before SIGKILL (default: 10)
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

impl Default for StopRequest {
    fn default() -> Self {
        Self {
            timeout_secs: Some(10),
        }
    }
}

/// Response from a stop request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopResponse {
    /// Whether the stop was successful
    pub success: bool,
    /// Message describing the result
    pub message: String,
    /// How the process was terminated
    #[serde(default)]
    pub termination: Option<TerminationType>,
}

/// How a process was terminated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminationType {
    /// Graceful shutdown via SIGTERM
    Graceful,
    /// Forced shutdown via SIGKILL
    Forced,
    /// Process was already stopped
    AlreadyStopped,
}

// ============================================================================
// Orchestrator Mode Protocol Types (Phase 2.5e)
// ============================================================================

use crate::metrics::BenchmarkResult;

/// Request to start a benchmark job on the orchestrator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkRequest {
    /// Fly.io app name for the pool
    pub app: String,
    /// Machine name to use as server
    pub server_machine: String,
    /// URL to download server binary (presigned Tigris URL)
    pub server_binary_url: String,
    /// Original binary filename
    pub server_binary_name: String,
    /// Port the server binary listens on
    pub server_port: u16,
    /// Environment variables for the server
    #[serde(default)]
    pub server_env: HashMap<String, String>,
    /// Arguments to pass to the server binary
    #[serde(default)]
    pub server_args: Vec<String>,
    /// Health check path for the server (e.g., "/health")
    #[serde(default)]
    pub server_health_path: Option<String>,
    /// Machine names to use as clients (if empty, server also acts as client)
    #[serde(default)]
    pub client_machines: Vec<String>,
    /// Workload configuration
    pub workload: WorkloadConfig,
    /// Stop all machines after the benchmark completes
    #[serde(default = "default_stop_after")]
    pub stop_after: bool,
    /// Use private network for inter-machine communication (faster but may not work in all configs)
    #[serde(default)]
    pub use_private_network: bool,
}

fn default_stop_after() -> bool {
    true
}

/// Response from starting a benchmark job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkStartResponse {
    /// Unique job ID for tracking
    pub job_id: String,
    /// Message describing the job status
    pub message: String,
}

/// Response from the job status endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobStatusResponse {
    /// Current job state
    pub state: JobState,
    /// Current phase of execution (if running)
    #[serde(default)]
    pub phase: Option<JobPhase>,
    /// Progress information
    #[serde(default)]
    pub progress: Option<JobProgress>,
    /// Error message if job failed
    #[serde(default)]
    pub error: Option<String>,
}

/// State of a benchmark job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    /// Job is queued but not started
    Pending,
    /// Job is currently executing
    Running,
    /// Job completed successfully
    Complete,
    /// Job failed
    Failed,
}

/// Current phase of job execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    /// Starting machines
    StartingMachines,
    /// Deploying server binary
    DeployingServer,
    /// Running workload
    RunningWorkload,
    /// Stopping machines
    StoppingMachines,
}

impl std::fmt::Display for JobPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobPhase::StartingMachines => write!(f, "Starting machines"),
            JobPhase::DeployingServer => write!(f, "Deploying server"),
            JobPhase::RunningWorkload => write!(f, "Running workload"),
            JobPhase::StoppingMachines => write!(f, "Stopping machines"),
        }
    }
}

/// Progress information for a running job.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JobProgress {
    /// Number of completed steps
    pub completed: u32,
    /// Total number of steps
    pub total: u32,
    /// Human-readable description
    #[serde(default)]
    pub description: Option<String>,
}

/// Response from the result endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResultResponse {
    /// Whether a result is available
    pub available: bool,
    /// The benchmark result (if available)
    #[serde(default)]
    pub result: Option<BenchmarkResult>,
    /// Error message if job failed
    #[serde(default)]
    pub error: Option<String>,
}

// ============================================================================
// Run-Based Lease System (Phase 2.6)
// ============================================================================

/// Request to submit a new run to the queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitRunRequest {
    pub server_regions: Vec<String>,
    pub client_regions: Vec<String>,
    pub server_binary_url: String,
    pub server_port: u16,
    #[serde(default)]
    pub server_env: Vec<(String, String)>,
    #[serde(default)]
    pub server_args: Vec<String>,
    #[serde(default)]
    pub server_health_path: Option<String>,
    pub workload: WorkloadConfig,
}

/// Response from submitting a run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitRunResponse {
    pub run_id: String,
    pub state: String,
}

/// Response from listing runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRunsResponse {
    pub runs: Vec<RunStatusInfo>,
}

/// Information about a run's status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStatusInfo {
    pub id: String,
    pub state: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub error: Option<String>,
}

/// Response from getting a specific run's status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRunStatusResponse {
    pub id: String,
    pub state: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub error: Option<String>,
}

/// Response from getting a run's result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRunResultResponse {
    pub available: bool,
    #[serde(default)]
    pub result: Option<BenchmarkResult>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Response from listing machines in the pool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListMachinesResponse {
    pub machines: Vec<MachineInfo>,
}

/// Information about a machine in the pool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineInfo {
    pub id: String,
    pub name: String,
    pub region: String,
    pub state: String,
    pub private_ip: Option<String>,
}

/// Response from listing active leases.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListLeasesResponse {
    pub leases: Vec<LeaseInfo>,
}

/// Information about an active lease.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaseInfo {
    pub id: String,
    pub run_id: String,
    pub machine_id: String,
    pub role: String,
    pub acquired_at: String,
    pub expires_at: String,
    pub last_heartbeat: Option<String>,
}

// ============================================================================
// Exec Endpoint (for DST - run binary to completion)
// ============================================================================

/// Request to execute a binary and wait for completion.
/// Unlike deploy (which runs as a daemon), exec runs to completion and returns output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecRequest {
    /// Binary as base64 (for small binaries <10MB)
    #[serde(default)]
    pub binary_data: Option<String>,
    /// URL to download binary (for larger binaries)
    #[serde(default)]
    pub binary_url: Option<String>,
    /// Filename for the binary
    pub binary_name: String,
    /// Command-line arguments
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables
    #[serde(default)]
    pub env: std::collections::HashMap<String, String>,
    /// Timeout in seconds (default: 300)
    #[serde(default = "default_exec_timeout")]
    pub timeout_secs: u32,
}

fn default_exec_timeout() -> u32 {
    300
}

/// Response from executing a binary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecResponse {
    /// Whether execution was successful (exit code 0)
    pub success: bool,
    /// Exit code of the process
    pub exit_code: Option<i32>,
    /// Standard output (last 1MB max)
    pub stdout: String,
    /// Standard error (last 1MB max)
    pub stderr: String,
    /// Execution duration in milliseconds
    pub duration_ms: u64,
    /// Error message if execution failed to start
    #[serde(default)]
    pub error: Option<String>,
    /// Path to SQLite database (for DST results replication)
    #[serde(default)]
    pub db_path: Option<String>,
}

impl ExecResponse {
    /// Create a successful response.
    pub fn success(exit_code: i32, stdout: String, stderr: String, duration_ms: u64) -> Self {
        Self {
            success: exit_code == 0,
            exit_code: Some(exit_code),
            stdout,
            stderr,
            duration_ms,
            error: None,
            db_path: None,
        }
    }

    /// Create an error response.
    pub fn error(error: String, duration_ms: u64) -> Self {
        Self {
            success: false,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms,
            error: Some(error),
            db_path: None,
        }
    }
}

// ============================================================================
// Package Execution (for code packages with setup commands)
// ============================================================================

/// Request to execute a code package with setup and run commands.
/// Useful for Python/Node.js benchmarks that need dependency installation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageExecRequest {
    /// Package as base64-encoded tarball (for small packages <10MB)
    #[serde(default)]
    pub package_data: Option<String>,
    /// URL to download package tarball (for larger packages)
    #[serde(default)]
    pub package_url: Option<String>,
    /// Setup commands to run before the main command (e.g., ["pip install .", "npm install"])
    #[serde(default)]
    pub setup_commands: Vec<String>,
    /// The main command to run (e.g., "python -m benchmark run --url :memory:")
    pub run_command: String,
    /// Working directory relative to package root (default: ".")
    #[serde(default)]
    pub workdir: Option<String>,
    /// Environment variables
    #[serde(default)]
    pub env: std::collections::HashMap<String, String>,
    /// Timeout in seconds (default: 300)
    #[serde(default = "default_package_exec_timeout")]
    pub timeout_secs: u32,
}

fn default_package_exec_timeout() -> u32 {
    300
}

/// Response from executing a code package.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageExecResponse {
    /// Whether execution was successful (exit code 0)
    pub success: bool,
    /// Exit code of the main command
    pub exit_code: Option<i32>,
    /// Standard output from the main command (last 1MB max)
    pub stdout: String,
    /// Standard error from the main command (last 1MB max)
    pub stderr: String,
    /// Setup output (combined stdout/stderr from setup commands)
    #[serde(default)]
    pub setup_output: String,
    /// Total execution duration in milliseconds (setup + run)
    pub duration_ms: u64,
    /// Setup duration in milliseconds
    pub setup_duration_ms: u64,
    /// Error message if execution failed
    #[serde(default)]
    pub error: Option<String>,
}

impl PackageExecResponse {
    /// Create a successful response.
    pub fn success(
        exit_code: i32,
        stdout: String,
        stderr: String,
        setup_output: String,
        duration_ms: u64,
        setup_duration_ms: u64,
    ) -> Self {
        Self {
            success: exit_code == 0,
            exit_code: Some(exit_code),
            stdout,
            stderr,
            setup_output,
            duration_ms,
            setup_duration_ms,
            error: None,
        }
    }

    /// Create an error response.
    pub fn error(error: String, duration_ms: u64) -> Self {
        Self {
            success: false,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            setup_output: String::new(),
            duration_ms,
            setup_duration_ms: 0,
            error: Some(error),
        }
    }
}

// ============================================================================
// Machine Registration (for auto-discovery)
// ============================================================================

/// Request to register a runner machine with the orchestrator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterMachineRequest {
    pub id: String,
    pub name: String,
    pub region: String,
    pub private_ip: String,
}

/// Response from machine registration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterMachineResponse {
    pub success: bool,
    pub message: String,
}

// ============================================================================
// SSE Streaming Protocol Types (Phase 4.8)
// ============================================================================

/// Event types for SSE streaming during benchmark execution.
/// Sent from runner to orchestrator/CLI for real-time progress updates.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    /// Progress update with current metrics (sent every 1s)
    Update(StreamUpdate),
    /// Final results when benchmark completes
    Complete(StreamComplete),
    /// Error occurred during benchmark
    Error(StreamError),
}

/// Real-time metrics update during benchmark execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamUpdate {
    /// Elapsed time since benchmark start in milliseconds
    pub elapsed_ms: u64,
    /// Total operations executed so far
    pub total_operations: u64,
    /// Successful operations so far
    pub successful_operations: u64,
    /// Failed operations so far
    pub failed_operations: u64,
    /// Current throughput (ops/sec over last interval)
    pub current_throughput_ops_sec: f64,
    /// Current p50 latency in milliseconds
    pub latency_p50_ms: f64,
    /// Current p95 latency in milliseconds
    pub latency_p95_ms: f64,
    /// Current p99 latency in milliseconds
    pub latency_p99_ms: f64,
    /// Region this runner is in
    pub region: String,
    /// Client/runner name for identification
    pub client_name: String,
}

/// Final benchmark completion event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamComplete {
    /// Full workload metrics
    pub metrics: WorkloadMetrics,
    /// Region this runner is in
    pub region: String,
    /// Client/runner name
    pub client_name: String,
    /// Total duration in milliseconds
    pub duration_ms: u64,
}

/// Error event during benchmark execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamError {
    /// Error message
    pub error: String,
    /// Region this runner is in
    pub region: String,
    /// Client/runner name
    pub client_name: String,
    /// Elapsed time when error occurred
    pub elapsed_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HttpMethod, Operation, Protocol};
    use std::time::Duration;

    #[test]
    fn test_run_request_serialization() {
        let request = RunRequest {
            target: "https://example.fly.dev".to_string(),
            workload: WorkloadConfig {
                protocol: Protocol::Http,
                duration: Duration::from_secs(60),
                rate_per_client: 100,
                connections_per_client: 1,
                operations: vec![Operation {
                    name: "get".to_string(),
                    method: HttpMethod::GET,
                    path: "/".to_string(),
                    body: None,
                    headers: Default::default(),
                    send: None,
                    expect: None,
                    expect_pattern: None,
                    weight: 1,
                }],
                framing: Default::default(),
            },
        };

        let json = serde_json::to_string(&request).unwrap();
        let parsed: RunRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.target, request.target);
    }

    #[test]
    fn test_run_response_success() {
        let metrics = WorkloadMetrics::default();
        let response = RunResponse::success(metrics, "iad".to_string(), "client-us".to_string());
        assert!(response.metrics.is_some());
        assert!(response.error.is_none());
        assert_eq!(response.region, "iad");
    }

    #[test]
    fn test_run_response_error() {
        let response =
            RunResponse::error("connection failed".to_string(), "fra".to_string(), "client-eu".to_string());
        assert!(response.metrics.is_none());
        assert!(response.error.is_some());
        assert_eq!(response.error.unwrap(), "connection failed");
    }

    #[test]
    fn test_deploy_request_serialization() {
        let request = DeployRequest {
            binary_data: Some("YmluYXJ5IGRhdGE=".to_string()),
            binary_url: None,
            binary_name: "my-server".to_string(),
            port: 8080,
            env: HashMap::from([("RUST_LOG".to_string(), "info".to_string())]),
            args: vec!["--workers".to_string(), "4".to_string()],
            health_path: Some("/health".to_string()),
            health_timeout_secs: Some(30),
        };

        let json = serde_json::to_string(&request).unwrap();
        let parsed: DeployRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.binary_name, "my-server");
        assert_eq!(parsed.port, 8080);
        assert_eq!(parsed.args.len(), 2);
    }

    #[test]
    fn test_deploy_request_minimal() {
        // Test that optional fields can be omitted
        let json = r#"{"binary_name": "test", "port": 8080}"#;
        let parsed: DeployRequest = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.binary_name, "test");
        assert!(parsed.binary_data.is_none());
        assert!(parsed.env.is_empty());
        assert!(parsed.args.is_empty());
    }

    #[test]
    fn test_deploy_response_ready() {
        let response = DeployResponse::ready(1234, 500, true);
        assert_eq!(response.status, DeployStatus::Ready);
        assert_eq!(response.pid, Some(1234));
        assert!(response.health_check_passed);
        assert!(response.error.is_none());
    }

    #[test]
    fn test_deploy_response_failed() {
        let response = DeployResponse::failed("binary not found".to_string(), 100);
        assert_eq!(response.status, DeployStatus::Failed);
        assert!(response.pid.is_none());
        assert!(!response.health_check_passed);
        assert_eq!(response.error.unwrap(), "binary not found");
    }

    #[test]
    fn test_status_response_serialization() {
        let response = StatusResponse {
            runner_version: "0.2.0".to_string(),
            region: "iad".to_string(),
            machine_id: "abc123".to_string(),
            machine_name: "iad-sm".to_string(),
            current_process: Some(ProcessInfo {
                binary_name: "my-server".to_string(),
                pid: 1234,
                port: 8080,
                started_at: Utc::now(),
                status: ProcessStatus::Running,
            }),
            uptime_secs: 3600,
        };

        let json = serde_json::to_string(&response).unwrap();
        let parsed: StatusResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.region, "iad");
        assert!(parsed.current_process.is_some());
    }

    #[test]
    fn test_stop_request_default() {
        let request = StopRequest::default();
        assert_eq!(request.timeout_secs, Some(10));
    }

    #[test]
    fn test_process_status_serialization() {
        // Test Running
        let status = ProcessStatus::Running;
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, r#""running""#);

        // Test Crashed with exit code
        let status = ProcessStatus::Crashed { exit_code: 1 };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("crashed"));
        assert!(json.contains("exit_code"));
    }

    #[test]
    fn test_stream_event_update_serialization() {
        let update = StreamUpdate {
            elapsed_ms: 5000,
            total_operations: 500,
            successful_operations: 495,
            failed_operations: 5,
            current_throughput_ops_sec: 100.0,
            latency_p50_ms: 2.5,
            latency_p95_ms: 10.0,
            latency_p99_ms: 25.0,
            region: "iad".to_string(),
            client_name: "runner-iad-0".to_string(),
        };
        let event = StreamEvent::Update(update);
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains(r#""type":"update""#));
        assert!(json.contains(r#""elapsed_ms":5000"#));
        assert!(json.contains(r#""region":"iad""#));
    }

    #[test]
    fn test_stream_event_complete_serialization() {
        let metrics = WorkloadMetrics::default();
        let complete = StreamComplete {
            metrics,
            region: "fra".to_string(),
            client_name: "runner-fra-0".to_string(),
            duration_ms: 60000,
        };
        let event = StreamEvent::Complete(complete);
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains(r#""type":"complete""#));
        assert!(json.contains(r#""duration_ms":60000"#));
    }

    #[test]
    fn test_stream_event_error_serialization() {
        let error = StreamError {
            error: "connection timeout".to_string(),
            region: "nrt".to_string(),
            client_name: "runner-nrt-0".to_string(),
            elapsed_ms: 30000,
        };
        let event = StreamEvent::Error(error);
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains(r#""type":"error""#));
        assert!(json.contains(r#""error":"connection timeout""#));
    }
}
