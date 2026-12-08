#!/usr/bin/env bash
set -euo pipefail

APPLY=0
BUILD_FROM_SOURCE=0
for arg in "$@"; do
  case "$arg" in
    --apply) APPLY=1 ;;
    --build-from-source) BUILD_FROM_SOURCE=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OS_NAME="$(uname -s)"
ARCH_NAME="$(uname -m)"

echo "AgentOS Bootstrap ($OS_NAME / $ARCH_NAME)"
echo "Repo root: $REPO_ROOT"

BIN=""
if [[ $BUILD_FROM_SOURCE -eq 0 && -x "$REPO_ROOT/target/release/agentos" ]]; then
  BIN="$REPO_ROOT/target/release/agentos"
elif [[ $BUILD_FROM_SOURCE -eq 0 ]] && command -v agentos >/dev/null 2>&1; then
  BIN="$(command -v agentos)"
else
  if ! command -v cargo >/dev/null 2>&1; then
    echo "Neither prebuilt target/release/agentos nor cargo found." >&2
    exit 1
  fi
  echo "Building agentos from source (cargo build --release --locked)..."
  (cd "$REPO_ROOT" && cargo build --release --locked)
  BIN="$REPO_ROOT/target/release/agentos"
fi

echo "Using binary: $BIN"
"$BIN" --repo "$REPO_ROOT" install
DOCTOR_RC=0
"$BIN" --repo "$REPO_ROOT" doctor || DOCTOR_RC=$?
if [[ $DOCTOR_RC -ne 0 ]]; then
  echo "Warning: agentos doctor exited with code $DOCTOR_RC (review diagnostics above)." >&2
fi

if [[ $APPLY -eq 1 ]]; then
  "$BIN" --repo "$REPO_ROOT" sync --apply
else
  SYNC_RC=0
  "$BIN" --repo "$REPO_ROOT" sync --dry-run || SYNC_RC=$?
  if [[ $SYNC_RC -eq 5 ]]; then
    echo "Warning: sync conflicts detected (exit 5). Inspect diffs before resolving." >&2
  elif [[ $SYNC_RC -ne 0 ]]; then
    exit $SYNC_RC
  fi
  echo "Dry-run complete. Re-run with --apply to synchronize skills and instructions."
fi
