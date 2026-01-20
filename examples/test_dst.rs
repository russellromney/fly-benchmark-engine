//! Test DST integration end-to-end
//!
//! Usage:
//!   cargo run --example test_dst -- <app-name> <machine-name>
//!
//! Example:
//!   cargo run --example test_dst -- fly-bench-pool iad-sm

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
        eprintln!("Usage: {} <app-name> <machine-name>", args[0]);
        eprintln!("Example: {} fly-bench-pool iad-sm", args[0]);
        std::process::exit(1);
    }

    let app_name = &args[1];
    let machine_name = &args[2];

    println!("===========================================");
    println!("DST Integration Test - Session 42");
    println!("===========================================");
    println!("App: {}", app_name);
    println!("Machine: {}", machine_name);
    println!();

    // Step 1: Build redlite-dst for linux/amd64
    println!("[1/4] Building redlite-dst for linux/amd64...");
    let binary_path = build_redlite_dst()?;
    let size = std::fs::metadata(&binary_path)?.len();
    println!("✓ Built redlite-dst ({:.2} MB)", size as f64 / 1_000_000.0);
    println!();

    // Step 2: Upload to Tigris
    println!("[2/4] Uploading to Tigris...");
    let client = TigrisClient::from_env()
        .context("Failed to create Tigris client (check AWS_* env vars)")?;

    let run_id = format!("dst_test_{}", chrono::Utc::now().timestamp());
    let binary_url = client.upload_binary(&binary_path, &run_id).await?;
    println!("✓ Uploaded successfully");
    println!("URL: {}...", &binary_url[..60.min(binary_url.len())]);
    println!();

    // Step 3: Call /exec on Fly runner
    println!("[3/4] Executing redlite-dst on Fly.io...");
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
        timeout_secs: 60,
    };

    let http_client = reqwest::Client::new();
    let url = format!("https://{}.fly.dev/exec", app_name);
    let response: ExecResponse = http_client
        .post(&url)
        .header("fly-force-instance-id", machine_name)
        .json(&exec_request)
        .send()
        .await
        .context("Failed to send /exec request")?
        .json()
        .await
        .context("Failed to parse /exec response")?;

    println!("✓ Execution complete ({:.2}s)", response.duration_ms as f64 / 1000.0);
    println!();

    // Step 4: Verify results
    println!("[4/4] Verifying results...");

    if !response.success {
        println!("✗ Execution failed!");
        println!("Exit code: {:?}", response.exit_code);
        println!("Stderr:\n{}", response.stderr);
        if let Some(error) = response.error {
            println!("Error: {}", error);
        }
        return Err(anyhow::anyhow!("Execution failed"));
    }

    // Try to parse stdout as JSON
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&response.stdout) {
        println!("✓ Valid JSON output");
        println!();
        println!("===========================================");
        println!("Results");
        println!("===========================================");
        println!("{}", serde_json::to_string_pretty(&json)?);
    } else {
        println!("⚠  Output is not JSON:");
        println!("{}", &response.stdout[..500.min(response.stdout.len())]);
    }

    if !response.stderr.is_empty() {
        println!();
        println!("Stderr:");
        println!("{}", response.stderr);
    }

    println!();
    println!("===========================================");
    println!("✓ Test Complete!");
    println!("===========================================");
    println!();
    println!("Next steps:");
    println!("1. Implement `fly-bench dst` command");
    println!("2. Add seed range distribution logic");
    println!("3. Test with multiple machines in parallel");

    Ok(())
}

fn build_redlite_dst() -> Result<std::path::PathBuf> {
    use std::process::Command;

    let project_root = std::env::current_dir()?;
    let redlite_dst_dir = project_root.join("../redlite/redlite-dst");

    // Check if target is installed
    let output = Command::new("rustup")
        .args(&["target", "list", "--installed"])
        .output()?;

    let targets = String::from_utf8_lossy(&output.stdout);
    if !targets.contains("x86_64-unknown-linux-gnu") {
        println!("Installing x86_64-unknown-linux-gnu target...");
        Command::new("rustup")
            .args(&["target", "add", "x86_64-unknown-linux-gnu"])
            .status()?;
    }

    // Build for Linux
    println!("Building redlite-dst...");
    let status = Command::new("cargo")
        .args(&["build", "--release", "--target", "x86_64-unknown-linux-gnu"])
        .current_dir(&redlite_dst_dir)
        .status()
        .context("Failed to run cargo build")?;

    if !status.success() {
        return Err(anyhow::anyhow!("cargo build failed"));
    }

    Ok(redlite_dst_dir.join("target/x86_64-unknown-linux-gnu/release/redlite-dst"))
}
