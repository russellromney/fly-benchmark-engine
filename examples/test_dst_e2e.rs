//! End-to-end DST test on Fly.io
//!
//! Usage: cargo run --example test_dst_e2e -- <app-name> <machine-id>

use anyhow::{Context, Result};
use fly_benchmark_engine::storage::TigrisClient;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Serialize)]
struct ExecRequest {
    binary_url: Option<String>,
    binary_name: String,
    args: Vec<String>,
    env: std::collections::HashMap<String, String>,
    timeout_secs: u32,
}

#[derive(Debug, Deserialize)]
struct ExecResponse {
    success: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    duration_ms: u64,
    error: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: {} <app-name> <machine-id>", args[0]);
        std::process::exit(1);
    }

    let app_name = &args[1];
    let machine_id = &args[2];

    println!("========================================");
    println!("DST End-to-End Test on Fly.io");
    println!("========================================");
    println!("App: {}", app_name);
    println!("Machine: {}", machine_id);
    println!();

    // Upload redlite-dst binary
    println!("[1/3] Uploading redlite-dst to Tigris...");
    let binary_path = Path::new("../redlite/redlite-dst/target/x86_64-unknown-linux-gnu/release/redlite-dst");
    if !binary_path.exists() {
        return Err(anyhow::anyhow!(
            "Binary not found: {:?}\nRun: cargo zigbuild --release --target x86_64-unknown-linux-gnu",
            binary_path
        ));
    }

    let size = std::fs::metadata(binary_path)?.len();
    println!("Binary size: {:.2} MB", size as f64 / 1_000_000.0);

    let client = TigrisClient::from_env()?;
    let run_id = format!("dst_e2e_{}", chrono::Utc::now().timestamp());
    let binary_url = client.upload_binary(binary_path, &run_id).await?;
    println!("✓ Uploaded");
    println!("URL: {}...", &binary_url[..60.min(binary_url.len())]);
    println!();

    // Execute DST test with seed range 0-10
    println!("[2/3] Running DST properties test (seeds 0-10)...");
    let exec_request = ExecRequest {
        binary_url: Some(binary_url),
        binary_name: "redlite-dst".to_string(),
        args: vec![
            "properties".to_string(),
            "--seed-start".to_string(),
            "0".to_string(),
            "--seed-end".to_string(),
            "10".to_string(),
            "--format".to_string(),
            "json".to_string(),
        ],
        env: std::collections::HashMap::new(),
        timeout_secs: 120,
    };

    let http_client = reqwest::Client::new();
    let url = format!("https://{}.fly.dev/exec", app_name);
    let response: ExecResponse = http_client
        .post(&url)
        .header("fly-force-instance-id", machine_id)
        .json(&exec_request)
        .send()
        .await
        .context("Failed to send /exec request")?
        .json()
        .await
        .context("Failed to parse /exec response")?;

    println!("✓ Execution complete ({:.2}s)", response.duration_ms as f64 / 1000.0);
    println!();

    // Parse and display results
    println!("[3/3] Parsing results...");

    if !response.success {
        println!("✗ Execution failed!");
        println!("Exit code: {:?}", response.exit_code);
        if !response.stderr.is_empty() {
            println!("Stderr:\n{}", response.stderr);
        }
        if let Some(error) = response.error {
            println!("Error: {}", error);
        }
        println!();
        println!("Stdout:\n{}", response.stdout);
        return Err(anyhow::anyhow!("DST execution failed"));
    }

    println!("========================================");
    println!("Results");
    println!("========================================");

    // Try to parse as JSON
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&response.stdout) {
        println!("{}", serde_json::to_string_pretty(&json)?);
        println!();

        // Extract key metrics if available
        if let Some(obj) = json.as_object() {
            if let Some(total) = obj.get("total_seeds").and_then(|v| v.as_u64()) {
                let passed = obj.get("passed").and_then(|v| v.as_u64()).unwrap_or(0);
                let failed = obj.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);

                println!("Summary:");
                println!("  Total seeds: {}", total);
                println!("  Passed: {}", passed);
                println!("  Failed: {}", failed);

                if failed > 0 {
                    println!();
                    println!("⚠  Failures detected!");
                    if let Some(failures) = obj.get("failures").and_then(|v| v.as_array()) {
                        for (i, failure) in failures.iter().enumerate() {
                            println!("  {}. {}", i + 1, failure);
                        }
                    }
                } else {
                    println!();
                    println!("✓ All tests passed!");
                }
            }
        }
    } else {
        println!("Output (not JSON):");
        println!("{}", &response.stdout[..500.min(response.stdout.len())]);
    }

    if !response.stderr.is_empty() {
        println!();
        println!("Stderr:");
        println!("{}", &response.stderr[..500.min(response.stderr.len())]);
    }

    println!();
    println!("========================================");
    println!("✓ DST End-to-End Test Complete!");
    println!("========================================");
    println!();
    println!("Next steps:");
    println!("1. Implement fly-bench dst command");
    println!("2. Add parallel execution across multiple machines");
    println!("3. Implement result aggregation");

    Ok(())
}
