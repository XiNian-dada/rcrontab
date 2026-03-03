#!/usr/bin/env bash
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE="rust:1.93-bookworm"

echo "[1/2] Building Linux ARM64 binary in Docker image ${IMAGE}..."
docker run --rm \
  --platform linux/arm64 \
  -v "${PROJECT_ROOT}:/work" \
  -w /work \
  "${IMAGE}" \
  bash -lc 'export PATH=/usr/local/cargo/bin:$PATH; cargo build --release'

echo "[2/2] Build artifact:"
file "${PROJECT_ROOT}/target/release/rcrontab"
ls -lh "${PROJECT_ROOT}/target/release/rcrontab"
