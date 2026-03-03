mod config;
mod notifier;
mod scheduler;

use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, Instant};

use anyhow::Result;
use chrono::{Duration, Utc};
use chrono_tz::Tz;
use clap::{Parser, Subcommand};
use tokio::process::Command;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

const DEFAULT_CONFIG_PATH: &str = "/etc/rcrontab/config.toml";
const DEFAULT_BINARY_PATH: &str = "/usr/local/bin/rcrontab";

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "rcrontab: crontab-like scheduler with pre/post notifications"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run scheduler loop.
    Run {
        #[arg(short, long, default_value = DEFAULT_CONFIG_PATH)]
        config: PathBuf,
    },
    /// Print the bundled example config to stdout.
    PrintExampleConfig,
    /// Print a systemd unit file to stdout.
    PrintSystemdUnit {
        #[arg(long, default_value = DEFAULT_BINARY_PATH)]
        binary: String,
        #[arg(long, default_value = DEFAULT_CONFIG_PATH)]
        config: String,
    },
}

#[derive(Debug)]
struct TaskExecutionResult {
    status: String,
    exit_code: Option<i32>,
    duration_ms: u128,
    stdout: String,
    stderr: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    let cli = Cli::parse();
    match cli.command.unwrap_or(Commands::Run {
        config: PathBuf::from(DEFAULT_CONFIG_PATH),
    }) {
        Commands::Run { config } => run_service_loop(&config).await,
        Commands::PrintExampleConfig => {
            print!("{}", include_str!("../config.example.toml"));
            Ok(())
        }
        Commands::PrintSystemdUnit { binary, config } => {
            print!("{}", render_systemd_unit(&binary, &config));
            Ok(())
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

async fn run_service_loop(config_path: &Path) -> Result<()> {
    info!(
        "starting rcrontab service with config {}",
        config_path.display()
    );

    loop {
        let config = match config::AppConfig::load(config_path) {
            Ok(value) => value,
            Err(err) => {
                error!("config load failed: {err:#}");
                tokio::time::sleep(StdDuration::from_secs(30)).await;
                continue;
            }
        };

        let tz = match config.timezone_tz() {
            Ok(value) => value,
            Err(err) => {
                error!("timezone parse failed: {err:#}");
                tokio::time::sleep(StdDuration::from_secs(30)).await;
                continue;
            }
        };

        let now = Utc::now().with_timezone(&tz);
        let event = match scheduler::next_task_event(&config, now) {
            Ok(value) => value,
            Err(err) => {
                error!("failed to compute next task run: {err:#}");
                tokio::time::sleep(StdDuration::from_secs(30)).await;
                continue;
            }
        };

        let command = event.task.effective_command();
        let notify_at = event.run_at - Duration::minutes(event.notify_before_minutes);
        info!(
            "next task='{}' schedule='{}' notify_at='{}' run_at='{}'",
            event.task.name,
            event.task.schedule,
            notify_at.format("%Y-%m-%d %H:%M:%S %Z"),
            event.run_at.format("%Y-%m-%d %H:%M:%S %Z")
        );

        if now < notify_at {
            sleep_until(notify_at).await;
        }

        let now_for_notify = Utc::now().with_timezone(&tz);
        if now_for_notify > event.run_at {
            warn!(
                "missed task '{}' planned at {}",
                event.task.name,
                event.run_at.format("%Y-%m-%d %H:%M:%S %Z")
            );
            continue;
        }

        let pre_context = notifier::NotificationContext {
            phase: notifier::NotificationPhase::Before,
            task_name: event.task.name.clone(),
            schedule: event.task.schedule.clone(),
            command: command.clone(),
            planned_time: event.run_at,
            now: now_for_notify,
            minutes_left: (event.run_at - now_for_notify).num_minutes().max(0),
            hostname: notifier::hostname_string(),
            status: "pending".to_string(),
            exit_code: "-".to_string(),
            duration_ms: "-".to_string(),
            stdout: String::new(),
            stderr: String::new(),
            log: String::new(),
        };
        notifier::send_all(&config, &pre_context).await;

        let now_before_run = Utc::now().with_timezone(&tz);
        if now_before_run < event.run_at {
            sleep_until(event.run_at).await;
        }

        info!("running task '{}' command: {}", event.task.name, command);
        let execution = execute_task_command(&command, config.timeout_secs_for(&event.task)).await;

        let max_output_chars = config.max_output_chars_for(&event.task);
        let stdout = truncate_chars(&execution.stdout, max_output_chars);
        let stderr = truncate_chars(&execution.stderr, max_output_chars);
        let log = truncate_chars(
            &format!(
                "stdout:\n{}\n\nstderr:\n{}",
                if stdout.is_empty() {
                    "(empty)"
                } else {
                    &stdout
                },
                if stderr.is_empty() {
                    "(empty)"
                } else {
                    &stderr
                }
            ),
            max_output_chars,
        );

        let should_notify_after =
            event.task.notify_after && !event.task.is_reboot_like_command(&command);
        if should_notify_after {
            let post_context = notifier::NotificationContext {
                phase: notifier::NotificationPhase::After,
                task_name: event.task.name.clone(),
                schedule: event.task.schedule.clone(),
                command: command.clone(),
                planned_time: event.run_at,
                now: Utc::now().with_timezone(&tz),
                minutes_left: 0,
                hostname: notifier::hostname_string(),
                status: execution.status.clone(),
                exit_code: execution
                    .exit_code
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                duration_ms: execution.duration_ms.to_string(),
                stdout,
                stderr,
                log,
            };
            notifier::send_all(&config, &post_context).await;
        } else if event.task.notify_after {
            info!(
                "skip post notification for reboot-like task '{}'",
                event.task.name
            );
        }

        tokio::time::sleep(StdDuration::from_secs(2)).await;
    }
}

async fn sleep_until(target: chrono::DateTime<Tz>) {
    let now_utc = Utc::now();
    let target_utc = target.with_timezone(&Utc);
    if target_utc > now_utc {
        match (target_utc - now_utc).to_std() {
            Ok(wait) => tokio::time::sleep(wait).await,
            Err(_) => tokio::time::sleep(StdDuration::from_secs(1)).await,
        }
    }
}

async fn execute_task_command(command: &str, timeout_secs: Option<u64>) -> TaskExecutionResult {
    let start = Instant::now();

    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).kill_on_drop(true);

    let output = if let Some(timeout) = timeout_secs {
        match tokio::time::timeout(StdDuration::from_secs(timeout), cmd.output()).await {
            Ok(result) => match result {
                Ok(output) => output,
                Err(err) => {
                    return TaskExecutionResult {
                        status: "error".to_string(),
                        exit_code: None,
                        duration_ms: start.elapsed().as_millis(),
                        stdout: String::new(),
                        stderr: format!("failed to execute command: {err}"),
                    };
                }
            },
            Err(_) => {
                return TaskExecutionResult {
                    status: "timeout".to_string(),
                    exit_code: None,
                    duration_ms: start.elapsed().as_millis(),
                    stdout: String::new(),
                    stderr: format!("command timed out after {}s", timeout),
                };
            }
        }
    } else {
        match cmd.output().await {
            Ok(output) => output,
            Err(err) => {
                return TaskExecutionResult {
                    status: "error".to_string(),
                    exit_code: None,
                    duration_ms: start.elapsed().as_millis(),
                    stdout: String::new(),
                    stderr: format!("failed to execute command: {err}"),
                };
            }
        }
    };

    let status = if output.status.success() {
        "success".to_string()
    } else {
        "failed".to_string()
    };

    TaskExecutionResult {
        status,
        exit_code: output.status.code(),
        duration_ms: start.elapsed().as_millis(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let total = value.chars().count();
    if total <= max_chars {
        return value.to_string();
    }

    let kept: String = value.chars().take(max_chars).collect();
    format!("{}\n... (truncated, {} chars total)", kept, total)
}

fn render_systemd_unit(binary: &str, config: &str) -> String {
    format!(
        "[Unit]\nDescription=rcrontab Scheduler Service\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nUser=root\nGroup=root\nExecStart={binary} run --config {config}\nRestart=always\nRestartSec=5\nNoNewPrivileges=true\n\n[Install]\nWantedBy=multi-user.target\n"
    )
}
