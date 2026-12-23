use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub agent: Option<String>,
    pub kind: Option<String>,
    pub done: bool,
    pub seconds: Option<u64>,
    pub started: Option<u64>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Step {
    User(String),
    Relayed(String),
    Agent(String),
    Tool {
        id: String,
        title: String,
        done: bool,
    },
}
