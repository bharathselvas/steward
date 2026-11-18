#!/usr/bin/env bash
set -euo pipefail

expected_version="flutter_rust_bridge_codegen 2.13.0"
if ! command -v flutter_rust_bridge_codegen >/dev/null 2>&1; then
  printf 'Missing %s; install with: cargo install --locked --version 2.13.0 flutter_rust_bridge_codegen\n' "$expected_version" >&2
  exit 1
fi

actual_version="$(flutter_rust_bridge_codegen --version)"
if [[ "$actual_version" != "$expected_version" ]]; then
  printf 'Expected %s, found %s\n' "$expected_version" "$actual_version" >&2
  exit 1
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root/apps/desktop"
exec flutter_rust_bridge_codegen generate --config-file flutter_rust_bridge.yaml "$@"
