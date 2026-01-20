//! Simple test of /exec endpoint with shell script
//!
//! Usage: cargo run --example test_exec_simple -- <app-name> <machine-id>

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
    println!("/exec Endpoint Test");
    println!("========================================");
    println!("App: {}", app_name);
    println!("Machine: {}", machine_id);
    println!();

    // Create test script
    println!("[1/3] Creating test script...");
    let script_content = r#"#!/bin/sh
cat <<'EOF'
{
  "test": "exec_endpoint",
  "status": "success",
  "machine": "fly.io",
  "timestamp": "2026-01-17"
}
EOF
exit 0
"#;
    let script_path = "/tmp/test_script.sh";
    std::fs::write(script_path, script_content)?;
    println!("✓ Script created");
    println!();

    // Upload to Tigris
    println!("[2/3] Uploading to Tigris...");
    let client = TigrisClient::from_env()?;
    let run_id = format!("exec_test_{}", chrono::Utc::now().timestamp());
    let binary_url = client.upload_binary(Path::new(script_path), &run_id).await?;
    println!("✓ Uploaded");
    println!("URL: {}...", &binary_url[..60.min(binary_url.len())]);
    println!();

    // Call /exec
    println!("[3/3] Calling /exec...");
    let exec_request = ExecRequest {
        binary_url: Some(binary_url),
        binary_name: "test_script.sh".to_string(),
        args: vec![],
        env: std::collections::HashMap::new(),
        timeout_secs: 30,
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

    println!("✓ Complete ({:.2}s)", response.duration_ms as f64 / 1000.0);
    println!();

    // Display results
    println!("========================================");
    println!("Results");
    println!("========================================");
    println!("Success: {}", response.success);
    println!("Exit code: {:?}", response.exit_code);
    println!("Duration: {}ms", response.duration_ms);
    println!();

    if !response.success {
        println!("Error: {:?}", response.error);
        if !response.stderr.is_empty() {
            println!("Stderr:\n{}", response.stderr);
        }
        return Err(anyhow::anyhow!("Execution failed"));
    }

    println!("Stdout:");
    println!("{}", response.stdout);

    // Try to parse as JSON
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&response.stdout) {
        println!();
        println!("✓ Valid JSON output:");
        println!("{}", serde_json::to_string_pretty(&json)?);
    }

    if !response.stderr.is_empty() {
        println!();
        println!("Stderr:");
        println!("{}", response.stderr);
    }

    println!();
    println!("========================================");
    println!("✓ /exec endpoint works!");
    println!("========================================");

    Ok(())
}
