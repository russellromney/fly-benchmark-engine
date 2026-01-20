//! Orchestrator for deploying and running distributed benchmarks.

use anyhow::{Context, Result};
use futures::future::join_all;
use std::collections::HashMap;
use uuid::Uuid;

use crate::client::{RunRequest, RunResponse};
use crate::config::{MachineRole, MachineSpec, SystemConfig, TopologyConfig, WorkloadConfig};
use crate::fly::client::{CreateMachineConfig, FlyClient};
use crate::fly::machine::{Machine, MachineState};
use crate::metrics::{AggregateMetrics, BenchmarkResult, RegionalMetrics};
use crate::workload::http::HttpDriver;
use crate::workload::{WorkloadDriver, WorkloadMetrics};

/// Default Docker image for benchmark clients.
/// Can be overridden with FLY_BENCH_CLIENT_IMAGE environment variable.
const DEFAULT_CLIENT_IMAGE: &str = "ghcr.io/russellromney/fly-bench-client:latest";

pub struct Orchestrator {
    client: FlyClient,
    http_client: reqwest::Client,
}

impl Orchestrator {
    pub fn new() -> Result<Self> {
        let client = FlyClient::new()?;
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(600)) // 10 minute timeout for long benchmarks
            .build()?;
        Ok(Self { client, http_client })
    }

    pub async fn run(
        &self,
        system: SystemConfig,
        topology: TopologyConfig,
        workload: WorkloadConfig,
    ) -> Result<BenchmarkResult> {
        let benchmark_id = format!("bench_{}", Uuid::new_v4().to_string()[..8].to_string());
        let app_name = format!("fly-bench-{}", &benchmark_id[6..]);

        tracing::info!(benchmark_id = %benchmark_id, app = %app_name, "Starting benchmark");

        // Create app
        tracing::info!("Creating Fly app: {}", app_name);
        let org = std::env::var("FLY_ORG").unwrap_or_else(|_| "personal".to_string());
        self.client.create_app(&app_name, &org).await?;

        // Track all deployed machines for cleanup
        let mut deployed_machines: Vec<(Machine, MachineRole)> = Vec::new();

        // Deploy server machines first
        for machine_spec in topology.servers() {
            let machine = self
                .deploy_server(&app_name, machine_spec, &system)
                .await?;
            deployed_machines.push((machine, MachineRole::Server));
        }

        // Get server URL for clients to target
        let server_url = deployed_machines
            .iter()
            .find(|(_, role)| *role == MachineRole::Server)
            .map(|(m, _)| m.public_url.clone().unwrap_or_default())
            .context("No server machine deployed")?;

        tracing::info!(url = %server_url, "Server ready");

        // Give the server a moment to fully initialize
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;

        // Check if we have client machines defined
        let clients: Vec<_> = topology.clients().collect();
        let start_time = std::time::Instant::now();

        let (by_region, aggregate) = if clients.is_empty() {
            // No clients defined - run workload locally (Phase 1 behavior)
            tracing::info!("No client machines defined, running workload locally");
            self.run_local_workload(&server_url, &workload, &deployed_machines)
                .await?
        } else {
            // Deploy client machines and run workload from them (Phase 2)
            tracing::info!(
                client_count = clients.len(),
                "Deploying client machines for multi-region benchmark"
            );

            let mut client_machines = Vec::new();
            for machine_spec in clients {
                let machine = self.deploy_client(&app_name, machine_spec).await?;
                client_machines.push((machine, machine_spec.region.clone()));
                deployed_machines.push((
                    Machine {
                        id: client_machines.last().unwrap().0.id.clone(),
                        name: client_machines.last().unwrap().0.name.clone(),
                        region: machine_spec.region.clone(),
                        state: MachineState::Started,
                        private_ip: client_machines.last().unwrap().0.private_ip.clone(),
                        public_url: client_machines.last().unwrap().0.public_url.clone(),
                    },
                    MachineRole::Client,
                ));
            }

            // Give clients a moment to start
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;

            self.run_distributed_workload(&server_url, &workload, &client_machines)
                .await?
        };

        let elapsed = start_time.elapsed();

        // Estimate cost (very rough)
        let hours = elapsed.as_secs_f64() / 3600.0;
        let cost_per_machine_hour = 0.003; // Shared CPU 1x approximate cost
        let cost_usd = hours * (deployed_machines.len() as f64) * cost_per_machine_hour;

        let result = BenchmarkResult {
            benchmark_id,
            system: system.name,
            topology: topology.name,
            duration_seconds: elapsed.as_secs(),
            aggregate,
            by_region,
            cost_usd,
        };

        // Cleanup
        tracing::info!("Cleaning up...");
        for (machine, _) in &deployed_machines {
            if let Err(e) = self
                .client
                .delete_machine(&app_name, &machine.id, true)
                .await
            {
                tracing::warn!(id = %machine.id, error = %e, "Failed to delete machine");
            }
        }

        if let Err(e) = self.client.delete_app(&app_name).await {
            tracing::warn!(app = %app_name, error = %e, "Failed to delete app");
        }

        tracing::info!("Benchmark complete");
        Ok(result)
    }

    /// Deploy a server machine.
    async fn deploy_server(
        &self,
        app_name: &str,
        machine_spec: &MachineSpec,
        system: &SystemConfig,
    ) -> Result<Machine> {
        tracing::info!(
            name = %machine_spec.name,
            region = %machine_spec.region,
            "Deploying server machine"
        );

        let config = CreateMachineConfig::new(
            &machine_spec.name,
            &machine_spec.region,
            &system.image,
            machine_spec.cpu,
            machine_spec.memory_mb,
        )
        .with_env(system.environment.clone())
        .with_http_service(system.port);

        let response = self.client.create_machine(app_name, config).await?;

        tracing::info!(
            id = %response.id,
            state = %response.state,
            "Machine created, waiting for start"
        );

        // Wait for machine to start
        self.client
            .wait_for_machine(app_name, &response.id, "started")
            .await?;

        // Get machine details after it's started
        let machine = self.client.get_machine(app_name, &response.id).await?;

        Ok(Machine {
            id: machine.id,
            name: machine.name,
            region: machine.region,
            state: MachineState::from(machine.state.as_str()),
            private_ip: machine.private_ip,
            public_url: Some(format!("https://{}.fly.dev", app_name)),
        })
    }

    /// Deploy a client machine for running benchmarks.
    async fn deploy_client(&self, app_name: &str, machine_spec: &MachineSpec) -> Result<Machine> {
        let client_image = std::env::var("FLY_BENCH_CLIENT_IMAGE")
            .unwrap_or_else(|_| DEFAULT_CLIENT_IMAGE.to_string());

        tracing::info!(
            name = %machine_spec.name,
            region = %machine_spec.region,
            image = %client_image,
            "Deploying client machine"
        );

        let config = CreateMachineConfig::new(
            &machine_spec.name,
            &machine_spec.region,
            &client_image,
            machine_spec.cpu,
            machine_spec.memory_mb,
        )
        .with_http_service(8080); // Client listens on port 8080

        let response = self.client.create_machine(app_name, config).await?;

        tracing::info!(
            id = %response.id,
            state = %response.state,
            "Client machine created, waiting for start"
        );

        // Wait for machine to start
        self.client
            .wait_for_machine(app_name, &response.id, "started")
            .await?;

        // Get machine details after it's started
        let machine = self.client.get_machine(app_name, &response.id).await?;

        // Client URL is region-specific via Fly's .internal DNS
        // But for now we'll use the app's public URL
        Ok(Machine {
            id: machine.id,
            name: machine.name.clone(),
            region: machine.region,
            state: MachineState::from(machine.state.as_str()),
            private_ip: machine.private_ip,
            // Each machine is accessible via the app URL, Fly routes to the closest one
            // For specific machine targeting, we need to use internal DNS
            public_url: Some(format!("https://{}.fly.dev", app_name)),
        })
    }

    /// Run workload locally (Phase 1 behavior - no client machines).
    async fn run_local_workload(
        &self,
        server_url: &str,
        workload: &WorkloadConfig,
        deployed_machines: &[(Machine, MachineRole)],
    ) -> Result<(HashMap<String, RegionalMetrics>, AggregateMetrics)> {
        tracing::info!(
            duration = ?workload.duration,
            rate = workload.rate_per_client,
            "Running workload locally"
        );

        let driver = HttpDriver::new();
        let metrics = driver.run(server_url, workload).await?;

        tracing::info!(
            total_ops = metrics.total_operations,
            success_rate = %format!("{:.2}%", metrics.success_rate * 100.0),
            "Workload completed"
        );

        let mut by_region = HashMap::new();

        // For local execution, label metrics as "local" region
        let region_label = deployed_machines
            .iter()
            .find(|(_, role)| *role == MachineRole::Server)
            .map(|(m, _)| format!("local->{}", m.region))
            .unwrap_or_else(|| "local".to_string());

        by_region.insert(
            region_label,
            RegionalMetrics {
                latency_p50_ms: metrics.latency_p50_ms,
                latency_p95_ms: metrics.latency_p95_ms,
                latency_p99_ms: metrics.latency_p99_ms,
                throughput_ops_sec: metrics.throughput_ops_sec,
                total_operations: metrics.total_operations,
                success_rate: metrics.success_rate,
            },
        );

        let aggregate = AggregateMetrics {
            total_operations: metrics.total_operations,
            throughput_ops_sec: metrics.throughput_ops_sec,
            success_rate: metrics.success_rate,
            latency_p50_ms: metrics.latency_p50_ms,
            latency_p95_ms: metrics.latency_p95_ms,
            latency_p99_ms: metrics.latency_p99_ms,
        };

        Ok((by_region, aggregate))
    }

    /// Run workload from distributed client machines (Phase 2).
    async fn run_distributed_workload(
        &self,
        server_url: &str,
        workload: &WorkloadConfig,
        client_machines: &[(Machine, String)],
    ) -> Result<(HashMap<String, RegionalMetrics>, AggregateMetrics)> {
        tracing::info!(
            duration = ?workload.duration,
            rate = workload.rate_per_client,
            clients = client_machines.len(),
            "Running distributed workload"
        );

        let request = RunRequest {
            target: server_url.to_string(),
            workload: workload.clone(),
        };

        // Send workload to all clients concurrently
        let futures: Vec<_> = client_machines
            .iter()
            .map(|(machine, region)| {
                let http_client = self.http_client.clone();
                let request = request.clone();
                let client_url = machine.public_url.clone().unwrap_or_default();
                let region = region.clone();
                let machine_name = machine.name.clone();

                async move {
                    tracing::info!(
                        client = %machine_name,
                        region = %region,
                        url = %client_url,
                        "Sending workload to client"
                    );

                    let result = http_client
                        .post(format!("{}/run", client_url))
                        .json(&request)
                        .send()
                        .await;

                    match result {
                        Ok(response) => {
                            if response.status().is_success() {
                                match response.json::<RunResponse>().await {
                                    Ok(run_response) => {
                                        tracing::info!(
                                            client = %machine_name,
                                            region = %run_response.region,
                                            "Received response from client"
                                        );
                                        Ok(run_response)
                                    }
                                    Err(e) => Err(anyhow::anyhow!(
                                        "Failed to parse response from {}: {}",
                                        machine_name,
                                        e
                                    )),
                                }
                            } else {
                                Err(anyhow::anyhow!(
                                    "Client {} returned error status: {}",
                                    machine_name,
                                    response.status()
                                ))
                            }
                        }
                        Err(e) => Err(anyhow::anyhow!(
                            "Failed to send request to {}: {}",
                            machine_name,
                            e
                        )),
                    }
                }
            })
            .collect();

        let results = join_all(futures).await;

        // Aggregate results by region
        let mut by_region: HashMap<String, RegionalMetrics> = HashMap::new();
        let mut all_metrics: Vec<WorkloadMetrics> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for result in results {
            match result {
                Ok(response) => {
                    if let Some(metrics) = response.metrics {
                        all_metrics.push(metrics.clone());

                        // Use the client's reported region
                        let region_key = response.region.clone();

                        // If multiple clients in same region, aggregate
                        if let Some(existing) = by_region.get_mut(&region_key) {
                            // Simple averaging for now - could be improved
                            existing.total_operations += metrics.total_operations;
                            existing.throughput_ops_sec += metrics.throughput_ops_sec;
                            // For latencies, take the max (conservative)
                            existing.latency_p50_ms =
                                existing.latency_p50_ms.max(metrics.latency_p50_ms);
                            existing.latency_p95_ms =
                                existing.latency_p95_ms.max(metrics.latency_p95_ms);
                            existing.latency_p99_ms =
                                existing.latency_p99_ms.max(metrics.latency_p99_ms);
                            // Average success rate
                            existing.success_rate =
                                (existing.success_rate + metrics.success_rate) / 2.0;
                        } else {
                            by_region.insert(
                                region_key,
                                RegionalMetrics {
                                    latency_p50_ms: metrics.latency_p50_ms,
                                    latency_p95_ms: metrics.latency_p95_ms,
                                    latency_p99_ms: metrics.latency_p99_ms,
                                    throughput_ops_sec: metrics.throughput_ops_sec,
                                    total_operations: metrics.total_operations,
                                    success_rate: metrics.success_rate,
                                },
                            );
                        }
                    } else if let Some(error) = response.error {
                        errors.push(format!("{} ({}): {}", response.client_name, response.region, error));
                    }
                }
                Err(e) => {
                    errors.push(e.to_string());
                }
            }
        }

        if !errors.is_empty() {
            tracing::warn!(errors = ?errors, "Some clients reported errors");
        }

        if all_metrics.is_empty() {
            return Err(anyhow::anyhow!(
                "No successful results from any client. Errors: {:?}",
                errors
            ));
        }

        // Calculate aggregate metrics across all regions
        let aggregate = aggregate_metrics(&all_metrics);

        tracing::info!(
            regions = by_region.len(),
            total_ops = aggregate.total_operations,
            "Distributed workload completed"
        );

        Ok((by_region, aggregate))
    }
}

/// Aggregate metrics from multiple sources.
fn aggregate_metrics(metrics: &[WorkloadMetrics]) -> AggregateMetrics {
    if metrics.is_empty() {
        return AggregateMetrics {
            total_operations: 0,
            throughput_ops_sec: 0.0,
            success_rate: 0.0,
            latency_p50_ms: 0.0,
            latency_p95_ms: 0.0,
            latency_p99_ms: 0.0,
        };
    }

    let total_operations: u64 = metrics.iter().map(|m| m.total_operations).sum();
    let throughput_ops_sec: f64 = metrics.iter().map(|m| m.throughput_ops_sec).sum();

    // Weighted average for success rate
    let total_successful: u64 = metrics.iter().map(|m| m.successful_operations).sum();
    let success_rate = if total_operations > 0 {
        total_successful as f64 / total_operations as f64
    } else {
        0.0
    };

    // For latency percentiles, we take the max across all regions (worst case)
    // A more sophisticated approach would merge histograms
    let latency_p50_ms = metrics
        .iter()
        .map(|m| m.latency_p50_ms)
        .fold(0.0_f64, f64::max);
    let latency_p95_ms = metrics
        .iter()
        .map(|m| m.latency_p95_ms)
        .fold(0.0_f64, f64::max);
    let latency_p99_ms = metrics
        .iter()
        .map(|m| m.latency_p99_ms)
        .fold(0.0_f64, f64::max);

    AggregateMetrics {
        total_operations,
        throughput_ops_sec,
        success_rate,
        latency_p50_ms,
        latency_p95_ms,
        latency_p99_ms,
    }
}
