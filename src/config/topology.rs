use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyConfig {
    pub name: String,
    pub machines: Vec<MachineSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineSpec {
    pub name: String,
    pub role: MachineRole,
    pub region: String,
    #[serde(default = "default_cpu")]
    pub cpu: u8,
    #[serde(default = "default_memory")]
    pub memory_mb: u32,
    #[serde(default)]
    pub disk_gb: Option<u32>,
}

fn default_cpu() -> u8 {
    1
}

fn default_memory() -> u32 {
    256
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineRole {
    Server,
    Client,
}

impl TopologyConfig {
    pub fn servers(&self) -> impl Iterator<Item = &MachineSpec> {
        self.machines.iter().filter(|m| m.role == MachineRole::Server)
    }

    pub fn clients(&self) -> impl Iterator<Item = &MachineSpec> {
        self.machines.iter().filter(|m| m.role == MachineRole::Client)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_single_machine() {
        let yaml = r#"
name: minimal
machines:
  - name: app
    role: server
    region: iad
"#;
        let config: TopologyConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.name, "minimal");
        assert_eq!(config.machines.len(), 1);
        assert_eq!(config.machines[0].cpu, 1); // default
        assert_eq!(config.machines[0].memory_mb, 256); // default
    }

    #[test]
    fn test_deserialize_multi_region() {
        let yaml = r#"
name: global-3-region
machines:
  - name: server
    role: server
    region: iad
    cpu: 4
    memory_mb: 4096
  - name: client-us
    role: client
    region: iad
    cpu: 1
    memory_mb: 512
  - name: client-eu
    role: client
    region: fra
    cpu: 1
    memory_mb: 512
  - name: client-asia
    role: client
    region: nrt
    cpu: 1
    memory_mb: 512
"#;
        let config: TopologyConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.machines.len(), 4);
        assert_eq!(config.servers().count(), 1);
        assert_eq!(config.clients().count(), 3);
    }

    #[test]
    fn test_role_parsing() {
        let yaml = r#"
name: test
machines:
  - name: s1
    role: server
    region: iad
  - name: c1
    role: client
    region: iad
"#;
        let config: TopologyConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.machines[0].role, MachineRole::Server);
        assert_eq!(config.machines[1].role, MachineRole::Client);
    }
}
