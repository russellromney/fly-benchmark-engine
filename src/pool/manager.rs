//! Pool manager for creating, listing, and destroying machine pools.
//!
//! Handles all interactions with Fly.io API for pool lifecycle management.

use anyhow::{Context, Result};
use chrono::Utc;
use futures::future::join_all;

use crate::client::StatusResponse;
use crate::fly::client::{CreateMachineConfig, FlyClient, MachineResponse};

use super::config::PoolConfig;
use super::state::{FlyMachineState, PoolMachineState, PoolStatus};

/// Default runner image (published fly-bench runner).
pub const DEFAULT_RUNNER_IMAGE: &str = "registry.fly.io/fly-benchmark-engine:latest";

/// Default runner port.
pub const DEFAULT_RUNNER_PORT: u16 = 4444;

/// Pool manager handles pool lifecycle operations.
pub struct PoolManager {
    fly: FlyClient,
}

impl PoolManager {
    /// Create a new pool manager.
    pub fn new() -> Result<Self> {
        Ok(Self {
            fly: FlyClient::new()?,
        })
    }

    /// Create a new pool manager with a specific Fly client.
    #[allow(dead_code)]
    pub fn with_client(fly: FlyClient) -> Self {
        Self { fly }
    }

    /// Create a new pool from configuration.
    ///
    /// This will:
    /// 1. Create the Fly.io app if it doesn't exist
    /// 2. Create all machines in the pool (stopped by default)
    pub async fn create(&self, config: &PoolConfig, runner_image: Option<&str>) -> Result<PoolStatus> {
        let image = runner_image.unwrap_or(DEFAULT_RUNNER_IMAGE);

        tracing::info!(
            pool = %config.name,
            app = %config.app,
            machines = %config.machines.len(),
            "Creating pool"
        );

        // Check if app already exists
        let app_exists = self.fly.app_exists(&config.app).await?;

        if app_exists {
            tracing::info!(app = %config.app, "App already exists, checking machines");

            // List existing machines
            let existing = self.fly.list_machines(&config.app).await?;

            // Check if all machines exist
            let existing_names: std::collections::HashSet<_> =
                existing.iter().map(|m| m.name.as_str()).collect();

            let missing: Vec<_> = config
                .machines
                .iter()
                .filter(|m| !existing_names.contains(m.name.as_str()))
                .collect();

            if missing.is_empty() {
                tracing::info!("All machines already exist");
            } else {
                tracing::info!(count = %missing.len(), "Creating missing machines");
                for spec in missing {
                    self.create_machine(config, spec, image).await?;
                }
            }
        } else {
            // Create app
            tracing::info!(app = %config.app, org = %config.organization, "Creating app");
            self.fly
                .create_app(&config.app, &config.organization)
                .await
                .context("Failed to create Fly app")?;

            // Create all machines
            for spec in &config.machines {
                self.create_machine(config, spec, image).await?;
            }
        }

        // Return pool status
        self.list(&config.app).await
    }

    /// Create a single machine in the pool.
    async fn create_machine(
        &self,
        config: &PoolConfig,
        spec: &super::config::MachinePoolSpec,
        image: &str,
    ) -> Result<MachineResponse> {
        let cpus = spec.effective_cpu(&config.defaults);
        let memory_mb = spec.effective_memory_mb(&config.defaults);
        let auto_stop = spec.effective_auto_stop(&config.defaults);

        tracing::info!(
            name = %spec.name,
            region = %spec.region,
            cpu = %cpus,
            memory = %memory_mb,
            "Creating machine"
        );

        let machine_config = CreateMachineConfig::for_pool_runner(
            &spec.name,
            &spec.region,
            image,
            cpus,
            memory_mb,
            DEFAULT_RUNNER_PORT,
            auto_stop,
        );

        let response = self
            .fly
            .create_machine(&config.app, machine_config)
            .await
            .with_context(|| format!("Failed to create machine: {}", spec.name))?;

        tracing::info!(
            name = %spec.name,
            id = %response.id,
            state = %response.state,
            "Machine created"
        );

        Ok(response)
    }

    /// List all machines in a pool and their status.
    pub async fn list(&self, app_name: &str) -> Result<PoolStatus> {
        tracing::info!(app = %app_name, "Listing pool machines");

        let machines = self
            .fly
            .list_machines(app_name)
            .await
            .context("Failed to list machines")?;

        // Query runner status for running machines (in parallel)
        let machine_states = self.get_machine_states(app_name, &machines).await?;

        Ok(PoolStatus::new(
            app_name.to_string(),
            app_name.to_string(),
            machine_states,
        ))
    }

    /// Get detailed state for each machine, including runner status.
    async fn get_machine_states(
        &self,
        app_name: &str,
        machines: &[MachineResponse],
    ) -> Result<Vec<PoolMachineState>> {
        let futures: Vec<_> = machines
            .iter()
            .map(|m| self.get_single_machine_state(app_name, m))
            .collect();

        let results = join_all(futures).await;

        // Collect results, logging errors but not failing
        let states: Vec<_> = results
            .into_iter()
            .filter_map(|r| match r {
                Ok(state) => Some(state),
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to get machine state");
                    None
                }
            })
            .collect();

        Ok(states)
    }

    /// Get state for a single machine.
    async fn get_single_machine_state(
        &self,
        app_name: &str,
        machine: &MachineResponse,
    ) -> Result<PoolMachineState> {
        let fly_state = FlyMachineState::from_api_state(&machine.state);

        // Try to query runner status if machine is running
        let current_process = if fly_state.is_running() {
            self.query_runner_status(app_name, machine).await.ok()
        } else {
            None
        };

        // TODO: Extract CPU/memory from machine config
        // For now, use defaults - would need to query machine config
        Ok(PoolMachineState {
            name: machine.name.clone(),
            machine_id: machine.id.clone(),
            region: machine.region.clone(),
            cpu: 1,      // Default, would need config query
            memory_mb: 256, // Default, would need config query
            fly_state,
            public_url: Some(format!("https://{}.fly.dev", app_name)),
            private_ip: machine.private_ip.clone(),
            current_process,
            updated_at: Utc::now(),
        })
    }

    /// Query runner /status endpoint for process info.
    async fn query_runner_status(
        &self,
        app_name: &str,
        machine: &MachineResponse,
    ) -> Result<crate::client::ProcessInfo> {
        // Use internal Fly networking via .internal DNS
        let url = format!(
            "http://{}.vm.{}.internal:{}/status",
            machine.id, app_name, DEFAULT_RUNNER_PORT
        );

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()?;

        let response: StatusResponse = client
            .get(&url)
            .send()
            .await
            .context("Failed to query runner")?
            .json()
            .await
            .context("Failed to parse runner status")?;

        response
            .current_process
            .ok_or_else(|| anyhow::anyhow!("No process running"))
    }

    /// Destroy an entire pool.
    ///
    /// This will:
    /// 1. Delete all machines in the app
    /// 2. Delete the Fly.io app
    #[allow(dead_code)]
    pub async fn destroy(&self, app_name: &str, force: bool) -> Result<()> {
        tracing::info!(app = %app_name, force = %force, "Destroying pool");

        // List all machines
        let machines = match self.fly.list_machines(app_name).await {
            Ok(m) => m,
            Err(e) => {
                if force {
                    tracing::warn!(error = %e, "Failed to list machines, attempting to delete app anyway");
                    vec![]
                } else {
                    return Err(e);
                }
            }
        };

        // Delete each machine
        for machine in &machines {
            tracing::info!(name = %machine.name, id = %machine.id, "Deleting machine");
            if let Err(e) = self.fly.delete_machine(app_name, &machine.id, force).await {
                if force {
                    tracing::warn!(error = %e, machine = %machine.name, "Failed to delete machine");
                } else {
                    return Err(e).context(format!("Failed to delete machine: {}", machine.name));
                }
            }
        }

        // Delete the app
        tracing::info!(app = %app_name, "Deleting app");
        self.fly
            .delete_app(app_name)
            .await
            .context("Failed to delete app")?;

        tracing::info!(app = %app_name, "Pool destroyed");
        Ok(())
    }

    /// Start specific machines in a pool.
    pub async fn start_machines(&self, app_name: &str, machine_names: &[String]) -> Result<()> {
        let machines = self.fly.list_machines(app_name).await?;

        let to_start: Vec<_> = machines
            .iter()
            .filter(|m| machine_names.contains(&m.name))
            .collect();

        if to_start.is_empty() {
            anyhow::bail!("No matching machines found");
        }

        for machine in to_start {
            tracing::info!(name = %machine.name, id = %machine.id, "Starting machine");
            self.fly.start_machine(app_name, &machine.id).await?;
        }

        Ok(())
    }

    /// Stop specific machines in a pool.
    pub async fn stop_machines(&self, app_name: &str, machine_names: &[String]) -> Result<()> {
        let machines = self.fly.list_machines(app_name).await?;

        let to_stop: Vec<_> = machines
            .iter()
            .filter(|m| machine_names.contains(&m.name))
            .collect();

        if to_stop.is_empty() {
            anyhow::bail!("No matching machines found");
        }

        for machine in to_stop {
            tracing::info!(name = %machine.name, id = %machine.id, "Stopping machine");
            self.fly.stop_machine(app_name, &machine.id).await?;
        }

        Ok(())
    }
}

/// Pretty-print pool status as a table.
pub fn print_pool_status(status: &PoolStatus) {
    println!("Pool: {} (app: {})", status.name, status.app);
    println!("Running: {} | Stopped: {}", status.running_count, status.stopped_count);
    println!();

    // Table header
    println!(
        "{:<15} {:<8} {:<12} {:<10} {:<25}",
        "Name", "Region", "Size", "Status", "Current Process"
    );
    println!("{}", "-".repeat(75));

    for machine in &status.machines {
        let size = format!("{}cpu/{}MB", machine.cpu, machine.memory_mb);
        let process = machine
            .current_process
            .as_ref()
            .map(|p| format!("{} (pid {})", p.binary_name, p.pid))
            .unwrap_or_else(|| "-".to_string());

        println!(
            "{:<15} {:<8} {:<12} {:<10} {:<25}",
            machine.name,
            machine.region,
            size,
            machine.fly_state.display(),
            process
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_print_pool_status() {
        let machines = vec![
            PoolMachineState {
                name: "iad-sm".to_string(),
                machine_id: "m1".to_string(),
                region: "iad".to_string(),
                cpu: 1,
                memory_mb: 256,
                fly_state: FlyMachineState::Stopped,
                public_url: None,
                private_ip: None,
                current_process: None,
                updated_at: Utc::now(),
            },
            PoolMachineState {
                name: "fra-sm".to_string(),
                machine_id: "m2".to_string(),
                region: "fra".to_string(),
                cpu: 2,
                memory_mb: 512,
                fly_state: FlyMachineState::Started,
                public_url: None,
                private_ip: Some("fdaa::1".to_string()),
                current_process: Some(crate::client::ProcessInfo {
                    binary_name: "my-server".to_string(),
                    pid: 1234,
                    port: 8080,
                    started_at: Utc::now(),
                    status: crate::client::ProcessStatus::Running,
                }),
                updated_at: Utc::now(),
            },
        ];

        let status = PoolStatus::new("test-pool".to_string(), "test-app".to_string(), machines);

        // Just verify it doesn't panic
        print_pool_status(&status);
    }
}
