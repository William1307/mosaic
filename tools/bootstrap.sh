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
  local url="$1" path="$2"
  if [[ -d "$path/.git" || -f "$path/.git" ]]; then
    echo "have $path"
  else
    say "submodule $path"
    git submodule add --depth 1 "$url" "$path"
  fi
}
# Read-only references. Our changes go in patches/ (see patches/README.md).
add_submodule https://github.com/ClassicOldSong/Apollo.git vendor/apollo
add_submodule https://github.com/moonlight-stream/moonlight-common-c.git vendor/moonlight-common-c
add_submodule https://github.com/moonlight-stream/moonlight-ios.git vendor/moonlight-ios

say "toolchains"
command -v cargo >/dev/null || echo "  install Rust: https://rustup.rs"
if command -v rustup >/dev/null; then
  rustup component add clippy rustfmt >/dev/null
  rustup target add x86_64-pc-windows-msvc >/dev/null && echo "  windows target ok (./tools/check.sh wincheck)"
fi
command -v swift >/dev/null || echo "  install Xcode (or the Command Line Tools) for swift"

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
