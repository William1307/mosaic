#!/usr/bin/env bash
# Runs every check that can run on this machine. Agents: this must pass before "done".
#
#   ./tools/check.sh            all applicable sections
#   ./tools/check.sh host       Rust: fmt, clippy, tests
#   ./tools/check.sh wincheck   type-check the Windows agent (needs the x86_64-pc-windows-msvc target)
#   ./tools/check.sh mac        Swift: build + test (macOS only)
#   ./tools/check.sh protocol   fixtures/scenarios are valid JSON and match the type lists
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WHAT="${1:-all}"
FAILED=()

section() { printf '\n\033[1m== %s ==\033[0m\n' "$1"; }
# run_in DIR NAME CMD...  (the cd happens in a subshell; FAILED is updated in this shell)
run_in() {
  local dir="$1" name="$2"; shift 2
  if (cd "$dir" && "$@"); then echo "ok: $name"; else echo "FAILED: $name"; FAILED+=("$name"); fi
}

check_protocol() {
  section protocol
  local f
  for f in "$ROOT"/protocol/fixtures/*.json "$ROOT"/protocol/scenarios/*.json; do
    run_in "$ROOT" "json $(basename "$f")" python3 -c 'import json, sys; json.load(open(sys.argv[1]))' "$f"
  done
}

check_host() {
  section "host (Rust)"
  command -v cargo >/dev/null || { echo "cargo not installed; skipping"; return; }
  run_in "$ROOT/host" "cargo fmt" cargo fmt --all -- --check
  run_in "$ROOT/host" "cargo clippy" cargo clippy --workspace --all-targets -q -- -D warnings
  run_in "$ROOT/host" "cargo test" cargo test --workspace -q
}

check_wincheck() {
  section "agent for Windows (type-check only)"
  command -v rustup >/dev/null || { echo "rustup not installed; skipping"; return; }
  if ! rustup target list --installed | grep -q x86_64-pc-windows-msvc; then
    echo "missing target; run: rustup target add x86_64-pc-windows-msvc"
    FAILED+=("wincheck (target missing)")
    return
  fi
  # ring (rustls, ADR-0008) compiles C for the target, and the Mac has no MSVC headers or lib.exe.
  # Nothing is linked here, so: ring's own no-libc switch, an empty stdlib.h (ring includes it for
  # an intrinsic clang knows anyway) and rust-lld's lib.exe mode. The real Windows build is untouched.
  local shim="$ROOT/host/target/wincheck-shim" lld
  lld="$(ls "$(rustc --print sysroot)"/lib/rustlib/*/bin/rust-lld | head -1)"
  mkdir -p "$shim" && : > "$shim/stdlib.h"
  printf '#!/bin/sh\nexec "%s" -flavor link /lib "$@"\n' "$lld" > "$shim/lib.sh" && chmod +x "$shim/lib.sh"
  export AR_x86_64_pc_windows_msvc="$shim/lib.sh"
  export CFLAGS_x86_64_pc_windows_msvc="-DRING_CORE_NOSTDLIBINC -isystem $shim"
  run_in "$ROOT/host" "cargo check (windows)" cargo check -q -p mosaic-agent --target x86_64-pc-windows-msvc
  run_in "$ROOT/host" "cargo clippy (windows)" cargo clippy -q -p mosaic-agent --target x86_64-pc-windows-msvc -- -D warnings
}

check_mac() {
  section "mac-client (Swift)"
  if [[ "$(uname)" != "Darwin" ]]; then echo "not macOS; skipping (CI covers it)"; return; fi
  run_in "$ROOT/mac-client" "swift build" swift build
  run_in "$ROOT/mac-client" "swift test" swift test
}

case "$WHAT" in
  all)
    check_protocol; check_host
    if rustup target list --installed 2>/dev/null | grep -q x86_64-pc-windows-msvc; then check_wincheck; fi
    check_mac ;;
  protocol) check_protocol ;;
  host) check_host ;;
  wincheck) check_wincheck ;;
  mac) check_mac ;;
  *) echo "usage: $0 [all|host|wincheck|mac|protocol]"; exit 2 ;;
esac

echo
if ((${#FAILED[@]})); then
  printf '\033[31mFAILED:\033[0m %s\n' "${FAILED[@]}"
  exit 1
fi
printf '\033[32mall checks passed\033[0m\n'
