# rcrontab

`rcrontab` 是一个运行在 `systemd` 下的定时任务服务，目标是替代onekvm 里不稳定的 `crontab`。

核心能力：

- 类 `crontab` 的定时表达式（支持多个任务）
- 任务执行前通知
- 任务执行后通知（含状态、退出码、耗时、日志）
- 多通知通道：SMTP 邮件、外部推送 API、自定义 webhook
- 对 `reboot` 这类任务自动只做前置通知（避免重启后通知失败）

---

## 1. 编译 Armbian 可用二进制（ARM64）

```bash
./scripts/build_armbian_arm64.sh
```

产物：

- `target/release/rcrontab`

检查架构：

```bash
file target/release/rcrontab
```

在 Armbian 目标机检查 CPU 架构：

```bash
uname -m
```

- `aarch64`：可直接使用当前二进制
- `armv7l`：需要单独编译 32 位版本

---

## 2. 安装 systemd 服务

安装脚本现在是自包含的，只需要这两个文件即可：

- `rcrontab` 二进制
- `install_systemd.sh`

比如你在服务器 `~/` 下放了它们，直接：

```bash
sudo ./install_systemd.sh ./rcrontab
```

在源码目录也可以：

```bash
sudo ./scripts/install_systemd.sh target/release/rcrontab
```

安装后路径：

- 二进制：`/usr/local/bin/rcrontab`
- 配置：`/etc/rcrontab/config.toml`
- 服务：`/etc/systemd/system/rcrontab.service`

查看状态与日志：

```bash
systemctl status rcrontab.service
journalctl -u rcrontab.service -f
```

---

## 3. 配置文件结构

默认配置路径：`/etc/rcrontab/config.toml`

```toml
timezone = "Asia/Shanghai"
default_notify_before_minutes = 5
default_task_timeout_secs = 600
default_task_max_output_chars = 4000

[[tasks]]
name = "disk-check"
schedule = "*/10 * * * *"
command = "df -h"
type = "command"
notify_before_minutes = 1
notify_after = true
timeout_secs = 120
max_output_chars = 4000
enabled = true
```

### 3.1 顶层字段

- `timezone`：时区
- `default_notify_before_minutes`：默认提前通知分钟数
- `default_task_timeout_secs`：默认任务超时（0 = 不限时）
- `default_task_max_output_chars`：日志截断长度

### 3.2 任务字段 `[[tasks]]`

- `name`：任务名（唯一可读）
- `schedule`：定时表达式
- `command`：执行命令（通过 `sh -c`）
- `type`：`command` 或 `reboot`
- `notify_before_minutes`：当前任务提前通知分钟数
- `notify_after`：是否发送执行后通知
- `timeout_secs`：当前任务超时（0 = 不限时）
- `max_output_chars`：当前任务日志截断长度
- `enabled`：是否启用

### 3.3 schedule 表达式

支持两种写法：

- 5 字段（兼容 Linux crontab）：`minute hour day month weekday`
- 6/7 字段（可带秒，及可选 year）

示例：

- `*/5 * * * *`：每 5 分钟
- `30 3 * * *`：每天 03:30
- `0 */30 * * * *`：每 30 分钟（含秒字段）

### 3.4 reboot 任务说明

如果 `type = "reboot"` 或命令被识别为 reboot 类（`shutdown -r` / `systemctl reboot` / `reboot`），
程序会自动跳过执行后通知，仅发送执行前通知。

---

## 4. 通知通道

### 4.1 SMTP 邮件

```toml
[notifications.email]
enabled = true
smtp_host = "smtp.example.com"
smtp_port = 587
use_starttls = true
use_tls = false
username = "bot@example.com"
password = "app_password"
from = "bot@example.com"
to = ["you@example.com"]
subject = "[rcrontab][{phase}] {task_name} on {hostname}"
body = """
Task: {task_name}
Phase: {phase}
Status: {status}
Log:
{log}
"""
```

### 4.2 外部推送 API（你的 QQ/微信链路）

```toml
[notifications.external_push]
enabled = true
url = "http://127.0.0.1:3000/api/post/send"
token = "YOUR_CHAT_TOKEN"
message = "[{phase}] {task_name} status={status} log={log}"
image = ""
images = []
file_path = ""
file_name = ""
timeout_secs = 10
```

发送结构：

- `token`（必填）
- `message`（可选）
- `image` / `images`（可选）
- `file_path` / `file_name`（可选）

### 4.3 自定义 webhook

```toml
[[notifications.webhooks]]
name = "ops-webhook"
enabled = true
method = "POST"
url = "https://example.com/hook/task"
headers = { Authorization = "Bearer XXX", Content-Type = "application/json" }
body = "{\"phase\":\"{phase}\",\"task\":\"{task_name}\",\"status\":\"{status}\",\"log\":\"{log}\"}"
timeout_secs = 10
```

---

## 5. 模板变量

可用于邮件 `subject/body`、external_push `message`、webhook `body`：

- `{phase}`：`before` / `after`
- `{task_name}`
- `{schedule}`
- `{command}`
- `{hostname}`
- `{now}`
- `{planned_time}`
- `{minutes_left}`
- `{status}`：`pending/success/failed/timeout/error`
- `{exit_code}`
- `{duration_ms}`
- `{stdout}`
- `{stderr}`
- `{log}`（stdout+stderr 合并后截断）

兼容旧变量：

- `{schedule_name}` 等同 `{task_name}`
- `{reboot_time}` 等同 `{planned_time}`

---

## 6. 常用命令

打印样例配置：

```bash
rcrontab print-example-config
```

打印 unit 文件：

```bash
rcrontab print-systemd-unit
```

前台调试运行：

```bash
rcrontab run --config /etc/rcrontab/config.toml
```

配置修改后重启服务：

```bash
sudo systemctl restart rcrontab.service
```

---

## 7. `.cargo/config.toml`

仓库里已包含 `.cargo/config.toml`，用于：

- 固定 `target` 输出目录
- 预留 ARM 交叉编译 linker 配置

当前推荐上线路径仍是：

- 使用 `scripts/build_armbian_arm64.sh` 在 Docker `linux/arm64` 环境编译
