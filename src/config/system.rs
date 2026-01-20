use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemConfig {
    pub name: String,
    pub image: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub environment: HashMap<String, String>,
    pub health_check: Option<HealthCheck>,
}

fn default_port() -> u16 {
    8080
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheck {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default = "default_interval")]
    pub interval_secs: u32,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u32,
}

fn default_interval() -> u32 {
    10
}

fn default_timeout() -> u32 {
    5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_minimal() {
        let yaml = r#"
name: my-app
image: myapp:latest
"#;
        let config: SystemConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.name, "my-app");
        assert_eq!(config.port, 8080); // default
        assert!(config.environment.is_empty());
    }

    #[test]
    fn test_deserialize_full() {
        let yaml = r#"
name: postgres-test
image: postgres:16
port: 5432
environment:
  POSTGRES_PASSWORD: benchmark
  POSTGRES_DB: testdb
health_check:
  command: pg_isready
  interval_secs: 5
  timeout_secs: 3
"#;
        let config: SystemConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.name, "postgres-test");
        assert_eq!(config.port, 5432);
        assert_eq!(config.environment.get("POSTGRES_PASSWORD"), Some(&"benchmark".to_string()));
        assert!(config.health_check.is_some());
        assert_eq!(config.health_check.unwrap().command, Some("pg_isready".to_string()));
    }
}
