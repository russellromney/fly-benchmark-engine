//! Pool state tracking.
//!
//! Tracks the state of machines in a pool, combining Fly.io machine state
//! with runner process information.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::client::ProcessInfo;

/// State of a pool machine (combines Fly API data with runner status).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolMachineState {
    /// Machine name (from pool config)
    pub name: String,

    /// Fly.io machine ID
    pub machine_id: String,

    /// Region
    pub region: String,

    /// CPU count
    pub cpu: u8,

    /// Memory in MB
    pub memory_mb: u32,

    /// Machine state from Fly.io (started, stopped, etc.)
    pub fly_state: FlyMachineState,

    /// Public URL (e.g., https://app-name.fly.dev for machine with services)
    pub public_url: Option<String>,

    /// Private IP address
    pub private_ip: Option<String>,

    /// Current process running on the machine (from runner /status)
    pub current_process: Option<ProcessInfo>,

    /// Last time state was updated
    pub updated_at: DateTime<Utc>,
}

/// Machine state as reported by Fly.io API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlyMachineState {
    /// Machine is being created
    Created,
    /// Machine is starting
    Starting,
    /// Machine is running
    Started,
    /// Machine is stopping
    Stopping,
    /// Machine is stopped
    Stopped,
    /// Machine is being replaced
    Replacing,
    /// Machine is being destroyed
    Destroying,
    /// Machine has been destroyed
    Destroyed,
    /// Unknown state
    Unknown,
}

impl FlyMachineState {
    /// Parse state from Fly API response string.
    pub fn from_api_state(state: &str) -> Self {
        match state.to_lowercase().as_str() {
            "created" => FlyMachineState::Created,
            "starting" => FlyMachineState::Starting,
            "started" => FlyMachineState::Started,
            "stopping" => FlyMachineState::Stopping,
            "stopped" => FlyMachineState::Stopped,
            "replacing" => FlyMachineState::Replacing,
            "destroying" => FlyMachineState::Destroying,
            "destroyed" => FlyMachineState::Destroyed,
            _ => FlyMachineState::Unknown,
        }
    }

    /// Check if machine is in a running state.
    pub fn is_running(&self) -> bool {
        matches!(self, FlyMachineState::Started)
    }

    /// Check if machine is stopped.
    pub fn is_stopped(&self) -> bool {
        matches!(self, FlyMachineState::Stopped)
    }

    /// Get display string for the state.
    pub fn display(&self) -> &'static str {
        match self {
            FlyMachineState::Created => "created",
            FlyMachineState::Starting => "starting",
            FlyMachineState::Started => "running",
            FlyMachineState::Stopping => "stopping",
            FlyMachineState::Stopped => "stopped",
            FlyMachineState::Replacing => "replacing",
            FlyMachineState::Destroying => "destroying",
            FlyMachineState::Destroyed => "destroyed",
            FlyMachineState::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for FlyMachineState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display())
    }
}

/// Summary of pool status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolStatus {
    /// Pool name
    pub name: String,

    /// Fly.io app name
    pub app: String,

    /// All machine states
    pub machines: Vec<PoolMachineState>,

    /// Number of running machines
    pub running_count: usize,

    /// Number of stopped machines
    pub stopped_count: usize,

    /// When status was fetched
    pub fetched_at: DateTime<Utc>,
}

impl PoolStatus {
    /// Create a new pool status from machine states.
    pub fn new(name: String, app: String, machines: Vec<PoolMachineState>) -> Self {
        let running_count = machines.iter().filter(|m| m.fly_state.is_running()).count();
        let stopped_count = machines.iter().filter(|m| m.fly_state.is_stopped()).count();

        Self {
            name,
            app,
            machines,
            running_count,
            stopped_count,
            fetched_at: Utc::now(),
        }
    }

    /// Get a machine by name.
    #[allow(dead_code)]
    pub fn get_machine(&self, name: &str) -> Option<&PoolMachineState> {
        self.machines.iter().find(|m| m.name == name)
    }

    /// Get all running machines.
    #[allow(dead_code)]
    pub fn running_machines(&self) -> Vec<&PoolMachineState> {
        self.machines.iter().filter(|m| m.fly_state.is_running()).collect()
    }

    /// Get all stopped machines.
    #[allow(dead_code)]
    pub fn stopped_machines(&self) -> Vec<&PoolMachineState> {
        self.machines.iter().filter(|m| m.fly_state.is_stopped()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fly_state_from_api() {
        assert_eq!(FlyMachineState::from_api_state("started"), FlyMachineState::Started);
        assert_eq!(FlyMachineState::from_api_state("STOPPED"), FlyMachineState::Stopped);
        assert_eq!(FlyMachineState::from_api_state("unknown_state"), FlyMachineState::Unknown);
    }

    #[test]
    fn test_fly_state_is_running() {
        assert!(FlyMachineState::Started.is_running());
        assert!(!FlyMachineState::Stopped.is_running());
        assert!(!FlyMachineState::Starting.is_running());
    }

    #[test]
    fn test_pool_status_counts() {
        let machines = vec![
            PoolMachineState {
                name: "node-1".to_string(),
                machine_id: "m1".to_string(),
                region: "iad".to_string(),
                cpu: 1,
                memory_mb: 256,
                fly_state: FlyMachineState::Started,
                public_url: None,
                private_ip: None,
                current_process: None,
                updated_at: Utc::now(),
            },
            PoolMachineState {
                name: "node-2".to_string(),
                machine_id: "m2".to_string(),
                region: "fra".to_string(),
                cpu: 1,
                memory_mb: 256,
                fly_state: FlyMachineState::Stopped,
                public_url: None,
                private_ip: None,
                current_process: None,
                updated_at: Utc::now(),
            },
            PoolMachineState {
                name: "node-3".to_string(),
                machine_id: "m3".to_string(),
                region: "nrt".to_string(),
                cpu: 1,
                memory_mb: 256,
                fly_state: FlyMachineState::Stopped,
                public_url: None,
                private_ip: None,
                current_process: None,
                updated_at: Utc::now(),
            },
        ];

        let status = PoolStatus::new("test".to_string(), "test-app".to_string(), machines);
        assert_eq!(status.running_count, 1);
        assert_eq!(status.stopped_count, 2);
        assert_eq!(status.running_machines().len(), 1);
        assert_eq!(status.stopped_machines().len(), 2);
    }
}
