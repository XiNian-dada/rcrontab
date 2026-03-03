use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::DateTime;
use chrono_tz::Tz;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox};
use reqwest::{Client, Method};
use serde_json::{Map, Value};
use tracing::{info, warn};

use crate::config::{AppConfig, EmailConfig, ExternalPushConfig, WebhookConfig};

#[derive(Debug, Clone, Copy)]
pub enum NotificationPhase {
    Before,
    After,
}

impl NotificationPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

pub struct NotificationContext {
    pub phase: NotificationPhase,
    pub task_name: String,
    pub schedule: String,
    pub command: String,
    pub planned_time: DateTime<Tz>,
    pub now: DateTime<Tz>,
    pub minutes_left: i64,
    pub hostname: String,
    pub status: String,
    pub exit_code: String,
    pub duration_ms: String,
    pub stdout: String,
    pub stderr: String,
    pub log: String,
}

pub async fn send_all(config: &AppConfig, context: &NotificationContext) {
    let client = Client::new();

    if config.notifications.email.enabled {
        if let Err(err) = send_email(&config.notifications.email, context).await {
            warn!("email notification failed: {err:#}");
        }
    }

    if config.notifications.external_push.enabled {
        if let Err(err) =
            send_external_push(&client, &config.notifications.external_push, context).await
        {
            warn!("external push notification failed: {err:#}");
        }
    }

    for webhook in config
        .notifications
        .webhooks
        .iter()
        .filter(|item| item.enabled)
    {
        if let Err(err) = send_webhook(&client, webhook, context).await {
            warn!("webhook '{}' failed: {err:#}", webhook.name);
        }
    }
}

async fn send_email(config: &EmailConfig, context: &NotificationContext) -> Result<()> {
    let subject = render_template(&config.subject, context);
    let body = render_template(&config.body, context);

    let from: Mailbox = config.from.parse().context("invalid email.from address")?;
    let mut builder = Message::builder().from(from).subject(subject);
    for recipient in &config.to {
        let mailbox: Mailbox = recipient
            .parse()
            .with_context(|| format!("invalid recipient address: {recipient}"))?;
        builder = builder.to(mailbox);
    }

    let email = builder.body(body).context("failed to build email")?;
    let creds = Credentials::new(config.username.clone(), config.password.clone());

    if config.use_starttls || config.use_tls {
        warn!(
            "TLS SMTP is not enabled in this build, falling back to plain SMTP for '{}:{}'",
            config.smtp_host, config.smtp_port
        );
    }
    let transport_builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.smtp_host);

    let mailer = transport_builder
        .port(config.smtp_port)
        .credentials(creds)
        .build();
    mailer.send(email).await.context("failed to send email")?;

    info!("email notification sent for task '{}'", context.task_name);
    Ok(())
}

async fn send_external_push(
    client: &Client,
    config: &ExternalPushConfig,
    context: &NotificationContext,
) -> Result<()> {
    let mut payload = Map::new();
    payload.insert("token".to_string(), Value::String(config.token.clone()));

    let message = render_template(&config.message, context);
    if !message.trim().is_empty() {
        payload.insert("message".to_string(), Value::String(message));
    }
    if !config.image.trim().is_empty() {
        payload.insert("image".to_string(), Value::String(config.image.clone()));
    }
    if !config.images.is_empty() {
        payload.insert(
            "images".to_string(),
            Value::Array(config.images.iter().cloned().map(Value::String).collect()),
        );
    }
    if !config.file_path.trim().is_empty() {
        payload.insert(
            "file_path".to_string(),
            Value::String(config.file_path.clone()),
        );
    }
    if !config.file_name.trim().is_empty() {
        payload.insert(
            "file_name".to_string(),
            Value::String(config.file_name.clone()),
        );
    }

    if !payload.contains_key("message")
        && !payload.contains_key("image")
        && !payload.contains_key("images")
        && !payload.contains_key("file_path")
    {
        bail!("external push payload has no message/image/images/file_path");
    }

    let response = client
        .post(&config.url)
        .timeout(Duration::from_secs(config.timeout_secs))
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("failed to send request to {}", config.url))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        bail!("external push returned {} with body '{}'", status, body);
    }

    info!("external push sent for task '{}'", context.task_name);
    Ok(())
}

async fn send_webhook(
    client: &Client,
    config: &WebhookConfig,
    context: &NotificationContext,
) -> Result<()> {
    let method = config
        .method
        .parse::<Method>()
        .with_context(|| format!("invalid webhook method '{}'", config.method))?;

    let mut request = client
        .request(method, &config.url)
        .timeout(Duration::from_secs(config.timeout_secs));

    for (key, value) in &config.headers {
        request = request.header(key, value);
    }

    if !config.body.is_empty() {
        request = request.body(render_template(&config.body, context));
    }

    let response = request
        .send()
        .await
        .with_context(|| format!("failed to call webhook {}", config.name))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        bail!(
            "webhook '{}' returned {} with body '{}'",
            config.name,
            status,
            body
        );
    }

    info!(
        "webhook '{}' sent for task '{}'",
        config.name, context.task_name
    );
    Ok(())
}

fn render_template(template: &str, context: &NotificationContext) -> String {
    template
        .replace("{phase}", context.phase.as_str())
        .replace("{task_name}", &context.task_name)
        .replace("{schedule_name}", &context.task_name)
        .replace("{schedule}", &context.schedule)
        .replace("{command}", &context.command)
        .replace(
            "{planned_time}",
            &context
                .planned_time
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string(),
        )
        .replace(
            "{reboot_time}",
            &context
                .planned_time
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string(),
        )
        .replace("{minutes_left}", &context.minutes_left.to_string())
        .replace(
            "{now}",
            &context.now.format("%Y-%m-%d %H:%M:%S %Z").to_string(),
        )
        .replace("{hostname}", &context.hostname)
        .replace("{status}", &context.status)
        .replace("{exit_code}", &context.exit_code)
        .replace("{duration_ms}", &context.duration_ms)
        .replace("{stdout}", &context.stdout)
        .replace("{stderr}", &context.stderr)
        .replace("{log}", &context.log)
}

pub fn hostname_string() -> String {
    hostname::get()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "unknown-host".to_string())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use chrono_tz::Asia::Shanghai;

    use super::{NotificationContext, NotificationPhase, render_template};

    #[test]
    fn template_replaces_fields() {
        let context = NotificationContext {
            phase: NotificationPhase::After,
            task_name: "nightly".to_string(),
            schedule: "30 3 * * *".to_string(),
            command: "echo ok".to_string(),
            planned_time: Shanghai.with_ymd_and_hms(2026, 3, 3, 23, 0, 0).unwrap(),
            now: Shanghai.with_ymd_and_hms(2026, 3, 3, 23, 0, 2).unwrap(),
            minutes_left: 0,
            hostname: "armbian-box".to_string(),
            status: "success".to_string(),
            exit_code: "0".to_string(),
            duration_ms: "128".to_string(),
            stdout: "ok".to_string(),
            stderr: String::new(),
            log: "ok".to_string(),
        };

        let rendered = render_template(
            "phase={phase};task={task_name};status={status};exit={exit_code}",
            &context,
        );
        assert!(rendered.contains("phase=after"));
        assert!(rendered.contains("task=nightly"));
        assert!(rendered.contains("status=success"));
        assert!(rendered.contains("exit=0"));
    }
}
