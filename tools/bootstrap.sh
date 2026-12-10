#!/usr/bin/env bash
# One-time setup on the Mac, from the repo root:  ./tools/bootstrap.sh
# Safe to re-run.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

say() { printf '\033[1m%s\033[0m\n' "$*"; }

if [[ ! -d .git ]]; then
  say "git init"
  git init -q -b main
fi

add_submodule() {
  local url="$1" path="$2" tag="${3:-}"
  if [[ -d "$path/.git" || -f "$path/.git" ]]; then
    echo "have $path"
  else
    say "submodule $path"
    git submodule add --depth 1 "$url" "$path"
    if [[ -n "$tag" ]]; then
      git -C "$path" fetch -q --depth 1 origin tag "$tag" && git -C "$path" checkout -q "$tag" && git add "$path"
    fi
  fi
}
# Read-only references. Our changes go in patches/ (see patches/README.md).
# The streamer, pinned to the release Mosaic Host ships (ADR-0007).
add_submodule https://github.com/Nonary/Vibepollo.git vendor/vibepollo 2.18.9
add_submodule https://github.com/moonlight-stream/moonlight-common-c.git vendor/moonlight-common-c
add_submodule https://github.com/moonlight-stream/moonlight-ios.git vendor/moonlight-ios
# moonlight-common-c's own enet and nanors, compiled into the Mac client (ADR-0006).
git submodule update --init --recursive vendor/moonlight-common-c

say "toolchains"
command -v cargo >/dev/null || echo "  install Rust: https://rustup.rs"
if command -v rustup >/dev/null; then
  rustup component add clippy rustfmt >/dev/null
  rustup target add x86_64-pc-windows-msvc >/dev/null && echo "  windows target ok (./tools/check.sh wincheck)"
fi
command -v swift >/dev/null || echo "  install Xcode (or the Command Line Tools) for swift"
if [[ "$(uname)" == "Darwin" ]]; then
  # Crypto for moonlight-common-c (ADR-0006).
  if command -v brew >/dev/null; then brew list openssl@3 >/dev/null 2>&1 || brew install openssl@3
  else echo "  install Homebrew, then: brew install openssl@3"; fi
fi

[[ -f tools/win.env ]] || { cp tools/win.env.example tools/win.env; echo "  created tools/win.env; edit it"; }
chmod +x tools/*.sh

if [[ -z "$(git log --oneline -1 2>/dev/null)" ]]; then
  git add -A
  git commit -q -m "Scaffold Mosaic" && say "initial commit"
fi

say "next"
echo "  1. ./tools/check.sh"
echo "  2. docs/windows-setup.md on the Windows box, then: git remote add win <ssh-url-of-WIN_REPO>"
echo "  3. docs/MILESTONES.md -> start at M1"
