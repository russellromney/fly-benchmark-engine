//! HTTP server for benchmark client and runner modes.

use axum::{
    extract::State,
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    routing::{delete, get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use chrono::{DateTime, Utc};
use futures::stream::Stream;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::sync::Mutex;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt;

use crate::config::Protocol;
use crate::workload::http::HttpDriver;
use crate::workload::tcp::TcpDriver;
use crate::workload::WorkloadDriver;

use super::protocol::{
    DeployRequest, DeployResponse, ProcessInfo, ProcessStatus, RunRequest, RunResponse,
    StatusResponse, StopRequest, StopResponse, StreamEvent, TerminationType,
};

/// Shared state for the client server (benchmark client mode).
#[derive(Clone)]
struct ClientState {
    /// Region this client is running in (from FLY_REGION env var)
    region: String,
    /// Client name (from FLY_MACHINE_ID or configured)
    client_name: String,
}

/// Run the benchmark client HTTP server (original Phase 2 mode).
pub async fn run_client_server(port: u16) -> anyhow::Result<()> {
    // Get region from Fly.io environment or default
    let region = std::env::var("FLY_REGION").unwrap_or_else(|_| "local".to_string());
    let client_name = std::env::var("FLY_MACHINE_ID")
        .or_else(|_| std::env::var("FLY_ALLOC_ID"))
        .unwrap_or_else(|_| "client".to_string());

    let state = ClientState {
        region: region.clone(),
        client_name: client_name.clone(),
    };

    let app = Router::new()
        .route("/health", get(client_health_handler))
        .route("/run", post(run_handler))
        .with_state(Arc::new(state));

    let addr = format!("[::]:{}", port);
    tracing::info!(
        addr = %addr,
        region = %region,
        client = %client_name,
        "Starting benchmark client server"
    );

    let listener = TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Health check endpoint for client mode.
async fn client_health_handler(State(state): State<Arc<ClientState>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "healthy",
        "region": state.region,
        "client": state.client_name
    }))
}

/// Run workload endpoint (used by both client and runner modes).
async fn run_handler(
    State(state): State<Arc<ClientState>>,
    Json(request): Json<RunRequest>,
) -> (StatusCode, Json<RunResponse>) {
    tracing::info!(
        target = %request.target,
        duration = ?request.workload.duration,
        rate = %request.workload.rate_per_client,
        protocol = ?request.workload.protocol,
        "Running workload"
    );

    let result = match request.workload.protocol {
        Protocol::Http => {
            let driver = HttpDriver::new();
            driver.run(&request.target, &request.workload).await
        }
        Protocol::Tcp => {
            let driver = TcpDriver::new();
            driver.run(&request.target, &request.workload).await
        }
    };

    match result {
        Ok(metrics) => {
            tracing::info!(
                total_ops = metrics.total_operations,
                success_rate = %format!("{:.2}%", metrics.success_rate * 100.0),
                p50_ms = %format!("{:.2}", metrics.latency_p50_ms),
                "Workload completed"
            );

            (
                StatusCode::OK,
                Json(RunResponse::success(
                    metrics,
                    state.region.clone(),
                    state.client_name.clone(),
                )),
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "Workload failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RunResponse::error(
                    e.to_string(),
                    state.region.clone(),
                    state.client_name.clone(),
                )),
            )
        }
    }
}

// ============================================================================
// Runner Mode (Phase 2.5)
// ============================================================================

/// Information about a managed child process.
struct ManagedProcess {
    /// The child process handle
    child: Child,
    /// Binary name
    binary_name: String,
    /// Port it's listening on
    port: u16,
    /// When it was started
    started_at: DateTime<Utc>,
    /// Path to the binary file
    binary_path: String,
}

/// Shared state for the runner server.
struct RunnerState {
    /// Region this runner is in
    region: String,
    /// Machine ID
    machine_id: String,
    /// Machine name
    machine_name: String,
    /// When the runner started
    started_at: Instant,
    /// Currently managed process
    current_process: Mutex<Option<ManagedProcess>>,
}

/// Run the benchmark runner HTTP server (Phase 2.5 mode).
///
/// The runner can accept binary deployments and manage child processes,
/// in addition to the workload execution from client mode.
pub async fn run_runner_server(port: u16) -> anyhow::Result<()> {
    let region = std::env::var("FLY_REGION").unwrap_or_else(|_| "local".to_string());
    let machine_id = std::env::var("FLY_MACHINE_ID").unwrap_or_else(|_| "local".to_string());
    let machine_name =
        std::env::var("FLY_ALLOC_ID").unwrap_or_else(|_| machine_id.clone());

    let state = Arc::new(RunnerState {
        region: region.clone(),
        machine_id: machine_id.clone(),
        machine_name: machine_name.clone(),
        started_at: Instant::now(),
        current_process: Mutex::new(None),
    });

    let app = Router::new()
        .route("/health", get(runner_health_handler))
        .route("/status", get(status_handler))
        .route("/deploy", post(deploy_handler))
        .route("/stop", post(stop_handler))
        .route("/kill", post(kill_handler))
        .route("/run", post(runner_run_handler))
        .route("/run/stream", post(runner_run_stream_handler))
        .route("/exec", post(exec_handler))
        .route("/package-exec", post(package_exec_handler))
        .with_state(state);

    let addr = format!("[::]:{}", port);
    tracing::info!(
        addr = %addr,
        region = %region,
        machine_id = %machine_id,
        "Starting benchmark runner server"
    );

    let listener = TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Health check endpoint for runner mode.
async fn runner_health_handler(
    State(state): State<Arc<RunnerState>>,
) -> Json<serde_json::Value> {
    let process_guard = state.current_process.lock().await;
    let has_process = process_guard.is_some();
    drop(process_guard);

    Json(serde_json::json!({
        "status": "healthy",
        "mode": "runner",
        "region": state.region,
        "machine_id": state.machine_id,
        "has_process": has_process
    }))
}

/// Status endpoint - returns detailed runner and process status.
async fn status_handler(State(state): State<Arc<RunnerState>>) -> Json<StatusResponse> {
    let uptime_secs = state.started_at.elapsed().as_secs();

    let process_guard = state.current_process.lock().await;
    let current_process = if let Some(ref managed) = *process_guard {
        // Check if process is still running
        let status = check_process_status(&managed.child).await;
        Some(ProcessInfo {
            binary_name: managed.binary_name.clone(),
            pid: managed.child.id().unwrap_or(0),
            port: managed.port,
            started_at: managed.started_at,
            status,
        })
    } else {
        None
    };
    drop(process_guard);

    Json(StatusResponse {
        runner_version: env!("CARGO_PKG_VERSION").to_string(),
        region: state.region.clone(),
        machine_id: state.machine_id.clone(),
        machine_name: state.machine_name.clone(),
        current_process,
        uptime_secs,
    })
}

/// Check the status of a child process without blocking.
async fn check_process_status(child: &Child) -> ProcessStatus {
    // Try to get process ID - if None, process has likely exited
    if child.id().is_none() {
        return ProcessStatus::Stopped;
    }
    // Process still has a PID, assume running
    // Note: A more robust check would use try_wait(), but that requires &mut
    ProcessStatus::Running
}

/// Deploy endpoint - deploy and run a binary.
async fn deploy_handler(
    State(state): State<Arc<RunnerState>>,
    Json(request): Json<DeployRequest>,
) -> (StatusCode, Json<DeployResponse>) {
    let start = Instant::now();

    tracing::info!(
        binary_name = %request.binary_name,
        port = %request.port,
        has_data = %request.binary_data.is_some(),
        has_url = %request.binary_url.is_some(),
        "Deploying binary"
    );

    // 1. Kill existing process
    {
        let mut process_guard = state.current_process.lock().await;
        if let Some(mut managed) = process_guard.take() {
            tracing::info!(pid = ?managed.child.id(), "Killing existing process");
            let _ = managed.child.kill().await;
            let _ = managed.child.wait().await;
            // Clean up old binary
            let _ = tokio::fs::remove_file(&managed.binary_path).await;
        }
    }

    // 2. Get binary bytes
    let binary_bytes = match get_binary_bytes(&request).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let startup_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to get binary bytes");
            return (
                StatusCode::BAD_REQUEST,
                Json(DeployResponse::failed(e.to_string(), startup_ms)),
            );
        }
    };

    // 3. Write to temp file
    let binary_path = format!("/tmp/{}", request.binary_name);
    if let Err(e) = tokio::fs::write(&binary_path, &binary_bytes).await {
        let startup_ms = start.elapsed().as_millis() as u64;
        tracing::error!(error = %e, path = %binary_path, "Failed to write binary");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(DeployResponse::failed(
                format!("Failed to write binary: {}", e),
                startup_ms,
            )),
        );
    }

    // 4. Make executable (Unix only)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) =
            tokio::fs::set_permissions(&binary_path, std::fs::Permissions::from_mode(0o755)).await
        {
            let startup_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to set executable permissions");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(DeployResponse::failed(
                    format!("Failed to set permissions: {}", e),
                    startup_ms,
                )),
            );
        }
    }

    // 5. Spawn process
    let mut command = tokio::process::Command::new(&binary_path);
    command.args(&request.args);
    command.envs(&request.env);
    // Redirect stdout/stderr to avoid blocking
    command.stdout(std::process::Stdio::null());
    command.stderr(std::process::Stdio::null());

    let child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let startup_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to spawn process");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(DeployResponse::failed(
                    format!("Failed to spawn process: {}", e),
                    startup_ms,
                )),
            );
        }
    };

    let pid = child.id().unwrap_or(0);
    tracing::info!(pid = %pid, "Process spawned");

    // Store the managed process
    let managed = ManagedProcess {
        child,
        binary_name: request.binary_name.clone(),
        port: request.port,
        started_at: Utc::now(),
        binary_path: binary_path.clone(),
    };

    {
        let mut process_guard = state.current_process.lock().await;
        *process_guard = Some(managed);
    }

    // 6. Health check (if path provided)
    let health_check_passed = if let Some(ref health_path) = request.health_path {
        let timeout_secs = request.health_timeout_secs.unwrap_or(30);
        let url = format!("http://127.0.0.1:{}{}", request.port, health_path);
        tracing::info!(url = %url, timeout = %timeout_secs, "Running health check");

        match wait_for_health(&url, timeout_secs).await {
            Ok(()) => {
                tracing::info!("Health check passed");
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "Health check failed");
                false
            }
        }
    } else {
        // No health check configured - give process a moment to start
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        true
    };

    let startup_ms = start.elapsed().as_millis() as u64;

    (
        StatusCode::OK,
        Json(DeployResponse::ready(pid, startup_ms, health_check_passed)),
    )
}

/// Get binary bytes from request (base64 or URL).
async fn get_binary_bytes(request: &DeployRequest) -> anyhow::Result<Vec<u8>> {
    if let Some(ref data) = request.binary_data {
        // Decode base64
        let bytes = BASE64
            .decode(data)
            .map_err(|e| anyhow::anyhow!("Invalid base64: {}", e))?;
        Ok(bytes)
    } else if let Some(ref url) = request.binary_url {
        // Download from URL
        let response = reqwest::get(url)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to download: {}", e))?;

        if !response.status().is_success() {
            return Err(anyhow::anyhow!(
                "Download failed with status: {}",
                response.status()
            ));
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read response: {}", e))?;
        Ok(bytes.to_vec())
    } else {
        Err(anyhow::anyhow!(
            "Either binary_data or binary_url must be provided"
        ))
    }
}

/// Wait for a health check endpoint to respond.
async fn wait_for_health(url: &str, timeout_secs: u32) -> anyhow::Result<()> {
    let client = reqwest::Client::new();
    let deadline = Instant::now() + std::time::Duration::from_secs(timeout_secs as u64);
    let mut attempts = 0;

    while Instant::now() < deadline {
        attempts += 1;
        match client.get(url).send().await {
            Ok(response) if response.status().is_success() => {
                tracing::debug!(attempts = %attempts, "Health check succeeded");
                return Ok(());
            }
            Ok(response) => {
                tracing::debug!(
                    status = %response.status(),
                    attempt = %attempts,
                    "Health check returned non-success"
                );
            }
            Err(e) => {
                tracing::debug!(
                    error = %e,
                    attempt = %attempts,
                    "Health check request failed"
                );
            }
        }

        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }

    Err(anyhow::anyhow!(
        "Health check timed out after {} attempts",
        attempts
    ))
}

/// Stop endpoint - gracefully stop the current process.
async fn stop_handler(
    State(state): State<Arc<RunnerState>>,
    Json(request): Json<StopRequest>,
) -> (StatusCode, Json<StopResponse>) {
    let timeout_secs = request.timeout_secs.unwrap_or(10);

    let mut process_guard = state.current_process.lock().await;

    if let Some(mut managed) = process_guard.take() {
        let pid = managed.child.id();
        tracing::info!(pid = ?pid, timeout = %timeout_secs, "Stopping process");

        // Try graceful shutdown first (SIGTERM on Unix)
        #[cfg(unix)]
        {
            use nix::sys::signal::{kill, Signal};
            use nix::unistd::Pid;

            if let Some(pid) = pid {
                let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
            }
        }

        // Wait for process to exit gracefully
        let graceful = tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs as u64),
            managed.child.wait(),
        )
        .await;

        let termination = match graceful {
            Ok(Ok(_)) => {
                tracing::info!("Process stopped gracefully");
                TerminationType::Graceful
            }
            _ => {
                // Force kill
                tracing::warn!("Process did not stop gracefully, sending SIGKILL");
                let _ = managed.child.kill().await;
                let _ = managed.child.wait().await;
                TerminationType::Forced
            }
        };

        // Clean up binary
        let _ = tokio::fs::remove_file(&managed.binary_path).await;

        drop(process_guard);

        (
            StatusCode::OK,
            Json(StopResponse {
                success: true,
                message: "Process stopped".to_string(),
                termination: Some(termination),
            }),
        )
    } else {
        drop(process_guard);

        (
            StatusCode::OK,
            Json(StopResponse {
                success: true,
                message: "No process running".to_string(),
                termination: Some(TerminationType::AlreadyStopped),
            }),
        )
    }
}

/// Kill endpoint - immediately SIGKILL the current process.
async fn kill_handler(
    State(state): State<Arc<RunnerState>>,
) -> (StatusCode, Json<StopResponse>) {
    let mut process_guard = state.current_process.lock().await;

    if let Some(mut managed) = process_guard.take() {
        let pid = managed.child.id();
        tracing::info!(pid = ?pid, "Killing process immediately with SIGKILL");

        // Send SIGKILL immediately
        let _ = managed.child.kill().await;
        let _ = managed.child.wait().await;

        // Clean up binary
        let _ = tokio::fs::remove_file(&managed.binary_path).await;

        drop(process_guard);

        (
            StatusCode::OK,
            Json(StopResponse {
                success: true,
                message: "Process killed".to_string(),
                termination: Some(TerminationType::Forced),
            }),
        )
    } else {
        drop(process_guard);

        (
            StatusCode::OK,
            Json(StopResponse {
                success: true,
                message: "No process running".to_string(),
                termination: Some(TerminationType::AlreadyStopped),
            }),
        )
    }
}

/// Run workload endpoint for runner mode.
async fn runner_run_handler(
    State(state): State<Arc<RunnerState>>,
    Json(request): Json<RunRequest>,
) -> (StatusCode, Json<RunResponse>) {
    tracing::info!(
        target = %request.target,
        duration = ?request.workload.duration,
        rate = %request.workload.rate_per_client,
        "Running workload"
    );

    let driver = HttpDriver::new();

    match driver.run(&request.target, &request.workload).await {
        Ok(metrics) => {
            tracing::info!(
                total_ops = metrics.total_operations,
                success_rate = %format!("{:.2}%", metrics.success_rate * 100.0),
                p50_ms = %format!("{:.2}", metrics.latency_p50_ms),
                "Workload completed"
            );

            (
                StatusCode::OK,
                Json(RunResponse::success(
                    metrics,
                    state.region.clone(),
                    state.machine_id.clone(),
                )),
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "Workload failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RunResponse::error(
                    e.to_string(),
                    state.region.clone(),
                    state.machine_id.clone(),
                )),
            )
        }
    }
}

/// SSE streaming endpoint for workload execution.
/// Returns real-time progress updates as Server-Sent Events.
async fn runner_run_stream_handler(
    State(state): State<Arc<RunnerState>>,
    Json(request): Json<RunRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    tracing::info!(
        target = %request.target,
        duration = ?request.workload.duration,
        rate = %request.workload.rate_per_client,
        protocol = ?request.workload.protocol,
        "Running workload with SSE streaming"
    );

    // Create channel for streaming events
    let (tx, rx) = tokio::sync::mpsc::channel::<StreamEvent>(32);

    let region = state.region.clone();
    let client_name = state.machine_id.clone();
    let target = request.target.clone();
    let workload = request.workload.clone();

    // Spawn the workload execution in the background
    tokio::spawn(async move {
        let result = match workload.protocol {
            Protocol::Http => {
                let driver = HttpDriver::new();
                driver
                    .run_streaming(&target, &workload, tx.clone(), region.clone(), client_name.clone())
                    .await
            }
            Protocol::Tcp => {
                let driver = TcpDriver::new();
                driver
                    .run_streaming(&target, &workload, tx.clone(), region.clone(), client_name.clone())
                    .await
            }
        };

        if let Err(e) = result {
            tracing::error!(error = %e, "Streaming workload failed");
            // Error event is sent inside run_streaming, but we log here for visibility
        }
    });

    // Convert the channel receiver to an SSE stream
    let stream = ReceiverStream::new(rx).map(|event| {
        let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
        Ok(Event::default().data(data))
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ============================================================================
// Exec Endpoint (for DST - run binary to completion)
// ============================================================================

use super::protocol::{ExecRequest, ExecResponse, PackageExecRequest, PackageExecResponse};

/// Execute a binary and wait for it to complete.
/// Unlike deploy (which runs as a daemon), this runs the binary to completion and returns output.
async fn exec_handler(
    State(_state): State<Arc<RunnerState>>,
    Json(request): Json<ExecRequest>,
) -> (StatusCode, Json<ExecResponse>) {
    let start = Instant::now();

    tracing::info!(
        binary_name = %request.binary_name,
        args = ?request.args,
        timeout = %request.timeout_secs,
        "Executing binary"
    );

    // 1. Get binary bytes
    let binary_bytes = match get_exec_binary_bytes(&request).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let duration_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to get binary bytes");
            return (
                StatusCode::BAD_REQUEST,
                Json(ExecResponse::error(e.to_string(), duration_ms)),
            );
        }
    };

    // 2. Write to temp file
    let binary_path = format!("/tmp/exec_{}", request.binary_name);
    if let Err(e) = tokio::fs::write(&binary_path, &binary_bytes).await {
        let duration_ms = start.elapsed().as_millis() as u64;
        tracing::error!(error = %e, path = %binary_path, "Failed to write binary");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ExecResponse::error(format!("Failed to write binary: {}", e), duration_ms)),
        );
    }

    // 3. Make executable (Unix only)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) =
            tokio::fs::set_permissions(&binary_path, std::fs::Permissions::from_mode(0o755)).await
        {
            let duration_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to set executable permissions");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ExecResponse::error(format!("Failed to set permissions: {}", e), duration_ms)),
            );
        }
    }

    // 4. Check if Litestream replication should be enabled
    let use_litestream = request.env.contains_key("RUN_ID")
        && request.env.contains_key("LITESTREAM_BUCKET");

    let (db_path, litestream_child) = if use_litestream {
        let run_id = request.env.get("RUN_ID").unwrap();
        let machine_id = request.env.get("MACHINE_ID")
            .cloned()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        let db_path = format!("/tmp/dst_{}.db", run_id);

        tracing::info!(
            run_id = %run_id,
            machine_id = %machine_id,
            db_path = %db_path,
            "Starting Litestream for DST result replication"
        );

        // Start Litestream
        let mut litestream_cmd = tokio::process::Command::new("litestream");
        litestream_cmd.args(&["replicate", "-config", "/etc/litestream.yml"]);
        litestream_cmd.env("RUN_ID", run_id);
        litestream_cmd.env("MACHINE_ID", &machine_id);

        // Pass through S3 credentials
        for key in &["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "LITESTREAM_BUCKET", "LITESTREAM_ENDPOINT"] {
            if let Some(val) = request.env.get(*key) {
                litestream_cmd.env(key, val);
            }
        }

        litestream_cmd.stdout(std::process::Stdio::null());
        litestream_cmd.stderr(std::process::Stdio::null());

        let litestream_child = match litestream_cmd.spawn() {
            Ok(child) => {
                tracing::info!(pid = ?child.id(), "Litestream started");
                Some(child)
            }
            Err(e) => {
                tracing::warn!(error = %e, "Failed to start Litestream, continuing without replication");
                None
            }
        };

        (Some(db_path), litestream_child)
    } else {
        (None, None)
    };

    // 5. Spawn process and capture output
    let mut command = tokio::process::Command::new(&binary_path);

    // Add --db-path if using Litestream
    let mut args = request.args.clone();
    if let Some(ref path) = db_path {
        args.push("--db-path".to_string());
        args.push(path.clone());
    }

    command.args(&args);
    command.envs(&request.env);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());

    let child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let duration_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to spawn process");
            // Clean up binary
            let _ = tokio::fs::remove_file(&binary_path).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ExecResponse::error(format!("Failed to spawn process: {}", e), duration_ms)),
            );
        }
    };

    tracing::info!(pid = ?child.id(), "Process spawned, waiting for completion");

    // 6. Wait for completion with timeout
    let timeout = std::time::Duration::from_secs(request.timeout_secs as u64);
    let result = tokio::time::timeout(timeout, child.wait_with_output()).await;

    // Clean up binary
    let _ = tokio::fs::remove_file(&binary_path).await;

    // Wait for Litestream to finish replication and clean up
    if let Some(mut litestream) = litestream_child {
        tracing::info!("Waiting for Litestream to finish replication");
        tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;

        // Kill Litestream
        if let Err(e) = litestream.kill().await {
            tracing::warn!(error = %e, "Failed to kill Litestream process");
        } else {
            tracing::info!("Litestream stopped");
        }
    }

    let duration_ms = start.elapsed().as_millis() as u64;

    match result {
        Ok(Ok(output)) => {
            let exit_code = output.status.code().unwrap_or(-1);

            // Limit output size to 2MB each (keep BEGINNING for JSON summary)
            let max_output = 2 * 1024 * 1024;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);

            // Keep the beginning of stdout (contains metadata + summary for DST JSON)
            let stdout_truncated = if stdout.len() > max_output {
                format!("{}\n...[truncated {} bytes]...", &stdout[..max_output], stdout.len() - max_output)
            } else {
                stdout.to_string()
            };

            let stderr_truncated = if stderr.len() > max_output {
                format!("{}\n...[truncated]...", &stderr[..max_output])
            } else {
                stderr.to_string()
            };

            tracing::info!(
                exit_code = %exit_code,
                stdout_len = %stdout.len(),
                stderr_len = %stderr.len(),
                duration_ms = %duration_ms,
                "Process completed"
            );

            let mut response = ExecResponse::success(exit_code, stdout_truncated, stderr_truncated, duration_ms);
            response.db_path = db_path.clone();

            (
                StatusCode::OK,
                Json(response),
            )
        }
        Ok(Err(e)) => {
            tracing::error!(error = %e, "Process wait failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ExecResponse::error(format!("Process wait failed: {}", e), duration_ms)),
            )
        }
        Err(_) => {
            tracing::error!(timeout_secs = %request.timeout_secs, "Process timed out");
            (
                StatusCode::REQUEST_TIMEOUT,
                Json(ExecResponse::error(
                    format!("Process timed out after {}s", request.timeout_secs),
                    duration_ms,
                )),
            )
        }
    }
}

/// Get binary bytes from exec request (base64 or URL).
async fn get_exec_binary_bytes(request: &ExecRequest) -> anyhow::Result<Vec<u8>> {
    if let Some(ref data) = request.binary_data {
        // Decode base64
        let bytes = BASE64
            .decode(data)
            .map_err(|e| anyhow::anyhow!("Invalid base64: {}", e))?;
        Ok(bytes)
    } else if let Some(ref url) = request.binary_url {
        // Download from URL
        let response = reqwest::get(url)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to download: {}", e))?;

        if !response.status().is_success() {
            return Err(anyhow::anyhow!(
                "Download failed with status: {}",
                response.status()
            ));
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read response: {}", e))?;
        Ok(bytes.to_vec())
    } else {
        Err(anyhow::anyhow!(
            "Either binary_data or binary_url must be provided"
        ))
    }
}

// ============================================================================
// Package Execution (for code packages with setup commands)
// ============================================================================

/// Execute a code package with setup commands and a run command.
/// Useful for Python/Node.js benchmarks that need dependency installation.
async fn package_exec_handler(
    State(_state): State<Arc<RunnerState>>,
    Json(request): Json<PackageExecRequest>,
) -> (StatusCode, Json<PackageExecResponse>) {
    let start = Instant::now();

    tracing::info!(
        setup_commands = ?request.setup_commands,
        run_command = %request.run_command,
        timeout = %request.timeout_secs,
        "Executing code package"
    );

    // 1. Get package bytes
    let package_bytes = match get_package_bytes(&request).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let duration_ms = start.elapsed().as_millis() as u64;
            tracing::error!(error = %e, "Failed to get package bytes");
            return (
                StatusCode::BAD_REQUEST,
                Json(PackageExecResponse::error(e.to_string(), duration_ms)),
            );
        }
    };

    // 2. Create temp directory and extract package
    let package_dir = format!("/tmp/package_{}", uuid::Uuid::new_v4());
    if let Err(e) = tokio::fs::create_dir_all(&package_dir).await {
        let duration_ms = start.elapsed().as_millis() as u64;
        tracing::error!(error = %e, "Failed to create package directory");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(PackageExecResponse::error(format!("Failed to create directory: {}", e), duration_ms)),
        );
    }

    // 3. Extract tarball
    if let Err(e) = extract_tarball(&package_bytes, &package_dir).await {
        let duration_ms = start.elapsed().as_millis() as u64;
        let _ = tokio::fs::remove_dir_all(&package_dir).await;
        tracing::error!(error = %e, "Failed to extract package");
        return (
            StatusCode::BAD_REQUEST,
            Json(PackageExecResponse::error(format!("Failed to extract: {}", e), duration_ms)),
        );
    }

    // 4. Determine working directory
    let workdir = if let Some(ref wd) = request.workdir {
        format!("{}/{}", package_dir, wd)
    } else {
        // Check if there's a single top-level directory
        match find_package_root(&package_dir).await {
            Ok(root) => root,
            Err(_) => package_dir.clone(),
        }
    };

    tracing::info!(workdir = %workdir, "Package extracted");

    // 5. Run setup commands
    let setup_start = Instant::now();
    let mut setup_output = String::new();

    for cmd in &request.setup_commands {
        tracing::info!(command = %cmd, "Running setup command");

        let output = match run_shell_command(cmd, &workdir, &request.env, 120).await {
            Ok(output) => output,
            Err(e) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                let _ = tokio::fs::remove_dir_all(&package_dir).await;
                tracing::error!(error = %e, command = %cmd, "Setup command failed");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(PackageExecResponse::error(
                        format!("Setup command '{}' failed: {}", cmd, e),
                        duration_ms,
                    )),
                );
            }
        };

        setup_output.push_str(&format!("$ {}\n{}\n", cmd, output));

        if !output.is_empty() {
            tracing::debug!(output = %output, "Setup command output");
        }
    }

    let setup_duration_ms = setup_start.elapsed().as_millis() as u64;
    tracing::info!(setup_duration_ms = %setup_duration_ms, "Setup completed");

    // 6. Run main command
    tracing::info!(command = %request.run_command, "Running main command");

    let timeout_remaining = request.timeout_secs.saturating_sub((setup_duration_ms / 1000) as u32);
    let result = run_shell_command_with_output(
        &request.run_command,
        &workdir,
        &request.env,
        timeout_remaining,
    )
    .await;

    // 7. Cleanup
    let _ = tokio::fs::remove_dir_all(&package_dir).await;

    let duration_ms = start.elapsed().as_millis() as u64;

    match result {
        Ok((exit_code, stdout, stderr)) => {
            tracing::info!(
                exit_code = %exit_code,
                stdout_len = %stdout.len(),
                stderr_len = %stderr.len(),
                "Package execution completed"
            );
            (
                StatusCode::OK,
                Json(PackageExecResponse::success(
                    exit_code,
                    stdout,
                    stderr,
                    setup_output,
                    duration_ms,
                    setup_duration_ms,
                )),
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "Main command failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(PackageExecResponse::error(e.to_string(), duration_ms)),
            )
        }
    }
}

/// Get package bytes from request (base64 or URL).
async fn get_package_bytes(request: &PackageExecRequest) -> anyhow::Result<Vec<u8>> {
    if let Some(ref data) = request.package_data {
        let bytes = BASE64
            .decode(data)
            .map_err(|e| anyhow::anyhow!("Invalid base64: {}", e))?;
        Ok(bytes)
    } else if let Some(ref url) = request.package_url {
        let response = reqwest::get(url)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to download: {}", e))?;

        if !response.status().is_success() {
            return Err(anyhow::anyhow!(
                "Download failed with status: {}",
                response.status()
            ));
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read response: {}", e))?;
        Ok(bytes.to_vec())
    } else {
        Err(anyhow::anyhow!(
            "Either package_data or package_url must be provided"
        ))
    }
}

/// Extract a tarball to a directory.
async fn extract_tarball(data: &[u8], dest: &str) -> anyhow::Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;
    use std::io::Cursor;

    let cursor = Cursor::new(data);
    let decoder = GzDecoder::new(cursor);
    let mut archive = Archive::new(decoder);

    archive
        .unpack(dest)
        .map_err(|e| anyhow::anyhow!("Failed to extract tarball: {}", e))?;

    Ok(())
}

/// Find the package root directory (handles tarballs with a single top-level dir).
async fn find_package_root(dir: &str) -> anyhow::Result<String> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut first_entry: Option<String> = None;
    let mut count = 0;

    while let Some(entry) = entries.next_entry().await? {
        count += 1;
        if count == 1 {
            let path = entry.path();
            if path.is_dir() {
                first_entry = Some(path.to_string_lossy().to_string());
            }
        }
    }

    // If there's exactly one directory, use it as root
    if count == 1 {
        if let Some(path) = first_entry {
            return Ok(path);
        }
    }

    Ok(dir.to_string())
}

/// Run a shell command and return combined output.
async fn run_shell_command(
    cmd: &str,
    workdir: &str,
    env: &std::collections::HashMap<String, String>,
    timeout_secs: u32,
) -> anyhow::Result<String> {
    let mut command = tokio::process::Command::new("sh");
    command.args(&["-c", cmd]);
    command.current_dir(workdir);
    command.envs(env);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());

    let child = command.spawn()?;
    let timeout = std::time::Duration::from_secs(timeout_secs as u64);

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            if output.status.success() {
                Ok(format!("{}{}", stdout, stderr))
            } else {
                Err(anyhow::anyhow!(
                    "Command exited with code {:?}: {}{}",
                    output.status.code(),
                    stdout,
                    stderr
                ))
            }
        }
        Ok(Err(e)) => Err(anyhow::anyhow!("Command failed: {}", e)),
        Err(_) => Err(anyhow::anyhow!("Command timed out after {}s", timeout_secs)),
    }
}

/// Run a shell command and return exit code + stdout + stderr separately.
async fn run_shell_command_with_output(
    cmd: &str,
    workdir: &str,
    env: &std::collections::HashMap<String, String>,
    timeout_secs: u32,
) -> anyhow::Result<(i32, String, String)> {
    let mut command = tokio::process::Command::new("sh");
    command.args(&["-c", cmd]);
    command.current_dir(workdir);
    command.envs(env);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());

    let child = command.spawn()?;
    let timeout = std::time::Duration::from_secs(timeout_secs as u64);

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            let exit_code = output.status.code().unwrap_or(-1);
            Ok((exit_code, stdout, stderr))
        }
        Ok(Err(e)) => Err(anyhow::anyhow!("Command failed: {}", e)),
        Err(_) => Err(anyhow::anyhow!("Command timed out after {}s", timeout_secs)),
    }
}

// ============================================================================
// Orchestrator Mode V2 (Phase 2.6 - Run-Based Lease System)
// ============================================================================

use super::protocol::{
    GetRunResultResponse, GetRunStatusResponse, LeaseInfo, ListLeasesResponse, ListMachinesResponse,
    ListRunsResponse, MachineInfo, RunStatusInfo, SubmitRunRequest, SubmitRunResponse,
};
use crate::pool::{Database, LeaseManager, RunQueue};
use axum::extract::Path;
use std::time::Duration as StdDuration;

/// Shared state for the orchestrator server with lease system.
struct OrchestratorStateV2 {
    /// Region this orchestrator is in
    region: String,
    /// Machine ID
    machine_id: String,
    /// When the orchestrator started
    started_at: Instant,
    /// Database connection
    db: Database,
    /// Lease manager
    lease_manager: Arc<LeaseManager>,
    /// Run queue
    run_queue: Arc<RunQueue>,
}

/// Sync machines from Fly API into the database.
///
/// This function queries the Fly API to get the current state of all machines in the runner app
/// and upserts them into the database. This is called on orchestrator startup to ensure the
/// database reflects reality.
async fn sync_machines_from_fly_api(db: &Database, app_name: &str) -> anyhow::Result<()> {
    use std::process::Command;

    tracing::info!("Syncing machines from Fly API for app '{}'", app_name);

    // Use fly CLI to list machines (avoids token auth complexity)
    let output = match Command::new("fly")
        .args(&["machines", "list", "-a", app_name, "--json"])
        .output()
    {
        Ok(output) => output,
        Err(e) => {
            tracing::warn!("Failed to run fly CLI: {} - skipping machine sync", e);
            return Ok(()); // Don't fail startup if we can't sync
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!("Failed to list machines via fly CLI: {} - skipping machine sync", stderr);
        return Ok(());
    }

    // Parse JSON output
    let machines: Vec<serde_json::Value> = match serde_json::from_slice(&output.stdout) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("Failed to parse fly CLI JSON output: {} - skipping machine sync", e);
            return Ok(());
        }
    };

    tracing::info!("Found {} machines in Fly API", machines.len());

    // Upsert each machine into database
    for machine in machines {
        let id = machine["id"].as_str().unwrap_or("unknown");
        let name = machine["name"].as_str().unwrap_or("unknown");
        let region = machine["region"].as_str().unwrap_or("unknown");
        let machine_state = machine["state"].as_str().unwrap_or("unknown");
        let private_ip = machine["private_ip"].as_str();

        let state = match machine_state {
            "started" => "available",
            "stopped" => "stopped",
            "created" => "created",
            _ => "available", // Default to available for unknown states
        };

        let result = sqlx::query(
            r#"
            INSERT INTO machines (id, name, region, state, private_ip, updated_at)
            VALUES (?, ?, ?, ?, ?, datetime('now'))
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                region = excluded.region,
                state = excluded.state,
                private_ip = excluded.private_ip,
                updated_at = datetime('now')
            "#,
        )
        .bind(id)
        .bind(name)
        .bind(region)
        .bind(state)
        .bind(private_ip)
        .execute(db.pool())
        .await;

        match result {
            Ok(_) => {
                tracing::debug!("Synced machine {} ({})", name, id);
            }
            Err(e) => {
                tracing::warn!("Failed to upsert machine {}: {}", id, e);
            }
        }
    }

    tracing::info!("Machine sync completed");
    Ok(())
}

/// Run the orchestrator HTTP server with run-based lease system (Phase 2.6).
///
/// This version supports parallel benchmark runs with isolated machine groups.
pub async fn run_orchestrator_server_v2(port: u16, database_path: &str) -> anyhow::Result<()> {
    let region = std::env::var("FLY_REGION").unwrap_or_else(|_| "local".to_string());
    let machine_id = std::env::var("FLY_MACHINE_ID").unwrap_or_else(|_| "local".to_string());

    tracing::info!("Initializing database at {}", database_path);
    let db = Database::new_from_file(database_path).await?;

    // Get runners app name from environment for machine sync and queue processor
    // Note: FLY_APP_NAME is the orchestrator's app, so we use RUNNERS_APP_NAME for the runners
    let app_name = std::env::var("RUNNERS_APP_NAME")
        .unwrap_or_else(|_| "unknown".to_string());

    // Sync machines from Fly API on startup
    if app_name != "unknown" {
        sync_machines_from_fly_api(&db, &app_name).await?;
    } else {
        tracing::warn!("RUNNERS_APP_NAME not set - skipping machine sync");
    }

    let lease_manager = Arc::new(LeaseManager::new(db.pool().clone()));
    let run_queue = Arc::new(RunQueue::new(db.pool().clone(), lease_manager.clone()));

    let state = Arc::new(OrchestratorStateV2 {
        region: region.clone(),
        machine_id: machine_id.clone(),
        started_at: Instant::now(),
        db: db.clone(),
        lease_manager: lease_manager.clone(),
        run_queue: run_queue.clone(),
    });

    // Spawn background tasks
    spawn_lease_cleanup_task(lease_manager.clone());
    spawn_queue_processor_task(run_queue.clone(), lease_manager.clone(), app_name);

    let app = Router::new()
        .route("/health", get(orch_v2_health_handler))
        // Run management
        .route("/runs", post(submit_run_handler))
        .route("/runs", get(list_runs_handler))
        .route("/runs/stream", post(stream_run_handler))
        .route("/runs/{id}", get(get_run_status_handler))
        .route("/runs/{id}/result", get(get_run_result_handler))
        .route("/runs/{id}", delete(cancel_run_handler))
        // Pool management
        .route("/machines", get(list_machines_handler))
        .route("/machines", post(register_machine_handler))
        .route("/leases", get(list_leases_handler))
        // Legacy compatibility
        .route("/status", get(orch_v2_status_handler))
        .with_state(state);

    let addr = format!("[::]:{}", port);
    tracing::info!(
        addr = %addr,
        region = %region,
        machine_id = %machine_id,
        database = %database_path,
        "Starting orchestrator server v2 with lease system"
    );

    let listener = TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Spawn background task to cleanup expired leases
fn spawn_lease_cleanup_task(lease_manager: Arc<LeaseManager>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(StdDuration::from_secs(30));
        loop {
            interval.tick().await;
            if let Err(e) = lease_manager.cleanup_expired().await {
                tracing::error!(error = %e, "Failed to cleanup expired leases");
            }
        }
    });
}

/// Health check endpoint
async fn orch_v2_health_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
) -> Json<serde_json::Value> {
    let stats = state.db.stats().await;

    Json(serde_json::json!({
        "status": "healthy",
        "mode": "orchestrator-v2",
        "region": state.region,
        "machine_id": state.machine_id,
        "db_connections": stats.size,
        "db_idle": stats.idle,
    }))
}

/// General status endpoint
async fn orch_v2_status_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
) -> Json<serde_json::Value> {
    let uptime = state.started_at.elapsed().as_secs();
    let stats = state.db.stats().await;

    // Get active runs count
    let runs = state.run_queue.list_runs(Some(100)).await.unwrap_or_default();
    let active_runs = runs.iter().filter(|r| r.state.as_str() == "running" || r.state.as_str() == "queued").count();

    // Get active leases count
    let leases = state.lease_manager.list_active_leases().await.unwrap_or_default();

    Json(serde_json::json!({
        "orchestrator_version": env!("CARGO_PKG_VERSION"),
        "region": state.region,
        "machine_id": state.machine_id,
        "uptime_secs": uptime,
        "active_runs": active_runs,
        "active_leases": leases.len(),
        "database": {
            "connections": stats.size,
            "idle": stats.idle,
        }
    }))
}

/// Submit a new run to the queue
async fn submit_run_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Json(request): Json<SubmitRunRequest>,
) -> (StatusCode, Json<SubmitRunResponse>) {
    // Convert to RunConfig
    let config = crate::pool::RunConfig {
        server_regions: request.server_regions,
        client_regions: request.client_regions,
        server_binary_url: request.server_binary_url,
        server_port: request.server_port,
        server_env: request.server_env,
        server_args: request.server_args,
        server_health_path: request.server_health_path,
        workload: request.workload,
    };

    match state.run_queue.submit(config).await {
        Ok(run_id) => {
            tracing::info!(run_id = %run_id, "Submitted run to queue");
            (
                StatusCode::CREATED,
                Json(SubmitRunResponse {
                    run_id,
                    state: "queued".to_string(),
                }),
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to submit run");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(SubmitRunResponse {
                    run_id: String::new(),
                    state: "failed".to_string(),
                }),
            )
        }
    }
}

/// List all runs
async fn list_runs_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
) -> (StatusCode, Json<ListRunsResponse>) {
    match state.run_queue.list_runs(Some(100)).await {
        Ok(runs) => {
            let run_infos: Vec<RunStatusInfo> = runs
                .into_iter()
                .map(|r| RunStatusInfo {
                    id: r.id,
                    state: r.state.as_str().to_string(),
                    created_at: r.created_at.to_rfc3339(),
                    started_at: r.started_at.map(|t| t.to_rfc3339()),
                    completed_at: r.completed_at.map(|t| t.to_rfc3339()),
                    error: r.error,
                })
                .collect();

            (StatusCode::OK, Json(ListRunsResponse { runs: run_infos }))
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to list runs");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(ListRunsResponse { runs: vec![] }))
        }
    }
}

/// Get status of a specific run
async fn get_run_status_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Path(run_id): Path<String>,
) -> (StatusCode, Json<GetRunStatusResponse>) {
    match state.run_queue.get_status(&run_id).await {
        Ok(status) => (
            StatusCode::OK,
            Json(GetRunStatusResponse {
                id: status.id,
                state: status.state.as_str().to_string(),
                created_at: status.created_at.to_rfc3339(),
                started_at: status.started_at.map(|t| t.to_rfc3339()),
                completed_at: status.completed_at.map(|t| t.to_rfc3339()),
                error: status.error,
            }),
        ),
        Err(e) => {
            tracing::error!(error = %e, run_id = %run_id, "Run not found");
            (
                StatusCode::NOT_FOUND,
                Json(GetRunStatusResponse {
                    id: run_id,
                    state: "not_found".to_string(),
                    created_at: Utc::now().to_rfc3339(),
                    started_at: None,
                    completed_at: None,
                    error: Some(e.to_string()),
                }),
            )
        }
    }
}

/// Get result of a completed run
async fn get_run_result_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Path(run_id): Path<String>,
) -> (StatusCode, Json<GetRunResultResponse>) {
    match state.run_queue.get_result(&run_id).await {
        Ok(Some(result)) => (
            StatusCode::OK,
            Json(GetRunResultResponse {
                available: true,
                result: Some(result),
                error: None,
            }),
        ),
        Ok(None) => (
            StatusCode::OK,
            Json(GetRunResultResponse {
                available: false,
                result: None,
                error: None,
            }),
        ),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(GetRunResultResponse {
                available: false,
                result: None,
                error: Some(e.to_string()),
            }),
        ),
    }
}

/// Cancel a run
async fn cancel_run_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Path(run_id): Path<String>,
) -> StatusCode {
    match state.run_queue.cancel(&run_id).await {
        Ok(_) => {
            tracing::info!(run_id = %run_id, "Cancelled run");
            StatusCode::NO_CONTENT
        }
        Err(e) => {
            tracing::error!(error = %e, run_id = %run_id, "Failed to cancel run");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

/// List all machines in the pool
async fn list_machines_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
) -> (StatusCode, Json<ListMachinesResponse>) {
    // Query machines from database
    let query_result: Result<Vec<(String, String, String, String, Option<String>)>, _> = sqlx::query_as(
        "SELECT id, name, region, state, private_ip FROM machines ORDER BY region, name"
    )
    .fetch_all(state.db.pool())
    .await;

    match query_result {
        Ok(rows) => {
            let machines: Vec<MachineInfo> = rows
                .into_iter()
                .map(|(id, name, region, state, private_ip)| MachineInfo {
                    id,
                    name,
                    region,
                    state,
                    private_ip,
                })
                .collect();

            (StatusCode::OK, Json(ListMachinesResponse { machines }))
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to list machines");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(ListMachinesResponse { machines: vec![] }))
        }
    }
}

/// List all active leases
async fn list_leases_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
) -> (StatusCode, Json<ListLeasesResponse>) {
    match state.lease_manager.list_active_leases().await {
        Ok(leases) => {
            let lease_infos: Vec<LeaseInfo> = leases
                .into_iter()
                .map(|l| LeaseInfo {
                    id: l.id,
                    run_id: l.run_id,
                    machine_id: l.machine_id,
                    role: l.role.as_str().to_string(),
                    acquired_at: l.acquired_at.to_rfc3339(),
                    expires_at: l.expires_at.to_rfc3339(),
                    last_heartbeat: l.last_heartbeat.map(|t| t.to_rfc3339()),
                })
                .collect();

            (StatusCode::OK, Json(ListLeasesResponse { leases: lease_infos }))
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to list leases");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(ListLeasesResponse { leases: vec![] }))
        }
    }
}

/// Register a machine in the pool
async fn register_machine_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Json(request): Json<super::protocol::RegisterMachineRequest>,
) -> (StatusCode, Json<super::protocol::RegisterMachineResponse>) {
    use chrono::Utc;

    tracing::info!(
        machine_id = %request.id,
        name = %request.name,
        region = %request.region,
        "Registering machine in pool"
    );

    // Insert machine into database
    let result = sqlx::query(
        r#"
        INSERT INTO machines (id, name, region, state, private_ip, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            region = excluded.region,
            private_ip = excluded.private_ip,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&request.id)
    .bind(&request.name)
    .bind(&request.region)
    .bind("available")
    .bind(&request.private_ip)
    .bind(Utc::now().to_rfc3339())
    .bind(Utc::now().to_rfc3339())
    .execute(state.db.pool())
    .await;

    match result {
        Ok(_) => {
            tracing::info!(machine_id = %request.id, "Machine registered successfully");
            (
                StatusCode::OK,
                Json(super::protocol::RegisterMachineResponse {
                    success: true,
                    message: format!("Machine {} registered successfully", request.id),
                }),
            )
        }
        Err(e) => {
            tracing::error!(error = %e, machine_id = %request.id, "Failed to register machine");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(super::protocol::RegisterMachineResponse {
                    success: false,
                    message: format!("Failed to register machine: {}", e),
                }),
            )
        }
    }
}

// ============================================================================
// Streaming Run Handler (Phase 4.9 - SSE relay through orchestrator)
// ============================================================================

/// Execute a benchmark run with SSE streaming, relaying events from runner to client.
/// This is the proper architecture: Client → Orchestrator → Runner with full streaming.
async fn stream_run_handler(
    State(state): State<Arc<OrchestratorStateV2>>,
    Json(request): Json<SubmitRunRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    use chrono::Duration;
    use reqwest_eventsource::{Event as SseEvent, EventSource};
    use super::protocol::{DeployRequest, DeployStatus, StreamError};

    tracing::info!(
        server_regions = ?request.server_regions,
        client_regions = ?request.client_regions,
        "Starting streaming run"
    );

    // Create a channel for events we'll send to the client
    let (tx, rx) = tokio::sync::mpsc::channel::<StreamEvent>(32);

    // Clone what we need for the spawned task
    let lease_manager = state.lease_manager.clone();
    let server_regions = request.server_regions.clone();
    let client_regions = request.client_regions.clone();
    let server_binary_url = request.server_binary_url.clone();
    let server_port = request.server_port;
    let server_env = request.server_env.clone();
    let server_args = request.server_args.clone();
    let server_health_path = request.server_health_path.clone();
    let workload = request.workload.clone();

    // Spawn background task to do the actual work
    tokio::spawn(async move {
        let start_time = Instant::now();
        let run_id = format!("stream_{}", uuid::Uuid::new_v4().to_string().split('-').next().unwrap_or("unknown"));

        // Helper to create and send error events
        let send_error = |tx: &tokio::sync::mpsc::Sender<StreamEvent>, msg: String, start: Instant| {
            let event = StreamEvent::Error(StreamError {
                error: msg,
                region: "orchestrator".to_string(),
                client_name: "orchestrator".to_string(),
                elapsed_ms: start.elapsed().as_millis() as u64,
            });
            tx.try_send(event).ok();
        };

        // Get Fly client
        let fly_client = match crate::fly::FlyClient::new() {
            Ok(c) => c,
            Err(e) => {
                send_error(&tx, format!("Failed to create Fly client: {}", e), start_time);
                return;
            }
        };

        // Get app name from environment
        let app_name = std::env::var("RUNNERS_APP_NAME").unwrap_or_else(|_| "unknown".to_string());
        if app_name == "unknown" {
            send_error(&tx, "RUNNERS_APP_NAME not configured".to_string(), start_time);
            return;
        }

        // 1. Acquire leases (5 minute TTL for streaming runs)
        tracing::info!(run_id = %run_id, "Acquiring machine leases for streaming run");
        let leases = match lease_manager.acquire(
            &run_id,
            &server_regions,
            &client_regions,
            Duration::minutes(5),
        ).await {
            Ok(l) => l,
            Err(e) => {
                send_error(&tx, format!("Failed to acquire leases: {}", e), start_time);
                return;
            }
        };

        tracing::info!(
            run_id = %run_id,
            servers = ?leases.server_machines,
            clients = ?leases.client_machines,
            "Leases acquired for streaming run"
        );

        // 2. Start machines
        for machine_id in &leases.server_machines {
            if let Err(e) = fly_client.start_machine(&app_name, machine_id).await {
                tracing::warn!(machine = %machine_id, error = %e, "Failed to start server machine");
            }
            let _ = fly_client.wait_for_machine(&app_name, machine_id, "started").await;
        }
        for machine_id in &leases.client_machines {
            if let Err(e) = fly_client.start_machine(&app_name, machine_id).await {
                tracing::warn!(machine = %machine_id, error = %e, "Failed to start client machine");
            }
            let _ = fly_client.wait_for_machine(&app_name, machine_id, "started").await;
        }

        // 3. Deploy server binary
        let server = &leases.servers[0];
        let server_private_ip = match &server.private_ip {
            Some(ip) => ip.clone(),
            None => {
                send_error(&tx, format!("Server machine {} has no private IP", server.machine_id), start_time);
                let _ = lease_manager.release(&run_id).await;
                return;
            }
        };

        let deploy_request = DeployRequest {
            binary_data: None,
            binary_url: Some(server_binary_url),
            binary_name: "server".to_string(),
            port: server_port,
            env: server_env.into_iter().collect(),
            args: server_args,
            health_path: server_health_path,
            health_timeout_secs: Some(30),
        };

        let http_client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build() {
            Ok(c) => c,
            Err(e) => {
                send_error(&tx, format!("Failed to create HTTP client: {}", e), start_time);
                let _ = lease_manager.release(&run_id).await;
                return;
            }
        };

        // Deploy via private network
        let deploy_url = format!("http://[{}]:4444/deploy", server_private_ip);
        tracing::info!(url = %deploy_url, "Deploying server binary");

        let deploy_response = match http_client.post(&deploy_url).json(&deploy_request).send().await {
            Ok(resp) => match resp.json::<super::protocol::DeployResponse>().await {
                Ok(r) => r,
                Err(e) => {
                    send_error(&tx, format!("Failed to parse deploy response: {}", e), start_time);
                    let _ = lease_manager.release(&run_id).await;
                    return;
                }
            },
            Err(e) => {
                send_error(&tx, format!("Deploy request failed: {}", e), start_time);
                let _ = lease_manager.release(&run_id).await;
                return;
            }
        };

        if deploy_response.status != DeployStatus::Ready {
            send_error(&tx, format!("Server deployment failed: {:?}", deploy_response.error), start_time);
            let _ = lease_manager.release(&run_id).await;
            return;
        }

        tracing::info!(run_id = %run_id, "Server deployed, waiting for ready");
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        // 4. Run workload on client with streaming - relay SSE events
        let client_info = &leases.clients[0];
        let client_private_ip = match &client_info.private_ip {
            Some(ip) => ip.clone(),
            None => {
                send_error(&tx, format!("Client machine {} has no private IP", client_info.machine_id), start_time);
                let _ = lease_manager.release(&run_id).await;
                return;
            }
        };

        // Target URL uses server's private IP
        let target_url = format!("http://[{}]:{}", server_private_ip, server_port);
        let run_request = super::protocol::RunRequest {
            target: target_url,
            workload,
        };

        // Call runner's /run/stream endpoint via private network
        let stream_url = format!("http://[{}]:4444/run/stream", client_private_ip);
        tracing::info!(url = %stream_url, "Starting streaming workload via private network");

        let request = http_client.post(&stream_url).json(&run_request);
        let mut es = match EventSource::new(request) {
            Ok(es) => es,
            Err(e) => {
                send_error(&tx, format!("Failed to create EventSource: {}", e), start_time);
                let _ = lease_manager.release(&run_id).await;
                return;
            }
        };

        // Relay SSE events from runner to client
        use futures::StreamExt as FuturesStreamExt;
        while let Some(event) = FuturesStreamExt::next(&mut es).await {
            match event {
                Ok(SseEvent::Open) => {
                    tracing::debug!("SSE connection to runner opened");
                }
                Ok(SseEvent::Message(msg)) => {
                    // Parse and relay the event
                    if let Ok(stream_event) = serde_json::from_str::<StreamEvent>(&msg.data) {
                        let is_terminal = matches!(&stream_event, StreamEvent::Complete(_) | StreamEvent::Error(_));
                        if tx.send(stream_event).await.is_err() {
                            tracing::warn!("Client disconnected, stopping relay");
                            break;
                        }
                        if is_terminal {
                            break;
                        }
                    }
                }
                Err(e) => {
                    send_error(&tx, format!("SSE relay error: {}", e), start_time);
                    break;
                }
            }
        }
        es.close();

        // 5. Stop server and release leases
        let stop_url = format!("http://[{}]:4444/stop", server_private_ip);
        let _ = http_client.post(&stop_url).send().await;

        if let Err(e) = lease_manager.release(&run_id).await {
            tracing::warn!(run_id = %run_id, error = %e, "Failed to release leases");
        }

        tracing::info!(run_id = %run_id, "Streaming run completed");
    });

    // Return SSE stream that reads from our channel
    // Use tokio_stream's map since ReceiverStream is from tokio_stream
    let stream = ReceiverStream::new(rx).map(|event| {
        let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
        Ok(Event::default().data(data))
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ============================================================================
// Queue Processor (Phase 2.6e)
// ============================================================================

use crate::fly::FlyClient;

/// Spawn background task to process queued runs
fn spawn_queue_processor_task(
    run_queue: Arc<RunQueue>,
    lease_manager: Arc<LeaseManager>,
    app_name: String,
) {
    tokio::spawn(async move {
        tracing::info!("Queue processor started");
        let mut interval = tokio::time::interval(StdDuration::from_secs(5));

        // Create FlyClient from environment variable
        let fly_client = match FlyClient::new() {
            Ok(client) => Arc::new(client),
            Err(e) => {
                tracing::error!(error = %e, "Failed to create FlyClient - queue processor disabled");
                return;
            }
        };

        loop {
            interval.tick().await;

            // Get next queued run
            match run_queue.get_next_queued_run().await {
                Ok(Some((run_id, config))) => {
                    tracing::info!(run_id = %run_id, "Processing queued run");

                    // Spawn task to execute this run (non-blocking)
                    let rq = run_queue.clone();
                    let lm = lease_manager.clone();
                    let fc = fly_client.clone();
                    let app = app_name.clone();

                    tokio::spawn(async move {
                        if let Err(e) = execute_run(run_id.clone(), config, rq.clone(), lm, fc, app).await {
                            tracing::error!(run_id = %run_id, error = %e, "Run execution failed");
                            // Store error in database
                            let _ = rq.store_error(&run_id, &e.to_string()).await;
                            let _ = rq.update_state(&run_id, crate::pool::RunState::Failed).await;
                        }
                    });
                }
                Ok(None) => {
                    // No queued runs, continue polling
                }
                Err(e) => {
                    tracing::error!(error = %e, "Failed to fetch queued run");
                }
            }
        }
    });
}

/// Execute a single benchmark run
async fn execute_run(
    run_id: String,
    config: crate::pool::RunConfig,
    run_queue: Arc<RunQueue>,
    lease_manager: Arc<LeaseManager>,
    fly_client: Arc<FlyClient>,
    app_name: String,
) -> anyhow::Result<()> {
    use chrono::Duration;
    use super::protocol::{DeployRequest, DeployResponse, DeployStatus, RunRequest, RunResponse};
    use crate::pool::RunState;

    tracing::info!(run_id = %run_id, "Starting run execution");

    // 1. Update state to running
    run_queue.update_state(&run_id, RunState::Running).await?;

    // 2. Acquire leases (10 minute TTL)
    tracing::info!(run_id = %run_id, "Acquiring machine leases");
    let leases = lease_manager.acquire(
        &run_id,
        &config.server_regions,
        &config.client_regions,
        Duration::minutes(10),
    ).await?;

    tracing::info!(
        run_id = %run_id,
        servers = ?leases.server_machines,
        clients = ?leases.client_machines,
        "Leases acquired"
    );

    // 3. Start machines via Fly API
    tracing::info!(run_id = %run_id, "Starting machines");
    for machine_id in &leases.server_machines {
        fly_client.start_machine(&app_name, machine_id).await?;
        fly_client.wait_for_machine(&app_name, machine_id, "started").await?;
    }
    for machine_id in &leases.client_machines {
        fly_client.start_machine(&app_name, machine_id).await?;
        fly_client.wait_for_machine(&app_name, machine_id, "started").await?;
    }

    // 4. Deploy server binary via private network
    tracing::info!(run_id = %run_id, "Deploying server binary");
    let server = &leases.servers[0];
    let server_private_ip = server.private_ip.as_ref()
        .ok_or_else(|| anyhow::anyhow!("Server machine {} has no private IP", server.machine_id))?;

    let deploy_request = DeployRequest {
        binary_data: None,
        binary_url: Some(config.server_binary_url.clone()),
        binary_name: "server".to_string(),
        port: config.server_port,
        env: config.server_env.clone().into_iter().collect(),
        args: config.server_args.clone(),
        health_path: config.server_health_path.clone(),
        health_timeout_secs: Some(30),
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    // Use private network (fdaa::/16) for ~1ms latency instead of ~50-100ms
    let deploy_url = format!("http://[{}]:4444/deploy", server_private_ip);
    tracing::debug!(url = %deploy_url, "Sending deploy request via private network");

    let deploy_response: DeployResponse = client
        .post(&deploy_url)
        .json(&deploy_request)
        .send()
        .await?
        .json()
        .await?;

    if deploy_response.status != DeployStatus::Ready {
        anyhow::bail!("Server deployment failed: {:?}", deploy_response);
    }

    tracing::info!(run_id = %run_id, "Server deployed successfully");

    // 5. Run workload on clients via private network
    tracing::info!(run_id = %run_id, "Running workload on {} clients", leases.clients.len());

    // Server URL uses private IP so clients can reach it on Fly's private network
    let server_url = format!("http://[{}]:{}", server_private_ip, config.server_port);
    let mut tasks = vec![];

    for client_info in &leases.clients {
        let client_private_ip = match &client_info.private_ip {
            Some(ip) => ip.clone(),
            None => {
                tracing::warn!(machine = %client_info.machine_id, "Client has no private IP, skipping");
                continue;
            }
        };

        let run_request = RunRequest {
            target: server_url.clone(),
            workload: config.workload.clone(),
        };

        let client_clone = client.clone();
        let run_url = format!("http://[{}]:4444/run", client_private_ip);

        let task = tokio::spawn(async move {
            client_clone
                .post(&run_url)
                .json(&run_request)
                .send()
                .await?
                .json::<RunResponse>()
                .await
        });

        tasks.push(task);
    }

    // Wait for all clients to complete
    let results: Vec<RunResponse> = futures::future::try_join_all(tasks).await?
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;

    tracing::info!(run_id = %run_id, "All clients completed");

    // 6. Aggregate results
    tracing::info!(run_id = %run_id, "Aggregating results");
    let benchmark_result = aggregate_run_results(&run_id, results)?;

    // 7. Release leases
    tracing::info!(run_id = %run_id, "Releasing leases");
    lease_manager.release(&run_id).await?;

    // 8. Update state to completed
    run_queue.update_state(&run_id, RunState::Completed).await?;
    run_queue.store_result(&run_id, &benchmark_result).await?;

    tracing::info!(run_id = %run_id, "Run completed successfully");

    Ok(())
}

/// Aggregate results from multiple clients
fn aggregate_run_results(
    run_id: &str,
    results: Vec<super::protocol::RunResponse>,
) -> anyhow::Result<crate::metrics::BenchmarkResult> {
    use crate::metrics::{AggregateMetrics, BenchmarkResult, RegionalMetrics};
    use std::collections::HashMap;

    // Extract metrics from each RunResponse
    let mut all_metrics = vec![];
    let mut by_region: HashMap<String, RegionalMetrics> = HashMap::new();

    for result in results {
        if let Some(workload_metrics) = result.metrics {
            // Convert WorkloadMetrics to RegionalMetrics
            let regional_metrics = RegionalMetrics {
                latency_p50_ms: workload_metrics.latency_p50_ms,
                latency_p95_ms: workload_metrics.latency_p95_ms,
                latency_p99_ms: workload_metrics.latency_p99_ms,
                throughput_ops_sec: workload_metrics.throughput_ops_sec,
                total_operations: workload_metrics.total_operations,
                success_rate: workload_metrics.success_rate,
            };
            by_region.insert(result.region.clone(), regional_metrics.clone());
            all_metrics.push(workload_metrics);
        }
    }

    if all_metrics.is_empty() {
        anyhow::bail!("No metrics collected from clients");
    }

    // Aggregate across all regions
    let total_operations: u64 = all_metrics.iter().map(|m| m.total_operations).sum();
    let total_errors: u64 = all_metrics.iter().map(|m| m.failed_operations).sum();

    // Calculate average throughput across all clients
    let avg_throughput: f64 = all_metrics.iter().map(|m| m.throughput_ops_sec).sum::<f64>();

    // For latency, take the worst p99 across all regions
    let latency_p50_ms = all_metrics.iter().map(|m| m.latency_p50_ms).max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap_or(0.0);
    let latency_p95_ms = all_metrics.iter().map(|m| m.latency_p95_ms).max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap_or(0.0);
    let latency_p99_ms = all_metrics.iter().map(|m| m.latency_p99_ms).max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap_or(0.0);

    let aggregate = AggregateMetrics {
        total_operations,
        throughput_ops_sec: avg_throughput,
        success_rate: if total_operations > 0 {
            (total_operations - total_errors) as f64 / total_operations as f64
        } else {
            0.0
        },
        latency_p50_ms,
        latency_p95_ms,
        latency_p99_ms,
    };

    // Calculate duration from first result (all should be same duration)
    let duration_seconds = if !all_metrics.is_empty() && all_metrics[0].total_operations > 0 {
        (all_metrics[0].total_operations as f64 / all_metrics[0].throughput_ops_sec) as u64
    } else {
        0
    };

    Ok(BenchmarkResult {
        benchmark_id: run_id.to_string(),
        system: "server".to_string(),
        topology: format!("pool:{}", "auto"), // TODO: get from config
        duration_seconds,
        aggregate,
        by_region,
        cost_usd: 0.0, // TODO: calculate cost
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HttpMethod, Operation, Protocol, WorkloadConfig};
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use std::time::Duration;
    use tower::ServiceExt;

    fn create_test_client_app() -> Router {
        let state = ClientState {
            region: "test-region".to_string(),
            client_name: "test-client".to_string(),
        };

        Router::new()
            .route("/health", get(client_health_handler))
            .route("/run", post(run_handler))
            .with_state(Arc::new(state))
    }

    fn create_test_runner_app() -> Router {
        let state = Arc::new(RunnerState {
            region: "test-region".to_string(),
            machine_id: "test-machine".to_string(),
            machine_name: "test-name".to_string(),
            started_at: Instant::now(),
            current_process: Mutex::new(None),
        });

        Router::new()
            .route("/health", get(runner_health_handler))
            .route("/status", get(status_handler))
            .route("/deploy", post(deploy_handler))
            .route("/stop", post(stop_handler))
            .route("/kill", post(kill_handler))
            .route("/run", post(runner_run_handler))
            .route("/run/stream", post(runner_run_stream_handler))
            .with_state(state)
    }

    #[tokio::test]
    async fn test_client_health_endpoint() {
        let app = create_test_client_app();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_runner_health_endpoint() {
        let app = create_test_runner_app();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["mode"], "runner");
        assert_eq!(json["has_process"], false);
    }

    #[tokio::test]
    async fn test_runner_status_endpoint() {
        let app = create_test_runner_app();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let status: StatusResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(status.region, "test-region");
        assert_eq!(status.machine_id, "test-machine");
        assert!(status.current_process.is_none());
    }

    #[tokio::test]
    async fn test_runner_stop_no_process() {
        let app = create_test_runner_app();

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/stop")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let stop_response: StopResponse = serde_json::from_slice(&body).unwrap();
        assert!(stop_response.success);
        assert_eq!(stop_response.termination, Some(TerminationType::AlreadyStopped));
    }

    #[tokio::test]
    async fn test_runner_deploy_missing_binary() {
        let app = create_test_runner_app();

        let request = DeployRequest {
            binary_data: None,
            binary_url: None,
            binary_name: "test".to_string(),
            port: 8080,
            env: Default::default(),
            args: vec![],
            health_path: None,
            health_timeout_secs: None,
        };

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/deploy")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_string(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_client_run_endpoint_structure() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // Start a mock server to act as the benchmark target
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let app = create_test_client_app();

        let request = RunRequest {
            target: mock_server.uri(),
            workload: WorkloadConfig {
                protocol: Protocol::Http,
                duration: Duration::from_secs(1),
                rate_per_client: 5,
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

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/run")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_string(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let run_response: RunResponse = serde_json::from_slice(&body).unwrap();

        assert!(run_response.metrics.is_some());
        assert!(run_response.error.is_none());
        assert_eq!(run_response.region, "test-region");
        assert_eq!(run_response.client_name, "test-client");
    }

    // ========================================================================
    // SSE Streaming Endpoint Tests (Phase 4.8)
    // ========================================================================

    #[tokio::test]
    async fn test_runner_stream_endpoint_returns_sse() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // Start a mock server to act as the benchmark target
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let app = create_test_runner_app();

        let request = RunRequest {
            target: mock_server.uri(),
            workload: WorkloadConfig {
                protocol: Protocol::Http,
                duration: Duration::from_secs(2),
                rate_per_client: 10,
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

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/run/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_string(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        // SSE endpoint should return 200 with text/event-stream content type
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers().get("content-type")
                .map(|v| v.to_str().unwrap_or("").contains("text/event-stream"))
                .unwrap_or(false),
            "Response should have text/event-stream content type"
        );

        // Read the body as bytes and parse SSE events
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body_str = String::from_utf8_lossy(&body);

        // SSE events should be in "data: {...}\n\n" format
        let events: Vec<&str> = body_str
            .split("\n\n")
            .filter(|s| !s.is_empty())
            .collect();

        assert!(!events.is_empty(), "Should receive at least one SSE event");

        // Parse each event and verify structure
        let mut found_complete = false;

        for event in events {
            // SSE format: "data: {...}"
            if let Some(data) = event.strip_prefix("data: ") {
                if let Ok(stream_event) = serde_json::from_str::<StreamEvent>(data) {
                    match stream_event {
                        StreamEvent::Update(_) => {}
                        StreamEvent::Complete(_) => found_complete = true,
                        StreamEvent::Error(_) => {}
                    }
                }
            }
        }

        assert!(found_complete, "Should receive a completion event");
    }

    #[tokio::test]
    async fn test_runner_stream_endpoint_emits_update_events() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let app = create_test_runner_app();

        // Use 3 second duration to ensure we get updates
        let request = RunRequest {
            target: mock_server.uri(),
            workload: WorkloadConfig {
                protocol: Protocol::Http,
                duration: Duration::from_secs(3),
                rate_per_client: 20,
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

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/run/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_string(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body_str = String::from_utf8_lossy(&body);

        // Count update events
        let mut update_count = 0;
        let mut complete_event = None;

        for event in body_str.split("\n\n").filter(|s| !s.is_empty()) {
            if let Some(data) = event.strip_prefix("data: ") {
                if let Ok(stream_event) = serde_json::from_str::<StreamEvent>(data) {
                    match stream_event {
                        StreamEvent::Update(u) => {
                            update_count += 1;
                            // Verify update has expected fields
                            assert!(u.elapsed_ms > 0, "Update should have elapsed time");
                            assert_eq!(u.region, "test-region", "Update should have correct region");
                        }
                        StreamEvent::Complete(c) => {
                            complete_event = Some(c);
                        }
                        StreamEvent::Error(_) => {}
                    }
                }
            }
        }

        // With 3 second duration, expect 2-3 updates (every 1 second)
        assert!(update_count >= 1, "Should receive at least 1 update, got {}", update_count);
        assert!(complete_event.is_some(), "Should receive completion event");

        let complete = complete_event.unwrap();
        assert!(complete.metrics.total_operations > 0, "Should have executed operations");
        assert_eq!(complete.region, "test-region");
    }

    #[tokio::test]
    async fn test_runner_stream_endpoint_handles_errors_gracefully() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        // Return 500 errors
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Error"))
            .mount(&mock_server)
            .await;

        let app = create_test_runner_app();

        let request = RunRequest {
            target: mock_server.uri(),
            workload: WorkloadConfig {
                protocol: Protocol::Http,
                duration: Duration::from_secs(2),
                rate_per_client: 10,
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

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/run/stream")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_string(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body_str = String::from_utf8_lossy(&body);

        // Should still complete even with failures
        let mut found_complete = false;
        for event in body_str.split("\n\n").filter(|s| !s.is_empty()) {
            if let Some(data) = event.strip_prefix("data: ") {
                if let Ok(StreamEvent::Complete(c)) = serde_json::from_str::<StreamEvent>(data) {
                    found_complete = true;
                    // All operations should be failures
                    assert!(c.metrics.failed_operations > 0, "Should have failed operations");
                    assert_eq!(
                        c.metrics.total_operations,
                        c.metrics.failed_operations,
                        "All operations should be failures"
                    );
                }
            }
        }

        assert!(found_complete, "Should complete even with all failures");
    }

    #[tokio::test]
    async fn test_stream_event_json_format() {
        use crate::client::protocol::{StreamComplete, StreamError, StreamUpdate};
        use crate::workload::WorkloadMetrics;

        // Test Update event serialization matches expected format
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
            client_name: "runner-0".to_string(),
        };
        let event = StreamEvent::Update(update);
        let json = serde_json::to_string(&event).unwrap();

        // Verify it can be parsed back
        let parsed: StreamEvent = serde_json::from_str(&json).unwrap();
        if let StreamEvent::Update(u) = parsed {
            assert_eq!(u.elapsed_ms, 5000);
            assert_eq!(u.total_operations, 500);
            assert_eq!(u.region, "iad");
        } else {
            panic!("Expected Update event");
        }

        // Test Complete event
        let complete = StreamComplete {
            metrics: WorkloadMetrics::default(),
            region: "fra".to_string(),
            client_name: "runner-1".to_string(),
            duration_ms: 60000,
        };
        let event = StreamEvent::Complete(complete);
        let json = serde_json::to_string(&event).unwrap();
        let parsed: StreamEvent = serde_json::from_str(&json).unwrap();
        assert!(matches!(parsed, StreamEvent::Complete(_)));

        // Test Error event
        let error = StreamError {
            error: "connection failed".to_string(),
            region: "nrt".to_string(),
            client_name: "runner-2".to_string(),
            elapsed_ms: 30000,
        };
        let event = StreamEvent::Error(error);
        let json = serde_json::to_string(&event).unwrap();
        let parsed: StreamEvent = serde_json::from_str(&json).unwrap();
        if let StreamEvent::Error(e) = parsed {
            assert_eq!(e.error, "connection failed");
        } else {
            panic!("Expected Error event");
        }
    }
}
