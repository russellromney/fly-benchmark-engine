//! Pool configuration parsing and types.
//!
//! Defines the YAML configuration format for machine pools.

use serde::{Deserialize, Serialize};

/// Pool configuration for pre-provisioning machines.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolConfig {
    /// Human-readable pool name
    pub name: String,

    /// Fly.io app name (created once, reused)
    pub app: String,

    /// Fly.io organization slug
    #[serde(default = "default_org")]
    pub organization: String,

    /// Default machine settings (applied to all machines unless overridden)
    #[serde(default)]
    pub defaults: MachineDefaults,

    /// Machine specifications
    pub machines: Vec<MachinePoolSpec>,
}

fn default_org() -> String {
    "personal".to_string()
}

/// Default settings applied to all machines in the pool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineDefaults {
    /// CPU count (default: 1)
    #[serde(default = "default_cpu")]
    pub cpu: u8,

    /// Memory in MB (default: 256)
    #[serde(default = "default_memory")]
    pub memory_mb: u32,

    /// Enable Fly's auto-stop feature (default: true)
    #[serde(default = "default_true")]
    pub auto_stop: bool,

    /// Enable Fly's auto-start feature (default: true)
    #[serde(default = "default_true")]
    pub auto_start: bool,
}

fn default_cpu() -> u8 {
    1
}

fn default_memory() -> u32 {
    256
}

fn default_true() -> bool {
    true
}

impl Default for MachineDefaults {
    fn default() -> Self {
        Self {
            cpu: default_cpu(),
            memory_mb: default_memory(),
            auto_stop: true,
            auto_start: true,
        }
    }
}

/// Specification for a machine in the pool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachinePoolSpec {
    /// Unique name for this machine within the pool
    pub name: String,

    /// Fly.io region (e.g., "iad", "fra", "nrt")
    pub region: String,

    /// CPU count (overrides default)
    #[serde(default)]
    pub cpu: Option<u8>,

    /// Memory in MB (overrides default)
    #[serde(default)]
    pub memory_mb: Option<u32>,

    /// Enable Fly's auto-stop feature (overrides default)
    #[serde(default)]
    pub auto_stop: Option<bool>,

    /// Enable Fly's auto-start feature (overrides default)
    #[serde(default)]
    pub auto_start: Option<bool>,
}

impl MachinePoolSpec {
    /// Get effective CPU count (spec value or default).
    pub fn effective_cpu(&self, defaults: &MachineDefaults) -> u8 {
        self.cpu.unwrap_or(defaults.cpu)
    }

    /// Get effective memory in MB (spec value or default).
    pub fn effective_memory_mb(&self, defaults: &MachineDefaults) -> u32 {
        self.memory_mb.unwrap_or(defaults.memory_mb)
    }

    /// Get effective auto-stop setting (spec value or default).
    pub fn effective_auto_stop(&self, defaults: &MachineDefaults) -> bool {
        self.auto_stop.unwrap_or(defaults.auto_stop)
    }

    /// Get effective auto-start setting (spec value or default).
    #[allow(dead_code)]
    pub fn effective_auto_start(&self, defaults: &MachineDefaults) -> bool {
        self.auto_start.unwrap_or(defaults.auto_start)
    }
}

impl PoolConfig {
    /// Load pool configuration from a YAML file.
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config: PoolConfig = serde_yaml::from_str(&content)?;
        config.validate()?;
        Ok(config)
    }

    /// Validate the pool configuration.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.name.is_empty() {
            anyhow::bail!("Pool name cannot be empty");
        }
        if self.app.is_empty() {
            anyhow::bail!("Pool app name cannot be empty");
        }
        if self.machines.is_empty() {
            anyhow::bail!("Pool must have at least one machine");
        }

        // Check for duplicate machine names
        let mut names = std::collections::HashSet::new();
        for machine in &self.machines {
            if !names.insert(&machine.name) {
                anyhow::bail!("Duplicate machine name: {}", machine.name);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_minimal_config() {
        let yaml = r#"
name: test-pool
app: test-app
machines:
  - name: node-1
    region: iad
"#;
        let config: PoolConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.name, "test-pool");
        assert_eq!(config.app, "test-app");
        assert_eq!(config.organization, "personal");
        assert_eq!(config.machines.len(), 1);
        assert_eq!(config.machines[0].name, "node-1");
        assert_eq!(config.machines[0].region, "iad");
    }

    #[test]
    fn test_parse_full_config() {
        let yaml = r#"
name: dev-pool
app: fly-bench-pool
organization: myorg

defaults:
  cpu: 2
  memory_mb: 512
  auto_stop: true
  auto_start: true

machines:
  - name: iad-sm
    region: iad

  - name: fra-sm
    region: fra

  - name: iad-lg
    region: iad
    cpu: 4
    memory_mb: 4096
"#;
        let config: PoolConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.name, "dev-pool");
        assert_eq!(config.organization, "myorg");
        assert_eq!(config.defaults.cpu, 2);
        assert_eq!(config.defaults.memory_mb, 512);
        assert_eq!(config.machines.len(), 3);

        // Check effective values
        let iad_sm = &config.machines[0];
        assert_eq!(iad_sm.effective_cpu(&config.defaults), 2);
        assert_eq!(iad_sm.effective_memory_mb(&config.defaults), 512);

        let iad_lg = &config.machines[2];
        assert_eq!(iad_lg.effective_cpu(&config.defaults), 4);
        assert_eq!(iad_lg.effective_memory_mb(&config.defaults), 4096);
    }

    #[test]
    fn test_validate_empty_name() {
        let config = PoolConfig {
            name: "".to_string(),
            app: "test-app".to_string(),
            organization: "personal".to_string(),
            defaults: MachineDefaults::default(),
            machines: vec![MachinePoolSpec {
                name: "node-1".to_string(),
                region: "iad".to_string(),
                cpu: None,
                memory_mb: None,
                auto_stop: None,
                auto_start: None,
            }],
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_duplicate_names() {
        let config = PoolConfig {
            name: "test".to_string(),
            app: "test-app".to_string(),
            organization: "personal".to_string(),
            defaults: MachineDefaults::default(),
            machines: vec![
                MachinePoolSpec {
                    name: "node-1".to_string(),
                    region: "iad".to_string(),
                    cpu: None,
                    memory_mb: None,
                    auto_stop: None,
                    auto_start: None,
                },
                MachinePoolSpec {
                    name: "node-1".to_string(),
                    region: "fra".to_string(),
                    cpu: None,
                    memory_mb: None,
                    auto_stop: None,
                    auto_start: None,
                },
            ],
        };
        assert!(config.validate().is_err());
    }
}
