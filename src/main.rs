use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

mod cli;
mod client;
mod compare;
mod config;
mod fly;
mod metrics;
mod pool;
mod storage;
mod tui;
mod workload;

use cli::{Cli, Commands, CompareFormat, OptimizeMetric, OutputFormat, PoolCommands};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "fly_bench=info".into()),
        ))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Run {
            system,
            topology,
            workload,
            output,
            dry_run,
        } => {
            run_benchmark(system, topology, workload, output, dry_run).await?;
        }
        Commands::Validate {
            system,
            topology,
            workload,
        } => {
            validate_configs(system, topology, workload)?;
        }
        Commands::Client { port } => {
            client::run_client_server(port).await?;
        }
        Commands::Runner { port } => {
            client::run_runner_server(port).await?;
        }
        Commands::Orchestrator { port } => {
            // Use v2 orchestrator with lease-based run queue (Phase 2.6)
            let database_path = std::env::var("DATABASE_PATH")
                .unwrap_or_else(|_| "/data/orchestrator.db".to_string());
            client::run_orchestrator_server_v2(port, &database_path).await?;
        }
        Commands::Pool { command } => {
            handle_pool_command(command).await?;
        }
        Commands::Deploy {
            app,
            machine,
            binary,
            port,
            env,
            args,
            health_path,
        } => {
            handle_deploy_command(app, machine, binary, port, env, args, health_path).await?;
        }
        Commands::Status { app, machine, format } => {
            handle_status_command(app, machine, format).await?;
        }
        Commands::Stop {
            app,
            machine,
            force,
            timeout,
        } => {
            handle_stop_command(app, machine, force, timeout).await?;
        }
        Commands::Logs {
            app,
            machine,
            follow,
        } => {
            handle_logs_command(app, machine, follow).await?;
        }
        Commands::Dst {
            app,
            binary,
            command,
            seeds,
            machines,
            output,
            args,
        } => {
            handle_dst_command(app, binary, command, seeds, machines, output, args).await?;
        }
        Commands::Matrix {
            app,
            server_binary,
            server_port,
            workload,
            system,
            topology,
            variables,
            server_regions,
            client_regions,
            server_env,
            server_args,
            server_health_path,
            dry_run,
            parallel,
            optimize,
            output,
            format,
            no_stream,
            use_orchestrator,
        } => {
            handle_matrix_command(
                app,
                server_binary,
                server_port,
                workload,
                system,
                topology,
                variables,
                server_regions,
                client_regions,
                server_env,
                server_args,
                server_health_path,
                dry_run,
                parallel,
                optimize,
                output,
                format,
                no_stream,
                use_orchestrator,
            )
            .await?;
        }
        Commands::PackageRun {
            app,
            package,
            setup_commands,
            run,
            machines,
            workdir,
            timeout,
            output,
            include,
        } => {
            handle_package_run_command(
                app,
                package,
                setup_commands,
                run,
                machines,
                workdir,
                timeout,
                output,
                include,
            )
            .await?;
        }
        Commands::Compare {
            baseline,
            candidate,
            pool,
            format,
        } => {
            handle_compare_command(baseline, candidate, pool, format).await?;
        }
    }

    Ok(())
}

async fn handle_pool_command(command: PoolCommands) -> Result<()> {
    use pool::{print_pool_status, PoolConfig, PoolManager};

    match command {
        PoolCommands::Setup {
            name,
            regions,
            runners_per_region,
            org,
            image,
            orchestrator_region,
        } => {
            // Import the setup module
            mod setup {
                include!("commands/setup.rs");
            }

            let config = setup::PoolSetupConfig {
                name: name.clone(),
                regions: regions.clone(),
                runners_per_region,
                org: org.clone(),
                image: image.unwrap_or_else(|| "registry.fly.io/fly-benchmark-engine:latest".to_string()),
                orchestrator_region: orchestrator_region.clone(),
            };

            setup::setup_pool(config).await?;
        }

        PoolCommands::Create { config, image } => {
            let manager = PoolManager::new()?;
            let pool_config = PoolConfig::from_file(&config)?;
            let status = manager.create(&pool_config, image.as_deref()).await?;

            println!();
            println!("Pool created successfully!");
            println!();
            print_pool_status(&status);
        }

        PoolCommands::List { app, config, format } => {
            let manager = PoolManager::new()?;
            let app_name = get_app_name(app, config)?;
            let status = manager.list(&app_name).await?;

            match format {
                OutputFormat::Table => {
                    print_pool_status(&status);
                }
                OutputFormat::Json => {
                    println!("{}", serde_json::to_string_pretty(&status)?);
                }
            }
        }

        PoolCommands::Destroy { app, config, force } => {
            let app_name = get_app_name(app, config)?;
            pool_destroy(&app_name, force).await?;
        }

        PoolCommands::Start { app, machines } => {
            let manager = PoolManager::new()?;
            manager.start_machines(&app, &machines).await?;
            println!("Machines started: {}", machines.join(", "));
        }

        PoolCommands::Stop { app, machines } => {
            let manager = PoolManager::new()?;
            manager.stop_machines(&app, &machines).await?;
            println!("Machines stopped: {}", machines.join(", "));
        }

        PoolCommands::Status { app } => {
            pool_status(&app).await?;
        }

        PoolCommands::Run {
            app,
            server_regions,
            client_regions,
            server_binary,
            server_port,
            server_env,
            server_args,
            server_health_path,
            workload,
            output,
        } => {
            // Parse workload configuration
            let workload_config: config::WorkloadConfig = config::load_yaml(&workload)?;

            // Parse server args from single string if provided, handling quoted arguments
            let args: Vec<String> = match server_args {
                Some(s) => shell_words::split(&s)
                    .context("Failed to parse --server-args (check quoting)")?,
                None => vec![],
            };

            // Use server regions as client regions if not specified
            let client_regs = client_regions.unwrap_or_else(|| server_regions.clone());

            let result = run_with_lease_system(
                app,
                server_regions,
                client_regs,
                server_binary,
                server_port,
                server_env,
                args,
                server_health_path,
                workload_config,
            )
            .await?;

            let json = serde_json::to_string_pretty(&result)?;

            if let Some(path) = output {
                std::fs::write(&path, &json)?;
                tracing::info!(path = %path.display(), "Results written to file");
            } else {
                println!("{}", json);
            }
        }
    }

    Ok(())
}

/// Display pool status including runs, leases, and machines.
async fn pool_status(app: &str) -> Result<()> {
    use client::{ListLeasesResponse, ListMachinesResponse, ListRunsResponse};
    use fly::client::FlyClient;

    // Two-app architecture: orchestrator is in {app}-orchestrator
    let orchestrator_app = format!("{}-orchestrator", app);
    let base_url = format!("https://{}.fly.dev", orchestrator_app);

    // 1. Ensure orchestrator is running
    let fly = FlyClient::new()?;
    let machines = fly.list_machines(&orchestrator_app).await?;
    let orchestrator_machine = machines
        .iter()
        .find(|m| m.name == "orchestrator")
        .context(format!(
            "Orchestrator machine not found in '{}'. Run 'pool setup' first.",
            orchestrator_app
        ))?;

    if orchestrator_machine.state != "started" {
        tracing::info!("Starting orchestrator machine");
        fly.start_machine(&orchestrator_app, &orchestrator_machine.id).await?;
        fly.wait_for_machine(&orchestrator_app, &orchestrator_machine.id, "started").await?;
    }

    // 2. Fetch data from orchestrator
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let runs_response = http_client
        .get(format!("{}/runs", base_url))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .send()
        .await
        .context("Failed to fetch runs")?;

    if !runs_response.status().is_success() {
        anyhow::bail!("Failed to fetch runs: {}", runs_response.status());
    }

    let runs: ListRunsResponse = runs_response.json().await?;

    let leases_response = http_client
        .get(format!("{}/leases", base_url))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .send()
        .await
        .context("Failed to fetch leases")?;

    if !leases_response.status().is_success() {
        anyhow::bail!("Failed to fetch leases: {}", leases_response.status());
    }

    let leases: ListLeasesResponse = leases_response.json().await?;

    let machines_response = http_client
        .get(format!("{}/machines", base_url))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .send()
        .await
        .context("Failed to fetch machines")?;

    if !machines_response.status().is_success() {
        anyhow::bail!("Failed to fetch machines: {}", machines_response.status());
    }

    let pool_machines: ListMachinesResponse = machines_response.json().await?;

    // 3. Display formatted output
    println!("========================================");
    println!("Pool Status: {}", app);
    println!("========================================");
    println!("Orchestrator: https://{}.fly.dev", orchestrator_app);
    println!("Machines: {} total", pool_machines.machines.len());
    println!();

    // Active runs
    let active_runs: Vec<_> = runs
        .runs
        .iter()
        .filter(|r| r.state != "completed" && r.state != "failed")
        .collect();

    if active_runs.is_empty() {
        println!("Active Runs: None");
    } else {
        println!("Active Runs:");
        for run in &active_runs {
            let run_leases: Vec<_> = leases
                .leases
                .iter()
                .filter(|l| l.run_id == run.id)
                .collect();

            let machine_info = if run_leases.is_empty() {
                "no machines assigned".to_string()
            } else {
                run_leases
                    .iter()
                    .map(|l| {
                        let machine = pool_machines
                            .machines
                            .iter()
                            .find(|m| m.id == l.machine_id)
                            .map(|m| format!("{}:{}", m.region, l.role))
                            .unwrap_or_else(|| format!("{}:{}", l.machine_id, l.role));
                        machine
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };

            println!(
                "  {} | {:8} | {} | {}",
                run.id, run.state, machine_info, run.created_at
            );
        }
    }
    println!();

    // Leases
    if leases.leases.is_empty() {
        println!("Active Leases: None");
    } else {
        println!("Active Leases:");
        for lease in &leases.leases {
            // Parse expires_at and calculate remaining time
            let expires_info = if let Ok(expires_at) = chrono::DateTime::parse_from_rfc3339(&lease.expires_at) {
                let now = chrono::Utc::now();
                let remaining = expires_at.signed_duration_since(now);
                let mins = remaining.num_minutes();
                let secs = remaining.num_seconds() % 60;
                if mins > 0 {
                    format!("expires in {}m {}s", mins, secs)
                } else {
                    format!("expires in {}s", secs)
                }
            } else {
                format!("expires at {}", lease.expires_at)
            };

            let machine_name = pool_machines
                .machines
                .iter()
                .find(|m| m.id == lease.machine_id)
                .map(|m| m.region.clone())
                .unwrap_or_else(|| lease.machine_id.clone());

            println!(
                "  {} | {} | {:8} | {}",
                lease.run_id, machine_name, lease.role, expires_info
            );
        }
    }
    println!();

    // Machine availability
    let leased_machine_ids: std::collections::HashSet<_> =
        leases.leases.iter().map(|l| l.machine_id.as_str()).collect();

    let available: Vec<_> = pool_machines
        .machines
        .iter()
        .filter(|m| !leased_machine_ids.contains(m.id.as_str()) && m.state == "available")
        .collect();

    let leased: Vec<_> = pool_machines
        .machines
        .iter()
        .filter(|m| leased_machine_ids.contains(m.id.as_str()))
        .collect();

    println!("Machine Availability:");
    println!("  Available: {} machines", available.len());
    if !available.is_empty() {
        for machine in &available {
            println!("    • {} ({})", machine.region, machine.name);
        }
    }
    println!("  Leased: {} machines", leased.len());
    if !leased.is_empty() {
        for machine in &leased {
            println!("    • {} ({})", machine.region, machine.name);
        }
    }

    println!("========================================");

    Ok(())
}

/// Destroy a pool including orchestrator and runner apps.
async fn pool_destroy(app: &str, force: bool) -> Result<()> {
    use client::{ListRunsResponse};
    use fly::client::FlyClient;
    use std::io::{self, Write};

    // Two-app architecture: orchestrator is in {app}-orchestrator, runners in {app}
    let orchestrator_app = format!("{}-orchestrator", app);
    let runner_app = app.to_string();

    println!("========================================");
    println!("Pool Destruction: {}", app);
    println!("========================================");
    println!("This will delete:");
    println!("  • Orchestrator app: {}", orchestrator_app);
    println!("  • Runner app: {}", runner_app);
    println!("  • All machines in both apps");
    println!("  • All volumes");
    println!();

    let fly = FlyClient::new()?;

    // 1. Check for active runs via orchestrator API (if orchestrator exists)
    let mut active_runs = 0;
    if fly.app_exists(&orchestrator_app).await? {
        let machines = fly.list_machines(&orchestrator_app).await;
        if let Ok(machines) = machines {
            if let Some(orchestrator_machine) = machines.iter().find(|m| m.name == "orchestrator") {
                if orchestrator_machine.state == "started" {
                    let base_url = format!("https://{}.fly.dev", orchestrator_app);
                    let http_client = reqwest::Client::builder()
                        .timeout(std::time::Duration::from_secs(10))
                        .build()?;

                    if let Ok(response) = http_client
                        .get(format!("{}/runs", base_url))
                        .header("fly-force-instance-id", &orchestrator_machine.id)
                        .send()
                        .await
                    {
                        if response.status().is_success() {
                            if let Ok(runs) = response.json::<ListRunsResponse>().await {
                                active_runs = runs
                                    .runs
                                    .iter()
                                    .filter(|r| r.state == "running" || r.state == "queued")
                                    .count();
                            }
                        }
                    }
                }
            }
        }
    }

    if active_runs > 0 {
        println!("⚠️  {} active runs will be cancelled", active_runs);
        println!();
    }

    // 2. Request confirmation unless --force
    if !force {
        print!("Type 'yes' to confirm destruction: ");
        io::stdout().flush()?;

        let mut input = String::new();
        io::stdin().read_line(&mut input)?;

        if input.trim() != "yes" {
            println!("Destruction cancelled");
            return Ok(());
        }
        println!();
    }

    println!("Destroying pool...");
    println!();

    // 3. Delete orchestrator app (with machines and volume)
    if fly.app_exists(&orchestrator_app).await? {
        println!("[1/2] Deleting orchestrator app: {}", orchestrator_app);

        // List and delete machines
        if let Ok(machines) = fly.list_machines(&orchestrator_app).await {
            for machine in &machines {
                print!("  Stopping machine: {}...", machine.name);
                let _ = fly.stop_machine(&orchestrator_app, &machine.id).await;
                println!(" ✓");

                print!("  Deleting machine: {}...", machine.name);
                match fly.delete_machine(&orchestrator_app, &machine.id, true).await {
                    Ok(_) => println!(" ✓"),
                    Err(e) if force => println!(" ⚠️  {}", e),
                    Err(e) => return Err(e),
                }
            }
        }

        // Delete volume via fly CLI
        print!("  Deleting volume orchestrator_data...");
        let volume_result = std::process::Command::new("fly")
            .args(&[
                "volumes",
                "destroy",
                "-a",
                &orchestrator_app,
                "orchestrator_data",
                "--yes",
            ])
            .output();

        match volume_result {
            Ok(output) if output.status.success() => println!(" ✓"),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if force || stderr.contains("not found") || stderr.contains("does not exist") {
                    println!(" ⚠️  {}", stderr.trim());
                } else {
                    anyhow::bail!("Failed to delete volume: {}", stderr);
                }
            }
            Err(e) if force => println!(" ⚠️  {}", e),
            Err(e) => return Err(e.into()),
        }

        // Delete orchestrator app
        print!("  Deleting app: {}...", orchestrator_app);
        match fly.delete_app(&orchestrator_app).await {
            Ok(_) => println!(" ✓"),
            Err(e) if force => println!(" ⚠️  {}", e),
            Err(e) => return Err(e),
        }

        println!();
    } else {
        println!("[1/2] Orchestrator app not found, skipping");
        println!();
    }

    // 4. Delete runner app (with machines)
    if fly.app_exists(&runner_app).await? {
        println!("[2/2] Deleting runner app: {}", runner_app);

        // List and delete machines
        if let Ok(machines) = fly.list_machines(&runner_app).await {
            for machine in &machines {
                print!("  Stopping machine: {}...", machine.name);
                let _ = fly.stop_machine(&runner_app, &machine.id).await;
                println!(" ✓");

                print!("  Deleting machine: {}...", machine.name);
                match fly.delete_machine(&runner_app, &machine.id, true).await {
                    Ok(_) => println!(" ✓"),
                    Err(e) if force => println!(" ⚠️  {}", e),
                    Err(e) => return Err(e),
                }
            }
        }

        // Delete runner app
        print!("  Deleting app: {}...", runner_app);
        match fly.delete_app(&runner_app).await {
            Ok(_) => println!(" ✓"),
            Err(e) if force => println!(" ⚠️  {}", e),
            Err(e) => return Err(e),
        }

        println!();
    } else {
        println!("[2/2] Runner app not found, skipping");
        println!();
    }

    println!("========================================");
    println!("✓ Pool '{}' destroyed successfully", app);
    println!("========================================");

    Ok(())
}

/// Run benchmark using the Phase 2.6 lease-based system.
///
/// This uploads the binary to Tigris, submits a run to the orchestrator's queue,
/// and polls for completion. The orchestrator handles machine allocation via leases.
///
/// The pool uses two Fly apps:
/// - `{app}-orchestrator`: The orchestrator machine with lease database
/// - `{app}`: Runner machines in various regions
async fn run_with_lease_system(
    app: String,
    server_regions: Vec<String>,
    client_regions: Vec<String>,
    server_binary: std::path::PathBuf,
    server_port: u16,
    server_env: Vec<(String, String)>,
    server_args: Vec<String>,
    server_health_path: Option<String>,
    workload: config::WorkloadConfig,
) -> Result<metrics::BenchmarkResult> {
    use client::{GetRunResultResponse, GetRunStatusResponse, SubmitRunRequest, SubmitRunResponse};
    use fly::client::FlyClient;
    use storage::TigrisClient;

    // Two-app architecture: orchestrator is in {app}-orchestrator, runners in {app}
    let orchestrator_app = format!("{}-orchestrator", app);

    let run_id = format!("run_{}", &uuid::Uuid::new_v4().to_string()[..8]);

    // 1. Upload binary to Tigris
    tracing::info!(
        binary = %server_binary.display(),
        run_id = %run_id,
        "Uploading binary to Tigris"
    );

    let tigris = TigrisClient::from_env()
        .context("Tigris storage is required. Set AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_ENDPOINT_URL, BUCKET_NAME")?;
    let binary_url = tigris.upload_binary(&server_binary, &run_id).await?;

    tracing::info!(url = %binary_url, "Binary uploaded");

    // 2. Find orchestrator machine (in orchestrator app)
    let fly = FlyClient::new()?;
    let machines = fly.list_machines(&orchestrator_app).await?;
    let orchestrator_machine = machines
        .iter()
        .find(|m| m.name == "orchestrator")
        .context(format!(
            "Orchestrator machine not found in '{}'. Run 'pool setup' first.",
            orchestrator_app
        ))?;

    // 3. Start orchestrator if not running
    if orchestrator_machine.state != "started" {
        tracing::info!("Starting orchestrator machine");
        fly.start_machine(&orchestrator_app, &orchestrator_machine.id).await?;
        fly.wait_for_machine(&orchestrator_app, &orchestrator_machine.id, "started").await?;
    }

    // 4. Submit run to orchestrator
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;

    let orchestrator_url = format!("https://{}.fly.dev", orchestrator_app);

    let submit_request = SubmitRunRequest {
        server_regions,
        client_regions,
        server_binary_url: binary_url,
        server_port,
        server_env,
        server_args,
        server_health_path,
        workload,
    };

    tracing::info!(
        url = %orchestrator_url,
        "Submitting run to orchestrator"
    );

    let response = http_client
        .post(format!("{}/runs", orchestrator_url))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .json(&submit_request)
        .send()
        .await
        .context("Failed to submit run")?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Submit run failed with status {}: {}", status, body);
    }

    let submit_response: SubmitRunResponse = response
        .json()
        .await
        .context("Failed to parse submit response")?;

    let submitted_run_id = submit_response.run_id;
    tracing::info!(run_id = %submitted_run_id, "Run submitted");
    println!("✓ Run submitted: {}", submitted_run_id);

    // 5. Poll for completion
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let status_response = http_client
            .get(format!("{}/runs/{}", orchestrator_url, submitted_run_id))
            .header("fly-force-instance-id", &orchestrator_machine.id)
            .send()
            .await
            .context("Failed to get run status")?;

        if !status_response.status().is_success() {
            tracing::warn!(
                status = %status_response.status(),
                "Status request returned error"
            );
            continue;
        }

        let status: GetRunStatusResponse = status_response
            .json()
            .await
            .context("Failed to parse status response")?;

        match status.state.as_str() {
            "queued" => {
                println!("⏳ Queued...");
            }
            "running" => {
                println!("🚀 Running...");
            }
            "completed" => {
                println!("✓ Run completed");
                break;
            }
            "failed" => {
                let error = status.error.unwrap_or_else(|| "Unknown error".to_string());
                anyhow::bail!("Run failed: {}", error);
            }
            other => {
                tracing::warn!(state = %other, "Unknown state");
            }
        }
    }

    // 6. Fetch results
    let result_response = http_client
        .get(format!("{}/runs/{}/result", orchestrator_url, submitted_run_id))
        .header("fly-force-instance-id", &orchestrator_machine.id)
        .send()
        .await
        .context("Failed to get run result")?;

    if !result_response.status().is_success() {
        let status = result_response.status();
        let body = result_response.text().await.unwrap_or_default();
        anyhow::bail!("Result request failed with status {}: {}", status, body);
    }

    let result: GetRunResultResponse = result_response
        .json()
        .await
        .context("Failed to parse result response")?;

    if !result.available {
        if let Some(error) = result.error {
            anyhow::bail!("Run failed: {}", error);
        } else {
            anyhow::bail!("Result not available");
        }
    }

    result.result.context("Result marked available but no data")
}

/// Run benchmark using remote orchestration on Fly.io (legacy).
///
/// This uploads the binary to Tigris, starts an orchestrator machine,
/// and coordinates the benchmark over Fly's private network.
#[allow(dead_code)]
async fn run_remote_orchestration(
    app: String,
    server: String,
    server_binary: std::path::PathBuf,
    server_port: u16,
    server_env: std::collections::HashMap<String, String>,
    server_args: Vec<String>,
    server_health_path: Option<String>,
    client_machines: Vec<String>,
    workload: config::WorkloadConfig,
    stop_after: bool,
    orchestrator_machine: Option<String>,
) -> Result<metrics::BenchmarkResult> {
    use client::{BenchmarkRequest, JobState, JobStatusResponse};
    use fly::client::FlyClient;
    use storage::TigrisClient;

    let run_id = format!("run_{}", &uuid::Uuid::new_v4().to_string()[..8]);

    // 1. Upload binary to Tigris
    tracing::info!(
        binary = %server_binary.display(),
        run_id = %run_id,
        "Uploading binary to Tigris"
    );

    let tigris = TigrisClient::from_env()
        .context("Tigris storage is required for remote orchestration")?;
    let binary_url = tigris.upload_binary(&server_binary, &run_id).await?;

    let binary_name = server_binary
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "server".to_string());

    tracing::info!(url = %binary_url, "Binary uploaded");

    // 2. Determine orchestrator machine (use server if not specified)
    let orchestrator_name = orchestrator_machine.unwrap_or_else(|| server.clone());

    // 3. Start orchestrator machine
    let fly = FlyClient::new()?;
    let machines = fly.list_machines(&app).await?;
    let orchestrator_machine_info = machines
        .iter()
        .find(|m| m.name == orchestrator_name)
        .context(format!(
            "Orchestrator machine '{}' not found in pool",
            orchestrator_name
        ))?;

    tracing::info!(
        machine = %orchestrator_name,
        "Starting orchestrator machine"
    );

    fly.start_machine(&app, &orchestrator_machine_info.id).await?;
    fly.wait_for_machine(&app, &orchestrator_machine_info.id, "started").await?;

    // 4. Send benchmark request to orchestrator
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;

    let orchestrator_url = format!("https://{}.fly.dev", app);

    let benchmark_request = BenchmarkRequest {
        app: app.clone(),
        server_machine: server,
        server_binary_url: binary_url,
        server_binary_name: binary_name,
        server_port,
        server_env,
        server_args,
        server_health_path,
        client_machines,
        workload,
        stop_after,
        use_private_network: false, // Use public URLs by default
    };

    tracing::info!(
        url = %orchestrator_url,
        machine_id = %orchestrator_machine_info.id,
        "Sending benchmark request to orchestrator"
    );

    let response = http_client
        .post(format!("{}/benchmark", orchestrator_url))
        .header("fly-force-instance-id", &orchestrator_machine_info.id)
        .json(&benchmark_request)
        .send()
        .await
        .context("Failed to send benchmark request")?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Benchmark request failed with status {}: {}", status, body);
    }

    let start_response: client::BenchmarkStartResponse = response
        .json()
        .await
        .context("Failed to parse benchmark start response")?;

    tracing::info!(job_id = %start_response.job_id, "Benchmark job started");

    // 5. Poll for status until complete
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let status_response = http_client
            .get(format!("{}/status", orchestrator_url))
            .header("fly-force-instance-id", &orchestrator_machine_info.id)
            .send()
            .await
            .context("Failed to get job status")?;

        if !status_response.status().is_success() {
            tracing::warn!(
                status = %status_response.status(),
                "Status request returned error"
            );
            continue;
        }

        let status: JobStatusResponse = status_response
            .json()
            .await
            .context("Failed to parse status response")?;

        match status.state {
            JobState::Pending | JobState::Running => {
                if let Some(phase) = status.phase {
                    if let Some(progress) = &status.progress {
                        tracing::info!(
                            phase = %phase,
                            progress = %format!("{}/{}", progress.completed, progress.total),
                            description = ?progress.description,
                            "Job in progress"
                        );
                    } else {
                        tracing::info!(phase = %phase, "Job in progress");
                    }
                }
            }
            JobState::Complete => {
                tracing::info!("Job completed, fetching results");
                break;
            }
            JobState::Failed => {
                let error = status.error.unwrap_or_else(|| "Unknown error".to_string());
                anyhow::bail!("Benchmark job failed: {}", error);
            }
        }
    }

    // 6. Fetch results
    let result_response = http_client
        .get(format!("{}/result", orchestrator_url))
        .header("fly-force-instance-id", &orchestrator_machine_info.id)
        .send()
        .await
        .context("Failed to get job result")?;

    if !result_response.status().is_success() {
        let status = result_response.status();
        let body = result_response.text().await.unwrap_or_default();
        anyhow::bail!("Result request failed with status {}: {}", status, body);
    }

    let result: client::JobResultResponse = result_response
        .json()
        .await
        .context("Failed to parse result response")?;

    if !result.available {
        if let Some(error) = result.error {
            anyhow::bail!("Benchmark failed: {}", error);
        } else {
            anyhow::bail!("Benchmark result not available");
        }
    }

    let benchmark_result = result.result.context("Result marked available but no data")?;

    // 7. Stop orchestrator machine
    tracing::info!(
        machine = %orchestrator_name,
        "Stopping orchestrator machine"
    );
    let _ = fly.stop_machine(&app, &orchestrator_machine_info.id).await;

    Ok(benchmark_result)
}

/// Get app name from either --app flag or --config file.
fn get_app_name(app: Option<String>, config: Option<std::path::PathBuf>) -> Result<String> {
    match (app, config) {
        (Some(app), _) => Ok(app),
        (None, Some(config_path)) => {
            let pool_config = pool::PoolConfig::from_file(&config_path)?;
            Ok(pool_config.app)
        }
        (None, None) => {
            anyhow::bail!("Either --app or --config must be specified")
        }
    }
}

async fn run_benchmark(
    system_path: std::path::PathBuf,
    topology_path: std::path::PathBuf,
    workload_path: std::path::PathBuf,
    output_path: Option<std::path::PathBuf>,
    dry_run: bool,
) -> Result<()> {
    use config::{SystemConfig, TopologyConfig, WorkloadConfig};
    use fly::orchestrator::Orchestrator;
    use metrics::BenchmarkResult;

    tracing::info!("Loading configuration files...");

    let system: SystemConfig = config::load_yaml(&system_path)?;
    let topology: TopologyConfig = config::load_yaml(&topology_path)?;
    let workload: WorkloadConfig = config::load_yaml(&workload_path)?;

    tracing::info!(
        system = %system.name,
        topology = %topology.name,
        protocol = ?workload.protocol,
        "Configuration loaded"
    );

    if dry_run {
        tracing::info!("Dry run mode - validating configuration only");
        println!("Configuration valid:");
        println!("  System: {} ({})", system.name, system.image);
        println!("  Topology: {} ({} machines)", topology.name, topology.machines.len());
        println!("  Workload: {:?} protocol, {} operations", workload.protocol, workload.operations.len());
        return Ok(());
    }

    let orchestrator = Orchestrator::new()?;
    let result: BenchmarkResult = orchestrator.run(system, topology, workload).await?;

    let json = serde_json::to_string_pretty(&result)?;

    if let Some(path) = output_path {
        std::fs::write(&path, &json)?;
        tracing::info!(path = %path.display(), "Results written to file");
    } else {
        println!("{}", json);
    }

    Ok(())
}

/// Aggregate DST results from SQLite databases downloaded from Tigris.
async fn aggregate_dst_results_from_dbs(
    db_paths: Vec<(String, PathBuf)>, // (machine_id, db_path)
) -> Result<(u64, u64, Vec<serde_json::Value>)> {
    use rusqlite::Connection;

    let mut total_passed = 0u64;
    let mut total_failed = 0u64;
    let mut all_failures = Vec::new();

    for (machine_id, db_path) in db_paths {
        tracing::info!(machine_id = %machine_id, path = %db_path.display(), "Processing database");

        let conn = Connection::open(&db_path)
            .with_context(|| format!("Failed to open database: {}", db_path.display()))?;

        // Query results from the database
        let mut stmt = conn.prepare(
            "SELECT test_name, seed, passed, duration_ms, error FROM results"
        )?;

        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?, // test_name
                row.get::<_, i64>(1)?,    // seed
                row.get::<_, bool>(2)?,   // passed
                row.get::<_, i64>(3)?,    // duration_ms
                row.get::<_, Option<String>>(4)?, // error
            ))
        })?;

        for result in rows {
            let (test_name, seed, passed, duration_ms, error) = result?;

            if passed {
                total_passed += 1;
            } else {
                total_failed += 1;

                // Collect failure details
                let failure_json = serde_json::json!({
                    "machine_id": machine_id,
                    "test_name": test_name,
                    "seed": seed,
                    "duration_ms": duration_ms,
                    "error": error,
                });
                all_failures.push(failure_json);
            }
        }
    }

    Ok((total_passed, total_failed, all_failures))
}

async fn handle_dst_command(
    app: String,
    binary: PathBuf,
    command: String,
    seeds: u64,
    machines: Option<usize>,
    output: Option<PathBuf>,
    args: Option<String>,
) -> Result<()> {
    use client::{ExecRequest, ExecResponse};
    use fly::FlyClient;
    use storage::TigrisClient;

    println!("========================================");
    println!("DST Distributed Execution");
    println!("========================================");
    println!("App: {}", app);
    println!("Binary: {}", binary.display());
    println!("Command: {}", command);
    println!("Seeds: {}", seeds);
    println!();

    // Validate binary exists and is readable
    if !binary.exists() {
        return Err(anyhow::anyhow!(
            "Binary not found: {}\nPlease build the binary first.",
            binary.display()
        ));
    }
    if !binary.is_file() {
        return Err(anyhow::anyhow!(
            "Path is not a file: {}",
            binary.display()
        ));
    }

    // Get pool machines
    println!("[1/5] Discovering pool machines...");
    let fly_client = FlyClient::new()
        .context("Failed to create Fly client. Check FLY_API_TOKEN environment variable.")?;
    let pool_machines = fly_client.list_machines(&app).await
        .with_context(|| format!("Failed to list machines for app '{}'", app))?;

    // Filter to started machines
    let available_machines: Vec<_> = pool_machines
        .iter()
        .filter(|m| m.state == "started")
        .collect();

    if available_machines.is_empty() {
        let stopped_count = pool_machines.iter().filter(|m| m.state == "stopped").count();
        if stopped_count > 0 {
            return Err(anyhow::anyhow!(
                "No started machines in pool '{}'. Found {} stopped machines.\nStart them with: fly machine start --app {}",
                app, stopped_count, app
            ));
        } else {
            return Err(anyhow::anyhow!(
                "No machines found in pool '{}'. Create machines first.",
                app
            ));
        }
    }

    let machine_count = machines.unwrap_or(available_machines.len()).min(available_machines.len());
    let selected_machines = &available_machines[..machine_count];

    println!("✓ Found {} available machines, using {}", available_machines.len(), machine_count);
    for machine in selected_machines {
        println!("  • {} ({})", machine.id, machine.region);
    }
    println!();

    // Upload binary to Tigris
    println!("[2/5] Uploading binary to Tigris...");
    let tigris_client = TigrisClient::from_env()?;
    let run_id = format!("dst_{}", chrono::Utc::now().timestamp());

    let binary_size = std::fs::metadata(&binary)?.len();
    println!("Binary size: {:.2} MB", binary_size as f64 / 1_000_000.0);

    let binary_url = tigris_client.upload_binary(&binary, &run_id).await?;
    println!("✓ Uploaded to Tigris");
    println!();

    // Calculate seed ranges
    println!("[3/5] Calculating seed ranges...");
    let seeds_per_machine = seeds / machine_count as u64;
    let remainder = seeds % machine_count as u64;

    let mut seed_ranges = Vec::new();
    let mut current_seed = 0u64;

    for i in 0..machine_count {
        let extra = if i < remainder as usize { 1 } else { 0 };
        let count = seeds_per_machine + extra;
        seed_ranges.push((current_seed, current_seed + count));
        current_seed += count;
    }

    println!("Seed distribution:");
    for (i, (start, end)) in seed_ranges.iter().enumerate() {
        println!("  • Machine {} ({}): seeds {}-{} ({} seeds)",
            i, selected_machines[i].region, start, end - 1, end - start);
    }
    println!();

    // Execute on all machines in parallel with progress reporting
    println!("[4/5] Executing DST on {} machines...", machine_count);
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600)) // 10 minute timeout
        .build()?;
    let url = format!("https://{}.fly.dev/exec", app);

    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel(machine_count);

    let mut tasks = Vec::new();
    for (i, machine) in selected_machines.iter().enumerate() {
        let (start, end) = seed_ranges[i];
        let client = http_client.clone();
        let url = url.clone();
        let machine_id = machine.id.clone();
        let machine_region = machine.region.clone();
        let binary_url = binary_url.clone();
        let command = command.clone();
        let args = args.clone();
        let progress = progress_tx.clone();
        let run_id = run_id.clone();

        let task = tokio::spawn(async move {
            let mut exec_args = vec![
                command,
                "--seed-start".to_string(),
                start.to_string(),
                "--seed-end".to_string(),
                end.to_string(),
                "--format".to_string(),
                "json".to_string(),
            ];

            if let Some(extra_args) = args {
                exec_args.extend(extra_args.split_whitespace().map(|s| s.to_string()));
            }

            // Use unique binary name per run to avoid "Text file busy" errors
            // Add Tigris credentials for Litestream replication
            let mut env = std::collections::HashMap::new();
            env.insert("RUN_ID".to_string(), run_id.clone());
            env.insert("MACHINE_ID".to_string(), machine_id.clone());

            // Get Tigris credentials from environment
            if let Ok(val) = std::env::var("AWS_ACCESS_KEY_ID") {
                env.insert("AWS_ACCESS_KEY_ID".to_string(), val);
            }
            if let Ok(val) = std::env::var("AWS_SECRET_ACCESS_KEY") {
                env.insert("AWS_SECRET_ACCESS_KEY".to_string(), val);
            }
            if let Ok(bucket) = std::env::var("TIGRIS_BUCKET") {
                env.insert("LITESTREAM_BUCKET".to_string(), bucket);
            } else {
                env.insert("LITESTREAM_BUCKET".to_string(), "fly-bench-bin".to_string());
            }
            if let Ok(endpoint) = std::env::var("AWS_ENDPOINT_URL_S3") {
                env.insert("LITESTREAM_ENDPOINT".to_string(), endpoint);
            } else {
                env.insert("LITESTREAM_ENDPOINT".to_string(), "https://fly.storage.tigris.dev".to_string());
            }

            let request = ExecRequest {
                binary_data: None,
                binary_url: Some(binary_url),
                binary_name: format!("dst-{}", run_id),
                args: exec_args,
                env,
                timeout_secs: 600,
            };

            let http_response = client
                .post(&url)
                .header("fly-force-instance-id", &machine_id)
                .json(&request)
                .send()
                .await?;

            let status = http_response.status();
            let body_text = http_response.text().await?;

            if !status.is_success() {
                let _ = progress.send((machine_region.clone(), false, 0)).await;
                return Err(anyhow::anyhow!(
                    "HTTP error {}: {}",
                    status,
                    &body_text[..200.min(body_text.len())]
                ));
            }

            let response: ExecResponse = serde_json::from_str(&body_text)
                .with_context(|| format!("Failed to parse response (first 500 chars): {}", &body_text[..500.min(body_text.len())]))?;

            let _ = progress.send((machine_region.clone(), true, response.duration_ms)).await;

            Ok::<_, anyhow::Error>((machine_id, start, end, response))
        });

        tasks.push(task);
    }

    // Drop the original sender so the channel closes when all tasks complete
    drop(progress_tx);

    // Monitor progress in a separate task
    let progress_task = tokio::spawn(async move {
        let mut completed = 0;
        while let Some((region, success, duration_ms)) = progress_rx.recv().await {
            completed += 1;
            if success {
                println!("  • Machine {}/{} ({}) completed in {:.2}s",
                    completed, machine_count, region, duration_ms as f64 / 1000.0);
            } else {
                println!("  • Machine {}/{} ({}) failed",
                    completed, machine_count, region);
            }
        }
    });

    // Wait for all tasks
    let results = futures::future::join_all(tasks).await;
    progress_task.await?;
    println!("✓ All executions complete");
    println!();

    // Download and aggregate results from SQLite databases
    println!("[5/5] Downloading and aggregating results...");
    let mut execution_times = Vec::new();
    let mut db_paths = Vec::new();
    let mut download_errors = Vec::new();

    // Collect execution times and download DBs
    for result in results {
        let (machine_id, _start, _end, response) = result??;
        execution_times.push(response.duration_ms);

        if !response.success {
            let error_msg = response.error.unwrap_or_else(|| "Unknown error".to_string());
            eprintln!("✗ Machine {} execution failed: {}", machine_id, error_msg);
            if !response.stderr.is_empty() {
                eprintln!("  Stderr: {}", &response.stderr[..500.min(response.stderr.len())]);
            }
            eprintln!("  Exit code: {:?}", response.exit_code);
            download_errors.push(format!("Machine {} execution failed", machine_id));
            continue;
        }

        // Download database from Tigris if db_path is present
        if let Some(db_remote_path) = response.db_path {
            println!("  • Downloading results from {} ({})...", machine_id, db_remote_path);

            // Construct S3 URL for the database
            let db_url = format!(
                "runs/{}/{}.db",
                run_id,
                machine_id
            );

            match tigris_client.download_file(&db_url).await {
                Ok(db_bytes) => {
                    // Write to temp file
                    let temp_path = std::env::temp_dir().join(format!("dst_{}_{}.db", run_id, machine_id));
                    if let Err(e) = tokio::fs::write(&temp_path, &db_bytes).await {
                        eprintln!("✗ Failed to write DB for {}: {}", machine_id, e);
                        download_errors.push(format!("Machine {}: Failed to write DB", machine_id));
                    } else {
                        db_paths.push((machine_id.clone(), temp_path));
                    }
                }
                Err(e) => {
                    eprintln!("✗ Failed to download DB for {}: {}", machine_id, e);
                    download_errors.push(format!("Machine {}: Failed to download DB", machine_id));
                }
            }
        } else {
            eprintln!("⚠  Machine {}: No database path in response (Litestream may not be available)", machine_id);
            download_errors.push(format!("Machine {}: No database path", machine_id));
        }
    }

    // Aggregate results from downloaded databases
    let (total_passed, total_failed, all_failures) = if !db_paths.is_empty() {
        aggregate_dst_results_from_dbs(db_paths.clone()).await
            .context("Failed to aggregate results from databases")?
    } else {
        eprintln!("⚠  No databases downloaded - cannot aggregate results");
        (0, 0, Vec::new())
    };

    // Clean up temp files
    for (_machine_id, db_path) in &db_paths {
        let _ = tokio::fs::remove_file(db_path).await;
    }

    let total_tests = total_passed + total_failed;
    let success_rate = if total_tests > 0 {
        (total_passed as f64 / total_tests as f64) * 100.0
    } else {
        0.0
    };

    let avg_time = execution_times.iter().sum::<u64>() as f64 / execution_times.len() as f64;

    println!("========================================");
    println!("Results");
    println!("========================================");
    println!("Seeds tested: {}", seeds);
    println!("Machines used: {}", machine_count);
    println!("Total tests: {}", total_tests);
    println!("Passed: {}", total_passed);
    println!("Failed: {}", total_failed);
    println!("Success rate: {:.2}%", success_rate);
    println!("Avg execution time: {:.2}s", avg_time / 1000.0);
    println!();

    if !download_errors.is_empty() {
        println!("⚠  Download Errors ({} machines):", download_errors.len());
        for error in &download_errors {
            println!("  • {}", error);
        }
        println!();
    }

    if total_failed > 0 {
        println!("Failures:");
        for (i, failure) in all_failures.iter().enumerate() {
            println!("  {}. {}", i + 1, failure);
        }
        println!();
    }

    // Write output if specified
    if let Some(output_path) = output {
        let output_json = serde_json::json!({
            "metadata": {
                "app": app,
                "binary": binary.display().to_string(),
                "command": command,
                "seeds": seeds,
                "machines": machine_count,
                "timestamp": chrono::Utc::now().to_rfc3339(),
            },
            "summary": {
                "total_tests": total_tests,
                "passed": total_passed,
                "failed": total_failed,
                "success_rate": success_rate,
                "avg_execution_time_ms": avg_time,
            },
            "failures": all_failures,
        });

        std::fs::write(&output_path, serde_json::to_string_pretty(&output_json)?)?;
        println!("Results written to: {}", output_path.display());
    }

    println!("========================================");
    if total_failed > 0 {
        println!("✗ DST completed with {} failures", total_failed);
        std::process::exit(1);
    } else {
        println!("✓ DST completed successfully!");
    }

    Ok(())
}

async fn handle_package_run_command(
    app: String,
    package: PathBuf,
    setup_commands: Vec<String>,
    run: String,
    machines: usize,
    workdir: Option<String>,
    timeout: u32,
    output: Option<PathBuf>,
    include: Vec<PathBuf>,
) -> Result<()> {
    use client::{PackageExecRequest, PackageExecResponse};
    use fly::FlyClient;
    use storage::TigrisClient;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tar::Builder;

    println!("========================================");
    println!("Package-Based Execution");
    println!("========================================");
    println!("App: {}", app);
    println!("Package: {}", package.display());
    println!("Setup: {:?}", setup_commands);
    println!("Run: {}", run);
    println!("Machines: {}", machines);
    println!();

    // Validate package directory exists
    if !package.exists() {
        return Err(anyhow::anyhow!(
            "Package directory not found: {}",
            package.display()
        ));
    }
    if !package.is_dir() {
        return Err(anyhow::anyhow!(
            "Path is not a directory: {}",
            package.display()
        ));
    }

    // Get pool machines
    println!("[1/4] Discovering pool machines...");
    let fly_client = FlyClient::new()
        .context("Failed to create Fly client. Check FLY_API_TOKEN environment variable.")?;
    let pool_machines = fly_client.list_machines(&app).await
        .with_context(|| format!("Failed to list machines for app '{}'", app))?;

    // Filter to started machines
    let available_machines: Vec<_> = pool_machines
        .iter()
        .filter(|m| m.state == "started")
        .collect();

    if available_machines.is_empty() {
        let stopped_count = pool_machines.iter().filter(|m| m.state == "stopped").count();
        if stopped_count > 0 {
            return Err(anyhow::anyhow!(
                "No started machines in pool '{}'. Found {} stopped machines.\nStart them with: fly machine start --app {}",
                app, stopped_count, app
            ));
        } else {
            return Err(anyhow::anyhow!(
                "No machines found in pool '{}'. Create machines first.",
                app
            ));
        }
    }

    let machine_count = machines.min(available_machines.len());
    let selected_machines = &available_machines[..machine_count];

    println!("✓ Found {} available machines, using {}", available_machines.len(), machine_count);
    for machine in selected_machines {
        println!("  • {} ({})", machine.id, machine.region);
    }
    println!();

    // Create tarball from package directory
    println!("[2/4] Creating package tarball...");
    let mut tarball_data = Vec::new();
    {
        let encoder = GzEncoder::new(&mut tarball_data, Compression::default());
        let mut builder = Builder::new(encoder);

        // Add the main package directory
        builder.append_dir_all(
            package.file_name().unwrap_or_default(),
            &package
        )?;

        // Add any additional included files
        for include_path in &include {
            if include_path.exists() {
                if include_path.is_file() {
                    let mut file = std::fs::File::open(include_path)?;
                    builder.append_file(
                        include_path.file_name().unwrap_or_default(),
                        &mut file
                    )?;
                } else if include_path.is_dir() {
                    builder.append_dir_all(
                        include_path.file_name().unwrap_or_default(),
                        include_path
                    )?;
                }
            }
        }

        builder.finish()?;
    }

    println!("Tarball size: {:.2} KB", tarball_data.len() as f64 / 1024.0);
    println!();

    // Upload tarball to Tigris
    println!("[3/4] Uploading package to Tigris...");
    let tigris_client = TigrisClient::from_env()?;
    let run_id = format!("pkg_{}", chrono::Utc::now().timestamp());
    let tarball_filename = format!("{}.tar.gz", run_id);

    // Create a temp file for the tarball
    let temp_path = std::env::temp_dir().join(&tarball_filename);
    std::fs::write(&temp_path, &tarball_data)?;

    let package_url = tigris_client.upload_binary(&temp_path, &run_id).await?;
    let _ = std::fs::remove_file(&temp_path);
    println!("✓ Uploaded to Tigris");
    println!();

    // Execute on all machines in parallel
    println!("[4/4] Executing on {} machines...", machine_count);
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs((timeout + 60) as u64))
        .build()?;
    let url = format!("https://{}.fly.dev/package-exec", app);

    let mut tasks = Vec::new();
    for machine in selected_machines {
        let client = http_client.clone();
        let url = url.clone();
        let machine_id = machine.id.clone();
        let machine_region = machine.region.clone();
        let package_url = package_url.clone();
        let setup_commands = setup_commands.clone();
        let run = run.clone();
        let workdir = workdir.clone();

        let task = tokio::spawn(async move {
            let request = PackageExecRequest {
                package_data: None,
                package_url: Some(package_url),
                setup_commands,
                run_command: run,
                workdir,
                env: std::collections::HashMap::new(),
                timeout_secs: timeout,
            };

            let http_response = client
                .post(&url)
                .header("fly-force-instance-id", &machine_id)
                .json(&request)
                .send()
                .await?;

            let status = http_response.status();
            let body_text = http_response.text().await?;

            if !status.is_success() {
                return Err(anyhow::anyhow!(
                    "HTTP error {}: {}",
                    status,
                    &body_text[..200.min(body_text.len())]
                ));
            }

            let response: PackageExecResponse = serde_json::from_str(&body_text)
                .map_err(|e| anyhow::anyhow!("Failed to parse response: {} - {}", e, &body_text[..200.min(body_text.len())]))?;

            Ok::<_, anyhow::Error>((machine_id, machine_region, response))
        });

        tasks.push(task);
    }

    // Wait for all tasks to complete
    let results = futures::future::join_all(tasks).await;

    // Process results
    let mut all_outputs = Vec::new();
    let mut success_count = 0;
    let mut failure_count = 0;

    println!();
    println!("Results:");
    println!("----------------------------------------");

    for result in results {
        match result {
            Ok(Ok((machine_id, region, response))) => {
                if response.success {
                    success_count += 1;
                    println!("✓ {} ({}): exit_code={}",
                        region, machine_id, response.exit_code.unwrap_or(-1));

                    // Try to parse stdout as JSON
                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&response.stdout) {
                        all_outputs.push(serde_json::json!({
                            "machine_id": machine_id,
                            "region": region,
                            "success": true,
                            "duration_ms": response.duration_ms,
                            "setup_duration_ms": response.setup_duration_ms,
                            "result": json,
                        }));
                    } else {
                        all_outputs.push(serde_json::json!({
                            "machine_id": machine_id,
                            "region": region,
                            "success": true,
                            "duration_ms": response.duration_ms,
                            "setup_duration_ms": response.setup_duration_ms,
                            "stdout": response.stdout,
                            "stderr": response.stderr,
                        }));
                    }
                } else {
                    failure_count += 1;
                    println!("✗ {} ({}): {}",
                        region, machine_id,
                        response.error.as_ref().unwrap_or(&"Unknown error".to_string()));

                    all_outputs.push(serde_json::json!({
                        "machine_id": machine_id,
                        "region": region,
                        "success": false,
                        "error": response.error,
                        "stderr": response.stderr,
                    }));
                }
            }
            Ok(Err(e)) => {
                failure_count += 1;
                println!("✗ Task failed: {}", e);
            }
            Err(e) => {
                failure_count += 1;
                println!("✗ Task panicked: {}", e);
            }
        }
    }

    // Output results
    let output_json = serde_json::json!({
        "run_id": run_id,
        "app": app,
        "machines": machine_count,
        "success_count": success_count,
        "failure_count": failure_count,
        "results": all_outputs,
    });

    if let Some(output_path) = output {
        std::fs::write(&output_path, serde_json::to_string_pretty(&output_json)?)?;
        println!();
        println!("Results written to: {}", output_path.display());
    } else {
        println!();
        println!("JSON Output:");
        println!("{}", serde_json::to_string_pretty(&output_json)?);
    }

    println!("========================================");
    if failure_count > 0 {
        println!("✗ Completed with {} failures", failure_count);
        std::process::exit(1);
    } else {
        println!("✓ All {} executions completed successfully!", success_count);
    }

    Ok(())
}

fn validate_configs(
    system_path: std::path::PathBuf,
    topology_path: std::path::PathBuf,
    workload_path: std::path::PathBuf,
) -> Result<()> {
    use config::{SystemConfig, TopologyConfig, WorkloadConfig};

    let system: SystemConfig = config::load_yaml(&system_path)?;
    let topology: TopologyConfig = config::load_yaml(&topology_path)?;
    let workload: WorkloadConfig = config::load_yaml(&workload_path)?;

    println!("All configurations are valid:");
    println!();
    println!("System: {}", system.name);
    println!("  Image: {}", system.image);
    println!("  Port: {}", system.port);
    println!();
    println!("Topology: {}", topology.name);
    for machine in &topology.machines {
        println!("  - {} ({:?}) in {} [{} CPU, {} MB RAM]",
            machine.name, machine.role, machine.region, machine.cpu, machine.memory_mb);
    }
    println!();
    println!("Workload: {:?} protocol", workload.protocol);
    println!("  Duration: {:?}", workload.duration);
    println!("  Rate: {} req/sec per client", workload.rate_per_client);
    println!("  Operations: {}", workload.operations.len());

    Ok(())
}

/// Handle the compare command.
async fn handle_compare_command(
    baseline: String,
    candidate: String,
    pool: Option<String>,
    format: CompareFormat,
) -> Result<()> {
    use compare::{format_comparison, load_result, ComparisonResult};

    tracing::info!(baseline = %baseline, candidate = %candidate, "Loading benchmark results");

    // Load both results (potentially in parallel if both are files)
    let pool_ref = pool.as_deref();

    let (baseline_result, candidate_result) = tokio::try_join!(
        load_result(&baseline, pool_ref),
        load_result(&candidate, pool_ref),
    )?;

    // Perform comparison
    let comparison = ComparisonResult::compare(&baseline_result, &candidate_result);

    // Format and output
    let output = format_comparison(&comparison, format);
    println!("{}", output);

    Ok(())
}

// ============================================================================
// Runner DX Commands (Phase 2.5d)
// ============================================================================

/// Helper to resolve a machine name/ID to the actual machine info.
async fn resolve_machine(
    app: &str,
    machine_name_or_id: &str,
) -> Result<fly::client::MachineResponse> {
    let fly = fly::FlyClient::new()?;
    let machines = fly.list_machines(app).await?;

    // Try to find by name first, then by ID
    machines
        .into_iter()
        .find(|m| m.name == machine_name_or_id || m.id == machine_name_or_id)
        .context(format!(
            "Machine '{}' not found in app '{}'. Use 'fly-bench pool list --app {}' to see available machines.",
            machine_name_or_id, app, app
        ))
}

/// Deploy a binary to a specific runner machine.
async fn handle_deploy_command(
    app: String,
    machine: String,
    binary: PathBuf,
    port: u16,
    env: Vec<(String, String)>,
    args: Option<String>,
    health_path: Option<String>,
) -> Result<()> {
    use client::{DeployRequest, DeployResponse};
    use storage::TigrisClient;

    println!("========================================");
    println!("Deploying to Runner");
    println!("========================================");
    println!("App: {}", app);
    println!("Machine: {}", machine);
    println!("Binary: {}", binary.display());
    println!("Port: {}", port);
    println!();

    // Validate binary exists
    if !binary.exists() {
        anyhow::bail!("Binary not found: {}", binary.display());
    }

    // Resolve machine
    println!("[1/4] Resolving machine...");
    let machine_info = resolve_machine(&app, &machine).await?;
    println!("✓ Found machine: {} ({})", machine_info.name, machine_info.region);

    // Ensure machine is started
    if machine_info.state != "started" {
        println!("[2/4] Starting machine...");
        let fly = fly::FlyClient::new()?;
        fly.start_machine(&app, &machine_info.id).await?;
        fly.wait_for_machine(&app, &machine_info.id, "started").await?;
        println!("✓ Machine started");
    } else {
        println!("[2/4] Machine already running");
    }

    // Upload binary to Tigris
    println!("[3/4] Uploading binary to Tigris...");
    let tigris = TigrisClient::from_env()
        .context("Tigris storage required. Set AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_ENDPOINT_URL, BUCKET_NAME")?;
    let run_id = format!("deploy_{}", chrono::Utc::now().timestamp());
    let binary_url = tigris.upload_binary(&binary, &run_id).await?;
    println!("✓ Uploaded to Tigris");

    // Send deploy request
    println!("[4/4] Deploying to runner...");
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let url = format!("https://{}.fly.dev/deploy", app);
    let binary_name = binary
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "server".to_string());

    // Parse args
    let args_vec: Vec<String> = match args {
        Some(s) => shell_words::split(&s)
            .context("Failed to parse --args (check quoting)")?,
        None => vec![],
    };

    let request = DeployRequest {
        binary_data: None,
        binary_url: Some(binary_url),
        binary_name,
        port,
        env: env.into_iter().collect(),
        args: args_vec,
        health_path,
        health_timeout_secs: Some(30),
    };

    let response = http_client
        .post(&url)
        .header("fly-force-instance-id", &machine_info.id)
        .json(&request)
        .send()
        .await
        .context("Failed to send deploy request")?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Deploy failed with status {}: {}", status, body);
    }

    let deploy_response: DeployResponse = response.json().await?;

    println!();
    println!("========================================");
    match deploy_response.status {
        client::DeployStatus::Ready => {
            println!("✓ Deploy successful!");
            println!("  PID: {:?}", deploy_response.pid);
            println!("  Startup time: {}ms", deploy_response.startup_ms);
            println!("  Health check: {}", if deploy_response.health_check_passed { "passed" } else { "skipped" });
        }
        client::DeployStatus::Starting => {
            println!("⏳ Deploy in progress...");
        }
        client::DeployStatus::Failed => {
            println!("✗ Deploy failed!");
            if let Some(error) = deploy_response.error {
                println!("  Error: {}", error);
            }
        }
    }
    println!("========================================");

    Ok(())
}

/// Check status of a specific runner machine.
async fn handle_status_command(
    app: String,
    machine: String,
    format: OutputFormat,
) -> Result<()> {
    use client::StatusResponse;

    // Resolve machine
    let machine_info = resolve_machine(&app, &machine).await?;

    // Check if machine is running
    if machine_info.state != "started" {
        match format {
            OutputFormat::Json => {
                println!("{}", serde_json::json!({
                    "error": "Machine not running",
                    "machine_id": machine_info.id,
                    "machine_name": machine_info.name,
                    "machine_state": machine_info.state,
                }));
            }
            OutputFormat::Table => {
                println!("Machine '{}' is not running (state: {})", machine_info.name, machine_info.state);
                println!("Start it with: fly machine start {} --app {}", machine_info.id, app);
            }
        }
        return Ok(());
    }

    // Send status request
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let url = format!("https://{}.fly.dev/status", app);

    let response = http_client
        .get(&url)
        .header("fly-force-instance-id", &machine_info.id)
        .send()
        .await
        .context("Failed to send status request")?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Status request failed with status {}: {}", status, body);
    }

    let status_response: StatusResponse = response.json().await?;

    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&status_response)?);
        }
        OutputFormat::Table => {
            println!("========================================");
            println!("Runner Status: {}", machine_info.name);
            println!("========================================");
            println!("Version: {}", status_response.runner_version);
            println!("Region: {}", status_response.region);
            println!("Machine ID: {}", status_response.machine_id);
            println!("Uptime: {}s", status_response.uptime_secs);
            println!();

            if let Some(process) = status_response.current_process {
                println!("Current Process:");
                println!("  Binary: {}", process.binary_name);
                println!("  PID: {}", process.pid);
                println!("  Port: {}", process.port);
                println!("  Started: {}", process.started_at);
                println!("  Status: {:?}", process.status);
            } else {
                println!("Current Process: None");
            }
            println!("========================================");
        }
    }

    Ok(())
}

/// Stop the current process on a runner machine.
async fn handle_stop_command(
    app: String,
    machine: String,
    force: bool,
    timeout: u32,
) -> Result<()> {
    use client::{StopRequest, StopResponse};

    println!("========================================");
    println!("Stopping Process on Runner");
    println!("========================================");
    println!("App: {}", app);
    println!("Machine: {}", machine);
    println!("Force: {}", force);
    println!();

    // Resolve machine
    let machine_info = resolve_machine(&app, &machine).await?;

    // Check if machine is running
    if machine_info.state != "started" {
        println!("Machine '{}' is not running (state: {})", machine_info.name, machine_info.state);
        return Ok(());
    }

    // Send stop or kill request
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout as u64 + 30))
        .build()?;

    let response = if force {
        let url = format!("https://{}.fly.dev/kill", app);
        http_client
            .post(&url)
            .header("fly-force-instance-id", &machine_info.id)
            .send()
            .await
            .context("Failed to send kill request")?
    } else {
        let url = format!("https://{}.fly.dev/stop", app);
        let request = StopRequest {
            timeout_secs: Some(timeout),
        };
        http_client
            .post(&url)
            .header("fly-force-instance-id", &machine_info.id)
            .json(&request)
            .send()
            .await
            .context("Failed to send stop request")?
    };

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Stop request failed with status {}: {}", status, body);
    }

    let stop_response: StopResponse = response.json().await?;

    println!("========================================");
    if stop_response.success {
        println!("✓ {}", stop_response.message);
        if let Some(termination) = stop_response.termination {
            println!("  Termination: {:?}", termination);
        }
    } else {
        println!("✗ {}", stop_response.message);
    }
    println!("========================================");

    Ok(())
}

/// View logs from a runner machine.
async fn handle_logs_command(
    app: String,
    machine: String,
    follow: bool,
) -> Result<()> {
    // Resolve machine to get the ID
    let machine_info = resolve_machine(&app, &machine).await?;

    println!("Streaming logs from {} ({})...", machine_info.name, machine_info.id);
    println!();

    // Build fly logs command
    let mut cmd = std::process::Command::new("fly");
    cmd.args(&["logs", "--app", &app, "--instance", &machine_info.id]);

    if !follow {
        // fly logs doesn't have a --no-follow flag, it streams by default
        // We'll just run it and let the user Ctrl+C
    }

    // Execute the command, inheriting stdout/stderr
    let status = cmd
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .context("Failed to execute 'fly logs'. Is the Fly CLI installed?")?;

    if !status.success() {
        anyhow::bail!("fly logs exited with status: {}", status);
    }

    Ok(())
}

// ============================================================================
// Configuration Matrix (Phase 4)
// ============================================================================

use std::collections::HashMap;

/// A single cell in the configuration matrix (one combination of variables).
#[derive(Clone, Debug, serde::Serialize)]
struct MatrixCell {
    /// Index in the matrix (0, 1, 2, ...)
    index: usize,
    /// Variable bindings for this cell: {cpu: "4", memory: "512"}
    bindings: HashMap<String, String>,
}

/// Result from executing one matrix cell.
#[derive(Clone, Debug, serde::Serialize)]
struct MatrixCellResult {
    cell: MatrixCell,
    metrics: Option<workload::WorkloadMetrics>,
    duration_secs: f64,
    error: Option<String>,
}

/// Final matrix report.
#[derive(Clone, Debug, serde::Serialize)]
struct MatrixReport {
    total_cells: usize,
    completed_cells: usize,
    failed_cells: usize,
    cells: Vec<MatrixCellResult>,
    best_cell: Option<MatrixCell>,
    optimize_metric: String,
}

/// Generate all combinations (Cartesian product) of variables.
fn expand_matrix(variables: &[(String, Vec<String>)]) -> Vec<MatrixCell> {
    if variables.is_empty() {
        return vec![MatrixCell {
            index: 0,
            bindings: HashMap::new(),
        }];
    }

    let mut result: Vec<HashMap<String, String>> = vec![HashMap::new()];

    for (name, values) in variables {
        let mut new_result = Vec::new();
        for binding in &result {
            for value in values {
                let mut new_binding = binding.clone();
                new_binding.insert(name.clone(), value.clone());
                new_result.push(new_binding);
            }
        }
        result = new_result;
    }

    result
        .into_iter()
        .enumerate()
        .map(|(index, bindings)| MatrixCell { index, bindings })
        .collect()
}

/// Substitute ${var} and ${var:default} placeholders in a string with values from bindings.
///
/// Supports two syntaxes:
/// - `${var}` - replaced with binding value, or left unchanged if not bound
/// - `${var:default}` - replaced with binding value, or uses default if not bound
///
/// Examples:
/// - `${rate}` with bindings {"rate": "1000"} → "1000"
/// - `${rate:500}` with bindings {} → "500"
/// - `${rate:500}` with bindings {"rate": "1000"} → "1000"
fn substitute_variables(s: &str, bindings: &HashMap<String, String>) -> String {
    use regex::Regex;

    // Match ${var} or ${var:default} patterns
    // The regex captures: var_name and optionally :default_value
    let re = Regex::new(r"\$\{([^}:]+)(?::([^}]*))?\}").expect("Invalid regex");

    re.replace_all(s, |caps: &regex::Captures| {
        let var_name = &caps[1];
        let default_value = caps.get(2).map(|m| m.as_str());

        match (bindings.get(var_name), default_value) {
            // Variable is bound - use bound value
            (Some(bound_value), _) => bound_value.to_string(),
            // Variable not bound but has default - use default
            (None, Some(default)) => default.to_string(),
            // Variable not bound and no default - leave placeholder unchanged
            (None, None) => caps[0].to_string(),
        }
    })
    .to_string()
}

/// Run the configuration matrix.
#[allow(clippy::too_many_arguments)]
async fn handle_matrix_command(
    app: String,
    server_binary: PathBuf,
    server_port: u16,
    workload: PathBuf,
    system: Option<PathBuf>,
    topology: Option<PathBuf>,
    variables: Vec<(String, Vec<String>)>,
    server_regions: Vec<String>,
    client_regions: Option<Vec<String>>,
    server_env: Vec<(String, String)>,
    server_args: Option<String>,
    server_health_path: Option<String>,
    dry_run: bool,
    parallel: usize,
    optimize: OptimizeMetric,
    output: Option<PathBuf>,
    format: OutputFormat,
    no_stream: bool,
    use_orchestrator: bool,
) -> Result<()> {
    use config::{SystemConfig, TopologyConfig, WorkloadConfig};
    use futures::stream::{self, StreamExt};

    let parallel = if parallel == 0 { 1 } else { parallel };

    println!("========================================");
    println!("Configuration Matrix");
    println!("========================================");
    println!("App: {}", app);
    println!("Binary: {}", server_binary.display());
    println!("Port: {}", server_port);
    println!("Workload: {}", workload.display());
    if let Some(ref sys) = system {
        println!("System: {}", sys.display());
    }
    if let Some(ref topo) = topology {
        println!("Topology: {}", topo.display());
    }
    if parallel > 1 {
        println!("Parallel: {} cells concurrently", parallel);
    }
    if !no_stream {
        println!("Streaming: enabled (use --no-stream to disable)");
    }
    if use_orchestrator {
        println!("Mode: orchestrator (CLI → Orchestrator → Runner)");
    } else {
        println!("Mode: direct (CLI → Runner)");
    }
    println!();

    // Display variables
    println!("Variables:");
    if variables.is_empty() {
        println!("  (none - will run single benchmark)");
    } else {
        for (name, values) in &variables {
            println!("  {}: {} values ({})", name, values.len(), values.join(", "));
        }
    }
    println!();

    // Validate inputs
    if !server_binary.exists() {
        anyhow::bail!("Server binary not found: {}", server_binary.display());
    }
    if !workload.exists() {
        anyhow::bail!("Workload config not found: {}", workload.display());
    }

    // Read workload config (will be substituted per-cell)
    let workload_yaml = std::fs::read_to_string(&workload)
        .context("Failed to read workload config")?;
    // Validate base config parses correctly
    let _: WorkloadConfig = serde_yaml::from_str(&workload_yaml)
        .context("Failed to parse workload config")?;

    // Read system config if provided (will be substituted per-cell)
    let system_yaml = if let Some(ref sys_path) = system {
        if !sys_path.exists() {
            anyhow::bail!("System config not found: {}", sys_path.display());
        }
        let yaml = std::fs::read_to_string(sys_path)
            .context("Failed to read system config")?;
        // Validate base config parses correctly
        let _: SystemConfig = serde_yaml::from_str(&yaml)
            .context("Failed to parse system config")?;
        Some(yaml)
    } else {
        None
    };

    // Read topology config if provided (will be substituted per-cell)
    let topology_yaml = if let Some(ref topo_path) = topology {
        if !topo_path.exists() {
            anyhow::bail!("Topology config not found: {}", topo_path.display());
        }
        let yaml = std::fs::read_to_string(topo_path)
            .context("Failed to read topology config")?;
        // Validate base config parses correctly
        let _: TopologyConfig = serde_yaml::from_str(&yaml)
            .context("Failed to parse topology config")?;
        Some(yaml)
    } else {
        None
    };

    // Expand matrix
    let cells = expand_matrix(&variables);
    let total_combinations: usize = variables.iter().map(|(_, v)| v.len()).product();
    let total_combinations = if total_combinations == 0 { 1 } else { total_combinations };

    println!("Matrix Preview:");
    println!("  Total combinations: {}", total_combinations);
    println!();

    // Print matrix table
    if !cells.is_empty() && !cells[0].bindings.is_empty() {
        let var_names: Vec<&String> = variables.iter().map(|(n, _)| n).collect();

        // Header
        print!("  ");
        for name in &var_names {
            print!("{:>12} ", name);
        }
        println!();

        // Separator
        print!("  ");
        for _ in &var_names {
            print!("{} ", "-".repeat(12));
        }
        println!();

        // Rows (limit to first 20 for preview)
        let preview_limit = 20;
        for (i, cell) in cells.iter().take(preview_limit).enumerate() {
            print!("  ");
            for name in &var_names {
                let value = cell.bindings.get(*name).map(|s| s.as_str()).unwrap_or("-");
                print!("{:>12} ", value);
            }
            if i == preview_limit - 1 && cells.len() > preview_limit {
                println!("  ... and {} more", cells.len() - preview_limit);
            } else {
                println!();
            }
        }
        println!();
    }

    if dry_run {
        println!("Dry run mode - not executing benchmarks.");
        if parallel > 1 {
            println!("Would run {} cells with parallelism of {}", cells.len(), parallel);
        }
        println!("Remove --dry-run to execute the matrix.");
        return Ok(());
    }

    // Check credentials
    let tigris = storage::TigrisClient::from_env()
        .context("Tigris storage required for matrix execution")?;
    let fly = fly::FlyClient::new()?;

    // Discover available machines upfront
    let machines = fly.list_machines(&app).await?;
    let available_machines: Vec<_> = machines
        .iter()
        .filter(|m| m.state == "started" || m.state == "stopped")
        .filter(|m| server_regions.contains(&m.region))
        .collect();

    if available_machines.is_empty() {
        anyhow::bail!(
            "No machines available in regions: {:?}. Start some machines first.",
            server_regions
        );
    }

    // Limit parallelism to available machines
    let effective_parallel = std::cmp::min(parallel, available_machines.len());
    if parallel > available_machines.len() {
        println!(
            "Note: Reducing parallelism from {} to {} (available machines)",
            parallel,
            available_machines.len()
        );
    }

    // Upload binary once and reuse
    println!("Uploading binary to Tigris...");
    let run_id = format!("matrix_{}", chrono::Utc::now().timestamp_millis());
    let binary_url = tigris.upload_binary(&server_binary, &run_id).await?;
    println!("✓ Binary uploaded");
    println!();

    println!("========================================");
    println!("Executing Matrix");
    if effective_parallel > 1 {
        println!("Mode: Parallel ({} cells concurrently)", effective_parallel);
        println!("Available machines: {}", available_machines.len());
    } else {
        println!("Mode: Sequential");
    }
    println!("========================================");
    println!();

    let start_time = std::time::Instant::now();
    let results: Vec<MatrixCellResult>;

    if effective_parallel == 1 {
        // Sequential execution (original behavior)
        let mut seq_results: Vec<MatrixCellResult> = Vec::new();
        for (i, cell) in cells.iter().enumerate() {
            println!("----------------------------------------");
            println!("Cell {}/{}: {:?}", i + 1, cells.len(), cell.bindings);
            println!("----------------------------------------");

            let cell_start = std::time::Instant::now();

            // Substitute variables in server args
            let substituted_args = server_args
                .as_ref()
                .map(|s| substitute_variables(s, &cell.bindings));

            // Substitute variables in server env
            let substituted_env: Vec<(String, String)> = server_env
                .iter()
                .map(|(k, v)| (k.clone(), substitute_variables(v, &cell.bindings)))
                .collect();

            // Substitute variables in workload YAML and parse
            let substituted_workload_yaml = substitute_variables(&workload_yaml, &cell.bindings);
            let workload_config: WorkloadConfig = serde_yaml::from_str(&substituted_workload_yaml)
                .context("Failed to parse substituted workload config")?;

            // Substitute variables in system YAML if provided
            let _substituted_system: Option<SystemConfig> = if let Some(ref yaml) = system_yaml {
                let substituted = substitute_variables(yaml, &cell.bindings);
                Some(serde_yaml::from_str(&substituted)
                    .context("Failed to parse substituted system config")?)
            } else {
                None
            };

            // Substitute variables in topology YAML if provided
            let _substituted_topology: Option<TopologyConfig> = if let Some(ref yaml) = topology_yaml {
                let substituted = substitute_variables(yaml, &cell.bindings);
                Some(serde_yaml::from_str(&substituted)
                    .context("Failed to parse substituted topology config")?)
            } else {
                None
            };

            // Run benchmark for this cell
            let result = if use_orchestrator {
                // Orchestrator mode: CLI → Orchestrator → Runner
                run_matrix_cell_via_orchestrator(
                    &app,
                    &binary_url,
                    server_port,
                    &workload_config,
                    &server_regions,
                    client_regions.as_ref(),
                    &substituted_env,
                    substituted_args.as_deref(),
                    server_health_path.as_deref(),
                    |update| {
                        print!(
                            "\r  [{:.1}s] {} ops, {:.0}/s, p50: {:.1}ms, p99: {:.1}ms    ",
                            update.elapsed_ms as f64 / 1000.0,
                            update.total_operations,
                            update.current_throughput_ops_sec,
                            update.latency_p50_ms,
                            update.latency_p99_ms
                        );
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                    },
                )
                .await
            } else if !no_stream {
                // Direct mode with streaming: CLI → Runner
                let server_machine = available_machines[0];
                run_matrix_cell_with_streaming(
                    &app,
                    server_machine,
                    &binary_url,
                    &server_binary,
                    server_port,
                    &workload_config,
                    client_regions.as_ref(),
                    &substituted_env,
                    substituted_args.as_deref(),
                    server_health_path.as_deref(),
                    |update| {
                        print!(
                            "\r  [{:.1}s] {} ops, {:.0}/s, p50: {:.1}ms, p99: {:.1}ms    ",
                            update.elapsed_ms as f64 / 1000.0,
                            update.total_operations,
                            update.current_throughput_ops_sec,
                            update.latency_p50_ms,
                            update.latency_p99_ms
                        );
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                    },
                )
                .await
            } else {
                // Direct mode with polling: CLI → Runner
                let server_machine = available_machines[0];
                run_matrix_cell_with_machine(
                    &app,
                    server_machine,
                    &binary_url,
                    &server_binary,
                    server_port,
                    &workload_config,
                    client_regions.as_ref(),
                    &substituted_env,
                    substituted_args.as_deref(),
                    server_health_path.as_deref(),
                )
                .await
            };

            let duration_secs = cell_start.elapsed().as_secs_f64();

            // Clear streaming line if we were streaming (orchestrator or direct streaming)
            if use_orchestrator || !no_stream {
                println!();
            }

            match result {
                Ok(wm) => {
                    println!(
                        "✓ Completed in {:.1}s - p99: {:.2}ms, throughput: {:.0} rps",
                        duration_secs,
                        wm.latency_p99_ms,
                        wm.throughput_ops_sec
                    );
                    seq_results.push(MatrixCellResult {
                        cell: cell.clone(),
                        metrics: Some(wm),
                        duration_secs,
                        error: None,
                    });
                }
                Err(e) => {
                    println!("✗ Failed in {:.1}s: {}", duration_secs, e);
                    seq_results.push(MatrixCellResult {
                        cell: cell.clone(),
                        metrics: None,
                        duration_secs,
                        error: Some(e.to_string()),
                    });
                }
            }
            println!();
        }
        results = seq_results;
    } else {
        // Parallel execution with live TUI
        let total_cells = cells.len();

        // Create cell IDs for TUI state
        let cell_ids: Vec<String> = cells
            .iter()
            .map(|c| format!("{:?}", c.bindings).chars().take(20).collect())
            .collect();

        // Get estimated duration from workload config (default 60s)
        let estimated_duration = {
            if let Ok(workload_config) = serde_yaml::from_str::<config::WorkloadConfig>(&workload_yaml) {
                workload_config.duration.as_secs()
            } else {
                60
            }
        };

        // Create TUI state
        let tui_state = tui::TuiState::new(cell_ids.clone(), estimated_duration);
        tui_state.set_total_cells(total_cells);

        // Create tasks for all cells with assigned machines (round-robin)
        let cell_tasks: Vec<_> = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let machine = available_machines[i % available_machines.len()];
                let cell = cell.clone();
                let cell_id = cell_ids[i].clone();
                let app = app.clone();
                let binary_url = binary_url.clone();
                let server_binary = server_binary.clone();
                let workload_yaml = workload_yaml.clone();
                let system_yaml = system_yaml.clone();
                let topology_yaml = topology_yaml.clone();
                let client_regions = client_regions.clone();
                let server_regions = server_regions.clone();
                let server_env = server_env.clone();
                let server_args = server_args.clone();
                let server_health_path = server_health_path.clone();
                let tui_state = tui_state.clone();
                let machine_id = machine.id.clone();
                let machine_region = machine.region.clone();
                let machine_state = machine.state.clone();

                async move {
                    let cell_start = std::time::Instant::now();

                    // Mark cell as running
                    tui_state.update_cell(
                        &cell_id,
                        tui::CellMetrics {
                            cell_id: cell_id.clone(),
                            region: machine_region.clone(),
                            status: tui::CellStatus::Running,
                            ..Default::default()
                        },
                    );

                    // Substitute variables
                    let substituted_args = server_args
                        .as_ref()
                        .map(|s| substitute_variables(s, &cell.bindings));

                    let substituted_env: Vec<(String, String)> = server_env
                        .iter()
                        .map(|(k, v)| (k.clone(), substitute_variables(v, &cell.bindings)))
                        .collect();

                    // Substitute variables in workload YAML and parse
                    let substituted_workload_yaml = substitute_variables(&workload_yaml, &cell.bindings);
                    let workload_config: WorkloadConfig = match serde_yaml::from_str(&substituted_workload_yaml) {
                        Ok(c) => c,
                        Err(e) => {
                            let err_msg = format!("Failed to parse workload: {}", e);
                            tui_state.fail_cell(&cell_id, &err_msg);
                            return (cell, Err(anyhow::anyhow!("{}", err_msg)), 0.0);
                        }
                    };

                    // Substitute variables in system YAML if provided
                    let _substituted_system: Option<SystemConfig> = if let Some(ref yaml) = system_yaml {
                        let substituted = substitute_variables(yaml, &cell.bindings);
                        match serde_yaml::from_str(&substituted) {
                            Ok(c) => Some(c),
                            Err(e) => {
                                let err_msg = format!("Failed to parse system config: {}", e);
                                tui_state.fail_cell(&cell_id, &err_msg);
                                return (cell, Err(anyhow::anyhow!("{}", err_msg)), 0.0);
                            }
                        }
                    } else {
                        None
                    };

                    // Substitute variables in topology YAML if provided
                    let _substituted_topology: Option<TopologyConfig> = if let Some(ref yaml) = topology_yaml {
                        let substituted = substitute_variables(yaml, &cell.bindings);
                        match serde_yaml::from_str(&substituted) {
                            Ok(c) => Some(c),
                            Err(e) => {
                                let err_msg = format!("Failed to parse topology config: {}", e);
                                tui_state.fail_cell(&cell_id, &err_msg);
                                return (cell, Err(anyhow::anyhow!("{}", err_msg)), 0.0);
                            }
                        }
                    } else {
                        None
                    };

                    // Create a machine struct for the function (only used in direct mode)
                    let machine_for_fn = fly::MachineResponse {
                        id: machine_id,
                        name: String::new(),
                        state: machine_state,
                        region: machine_region.clone(),
                        instance_id: None,
                        private_ip: None,
                    };

                    // Helper for TUI callback
                    let tui_for_callback = tui_state.clone();
                    let cell_id_for_callback = cell_id.clone();
                    let region_for_callback = machine_region.clone();

                    let make_tui_callback = || {
                        let tui = tui_for_callback.clone();
                        let cell_id = cell_id_for_callback.clone();
                        let region = region_for_callback.clone();
                        move |update: &client::StreamUpdate| {
                            tui.update_cell(
                                &cell_id,
                                tui::CellMetrics {
                                    cell_id: cell_id.clone(),
                                    region: region.clone(),
                                    elapsed_ms: update.elapsed_ms,
                                    total_ops: update.total_operations,
                                    throughput: update.current_throughput_ops_sec,
                                    p50_ms: update.latency_p50_ms,
                                    p99_ms: update.latency_p99_ms,
                                    success_rate: if update.total_operations > 0 {
                                        update.successful_operations as f64
                                            / update.total_operations as f64
                                            * 100.0
                                    } else {
                                        100.0
                                    },
                                    status: tui::CellStatus::Running,
                                },
                            );
                        }
                    };

                    // Execute with retry logic for transient failures
                    let max_retries = 2;
                    let mut result = Err(anyhow::anyhow!("Not started"));

                    for attempt in 0..=max_retries {
                        if attempt > 0 {
                            tracing::warn!(cell_id = %cell_id, attempt = attempt, "Retrying after failure");
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        }

                        result = if use_orchestrator {
                            // Orchestrator mode: CLI → Orchestrator → Runner (parallel-safe)
                            run_matrix_cell_via_orchestrator(
                                &app,
                                &binary_url,
                                server_port,
                                &workload_config,
                                &server_regions,
                                client_regions.as_ref(),
                                &substituted_env,
                                substituted_args.as_deref(),
                                server_health_path.as_deref(),
                                make_tui_callback(),
                            )
                            .await
                        } else if !no_stream {
                            // Direct mode with streaming
                            run_matrix_cell_with_streaming(
                                &app,
                                &machine_for_fn,
                                &binary_url,
                                &server_binary,
                                server_port,
                                &workload_config,
                                client_regions.as_ref(),
                                &substituted_env,
                                substituted_args.as_deref(),
                                server_health_path.as_deref(),
                                make_tui_callback(),
                            )
                            .await
                        } else {
                            // Direct mode with polling
                            run_matrix_cell_with_machine(
                                &app,
                                &machine_for_fn,
                                &binary_url,
                                &server_binary,
                                server_port,
                                &workload_config,
                                client_regions.as_ref(),
                                &substituted_env,
                                substituted_args.as_deref(),
                                server_health_path.as_deref(),
                            )
                            .await
                        };

                        // Check if error is retryable (network/connection errors)
                        if let Err(ref e) = result {
                            let err_str = e.to_string().to_lowercase();
                            let is_retryable = err_str.contains("connection")
                                || err_str.contains("timeout")
                                || err_str.contains("sse error")
                                || err_str.contains("network")
                                || err_str.contains("broken pipe")
                                || err_str.contains("reset by peer");

                            if is_retryable && attempt < max_retries {
                                tracing::warn!(error = %e, "Retryable error, will retry");
                                continue;
                            }
                        }

                        // Success or non-retryable error
                        break;
                    }

                    let duration_secs = cell_start.elapsed().as_secs_f64();

                    // Update TUI with final state
                    match &result {
                        Ok(wm) => {
                            tui_state.complete_cell(
                                &cell_id,
                                tui::CellMetrics {
                                    cell_id: cell_id.clone(),
                                    region: machine_region,
                                    elapsed_ms: (duration_secs * 1000.0) as u64,
                                    total_ops: wm.total_operations,
                                    throughput: wm.throughput_ops_sec,
                                    p50_ms: wm.latency_p50_ms,
                                    p99_ms: wm.latency_p99_ms,
                                    success_rate: wm.success_rate * 100.0,
                                    status: tui::CellStatus::Completed,
                                },
                            );
                        }
                        Err(e) => {
                            tui_state.fail_cell(&cell_id, &e.to_string());
                        }
                    }

                    (cell, result, duration_secs)
                }
            })
            .collect();

        // Spawn TUI render task
        let tui_state_for_render = tui_state.clone();
        let tui_handle = tokio::spawn(async move {
            let mut live_tui = tui::LiveTui::new(tui_state_for_render);
            let _ = live_tui.run_until_complete().await;
        });

        // Execute with limited concurrency
        let parallel_results: Vec<_> = stream::iter(cell_tasks)
            .buffer_unordered(effective_parallel)
            .collect()
            .await;

        // Wait for TUI to finish rendering
        let _ = tui_handle.await;

        // Convert to MatrixCellResult
        results = parallel_results
            .into_iter()
            .map(|(cell, result, duration_secs)| match result {
                Ok(wm) => MatrixCellResult {
                    cell,
                    metrics: Some(wm),
                    duration_secs,
                    error: None,
                },
                Err(e) => MatrixCellResult {
                    cell,
                    metrics: None,
                    duration_secs,
                    error: Some(e.to_string()),
                },
            })
            .collect();

        println!();
    }

    let total_duration = start_time.elapsed();

    // Find best cell
    let best_cell = find_best_cell(&results, optimize);

    // Generate report
    let completed_cells = results.iter().filter(|r| r.metrics.is_some()).count();
    let failed_cells = results.iter().filter(|r| r.error.is_some()).count();

    let report = MatrixReport {
        total_cells: cells.len(),
        completed_cells,
        failed_cells,
        cells: results.clone(),
        best_cell: best_cell.clone(),
        optimize_metric: format!("{:?}", optimize),
    };

    // Output results
    println!("========================================");
    println!("Matrix Results");
    println!("========================================");
    println!("Total duration: {:.1}s", total_duration.as_secs_f64());
    println!("Completed: {}/{}", completed_cells, cells.len());
    if failed_cells > 0 {
        println!("Failed: {}", failed_cells);
    }
    println!();

    match format {
        OutputFormat::Json => {
            let json = serde_json::to_string_pretty(&report)?;
            if let Some(path) = &output {
                std::fs::write(path, &json)?;
                println!("Results written to: {}", path.display());
            } else {
                println!("{}", json);
            }
        }
        OutputFormat::Table => {
            // Print comparison table
            print_comparison_table(&results, &variables, optimize);

            // Print best configuration
            if let Some(best) = &best_cell {
                println!();
                println!("========================================");
                println!("Best Configuration (optimizing for {:?})", optimize);
                println!("========================================");
                for (name, value) in &best.bindings {
                    println!("  {}: {}", name, value);
                }

                if let Some(best_result) = results.iter().find(|r| r.cell.index == best.index) {
                    if let Some(wm) = &best_result.metrics {
                        println!();
                        println!("Performance:");
                        println!("  p50:        {:.2}ms", wm.latency_p50_ms);
                        println!("  p99:        {:.2}ms", wm.latency_p99_ms);
                        println!("  throughput: {:.0} rps", wm.throughput_ops_sec);
                    }
                }
            }

            // Write JSON to file if requested
            if let Some(path) = &output {
                let json = serde_json::to_string_pretty(&report)?;
                std::fs::write(path, &json)?;
                println!();
                println!("Full results written to: {}", path.display());
            }
        }
    }

    Ok(())
}

/// Run a single matrix cell benchmark with a pre-allocated machine and binary URL.
/// This is used by both sequential and parallel execution paths.
#[allow(clippy::too_many_arguments)]
async fn run_matrix_cell_with_machine(
    app: &str,
    server_machine: &fly::MachineResponse,
    binary_url: &str,
    server_binary: &PathBuf,
    server_port: u16,
    workload_config: &config::WorkloadConfig,
    client_regions: Option<&Vec<String>>,
    server_env: &[(String, String)],
    server_args: Option<&str>,
    server_health_path: Option<&str>,
) -> Result<workload::WorkloadMetrics> {
    let fly = fly::FlyClient::new()?;

    // Ensure server machine is started
    if server_machine.state != "started" {
        fly.start_machine(app, &server_machine.id).await?;
        fly.wait_for_machine(app, &server_machine.id, "started").await?;
    }

    // Deploy to server machine
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let binary_name = server_binary
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "server".to_string());

    let args_vec: Vec<String> = match server_args {
        Some(s) => shell_words::split(s)?,
        None => vec![],
    };

    let deploy_request = client::DeployRequest {
        binary_data: None,
        binary_url: Some(binary_url.to_string()),
        binary_name,
        port: server_port,
        env: server_env.iter().cloned().collect(),
        args: args_vec,
        health_path: server_health_path.map(|s| s.to_string()),
        health_timeout_secs: Some(30),
    };

    let deploy_url = format!("https://{}.fly.dev/deploy", app);
    let response = http_client
        .post(&deploy_url)
        .header("fly-force-instance-id", &server_machine.id)
        .json(&deploy_request)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Deploy failed: {} - {}", status, body);
    }

    let deploy_response: client::DeployResponse = response.json().await?;
    if deploy_response.status == client::DeployStatus::Failed {
        anyhow::bail!("Deploy failed: {:?}", deploy_response.error);
    }

    // Wait a moment for server to be ready
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;

    // Find a client machine (use server machine if no separate client)
    let client_machine_id = if let Some(client_regs) = client_regions {
        // Try to find a different machine in a client region
        let machines = fly.list_machines(app).await?;
        machines
            .iter()
            .find(|m| client_regs.contains(&m.region) && m.id != server_machine.id)
            .map(|m| m.id.clone())
            .unwrap_or_else(|| server_machine.id.clone())
    } else {
        server_machine.id.clone()
    };

    // Build target URL using Fly's private network
    let target = format!(
        "http://{}.vm.{}.internal:{}",
        server_machine.id, app, server_port
    );

    let run_request = client::RunRequest {
        workload: workload_config.clone(),
        target,
    };

    let run_url = format!("https://{}.fly.dev/run", app);
    let response = http_client
        .post(&run_url)
        .header("fly-force-instance-id", &client_machine_id)
        .json(&run_request)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Workload failed: {} - {}", status, body);
    }

    let run_response: client::RunResponse = response.json().await?;

    // Stop the server process
    let stop_url = format!("https://{}.fly.dev/stop", app);
    let _ = http_client
        .post(&stop_url)
        .header("fly-force-instance-id", &server_machine.id)
        .send()
        .await;

    // Return metrics or error
    if let Some(error) = run_response.error {
        anyhow::bail!("Workload error: {}", error);
    }
    run_response
        .metrics
        .ok_or_else(|| anyhow::anyhow!("No metrics returned from workload"))
}

/// Run a single matrix cell benchmark with SSE streaming for real-time progress.
/// Displays progress updates as the benchmark runs.
#[allow(clippy::too_many_arguments)]
async fn run_matrix_cell_with_streaming(
    app: &str,
    server_machine: &fly::MachineResponse,
    binary_url: &str,
    server_binary: &PathBuf,
    server_port: u16,
    workload_config: &config::WorkloadConfig,
    client_regions: Option<&Vec<String>>,
    server_env: &[(String, String)],
    server_args: Option<&str>,
    server_health_path: Option<&str>,
    on_update: impl Fn(&client::StreamUpdate),
) -> Result<workload::WorkloadMetrics> {
    use futures::StreamExt;
    use reqwest_eventsource::{Event, EventSource};

    let fly = fly::FlyClient::new()?;

    // Ensure server machine is started
    if server_machine.state != "started" {
        fly.start_machine(app, &server_machine.id).await?;
        fly.wait_for_machine(app, &server_machine.id, "started").await?;
    }

    // Deploy to server machine
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let binary_name = server_binary
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "server".to_string());

    let args_vec: Vec<String> = match server_args {
        Some(s) => shell_words::split(s)?,
        None => vec![],
    };

    let deploy_request = client::DeployRequest {
        binary_data: None,
        binary_url: Some(binary_url.to_string()),
        binary_name,
        port: server_port,
        env: server_env.iter().cloned().collect(),
        args: args_vec,
        health_path: server_health_path.map(|s| s.to_string()),
        health_timeout_secs: Some(30),
    };

    let deploy_url = format!("https://{}.fly.dev/deploy", app);
    let response = http_client
        .post(&deploy_url)
        .header("fly-force-instance-id", &server_machine.id)
        .json(&deploy_request)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Deploy failed: {} - {}", status, body);
    }

    let deploy_response: client::DeployResponse = response.json().await?;
    if deploy_response.status == client::DeployStatus::Failed {
        anyhow::bail!("Deploy failed: {:?}", deploy_response.error);
    }

    // Wait a moment for server to be ready
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;

    // Find a client machine (use server machine if no separate client)
    let client_machine_id = if let Some(client_regs) = client_regions {
        let machines = fly.list_machines(app).await?;
        machines
            .iter()
            .find(|m| client_regs.contains(&m.region) && m.id != server_machine.id)
            .map(|m| m.id.clone())
            .unwrap_or_else(|| server_machine.id.clone())
    } else {
        server_machine.id.clone()
    };

    // Build target URL using Fly's private network
    let target = format!(
        "http://{}.vm.{}.internal:{}",
        server_machine.id, app, server_port
    );

    let run_request = client::RunRequest {
        workload: workload_config.clone(),
        target,
    };

    // Use SSE streaming endpoint
    let run_url = format!("https://{}.fly.dev/run/stream", app);
    let request = http_client
        .post(&run_url)
        .header("fly-force-instance-id", &client_machine_id)
        .json(&run_request);

    let mut es = EventSource::new(request)?;
    let mut final_metrics: Option<workload::WorkloadMetrics> = None;
    let mut error_msg: Option<String> = None;

    while let Some(event) = es.next().await {
        match event {
            Ok(Event::Open) => {
                tracing::debug!("SSE connection opened");
            }
            Ok(Event::Message(msg)) => {
                if let Ok(stream_event) = serde_json::from_str::<client::StreamEvent>(&msg.data) {
                    match stream_event {
                        client::StreamEvent::Update(update) => {
                            on_update(&update);
                        }
                        client::StreamEvent::Complete(complete) => {
                            final_metrics = Some(complete.metrics);
                            break;
                        }
                        client::StreamEvent::Error(err) => {
                            error_msg = Some(err.error);
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                error_msg = Some(format!("SSE error: {}", e));
                break;
            }
        }
    }
    es.close();

    // Stop the server process
    let stop_url = format!("https://{}.fly.dev/stop", app);
    let _ = http_client
        .post(&stop_url)
        .header("fly-force-instance-id", &server_machine.id)
        .send()
        .await;

    // Return metrics or error
    if let Some(error) = error_msg {
        anyhow::bail!("Workload error: {}", error);
    }
    final_metrics.ok_or_else(|| anyhow::anyhow!("No metrics returned from streaming workload"))
}

/// Run a single matrix cell benchmark via orchestrator with SSE streaming.
/// This is the proper architecture: CLI → Orchestrator → Runner
#[allow(clippy::too_many_arguments)]
async fn run_matrix_cell_via_orchestrator(
    app: &str,
    binary_url: &str,
    server_port: u16,
    workload_config: &config::WorkloadConfig,
    server_regions: &[String],
    client_regions: Option<&Vec<String>>,
    server_env: &[(String, String)],
    server_args: Option<&str>,
    server_health_path: Option<&str>,
    on_update: impl Fn(&client::StreamUpdate),
) -> Result<workload::WorkloadMetrics> {
    use futures::StreamExt;
    use reqwest_eventsource::{Event, EventSource};

    // Build orchestrator URL (orchestrator app is {app}-orchestrator)
    let orchestrator_app = format!("{}-orchestrator", app);
    let orchestrator_url = format!("https://{}.fly.dev/runs/stream", orchestrator_app);

    tracing::info!(url = %orchestrator_url, "Calling orchestrator streaming endpoint");

    // Build the request
    let submit_request = client::SubmitRunRequest {
        server_regions: server_regions.to_vec(),
        client_regions: client_regions.cloned().unwrap_or_else(|| server_regions.to_vec()),
        server_binary_url: binary_url.to_string(),
        server_port,
        server_env: server_env.to_vec(),
        server_args: match server_args {
            Some(s) => shell_words::split(s).unwrap_or_default(),
            None => vec![],
        },
        server_health_path: server_health_path.map(|s| s.to_string()),
        workload: workload_config.clone(),
    };

    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300)) // 5 min timeout for full run
        .build()?;

    let request = http_client
        .post(&orchestrator_url)
        .json(&submit_request);

    let mut es = EventSource::new(request)?;
    let mut final_metrics: Option<workload::WorkloadMetrics> = None;
    let mut error_msg: Option<String> = None;

    while let Some(event) = es.next().await {
        match event {
            Ok(Event::Open) => {
                tracing::debug!("SSE connection to orchestrator opened");
            }
            Ok(Event::Message(msg)) => {
                if let Ok(stream_event) = serde_json::from_str::<client::StreamEvent>(&msg.data) {
                    match stream_event {
                        client::StreamEvent::Update(update) => {
                            on_update(&update);
                        }
                        client::StreamEvent::Complete(complete) => {
                            final_metrics = Some(complete.metrics);
                            break;
                        }
                        client::StreamEvent::Error(err) => {
                            error_msg = Some(err.error);
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                error_msg = Some(format!("SSE error: {}", e));
                break;
            }
        }
    }
    es.close();

    // Return metrics or error
    if let Some(error) = error_msg {
        anyhow::bail!("Orchestrator error: {}", error);
    }
    final_metrics.ok_or_else(|| anyhow::anyhow!("No metrics returned from orchestrator"))
}

/// Run a single matrix cell benchmark (legacy - discovers machines internally).
#[allow(dead_code)]
async fn run_matrix_cell(
    app: &str,
    server_binary: &PathBuf,
    server_port: u16,
    workload: &PathBuf,
    server_regions: &[String],
    client_regions: Option<&Vec<String>>,
    server_env: &[(String, String)],
    server_args: Option<&str>,
    server_health_path: Option<&str>,
) -> Result<workload::WorkloadMetrics> {
    use fly::FlyClient;
    use storage::TigrisClient;

    let fly = FlyClient::new()?;
    let tigris = TigrisClient::from_env()?;

    // Get available machines
    let machines = fly.list_machines(app).await?;
    let available: Vec<_> = machines
        .iter()
        .filter(|m| m.state == "started" || m.state == "stopped")
        .collect();

    // Find server machine in requested region
    let server_machine = available
        .iter()
        .find(|m| server_regions.contains(&m.region))
        .ok_or_else(|| anyhow::anyhow!(
            "No machine available in regions: {:?}. Available regions: {:?}",
            server_regions,
            available.iter().map(|m| &m.region).collect::<Vec<_>>()
        ))?;

    // Find client machine(s)
    let client_regions_to_use = client_regions.cloned().unwrap_or_else(|| server_regions.to_vec());
    let client_machine = available
        .iter()
        .find(|m| client_regions_to_use.contains(&m.region) && m.id != server_machine.id)
        .unwrap_or(server_machine);

    // Ensure machines are started
    if server_machine.state != "started" {
        fly.start_machine(app, &server_machine.id).await?;
        fly.wait_for_machine(app, &server_machine.id, "started").await?;
    }
    if client_machine.id != server_machine.id && client_machine.state != "started" {
        fly.start_machine(app, &client_machine.id).await?;
        fly.wait_for_machine(app, &client_machine.id, "started").await?;
    }

    // Upload binary
    let run_id = format!("matrix_{}", chrono::Utc::now().timestamp_millis());
    let binary_url = tigris.upload_binary(server_binary, &run_id).await?;

    // Deploy to server machine
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let binary_name = server_binary
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "server".to_string());

    let args_vec: Vec<String> = match server_args {
        Some(s) => shell_words::split(s)?,
        None => vec![],
    };

    let deploy_request = client::DeployRequest {
        binary_data: None,
        binary_url: Some(binary_url),
        binary_name,
        port: server_port,
        env: server_env.iter().cloned().collect(),
        args: args_vec,
        health_path: server_health_path.map(|s| s.to_string()),
        health_timeout_secs: Some(30),
    };

    let deploy_url = format!("https://{}.fly.dev/deploy", app);
    let response = http_client
        .post(&deploy_url)
        .header("fly-force-instance-id", &server_machine.id)
        .json(&deploy_request)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Deploy failed: {} - {}", status, body);
    }

    let deploy_response: client::DeployResponse = response.json().await?;
    if deploy_response.status == client::DeployStatus::Failed {
        anyhow::bail!("Deploy failed: {:?}", deploy_response.error);
    }

    // Wait a moment for server to be ready
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;

    // Run workload from client machine
    let workload_content = std::fs::read_to_string(workload)?;
    let workload_config: config::WorkloadConfig = serde_yaml::from_str(&workload_content)?;

    // Build target URL using Fly's private network
    let target = format!(
        "http://{}.vm.{}.internal:{}",
        server_machine.id, app, server_port
    );

    let run_request = client::RunRequest {
        workload: workload_config,
        target,
    };

    let run_url = format!("https://{}.fly.dev/run", app);
    let response = http_client
        .post(&run_url)
        .header("fly-force-instance-id", &client_machine.id)
        .json(&run_request)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("Workload failed: {} - {}", status, body);
    }

    let run_response: client::RunResponse = response.json().await?;

    // Stop the server process
    let stop_url = format!("https://{}.fly.dev/stop", app);
    let _ = http_client
        .post(&stop_url)
        .header("fly-force-instance-id", &server_machine.id)
        .send()
        .await;

    // Return metrics or error
    if let Some(error) = run_response.error {
        anyhow::bail!("Workload error: {}", error);
    }
    run_response
        .metrics
        .ok_or_else(|| anyhow::anyhow!("No metrics returned from workload"))
}

/// Find the best cell based on the optimization metric.
fn find_best_cell(results: &[MatrixCellResult], optimize: OptimizeMetric) -> Option<MatrixCell> {
    let successful: Vec<_> = results
        .iter()
        .filter(|r| r.metrics.is_some())
        .collect();

    if successful.is_empty() {
        return None;
    }

    let best = match optimize {
        OptimizeMetric::P50 => successful
            .iter()
            .min_by(|a, b| {
                let a_val = a.metrics.as_ref().unwrap().latency_p50_ms;
                let b_val = b.metrics.as_ref().unwrap().latency_p50_ms;
                a_val.partial_cmp(&b_val).unwrap_or(std::cmp::Ordering::Equal)
            }),
        OptimizeMetric::P99 => successful
            .iter()
            .min_by(|a, b| {
                let a_val = a.metrics.as_ref().unwrap().latency_p99_ms;
                let b_val = b.metrics.as_ref().unwrap().latency_p99_ms;
                a_val.partial_cmp(&b_val).unwrap_or(std::cmp::Ordering::Equal)
            }),
        OptimizeMetric::Throughput => successful
            .iter()
            .max_by(|a, b| {
                let a_val = a.metrics.as_ref().unwrap().throughput_ops_sec;
                let b_val = b.metrics.as_ref().unwrap().throughput_ops_sec;
                a_val.partial_cmp(&b_val).unwrap_or(std::cmp::Ordering::Equal)
            }),
        OptimizeMetric::Mean => successful
            .iter()
            .min_by(|a, b| {
                let a_val = a.metrics.as_ref().unwrap().latency_mean_ms;
                let b_val = b.metrics.as_ref().unwrap().latency_mean_ms;
                a_val.partial_cmp(&b_val).unwrap_or(std::cmp::Ordering::Equal)
            }),
    };

    best.map(|r| r.cell.clone())
}

/// Print a comparison table of all matrix results.
fn print_comparison_table(
    results: &[MatrixCellResult],
    variables: &[(String, Vec<String>)],
    optimize: OptimizeMetric,
) {
    if results.is_empty() {
        return;
    }

    let var_names: Vec<&String> = variables.iter().map(|(n, _)| n).collect();

    // Find best cell for highlighting
    let best_cell = find_best_cell(results, optimize);
    let best_index = best_cell.map(|c| c.index);

    // Header
    print!("  ");
    for name in &var_names {
        print!("{:>10} ", name);
    }
    println!("{:>10} {:>10} {:>12} {}", "p50 (ms)", "p99 (ms)", "throughput", "");

    // Separator
    print!("  ");
    for _ in &var_names {
        print!("{} ", "-".repeat(10));
    }
    println!("{} {} {} {}", "-".repeat(10), "-".repeat(10), "-".repeat(12), "-".repeat(6));

    // Rows
    for result in results {
        print!("  ");
        for name in &var_names {
            let value = result.cell.bindings.get(*name).map(|s| s.as_str()).unwrap_or("-");
            print!("{:>10} ", value);
        }

        if let Some(wm) = &result.metrics {
            let is_best = best_index == Some(result.cell.index);
            let marker = if is_best { " <- BEST" } else { "" };
            println!(
                "{:>10.2} {:>10.2} {:>12.0}{}",
                wm.latency_p50_ms,
                wm.latency_p99_ms,
                wm.throughput_ops_sec,
                marker
            );
        } else {
            println!("{:>10} {:>10} {:>12} {}", "FAILED", "-", "-", "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod matrix_expansion {
        use super::*;

        #[test]
        fn test_empty_variables_returns_single_cell() {
            let variables: Vec<(String, Vec<String>)> = vec![];
            let cells = expand_matrix(&variables);

            assert_eq!(cells.len(), 1);
            assert_eq!(cells[0].index, 0);
            assert!(cells[0].bindings.is_empty());
        }

        #[test]
        fn test_single_variable_single_value() {
            let variables = vec![("cpu".to_string(), vec!["4".to_string()])];
            let cells = expand_matrix(&variables);

            assert_eq!(cells.len(), 1);
            assert_eq!(cells[0].index, 0);
            assert_eq!(cells[0].bindings.get("cpu"), Some(&"4".to_string()));
        }

        #[test]
        fn test_single_variable_multiple_values() {
            let variables = vec![("cpu".to_string(), vec!["2".to_string(), "4".to_string(), "8".to_string()])];
            let cells = expand_matrix(&variables);

            assert_eq!(cells.len(), 3);

            // Check indexes are sequential
            assert_eq!(cells[0].index, 0);
            assert_eq!(cells[1].index, 1);
            assert_eq!(cells[2].index, 2);

            // Check values
            assert_eq!(cells[0].bindings.get("cpu"), Some(&"2".to_string()));
            assert_eq!(cells[1].bindings.get("cpu"), Some(&"4".to_string()));
            assert_eq!(cells[2].bindings.get("cpu"), Some(&"8".to_string()));
        }

        #[test]
        fn test_two_variables_cartesian_product() {
            let variables = vec![
                ("cpu".to_string(), vec!["2".to_string(), "4".to_string()]),
                ("memory".to_string(), vec!["256".to_string(), "512".to_string()]),
            ];
            let cells = expand_matrix(&variables);

            // 2x2 = 4 combinations
            assert_eq!(cells.len(), 4);

            // Collect all combinations
            let combinations: Vec<(&str, &str)> = cells
                .iter()
                .map(|c| {
                    (
                        c.bindings.get("cpu").unwrap().as_str(),
                        c.bindings.get("memory").unwrap().as_str(),
                    )
                })
                .collect();

            // All 4 combinations should exist
            assert!(combinations.contains(&("2", "256")));
            assert!(combinations.contains(&("2", "512")));
            assert!(combinations.contains(&("4", "256")));
            assert!(combinations.contains(&("4", "512")));
        }

        #[test]
        fn test_three_variables_cartesian_product() {
            let variables = vec![
                ("a".to_string(), vec!["1".to_string(), "2".to_string()]),
                ("b".to_string(), vec!["x".to_string(), "y".to_string()]),
                ("c".to_string(), vec!["p".to_string(), "q".to_string()]),
            ];
            let cells = expand_matrix(&variables);

            // 2x2x2 = 8 combinations
            assert_eq!(cells.len(), 8);

            // All indexes should be unique and sequential
            let indexes: Vec<usize> = cells.iter().map(|c| c.index).collect();
            assert_eq!(indexes, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        }

        #[test]
        fn test_asymmetric_variables() {
            let variables = vec![
                ("cpu".to_string(), vec!["1".to_string(), "2".to_string(), "4".to_string()]),
                ("memory".to_string(), vec!["256".to_string(), "512".to_string()]),
            ];
            let cells = expand_matrix(&variables);

            // 3x2 = 6 combinations
            assert_eq!(cells.len(), 6);
        }

        #[test]
        fn test_each_cell_has_all_variables() {
            let variables = vec![
                ("cpu".to_string(), vec!["2".to_string(), "4".to_string()]),
                ("memory".to_string(), vec!["256".to_string()]),
                ("region".to_string(), vec!["iad".to_string(), "fra".to_string()]),
            ];
            let cells = expand_matrix(&variables);

            for cell in &cells {
                assert!(cell.bindings.contains_key("cpu"));
                assert!(cell.bindings.contains_key("memory"));
                assert!(cell.bindings.contains_key("region"));
            }
        }
    }

    mod variable_substitution {
        use super::*;

        #[test]
        fn test_simple_substitution() {
            let bindings = HashMap::from([("cpu".to_string(), "4".to_string())]);
            let result = substitute_variables("--cpus ${cpu}", &bindings);
            assert_eq!(result, "--cpus 4");
        }

        #[test]
        fn test_multiple_substitutions_same_var() {
            let bindings = HashMap::from([("val".to_string(), "X".to_string())]);
            let result = substitute_variables("${val} and ${val}", &bindings);
            assert_eq!(result, "X and X");
        }

        #[test]
        fn test_multiple_different_vars() {
            let bindings = HashMap::from([
                ("cpu".to_string(), "4".to_string()),
                ("memory".to_string(), "512".to_string()),
            ]);
            let result = substitute_variables("cpu=${cpu},mem=${memory}", &bindings);
            assert_eq!(result, "cpu=4,mem=512");
        }

        #[test]
        fn test_no_substitution_when_var_missing() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("--cpus ${cpu}", &bindings);
            assert_eq!(result, "--cpus ${cpu}");
        }

        #[test]
        fn test_partial_substitution() {
            let bindings = HashMap::from([("cpu".to_string(), "4".to_string())]);
            let result = substitute_variables("cpu=${cpu},mem=${memory}", &bindings);
            assert_eq!(result, "cpu=4,mem=${memory}");
        }

        #[test]
        fn test_no_vars_in_string() {
            let bindings = HashMap::from([("cpu".to_string(), "4".to_string())]);
            let result = substitute_variables("plain string", &bindings);
            assert_eq!(result, "plain string");
        }

        #[test]
        fn test_empty_string() {
            let bindings = HashMap::from([("cpu".to_string(), "4".to_string())]);
            let result = substitute_variables("", &bindings);
            assert_eq!(result, "");
        }

        #[test]
        fn test_substitution_with_special_chars_in_value() {
            let bindings = HashMap::from([("url".to_string(), "http://example.com?foo=bar&baz=1".to_string())]);
            let result = substitute_variables("URL=${url}", &bindings);
            assert_eq!(result, "URL=http://example.com?foo=bar&baz=1");
        }

        #[test]
        fn test_default_value_when_var_missing() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("rate=${rate:100}", &bindings);
            assert_eq!(result, "rate=100");
        }

        #[test]
        fn test_default_value_overridden_by_binding() {
            let bindings = HashMap::from([("rate".to_string(), "500".to_string())]);
            let result = substitute_variables("rate=${rate:100}", &bindings);
            assert_eq!(result, "rate=500");
        }

        #[test]
        fn test_multiple_default_values() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("cpu=${cpu:4} mem=${mem:256}", &bindings);
            assert_eq!(result, "cpu=4 mem=256");
        }

        #[test]
        fn test_mixed_default_and_no_default() {
            let bindings = HashMap::from([("cpu".to_string(), "8".to_string())]);
            let result = substitute_variables("cpu=${cpu:4} mem=${mem}", &bindings);
            // cpu is bound so uses 8, mem has no default and no binding so stays as-is
            assert_eq!(result, "cpu=8 mem=${mem}");
        }

        #[test]
        fn test_empty_default_value() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("prefix=${prefix:}", &bindings);
            assert_eq!(result, "prefix=");
        }

        #[test]
        fn test_default_value_with_special_chars() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("url=${url:http://localhost:8080/path}", &bindings);
            assert_eq!(result, "url=http://localhost:8080/path");
        }

        #[test]
        fn test_default_value_numeric() {
            let bindings: HashMap<String, String> = HashMap::new();
            let result = substitute_variables("timeout=${timeout:30}", &bindings);
            assert_eq!(result, "timeout=30");
        }
    }

    mod yaml_substitution {
        use super::*;
        use config::WorkloadConfig;

        #[test]
        fn test_workload_yaml_rate_substitution() {
            let yaml = r#"
protocol: http
duration: 10s
rate_per_client: ${rate}
operations:
  - name: test
    method: GET
    path: /
    weight: 100
"#;
            let bindings = HashMap::from([("rate".to_string(), "500".to_string())]);
            let substituted = substitute_variables(yaml, &bindings);

            // Should parse successfully
            let config: WorkloadConfig = serde_yaml::from_str(&substituted).unwrap();
            assert_eq!(config.rate_per_client, 500);
        }

        #[test]
        fn test_workload_yaml_duration_substitution() {
            let yaml = r#"
protocol: http
duration: ${duration}s
rate_per_client: 100
operations:
  - name: test
    method: GET
    path: /
    weight: 100
"#;
            let bindings = HashMap::from([("duration".to_string(), "30".to_string())]);
            let substituted = substitute_variables(yaml, &bindings);

            let config: WorkloadConfig = serde_yaml::from_str(&substituted).unwrap();
            assert_eq!(config.duration.as_secs(), 30);
        }

        #[test]
        fn test_workload_yaml_path_substitution() {
            let yaml = r#"
protocol: http
duration: 10s
rate_per_client: 100
operations:
  - name: test
    method: GET
    path: ${endpoint}
    weight: 100
"#;
            let bindings = HashMap::from([("endpoint".to_string(), "/api/v2/users".to_string())]);
            let substituted = substitute_variables(yaml, &bindings);

            let config: WorkloadConfig = serde_yaml::from_str(&substituted).unwrap();
            assert_eq!(config.operations[0].path, "/api/v2/users");
        }

        #[test]
        fn test_workload_yaml_multiple_substitutions() {
            let yaml = r#"
protocol: http
duration: ${duration}s
rate_per_client: ${rate}
operations:
  - name: test
    method: ${method}
    path: /
    weight: 100
"#;
            let bindings = HashMap::from([
                ("duration".to_string(), "60".to_string()),
                ("rate".to_string(), "1000".to_string()),
                ("method".to_string(), "POST".to_string()),
            ]);
            let substituted = substitute_variables(yaml, &bindings);

            let config: WorkloadConfig = serde_yaml::from_str(&substituted).unwrap();
            assert_eq!(config.duration.as_secs(), 60);
            assert_eq!(config.rate_per_client, 1000);
            assert_eq!(config.operations[0].method, config::HttpMethod::POST);
        }
    }
}
