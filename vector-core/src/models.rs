//! Plain data types: runtime rows and the template v2/v3 import/export format.

use serde::{Deserialize, Serialize};

// ---------- Template v2 (import and export format) ----------

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub version: u32,
    pub goals: Vec<TemplateGoal>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateGoal {
    pub title: String,
    pub category: String,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    pub plan_days: i64,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub root_cause: Option<String>,
    #[serde(default)]
    pub design: Option<String>,
    #[serde(default)]
    pub milestones: Vec<TemplateMilestone>,
    #[serde(default)]
    pub metrics: Vec<TemplateMetric>,
    #[serde(default)]
    pub habits: Vec<TemplateHabit>,
    #[serde(default)]
    pub tasks: Vec<TemplateTask>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateMilestone {
    pub day: i64,
    pub title: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateMetric {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub baseline: Option<f64>,
    pub target: f64,
    pub direction: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateHabit {
    pub name: String,
    pub target_per_week: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateTask {
    pub title: String,
    #[serde(default)]
    pub due_date: Option<String>,
    /// When omitted on re-import, the existing priority is left unchanged.
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TemplateStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TemplateStep {
    pub title: String,
    #[serde(default)]
    pub done: bool,
}

// ---------- Runtime rows ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Goal {
    pub id: i64,
    pub title: String,
    pub category: String,
    pub why: Option<String>,
    pub start_date: Option<String>,
    pub plan_days: i64,
    pub problem: Option<String>,
    pub root_cause: Option<String>,
    pub design: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Milestone {
    pub id: i64,
    pub goal_id: i64,
    pub day: i64,
    pub title: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metric {
    pub id: i64,
    pub goal_id: i64,
    pub name: String,
    pub unit: String,
    pub baseline: Option<f64>,
    pub target: f64,
    pub direction: String,
}

/// Who created a task / habit log / metric entry. Agent CLI and MCP set [`WriteSource::Agent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WriteSource {
    #[default]
    User,
    Agent,
}

impl WriteSource {
    pub fn as_str(self) -> &'static str {
        match self {
            WriteSource::User => "user",
            WriteSource::Agent => "agent",
        }
    }

    pub fn parse(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("agent") {
            WriteSource::Agent
        } else {
            WriteSource::User
        }
    }

    pub fn is_agent(self) -> bool {
        matches!(self, WriteSource::Agent)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricEntry {
    pub id: i64,
    pub metric_id: i64,
    pub date: String,
    pub value: f64,
    pub note: Option<String>,
    pub source: WriteSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Habit {
    pub id: i64,
    pub goal_id: i64,
    pub name: String,
    pub target_per_week: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: i64,
    pub goal_id: Option<i64>,
    pub milestone_id: Option<i64>,
    pub title: String,
    pub due_date: Option<String>,
    pub priority: String,
    pub tags: String,
    pub done_at: Option<String>,
    pub recurrence_id: Option<i64>,
    pub occurrence_date: Option<String>,
    pub detached: bool,
    /// ISO datetime; due/overdue toasts stay quiet until this instant.
    pub snooze_until: Option<String>,
    pub notes: String,
    /// Local `HH:MM`; only meaningful with `due_date`.
    pub due_time: Option<String>,
    pub remind_at: Option<String>,
    pub remind_offset_min: Option<i64>,
    pub step_total: i64,
    pub step_done: i64,
    pub ext_source: Option<String>,
    pub ext_id: Option<String>,
    /// `user` (GUI / import) or `agent` (CLI / MCP).
    pub source: WriteSource,
    /// Agent check-in note stored on complete. Distinct from human `notes`.
    pub agent_note: Option<String>,
    /// Row in `agents` for the client that created this task. `None` when unnamed or user-created.
    pub source_agent_id: Option<i64>,
}

impl Task {
    pub fn has_notes(&self) -> bool {
        !self.notes.trim().is_empty()
    }

    pub fn via_agent(&self) -> bool {
        self.source.is_agent()
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub goal_id: Option<i64>,
    pub milestone_id: Option<i64>,
    pub title: String,
    pub due_date: Option<String>,
    pub priority: String,
    pub tags: String,
    pub notes: String,
    pub due_time: Option<String>,
    pub remind_at: Option<String>,
    pub remind_offset_min: Option<i64>,
    pub source: WriteSource,
    /// Set on agent creates. GUI and import leave this `None`.
    pub source_agent_id: Option<i64>,
}

/// A named agent that has written to this database. `match_key` does not change on rename.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: i64,
    pub match_key: String,
    pub display_name: String,
    /// `#RRGGBB`.
    pub color: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskStep {
    pub id: i64,
    pub task_id: i64,
    pub title: String,
    pub position: i64,
    pub done_at: Option<String>,
}

/// A recurring task series (rule JSON lives in `rule_json`).
#[derive(Debug, Clone, PartialEq)]
pub struct Recurrence {
    pub id: i64,
    pub title: String,
    pub goal_id: Option<i64>,
    pub priority: String,
    pub tags: String,
    pub rule_json: String,
    pub start_date: String,
    pub end_date: Option<String>,
    pub lead_days: i64,
    pub missed_policy: String,
    pub paused: bool,
    pub last_generated_through: Option<String>,
    pub notes: String,
    pub due_time: Option<String>,
    pub remind_offset_min: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub is_task: bool,
    pub id: i64,
    pub title: String,
    /// Goal category, or a task's due date (empty when none).
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DailyLog {
    pub date: String,
    pub effort_pct: Option<i64>,
    pub high_point: Option<String>,
    pub low_point: Option<String>,
    pub stress: Option<String>,
    pub action: Option<String>,
}

/// A running task timer (a focus session that has no length yet).
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveTimer {
    pub id: i64,
    pub task_id: Option<i64>,
    pub title: String,
    pub started: chrono::NaiveDateTime,
    /// Planned length; when elapsed reaches this, Vector chimes and opens stop.
    pub target_secs: Option<i64>,
}
