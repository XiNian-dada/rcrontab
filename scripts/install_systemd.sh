#!/usr/bin/env bash
set -euo pipefail

SERVICE_NAME="rcrontab.service"
BIN_SOURCE="${1:-./rcrontab}"
BIN_TARGET="/usr/local/bin/rcrontab"
CONFIG_DIR="/etc/rcrontab"
CONFIG_FILE="${CONFIG_DIR}/config.toml"
UNIT_TARGET="/etc/systemd/system/${SERVICE_NAME}"

if [[ "${EUID}" -ne 0 ]]; then
  echo "Please run as root: sudo ./install_systemd.sh [binary_path]"
  exit 1
fi

if [[ ! -f "${BIN_SOURCE}" ]]; then
  echo "Binary not found: ${BIN_SOURCE}"
  echo "Build first: cargo build --release"
  exit 1
fi

install -m 755 "${BIN_SOURCE}" "${BIN_TARGET}"
install -d -m 755 "${CONFIG_DIR}"

if [[ ! -f "${CONFIG_FILE}" ]]; then
  if "${BIN_TARGET}" print-example-config > "${CONFIG_FILE}.tmp" 2>/dev/null; then
    install -m 644 "${CONFIG_FILE}.tmp" "${CONFIG_FILE}"
    rm -f "${CONFIG_FILE}.tmp"
  else
    cat > "${CONFIG_FILE}" <<'EOF'
timezone = "Asia/Shanghai"
default_notify_before_minutes = 1
default_task_timeout_secs = 120
default_task_max_output_chars = 4000

[[tasks]]
name = "heartbeat"
schedule = "*/5 * * * *"
command = "echo \"$(date '+%F %T') rcrontab ok\" >> /var/log/rcrontab-heartbeat.log"
type = "command"
notify_before_minutes = 0
notify_after = false
enabled = true
EOF
    chmod 644 "${CONFIG_FILE}"
  fi
  echo "Created default config at ${CONFIG_FILE}"
else
  echo "Config already exists, keeping ${CONFIG_FILE}"
fi

if "${BIN_TARGET}" print-systemd-unit --binary "${BIN_TARGET}" --config "${CONFIG_FILE}" > "${UNIT_TARGET}.tmp" 2>/dev/null; then
  install -m 644 "${UNIT_TARGET}.tmp" "${UNIT_TARGET}"
  rm -f "${UNIT_TARGET}.tmp"
else
  cat > "${UNIT_TARGET}" <<EOF
[Unit]
Description=rcrontab Scheduler Service
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=root
Group=root
ExecStart=${BIN_TARGET} run --config ${CONFIG_FILE}
Restart=always
RestartSec=5
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
EOF
  chmod 644 "${UNIT_TARGET}"
fi

systemctl daemon-reload
systemctl enable --now "${SERVICE_NAME}"
systemctl status "${SERVICE_NAME}" --no-pager || true

echo
echo "Installed ${SERVICE_NAME}"
echo "Edit config: ${CONFIG_FILE}"
echo "Restart service after config changes: systemctl restart ${SERVICE_NAME}"
