use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const FLY_API_BASE: &str = "https://api.machines.dev/v1";

pub struct FlyClient {
    client: Client,
    token: String,
}

impl FlyClient {
    pub fn new() -> Result<Self> {
        let token = std::env::var("FLY_API_TOKEN")
            .context("FLY_API_TOKEN environment variable not set")?;

        Ok(Self {
            client: Client::new(),
            token,
        })
    }

    #[allow(dead_code)]
    pub fn with_token(token: String) -> Self {
        Self {
            client: Client::new(),
            token,
        }
    }

    pub async fn create_app(&self, name: &str, org: &str) -> Result<AppResponse> {
        let body = CreateAppRequest {
            app_name: name.to_string(),
            org_slug: org.to_string(),
        };

        let response = self
            .client
            .post(format!("{}/apps", FLY_API_BASE))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .context("Failed to create app")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to create app: {} - {}", status, text);
        }

        response.json().await.context("Failed to parse app response")
    }

    pub async fn delete_app(&self, name: &str) -> Result<()> {
        let response = self
            .client
            .delete(format!("{}/apps/{}", FLY_API_BASE, name))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to delete app")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to delete app: {} - {}", status, text);
        }

        Ok(())
    }

    pub async fn create_machine(
        &self,
        app_name: &str,
        config: CreateMachineConfig,
    ) -> Result<MachineResponse> {
        // Convert CreateMachineConfig to proper API request format
        // Fly API expects name, region, and skip_launch at top level, not inside config
        let body = CreateMachineRequest {
            name: config.name.clone(),
            region: config.region.clone(),
            skip_launch: config.skip_launch,
            config: config.to_machine_config(),
        };

        let response = self
            .client
            .post(format!("{}/apps/{}/machines", FLY_API_BASE, app_name))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .context("Failed to create machine")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to create machine: {} - {}", status, text);
        }

        response
            .json()
            .await
            .context("Failed to parse machine response")
    }

    pub async fn get_machine(&self, app_name: &str, machine_id: &str) -> Result<MachineResponse> {
        let response = self
            .client
            .get(format!(
                "{}/apps/{}/machines/{}",
                FLY_API_BASE, app_name, machine_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to get machine")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to get machine: {} - {}", status, text);
        }

        response
            .json()
            .await
            .context("Failed to parse machine response")
    }

    /// Wait for a machine to reach a specific state.
    ///
    /// The Fly API wait endpoint returns `{"ok":true}` on success, not a full
    /// machine response. This blocks until the machine reaches the target state.
    pub async fn wait_for_machine(
        &self,
        app_name: &str,
        machine_id: &str,
        state: &str,
    ) -> Result<()> {
        let response = self
            .client
            .get(format!(
                "{}/apps/{}/machines/{}/wait?state={}",
                FLY_API_BASE, app_name, machine_id, state
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to wait for machine")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to wait for machine: {} - {}", status, text);
        }

        // API returns {"ok":true} on success - we just need to check status
        Ok(())
    }

    pub async fn delete_machine(&self, app_name: &str, machine_id: &str, force: bool) -> Result<()> {
        let url = if force {
            format!(
                "{}/apps/{}/machines/{}?force=true",
                FLY_API_BASE, app_name, machine_id
            )
        } else {
            format!("{}/apps/{}/machines/{}", FLY_API_BASE, app_name, machine_id)
        };

        let response = self
            .client
            .delete(&url)
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to delete machine")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to delete machine: {} - {}", status, text);
        }

        Ok(())
    }

    pub async fn stop_machine(&self, app_name: &str, machine_id: &str) -> Result<()> {
        let response = self
            .client
            .post(format!(
                "{}/apps/{}/machines/{}/stop",
                FLY_API_BASE, app_name, machine_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to stop machine")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to stop machine: {} - {}", status, text);
        }

        Ok(())
    }

    /// Start a stopped machine.
    ///
    /// Returns Ok(()) if the machine was started or was already running.
    /// The Fly API returns 409 Conflict when starting an already-running machine,
    /// which we treat as success since the desired state is achieved.
    pub async fn start_machine(&self, app_name: &str, machine_id: &str) -> Result<()> {
        let response = self
            .client
            .post(format!(
                "{}/apps/{}/machines/{}/start",
                FLY_API_BASE, app_name, machine_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to start machine")?;

        let status = response.status();

        // 409 Conflict means machine is already started - that's fine
        if status == reqwest::StatusCode::CONFLICT {
            tracing::debug!(machine_id = %machine_id, "Machine already running");
            return Ok(());
        }

        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to start machine: {} - {}", status, text);
        }

        Ok(())
    }

    /// List all machines in an app.
    pub async fn list_machines(&self, app_name: &str) -> Result<Vec<MachineResponse>> {
        let response = self
            .client
            .get(format!("{}/apps/{}/machines", FLY_API_BASE, app_name))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to list machines")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to list machines: {} - {}", status, text);
        }

        response
            .json()
            .await
            .context("Failed to parse machines response")
    }

    /// Check if an app exists.
    pub async fn app_exists(&self, name: &str) -> Result<bool> {
        let response = self
            .client
            .get(format!("{}/apps/{}", FLY_API_BASE, name))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("Failed to check app")?;

        Ok(response.status().is_success())
    }
}

#[derive(Debug, Serialize)]
struct CreateAppRequest {
    app_name: String,
    org_slug: String,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct AppResponse {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Serialize)]
struct CreateMachineRequest {
    /// Machine name (at top level, not in config)
    name: String,
    /// Region to deploy in (at top level, not in config)
    region: String,
    /// Whether to skip starting the machine after creation
    #[serde(skip_serializing_if = "Option::is_none")]
    skip_launch: Option<bool>,
    /// Machine configuration
    config: MachineConfig,
}

/// Machine configuration (sent inside the "config" field)
#[derive(Debug, Clone, Serialize)]
pub struct MachineConfig {
    pub image: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<HashMap<String, String>>,
    pub guest: GuestConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<ServiceConfig>>,
    /// Auto-stop configuration (for pool machines)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_stop: Option<AutoStopConfig>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateMachineConfig {
    pub name: String,
    pub region: String,
    pub image: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<HashMap<String, String>>,
    pub guest: GuestConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<ServiceConfig>>,
    /// Auto-stop configuration (for pool machines)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_stop: Option<AutoStopConfig>,
    /// Whether to skip starting the machine after creation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_launch: Option<bool>,
}

/// Auto-stop configuration for Fly machines.
#[derive(Debug, Clone, Serialize)]
pub struct AutoStopConfig {
    /// Enable auto-stop when machine is idle
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Idle timeout before stopping (e.g., "5m", "1h")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_timeout: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GuestConfig {
    pub cpu_kind: String,
    pub cpus: u8,
    pub memory_mb: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceConfig {
    pub internal_port: u16,
    pub protocol: String,
    pub ports: Vec<PortConfig>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortConfig {
    pub port: u16,
    pub handlers: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct MachineResponse {
    pub id: String,
    pub name: String,
    pub state: String,
    pub region: String,
    #[serde(default)]
    pub private_ip: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub instance_id: Option<String>,
}

impl CreateMachineConfig {
    pub fn new(name: &str, region: &str, image: &str, cpus: u8, memory_mb: u32) -> Self {
        Self {
            name: name.to_string(),
            region: region.to_string(),
            image: image.to_string(),
            env: None,
            guest: GuestConfig {
                cpu_kind: "shared".to_string(),
                cpus,
                memory_mb,
            },
            services: None,
            auto_stop: None,
            skip_launch: None,
        }
    }

    /// Create machine config for a pool runner (starts stopped).
    pub fn for_pool_runner(
        name: &str,
        region: &str,
        image: &str,
        cpus: u8,
        memory_mb: u32,
        internal_port: u16,
        auto_stop: bool,
    ) -> Self {
        let mut config = Self::new(name, region, image, cpus, memory_mb)
            .with_http_service(internal_port);

        // Start machine in stopped state
        config.skip_launch = Some(true);

        // Configure auto-stop if enabled
        if auto_stop {
            config.auto_stop = Some(AutoStopConfig {
                enabled: Some(true),
                idle_timeout: Some("5m".to_string()),
            });
        }

        config
    }

    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = Some(env);
        self
    }

    pub fn with_http_service(mut self, internal_port: u16) -> Self {
        self.services = Some(vec![ServiceConfig {
            internal_port,
            protocol: "tcp".to_string(),
            ports: vec![
                PortConfig {
                    port: 80,
                    handlers: vec!["http".to_string()],
                },
                PortConfig {
                    port: 443,
                    handlers: vec!["http".to_string(), "tls".to_string()],
                },
            ],
        }]);
        self
    }

    /// Convert to MachineConfig for API request.
    /// This extracts the config fields that go inside the "config" object.
    pub fn to_machine_config(&self) -> MachineConfig {
        MachineConfig {
            image: self.image.clone(),
            env: self.env.clone(),
            guest: self.guest.clone(),
            services: self.services.clone(),
            auto_stop: self.auto_stop.clone(),
        }
    }
}
