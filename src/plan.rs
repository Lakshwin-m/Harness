use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

impl StepStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }

    pub fn marker(self) -> &'static str {
        match self {
            Self::Pending => " ",
            Self::InProgress => ">",
            Self::Completed => "x",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub step: String,
    pub status: StepStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub steps: Vec<PlanStep>,
}

pub type PlanHandle = Arc<Mutex<Plan>>;

pub fn new_plan_handle() -> PlanHandle {
    Arc::new(Mutex::new(Plan::default()))
}

pub fn snapshot(handle: &PlanHandle) -> Plan {
    handle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub fn replace(handle: &PlanHandle, plan: Plan) -> Plan {
    let mut guard = handle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = plan;
    guard.clone()
}

pub fn active_step_number(handle: &PlanHandle) -> Option<usize> {
    handle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .active_step_number()
}

impl Plan {
    pub fn new(steps: Vec<PlanStep>) -> Self {
        Self { steps }
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn active_step_number(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|step| step.status == StepStatus::InProgress)
            .map(|index| index + 1)
    }

    pub fn completed_steps(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.status == StepStatus::Completed)
            .count()
    }

    pub fn render_plain(&self) -> String {
        if self.steps.is_empty() {
            return "No active plan.".to_string();
        }
        self.steps
            .iter()
            .enumerate()
            .map(|(index, step)| format!("[{}] {}. {}", step.status.marker(), index + 1, step.step))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_active_and_completed_steps() {
        let plan = Plan::new(vec![
            PlanStep {
                step: "Inspect repository".to_string(),
                status: StepStatus::Completed,
            },
            PlanStep {
                step: "Implement change".to_string(),
                status: StepStatus::InProgress,
            },
            PlanStep {
                step: "Run tests".to_string(),
                status: StepStatus::Pending,
            },
        ]);

        assert_eq!(plan.active_step_number(), Some(2));
        assert_eq!(plan.completed_steps(), 1);
        assert_eq!(
            plan.render_plain(),
            "[x] 1. Inspect repository\n[>] 2. Implement change\n[ ] 3. Run tests"
        );
    }

    #[test]
    fn empty_plan_has_no_active_step() {
        let plan = Plan::default();
        assert!(plan.is_empty());
        assert_eq!(plan.active_step_number(), None);
        assert_eq!(plan.render_plain(), "No active plan.");
    }

    #[test]
    fn handle_replaces_and_snapshots_plans() {
        let handle = new_plan_handle();
        let plan = Plan::new(vec![PlanStep {
            step: "One".to_string(),
            status: StepStatus::InProgress,
        }]);
        replace(&handle, plan.clone());
        assert_eq!(snapshot(&handle), plan);
        assert_eq!(active_step_number(&handle), Some(1));
    }
}
