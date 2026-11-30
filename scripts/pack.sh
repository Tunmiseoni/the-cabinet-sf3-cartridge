#!/bin/bash
# pack — build the SF3 cartridge (.cart) from cartridge.toml and the sf3-cart binaries.
#
# Usage:
#   scripts/pack.sh --bins DIR [--out FILE] [--key SECRET] [--min-cabinet VERSION]
#   scripts/pack.sh --host-only [--out FILE] [--key SECRET] [--min-cabinet VERSION]
#
# --bins DIR       a folder holding the release binaries at
#                    macos-aarch64/sf3-cart, linux-x86_64/sf3-cart, windows-x86_64/sf3-cart.exe
#                  (the layout the release workflow downloads its build artifacts into).
# --host-only      build sf3-cart for this machine only and fill the other platforms with
#                  placeholders. For local testing: the result runs on this platform only.
# --key SECRET     sign with this cartridge publisher key (Minisign secret key). An encrypted key
#                  takes its password from CABINET_PACK_KEY_PASSWORD. Without a key the cartridge
#                  is unsigned.
# --min-cabinet V  override min_cabinet in the packed manifest (local testing against a dev build
#                  of The Cabinet that does not report 2.0.0 yet).
#
# cabinet-pack comes from $CABINET_PACK, else from PATH. Install it with:
#   cargo install --git https://github.com/Tunmiseoni/the-cabinet --rev <rev> cabinet-cartridge --bin cabinet-pack
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PLATFORMS=(macos-aarch64 linux-x86_64 windows-x86_64)

BINS=""
HOST_ONLY=0
OUT=""
KEY=""
MIN_CABINET=""

while [ $# -gt 0 ]; do
  case "$1" in
    --bins) BINS="$2"; shift 2 ;;
    --host-only) HOST_ONLY=1; shift ;;
    --out) OUT="$2"; shift 2 ;;
    --key) KEY="$2"; shift 2 ;;
    --min-cabinet) MIN_CABINET="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 1 ;;
  esac
done

if [ -z "$BINS" ] && [ "$HOST_ONLY" -eq 0 ]; then
  echo "pass --bins DIR or --host-only" >&2
  exit 1
fi

PACK="${CABINET_PACK:-$(command -v cabinet-pack || true)}"
if [ -z "$PACK" ]; then
  echo "cabinet-pack not found: set CABINET_PACK or put it on PATH" >&2
  exit 1
fi

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$ROOT/cartridge.toml" | head -n 1)"
OUT="${OUT:-$ROOT/sf3-$VERSION.cart}"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

cp "$ROOT/cartridge.toml" "$STAGE/cartridge.toml"
if [ -n "$MIN_CABINET" ]; then
  sed -i.bak "s/^min_cabinet *= *\".*\"/min_cabinet = \"$MIN_CABINET\"/" "$STAGE/cartridge.toml"
  rm -f "$STAGE/cartridge.toml.bak"
fi

binary_name() {
  case "$1" in
    windows-*) echo "sf3-cart.exe" ;;
    *) echo "sf3-cart" ;;
  esac
}

host_platform() {
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) echo "macos-aarch64" ;;
    Linux-x86_64) echo "linux-x86_64" ;;
    MINGW*-x86_64|MSYS*-x86_64|CYGWIN*-x86_64) echo "windows-x86_64" ;;
    *) echo "unsupported" ;;
  esac
}

if [ "$HOST_ONLY" -eq 1 ]; then
  HOST="$(host_platform)"
  if [ "$HOST" = "unsupported" ]; then
    echo "this machine is not one of the cartridge's platforms" >&2
    exit 1
  fi
  (cd "$ROOT" && cargo build --release -p sf3-cart)
  for platform in "${PLATFORMS[@]}"; do
    name="$(binary_name "$platform")"
    mkdir -p "$STAGE/files/$platform"
    if [ "$platform" = "$HOST" ]; then
      cp "$ROOT/target/release/$name" "$STAGE/files/$platform/$name"
    else
      printf 'placeholder: built with --host-only on %s\n' "$HOST" > "$STAGE/files/$platform/$name"
    fi
  done
  echo "warning: host-only pack; it runs on $HOST only" >&2
else
  for platform in "${PLATFORMS[@]}"; do
    name="$(binary_name "$platform")"
    if [ ! -f "$BINS/$platform/$name" ]; then
      echo "missing $BINS/$platform/$name" >&2
      exit 1
    fi
    mkdir -p "$STAGE/files/$platform"
    cp "$BINS/$platform/$name" "$STAGE/files/$platform/$name"
    chmod +x "$STAGE/files/$platform/$name"
  done
fi

if [ -n "$KEY" ]; then
  "$PACK" pack "$STAGE" --out "$OUT" --key "$KEY"
else
  "$PACK" pack "$STAGE" --out "$OUT"
fi
