mod system;
mod topology;
mod workload;

pub use system::SystemConfig;
pub use topology::{MachineRole, MachineSpec, TopologyConfig};
#[allow(unused_imports)]
pub use workload::{FramingStrategy, HttpMethod, Operation, Protocol, WorkloadConfig};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use std::path::Path;

pub fn load_yaml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read file: {}", path.display()))?;

    serde_yaml::from_str(&content)
        .with_context(|| format!("Failed to parse YAML: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;
    use std::io::Write;

    #[test]
    fn test_load_system_yaml() {
        let yaml = r#"
name: test-system
image: nginx:latest
port: 80
environment:
  NGINX_PORT: "80"
"#;
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(yaml.as_bytes()).unwrap();

        let config: SystemConfig = load_yaml(file.path()).unwrap();
        assert_eq!(config.name, "test-system");
        assert_eq!(config.image, "nginx:latest");
        assert_eq!(config.port, 80);
    }

    #[test]
    fn test_load_topology_yaml() {
        let yaml = r#"
name: single-region
machines:
  - name: server
    role: server
    region: iad
    cpu: 2
    memory_mb: 1024
  - name: client
    role: client
    region: iad
    cpu: 1
    memory_mb: 512
"#;
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(yaml.as_bytes()).unwrap();

        let config: TopologyConfig = load_yaml(file.path()).unwrap();
        assert_eq!(config.name, "single-region");
        assert_eq!(config.machines.len(), 2);
        assert_eq!(config.machines[0].role, MachineRole::Server);
    }

    #[test]
    fn test_load_workload_yaml() {
        let yaml = r#"
protocol: http
duration_secs: 60
rate_per_client: 100
operations:
  - name: health-check
    method: GET
    path: /health
    weight: 100
"#;
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(yaml.as_bytes()).unwrap();

        let config: WorkloadConfig = load_yaml(file.path()).unwrap();
        assert_eq!(config.protocol, Protocol::Http);
        assert_eq!(config.rate_per_client, 100);
        assert_eq!(config.operations.len(), 1);
    }
}
