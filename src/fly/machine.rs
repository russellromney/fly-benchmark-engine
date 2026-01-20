use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub region: String,
    pub state: MachineState,
    pub private_ip: Option<String>,
    pub public_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineState {
    Created,
    Starting,
    Started,
    Stopping,
    Stopped,
    Destroying,
    Destroyed,
    Replacing,
    Unknown,
}

impl From<&str> for MachineState {
    fn from(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "created" => MachineState::Created,
            "starting" => MachineState::Starting,
            "started" => MachineState::Started,
            "stopping" => MachineState::Stopping,
            "stopped" => MachineState::Stopped,
            "destroying" => MachineState::Destroying,
            "destroyed" => MachineState::Destroyed,
            "replacing" => MachineState::Replacing,
            _ => MachineState::Unknown,
        }
    }
}

impl std::fmt::Display for MachineState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MachineState::Created => write!(f, "created"),
            MachineState::Starting => write!(f, "starting"),
            MachineState::Started => write!(f, "started"),
            MachineState::Stopping => write!(f, "stopping"),
            MachineState::Stopped => write!(f, "stopped"),
            MachineState::Destroying => write!(f, "destroying"),
            MachineState::Destroyed => write!(f, "destroyed"),
            MachineState::Replacing => write!(f, "replacing"),
            MachineState::Unknown => write!(f, "unknown"),
        }
    }
}
