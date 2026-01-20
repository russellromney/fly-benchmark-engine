use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadConfig {
    pub protocol: Protocol,
    #[serde(with = "humantime_serde", default = "default_duration")]
    pub duration: Duration,
    #[serde(default = "default_rate")]
    pub rate_per_client: u32,
    pub operations: Vec<Operation>,
    #[serde(default = "default_connections")]
    pub connections_per_client: u32,
    /// Framing strategy for TCP protocol (ignored for HTTP)
    #[serde(default)]
    pub framing: FramingStrategy,
}

// Custom deserializer for duration since humantime_serde might not be available
mod humantime_serde {
    use serde::{self, Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u64(duration.as_secs())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Duration, D::Error>
    where
        D: Deserializer<'de>,
    {
        // Try to deserialize as either a number (seconds) or a string
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum DurationValue {
            Seconds(u64),
            String(String),
        }

        match DurationValue::deserialize(deserializer)? {
            DurationValue::Seconds(secs) => Ok(Duration::from_secs(secs)),
            DurationValue::String(s) => parse_duration(&s).map_err(serde::de::Error::custom),
        }
    }

    fn parse_duration(s: &str) -> Result<Duration, String> {
        let s = s.trim();
        if s.ends_with('s') {
            let num: u64 = s[..s.len() - 1]
                .trim()
                .parse()
                .map_err(|_| format!("Invalid duration: {}", s))?;
            Ok(Duration::from_secs(num))
        } else if s.ends_with('m') {
            let num: u64 = s[..s.len() - 1]
                .trim()
                .parse()
                .map_err(|_| format!("Invalid duration: {}", s))?;
            Ok(Duration::from_secs(num * 60))
        } else if s.ends_with('h') {
            let num: u64 = s[..s.len() - 1]
                .trim()
                .parse()
                .map_err(|_| format!("Invalid duration: {}", s))?;
            Ok(Duration::from_secs(num * 3600))
        } else {
            // Try parsing as plain seconds
            let num: u64 = s.parse().map_err(|_| format!("Invalid duration: {}", s))?;
            Ok(Duration::from_secs(num))
        }
    }
}

fn default_duration() -> Duration {
    Duration::from_secs(60)
}

fn default_rate() -> u32 {
    100
}

fn default_connections() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Http,
    Tcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum FramingStrategy {
    /// Messages delimited by newline (\n)
    Newline,
    /// Messages delimited by CRLF (\r\n)
    Crlf,
    /// Messages prefixed with length as N-byte big-endian integer
    LengthPrefix { bytes: usize },
    /// Fixed-size messages
    FixedSize { bytes: usize },
    /// No framing - raw bytes
    #[serde(rename = "none")]
    NoFraming,
}

impl Default for FramingStrategy {
    fn default() -> Self {
        FramingStrategy::Newline
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub name: String,
    // HTTP-specific fields
    #[serde(default)]
    pub method: HttpMethod,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
    // TCP-specific fields
    /// Data to send for TCP operations (supports {{random}} and {{random:N}} variables)
    #[serde(default)]
    pub send: Option<String>,
    /// Expected exact response (optional)
    #[serde(default)]
    pub expect: Option<String>,
    /// Expected response pattern (regex, optional)
    #[serde(default)]
    pub expect_pattern: Option<String>,
    // Common fields
    #[serde(default = "default_weight")]
    pub weight: u32,
}

fn default_path() -> String {
    "/".to_string()
}

fn default_weight() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    #[default]
    GET,
    POST,
    PUT,
    DELETE,
    PATCH,
    HEAD,
}

impl WorkloadConfig {
    /// Load workload configuration from a YAML file.
    #[allow(dead_code)]
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config: WorkloadConfig = serde_yaml::from_str(&content)?;
        Ok(config)
    }

    pub fn total_weight(&self) -> u32 {
        self.operations.iter().map(|op| op.weight).sum()
    }

    pub fn select_operation(&self, random_value: u32) -> &Operation {
        let total = self.total_weight();
        let mut value = random_value % total;

        for op in &self.operations {
            if value < op.weight {
                return op;
            }
            value -= op.weight;
        }

        // Fallback to first operation
        &self.operations[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_http_workload() {
        let yaml = r#"
protocol: http
duration: 60s
rate_per_client: 1000
operations:
  - name: get-home
    method: GET
    path: /
    weight: 70
  - name: post-data
    method: POST
    path: /api/data
    body: '{"key": "value"}'
    weight: 30
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Http);
        assert_eq!(config.duration.as_secs(), 60);
        assert_eq!(config.rate_per_client, 1000);
        assert_eq!(config.operations.len(), 2);
        assert_eq!(config.operations[0].method, HttpMethod::GET);
        assert_eq!(config.operations[1].method, HttpMethod::POST);
    }

    #[test]
    fn test_deserialize_duration_formats() {
        let yaml_secs = r#"
protocol: http
duration: 30s
rate_per_client: 100
operations:
  - name: test
    path: /
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml_secs).unwrap();
        assert_eq!(config.duration.as_secs(), 30);

        let yaml_mins = r#"
protocol: http
duration: 5m
rate_per_client: 100
operations:
  - name: test
    path: /
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml_mins).unwrap();
        assert_eq!(config.duration.as_secs(), 300);
    }

    #[test]
    fn test_weight_selection() {
        let yaml = r#"
protocol: http
duration: 60s
rate_per_client: 100
operations:
  - name: op1
    path: /1
    weight: 70
  - name: op2
    path: /2
    weight: 30
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.total_weight(), 100);

        // Test selection
        assert_eq!(config.select_operation(0).name, "op1");
        assert_eq!(config.select_operation(50).name, "op1");
        assert_eq!(config.select_operation(70).name, "op2");
        assert_eq!(config.select_operation(99).name, "op2");
    }

    #[test]
    fn test_deserialize_tcp_workload_newline() {
        let yaml = r#"
protocol: tcp
duration: 30s
rate_per_client: 500
framing:
  type: newline
operations:
  - name: ping
    send: "PING\n"
    expect: "PONG\n"
    weight: 100
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Tcp);
        assert_eq!(config.framing, FramingStrategy::Newline);
        assert_eq!(config.operations.len(), 1);
        assert_eq!(config.operations[0].name, "ping");
        assert_eq!(config.operations[0].send, Some("PING\n".to_string()));
        assert_eq!(config.operations[0].expect, Some("PONG\n".to_string()));
    }

    #[test]
    fn test_deserialize_tcp_workload_crlf() {
        let yaml = r#"
protocol: tcp
duration: 60s
rate_per_client: 1000
framing:
  type: crlf
operations:
  - name: get-key
    send: "GET mykey\r\n"
    expect_pattern: "^VALUE.*\r\n$"
    weight: 80
  - name: set-key
    send: "SET mykey 0 0 5\r\nhello\r\n"
    expect: "STORED\r\n"
    weight: 20
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Tcp);
        assert_eq!(config.framing, FramingStrategy::Crlf);
        assert_eq!(config.operations.len(), 2);
        assert_eq!(config.operations[0].expect_pattern, Some("^VALUE.*\r\n$".to_string()));
        assert_eq!(config.operations[1].expect, Some("STORED\r\n".to_string()));
    }

    #[test]
    fn test_deserialize_tcp_workload_length_prefix() {
        let yaml = r#"
protocol: tcp
duration: 45s
rate_per_client: 200
framing:
  type: length_prefix
  bytes: 4
operations:
  - name: binary-request
    send: "{{random:100}}"
    weight: 100
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Tcp);
        assert_eq!(config.framing, FramingStrategy::LengthPrefix { bytes: 4 });
        assert_eq!(config.operations[0].send, Some("{{random:100}}".to_string()));
    }

    #[test]
    fn test_deserialize_tcp_workload_fixed_size() {
        let yaml = r#"
protocol: tcp
duration: 20s
rate_per_client: 150
framing:
  type: fixed_size
  bytes: 64
operations:
  - name: fixed-message
    send: "{{random:64}}"
    weight: 100
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Tcp);
        assert_eq!(config.framing, FramingStrategy::FixedSize { bytes: 64 });
    }

    #[test]
    fn test_deserialize_tcp_workload_no_framing() {
        let yaml = r#"
protocol: tcp
duration: 10s
rate_per_client: 50
framing:
  type: none
operations:
  - name: raw-bytes
    send: "{{random}}"
    weight: 100
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.protocol, Protocol::Tcp);
        assert_eq!(config.framing, FramingStrategy::NoFraming);
    }

    #[test]
    fn test_tcp_workload_default_framing() {
        let yaml = r#"
protocol: tcp
duration: 30s
rate_per_client: 100
operations:
  - name: test
    send: "TEST\n"
"#;
        let config: WorkloadConfig = serde_yaml::from_str(yaml).unwrap();
        // Should default to Newline
        assert_eq!(config.framing, FramingStrategy::Newline);
    }
}
