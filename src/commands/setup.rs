/// Pool setup command - creates a complete benchmark pool from scratch.

use anyhow::{Context, Result};
use std::process::Command;
use tracing::{info, warn};

/// Configuration for pool setup.
pub struct PoolSetupConfig {
    /// Name of the pool (base name for Fly apps)
    /// Creates two apps: {name} (runners) and {name}-orchestrator
    pub name: String,
    /// Regions to create runners in
    pub regions: Vec<String>,
    /// Number of runner machines per region
    pub runners_per_region: usize,
    /// Fly organization slug
    pub org: String,
    /// Docker image to use
    pub image: String,
    /// Orchestrator region
    pub orchestrator_region: String,
}

impl PoolSetupConfig {
    /// Get the orchestrator app name
    pub fn orchestrator_app(&self) -> String {
        format!("{}-orchestrator", self.name)
    }

    /// Get the runners app name
    pub fn runners_app(&self) -> String {
        self.name.clone()
    }
}

impl Default for PoolSetupConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            regions: vec!["iad".to_string(), "fra".to_string(), "nrt".to_string()],
            runners_per_region: 2,
            org: "personal".to_string(),
            image: "registry.fly.io/fly-benchmark-engine:latest".to_string(),
            orchestrator_region: "iad".to_string(),
        }
    }
}

/// Set up a complete benchmark pool.
pub async fn setup_pool(config: PoolSetupConfig) -> Result<()> {
    let orchestrator_app = config.orchestrator_app();
    let runners_app = config.runners_app();

    println!("🚀 Setting up benchmark pool '{}'", config.name);
    println!("   Orchestrator app: {}", orchestrator_app);
    println!("   Runners app: {}", runners_app);
    println!();

    // 1. Create Fly apps (two separate apps for proper routing)
    // Use fly CLI directly since it uses stored auth credentials
    info!("Creating Fly apps...");

    // Create orchestrator app
    let app_create_result = Command::new("fly")
        .args(&["apps", "create", &orchestrator_app, "--org", &config.org])
        .output()
        .context("Failed to run fly apps create")?;

    if app_create_result.status.success() {
        println!("✅ Created orchestrator app '{}'", orchestrator_app);
    } else {
        let stderr = String::from_utf8_lossy(&app_create_result.stderr);
        if stderr.contains("already exists") {
            println!("⚠️  App '{}' already exists, continuing...", orchestrator_app);
        } else {
            warn!("Orchestrator app creation may have failed: {}", stderr);
            println!("⚠️  App '{}' may already exist, continuing...", orchestrator_app);
        }
    }

    // Create runners app
    let app_create_result = Command::new("fly")
        .args(&["apps", "create", &runners_app, "--org", &config.org])
        .output()
        .context("Failed to run fly apps create")?;

    if app_create_result.status.success() {
        println!("✅ Created runners app '{}'", runners_app);
    } else {
        let stderr = String::from_utf8_lossy(&app_create_result.stderr);
        if stderr.contains("already exists") {
            println!("⚠️  App '{}' already exists, continuing...", runners_app);
        } else {
            warn!("Runners app creation may have failed: {}", stderr);
            println!("⚠️  App '{}' may already exist, continuing...", runners_app);
        }
    }

    // 2. Create volume for SQLite database (in orchestrator app)
    info!("Creating volume for orchestrator database...");
    let volume_result = Command::new("fly")
        .args(&[
            "volumes",
            "create",
            "orchestrator_data",
            "--region",
            &config.orchestrator_region,
            "--size",
            "1",
            "--app",
            &orchestrator_app,
            "--yes",
        ])
        .output()
        .context("Failed to execute fly volumes create")?;

    if volume_result.status.success() {
        println!("✅ Created volume for orchestrator in {}", config.orchestrator_region);
    } else {
        let stderr = String::from_utf8_lossy(&volume_result.stderr);
        if stderr.contains("already exists") || stderr.contains("Volume already created") {
            println!("⚠️  Volume already exists, continuing...");
        } else {
            anyhow::bail!("Failed to create volume: {}", stderr);
        }
    }

    // 3. Deploy orchestrator machine with volume mount
    info!("Creating orchestrator machine...");
    info!("Deploying orchestrator via fly CLI...");

    let orchestrator_result = Command::new("fly")
        .args(&[
            "machine",
            "run",
            &config.image,
            "--entrypoint",
            "/bin/sh",
            "--name",
            "orchestrator",
            "--region",
            &config.orchestrator_region,
            "--app",
            &orchestrator_app,
            "--port",
            "443:8080/tcp:http:tls",
            "--env",
            &format!("RUNNERS_APP_NAME={}", runners_app),
            "--env",
            "DATABASE_PATH=/data/orchestrator.db",
            "--volume",
            "orchestrator_data:/data",
            "--",
            "-c",
            "fly-bench orchestrator -p 8080",
        ])
        .output()
        .context("Failed to create orchestrator machine")?;

    if !orchestrator_result.status.success() {
        let stderr = String::from_utf8_lossy(&orchestrator_result.stderr);
        anyhow::bail!("Failed to create orchestrator: {}", stderr);
    }

    println!("✅ Created orchestrator machine in {}", config.orchestrator_region);

    // 4. Set FLY_API_TOKEN secret on both apps
    info!("Setting FLY_API_TOKEN secrets...");
    let api_token = std::env::var("FLY_API_TOKEN")
        .context("FLY_API_TOKEN environment variable required")?;

    // Set on orchestrator app
    let secret_result = Command::new("fly")
        .args(&[
            "secrets",
            "set",
            &format!("FLY_API_TOKEN={}", api_token),
            "--app",
            &orchestrator_app,
        ])
        .output()
        .context("Failed to set secret")?;

    if secret_result.status.success() {
        println!("✅ Set FLY_API_TOKEN secret on orchestrator");
    } else {
        warn!("Failed to set secret on orchestrator");
    }

    // Set on runners app (needed for machine management)
    let secret_result = Command::new("fly")
        .args(&[
            "secrets",
            "set",
            &format!("FLY_API_TOKEN={}", api_token),
            "--app",
            &runners_app,
        ])
        .output()
        .context("Failed to set secret")?;

    if secret_result.status.success() {
        println!("✅ Set FLY_API_TOKEN secret on runners");
    } else {
        warn!("Failed to set secret on runners");
    }

    // 5. Create runner machines (in runners app) using fly CLI
    info!("Creating runner machines...");
    println!();

    let mut total_runners = 0;
    for region in &config.regions {
        for i in 0..config.runners_per_region {
            let machine_name = format!("{}-runner-{}", region, i);

            info!("Creating runner: {}", machine_name);

            // Use fly CLI to create runner machine (more reliable auth)
            let runner_result = Command::new("fly")
                .args(&[
                    "machine",
                    "run",
                    &config.image,
                    "--name",
                    &machine_name,
                    "--region",
                    region,
                    "--app",
                    &runners_app,
                    "--env",
                    "MODE=runner",
                    "--env",
                    "PORT=4444",
                    "--vm-size",
                    "shared-cpu-1x",
                    "--vm-memory",
                    "256",
                ])
                .output()
                .context(format!("Failed to run fly machine for {}", machine_name))?;

            if !runner_result.status.success() {
                let stderr = String::from_utf8_lossy(&runner_result.stderr);
                warn!("Failed to create runner {}: {}", machine_name, stderr);
                continue;
            }

            total_runners += 1;
            println!("  ✅ Created runner {}", machine_name);
        }
    }

    println!();
    println!("✅ Created {} runner machines across {} regions", total_runners, config.regions.len());

    // 7. Wait for orchestrator to be ready
    info!("Waiting for orchestrator to be ready...");
    let orchestrator_url = format!("https://{}.fly.dev/health", orchestrator_app);
    let client = reqwest::Client::new();

    for attempt in 1..=10 {
        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

        match client.get(&orchestrator_url).send().await {
            Ok(response) if response.status().is_success() => {
                println!("✅ Orchestrator is ready");
                break;
            }
            _ => {
                if attempt == 10 {
                    warn!("Orchestrator may not be ready yet, continuing anyway...");
                } else {
                    print!(".");
                    std::io::Write::flush(&mut std::io::stdout()).ok();
                }
            }
        }
    }

    // 8. Output summary
    println!();
    println!("🎉 Pool '{}' created successfully!", config.name);
    println!();
    println!("📊 Pool Summary:");
    println!("  Orchestrator:  https://{}.fly.dev", orchestrator_app);
    println!("  Runners app:   {}", runners_app);
    println!("  Regions:       {}", config.regions.join(", "));
    println!("  Runners:       {} machines ({} per region)", total_runners, config.runners_per_region);
    println!();
    println!("ℹ️  The orchestrator will automatically discover and sync runner machines on startup.");
    println!();
    println!("🚀 Next steps:");
    println!("  1. Run a benchmark:");
    println!("     fly-bench pool run --app {} --server-regions iad --client-regions fra,nrt --server-binary ./server --workload workload.yaml", config.name);
    println!("  2. Check pool status:");
    println!("     fly-bench pool status --app {}", config.name);
    println!();

    Ok(())
}
