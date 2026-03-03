use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use chrono_tz::Tz;
use cron::Schedule;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default = "default_notify_before_minutes")]
    pub default_notify_before_minutes: i64,
    #[serde(default = "default_task_timeout_secs")]
    pub default_task_timeout_secs: u64,
    #[serde(default = "default_task_max_output_chars")]
    pub default_task_max_output_chars: usize,
    #[serde(default)]
    pub tasks: Vec<TaskConfig>,
    #[serde(default)]
    pub notifications: NotificationsConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskConfig {
    pub name: String,
    pub schedule: String,
    #[serde(default)]
    pub command: String,
    #[serde(default = "default_task_type", rename = "type")]
    pub task_type: String,
    #[serde(default)]
    pub notify_before_minutes: Option<i64>,
    #[serde(default = "default_true")]
    pub notify_after: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_output_chars: Option<usize>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NotificationsConfig {
    #[serde(default)]
    pub email: EmailConfig,
    #[serde(default)]
    pub external_push: ExternalPushConfig,
    #[serde(default)]
    pub webhooks: Vec<WebhookConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmailConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub smtp_host: String,
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default = "default_true")]
    pub use_starttls: bool,
    #[serde(default)]
    pub use_tls: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default = "default_email_subject")]
    pub subject: String,
    #[serde(default = "default_email_body")]
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExternalPushConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_external_push_url")]
    pub url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default = "default_external_message")]
    pub message: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WebhookConfig {
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_http_method")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            smtp_host: String::new(),
            smtp_port: default_smtp_port(),
            use_starttls: default_true(),
            use_tls: false,
            username: String::new(),
            password: String::new(),
            from: String::new(),
            to: Vec::new(),
            subject: default_email_subject(),
            body: default_email_body(),
        }
    }
}

impl Default for ExternalPushConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: default_external_push_url(),
            token: String::new(),
            message: default_external_message(),
            image: String::new(),
            images: Vec::new(),
            file_path: String::new(),
            file_name: String::new(),
            timeout_secs: default_timeout_secs(),
        }
    }
}

impl TaskConfig {
    pub fn is_reboot_type(&self) -> bool {
        self.task_type.trim().eq_ignore_ascii_case("reboot")
    }

    pub fn effective_command(&self) -> String {
        if self.command.trim().is_empty() && self.is_reboot_type() {
            default_reboot_command()
        } else {
            self.command.trim().to_string()
        }
    }

    pub fn is_reboot_like_command(&self, command: &str) -> bool {
        if self.is_reboot_type() {
            return true;
        }

        let normalized = command.to_ascii_lowercase();
        normalized.contains("shutdown -r")
            || normalized.contains("systemctl reboot")
            || normalized.contains(" reboot")
            || normalized == "reboot"
    }
}

impl AppConfig {
    pub fn load(config_path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(config_path)
            .with_context(|| format!("failed to read config: {}", config_path.display()))?;
        let config: AppConfig = toml::from_str(&raw).context("failed to parse TOML config")?;
        config.validate()?;
        Ok(config)
    }

    pub fn timezone_tz(&self) -> Result<Tz> {
        self.timezone
            .parse::<Tz>()
            .with_context(|| format!("invalid timezone: {}", self.timezone))
    }

    pub fn notify_before_minutes_for(&self, task: &TaskConfig) -> i64 {
        task.notify_before_minutes
            .unwrap_or(self.default_notify_before_minutes)
    }

    pub fn timeout_secs_for(&self, task: &TaskConfig) -> Option<u64> {
        let value = task.timeout_secs.unwrap_or(self.default_task_timeout_secs);
        if value == 0 { None } else { Some(value) }
    }

    pub fn max_output_chars_for(&self, task: &TaskConfig) -> usize {
        task.max_output_chars
            .unwrap_or(self.default_task_max_output_chars)
    }

    fn validate(&self) -> Result<()> {
        if self.default_notify_before_minutes < 0 {
            bail!("default_notify_before_minutes must be >= 0");
        }
        if self.default_task_max_output_chars == 0 {
            bail!("default_task_max_output_chars must be > 0");
        }

        if self.tasks.is_empty() {
            bail!("at least one item is required in [[tasks]]");
        }
        if !self.tasks.iter().any(|task| task.enabled) {
            bail!("at least one enabled task is required");
        }

        for task in &self.tasks {
            if task.name.trim().is_empty() {
                bail!("task name cannot be empty");
            }

            let task_type = task.task_type.trim().to_ascii_lowercase();
            if task_type != "command" && task_type != "reboot" {
                bail!(
                    "task '{}' type must be 'command' or 'reboot', got '{}'",
                    task.name,
                    task.task_type
                );
            }

            let normalized = normalize_cron_expression(&task.schedule)
                .with_context(|| format!("invalid cron expression for task '{}'", task.name))?;
            let _ = Schedule::from_str(&normalized).with_context(|| {
                format!("invalid cron expression '{}': {}", task.schedule, task.name)
            })?;

            let command = task.effective_command();
            if command.is_empty() {
                bail!(
                    "task '{}' command cannot be empty (or set type='reboot')",
                    task.name
                );
            }

            if let Some(minutes) = task.notify_before_minutes {
                if minutes < 0 {
                    bail!("task '{}' notify_before_minutes must be >= 0", task.name);
                }
            }

            if let Some(max_chars) = task.max_output_chars {
                if max_chars == 0 {
                    bail!("task '{}' max_output_chars must be > 0", task.name);
                }
            }
        }

        validate_notifications(&self.notifications)
    }
}

fn validate_notifications(notifications: &NotificationsConfig) -> Result<()> {
    if notifications.email.enabled {
        let email = &notifications.email;
        if email.smtp_host.trim().is_empty() {
            bail!("notifications.email.smtp_host is required when email is enabled");
        }
        if email.username.trim().is_empty() {
            bail!("notifications.email.username is required when email is enabled");
        }
        if email.password.trim().is_empty() {
            bail!("notifications.email.password is required when email is enabled");
        }
        if email.from.trim().is_empty() {
            bail!("notifications.email.from is required when email is enabled");
        }
        if email.to.is_empty() {
            bail!("notifications.email.to requires at least one recipient");
        }
    }

    if notifications.external_push.enabled {
        let push = &notifications.external_push;
        if push.token.trim().is_empty() {
            bail!("notifications.external_push.token is required when external_push is enabled");
        }
        if push.url.trim().is_empty() {
            bail!("notifications.external_push.url cannot be empty");
        }
        if push.timeout_secs == 0 {
            bail!("notifications.external_push.timeout_secs must be > 0");
        }

        let has_message = !push.message.trim().is_empty();
        let has_image = !push.image.trim().is_empty();
        let has_images = !push.images.is_empty();
        let has_file = !push.file_path.trim().is_empty();
        if !has_message && !has_image && !has_images && !has_file {
            bail!("external_push needs at least one of message/image/images/file_path to be set");
        }
    }

    for webhook in notifications.webhooks.iter().filter(|item| item.enabled) {
        if webhook.name.trim().is_empty() {
            bail!("webhook name cannot be empty");
        }
        if webhook.url.trim().is_empty() {
            bail!("webhook '{}' url cannot be empty", webhook.name);
        }
        if webhook.timeout_secs == 0 {
            bail!("webhook '{}' timeout_secs must be > 0", webhook.name);
        }
        let _ = webhook
            .method
            .parse::<reqwest::Method>()
            .with_context(|| format!("invalid webhook method '{}'", webhook.method))?;
    }

    Ok(())
}

pub fn normalize_cron_expression(expr: &str) -> Result<String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    match fields.len() {
        // Linux crontab style: minute hour day month weekday
        5 => Ok(format!("0 {}", expr.trim())),
        // With second field.
        6 | 7 => Ok(expr.trim().to_string()),
        _ => bail!("cron expression '{}' must have 5, 6, or 7 fields", expr),
    }
}

fn default_timezone() -> String {
    "Asia/Shanghai".to_string()
}

fn default_notify_before_minutes() -> i64 {
    5
}

fn default_task_timeout_secs() -> u64 {
    0
}

fn default_task_max_output_chars() -> usize {
    4000
}

fn default_task_type() -> String {
    "command".to_string()
}

fn default_enabled() -> bool {
    true
}

fn default_true() -> bool {
    true
}

fn default_reboot_command() -> String {
    "shutdown -r now".to_string()
}

fn default_smtp_port() -> u16 {
    587
}

fn default_email_subject() -> String {
    "[rcrontab][{phase}] {task_name} on {hostname}".to_string()
}

fn default_email_body() -> String {
    "Phase: {phase}\nHost: {hostname}\nTask: {task_name}\nSchedule: {schedule}\nCommand: {command}\nNow: {now}\nPlanned Time: {planned_time}\nMinutes Left: {minutes_left}\nStatus: {status}\nExit Code: {exit_code}\nDuration(ms): {duration_ms}\nLog:\n{log}\n".to_string()
}

fn default_external_push_url() -> String {
    "http://127.0.0.1:3000/api/post/send".to_string()
}

fn default_external_message() -> String {
    "[{phase}] task={task_name}, host={hostname}, planned={planned_time}, status={status}, minutes_left={minutes_left}".to_string()
}

fn default_timeout_secs() -> u64 {
    10
}

fn default_http_method() -> String {
    "POST".to_string()
}
