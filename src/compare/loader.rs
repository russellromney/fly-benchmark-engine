//! Load benchmark results from files or orchestrator API.

use anyhow::{Context, Result};
use std::path::Path;

use crate::client::GetRunResultResponse;
use crate::fly::client::FlyClient;
use crate::metrics::BenchmarkResult;

/// Source of a benchmark result.
#[derive(Debug, Clone)]
pub enum ResultSource {
    /// JSON file path
    File(String),
    /// Run ID from orchestrator
    RunId(String),
}

impl ResultSource {
    /// Parse a string as either a file path or run ID.
    /// Strings starting with "run_" are treated as run IDs.
    /// Strings ending with ".json" are treated as files.
    /// Otherwise, check if path exists.
    pub fn parse(s: &str) -> Self {
        if s.starts_with("run_") {
            ResultSource::RunId(s.to_string())
        } else if s.ends_with(".json") || Path::new(s).exists() {
            ResultSource::File(s.to_string())
        } else {
            // Assume it's a run ID if it doesn't look like a file
            ResultSource::RunId(s.to_string())
        }
    }
}

/// Load a benchmark result from a file.
pub fn load_from_file(path: &str) -> Result<BenchmarkResult> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read file: {}", path))?;

    serde_json::from_str(&content)
        .with_context(|| format!("Failed to parse JSON from: {}", path))
}

/// Load a benchmark result from the orchestrator API by run ID.
pub async fn load_from_orchestrator(
    pool: &str,
    run_id: &str,
) -> Result<BenchmarkResult> {
    let orchestrator_app = format!("{}-orchestrator", pool);
    let fly = FlyClient::new()?;

    // Find and start orchestrator if needed
    let machines = fly.list_machines(&orchestrator_app).await
        .with_context(|| format!("Failed to list machines in {}", orchestrator_app))?;

    let orchestrator_machine = machines
        .iter()
        .find(|m| m.name == "orchestrator")
        .context(format!(
            "Orchestrator machine not found in '{}'. Is this a valid pool?",
            orchestrator_app
        ))?;

    if orchestrator_machine.state != "started" {
        tracing::info!("Starting orchestrator machine for result lookup");
        fly.start_machine(&orchestrator_app, &orchestrator_machine.id).await?;
        fly.wait_for_machine(&orchestrator_app, &orchestrator_machine.id, "started").await?;
    }

    // Fetch result via HTTP API
    let base_url = format!("https://{}.fly.dev", orchestrator_app);
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let response = http_client
        .get(format!("{}/runs/{}/result", base_url, run_id))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .send()
        .await
        .with_context(|| format!("Failed to fetch result for run {}", run_id))?;

    if !response.status().is_success() {
        anyhow::bail!("Failed to fetch run result: HTTP {}", response.status());
    }

    let result_response: GetRunResultResponse = response.json().await
        .context("Failed to parse result response")?;

    result_response
        .result
        .ok_or_else(|| anyhow::anyhow!(
            "No result available for run {}. {}",
            run_id,
            result_response.error.unwrap_or_else(|| "Run may still be in progress.".to_string())
        ))
}

/// Load a benchmark result from either a file or run ID.
pub async fn load_result(
    source: &str,
    pool: Option<&str>,
) -> Result<BenchmarkResult> {
    let source = ResultSource::parse(source);

    match source {
        ResultSource::File(path) => load_from_file(&path),
        ResultSource::RunId(run_id) => {
            let pool = pool.ok_or_else(|| anyhow::anyhow!(
                "Run ID '{}' requires --pool to specify which pool to query",
                run_id
            ))?;
            load_from_orchestrator(pool, &run_id).await
        }
    }
}
