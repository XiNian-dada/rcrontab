use std::str::FromStr;

use anyhow::{Context, Result};
use chrono::DateTime;
use chrono_tz::Tz;
use cron::Schedule;

use crate::config::{AppConfig, TaskConfig, normalize_cron_expression};

#[derive(Debug, Clone)]
pub struct ScheduledTaskEvent {
    pub task: TaskConfig,
    pub run_at: DateTime<Tz>,
    pub notify_before_minutes: i64,
}

pub fn next_task_event(config: &AppConfig, now: DateTime<Tz>) -> Result<ScheduledTaskEvent> {
    let mut best: Option<ScheduledTaskEvent> = None;

    for task in config.tasks.iter().filter(|item| item.enabled) {
        let run_at = next_occurrence(task, now)
            .with_context(|| format!("failed to calculate next run for task '{}'", task.name))?;
        let event = ScheduledTaskEvent {
            task: task.clone(),
            run_at,
            notify_before_minutes: config.notify_before_minutes_for(task),
        };

        if best
            .as_ref()
            .map(|current| event.run_at < current.run_at)
            .unwrap_or(true)
        {
            best = Some(event);
        }
    }

    best.ok_or_else(|| anyhow::anyhow!("no enabled tasks found"))
}

fn next_occurrence(task: &TaskConfig, now: DateTime<Tz>) -> Result<DateTime<Tz>> {
    let expression = normalize_cron_expression(&task.schedule)?;
    let schedule = Schedule::from_str(&expression)
        .with_context(|| format!("invalid cron expression '{}'", task.schedule))?;

    schedule
        .after(&now)
        .next()
        .ok_or_else(|| anyhow::anyhow!("no future run for task '{}'", task.name))
}
