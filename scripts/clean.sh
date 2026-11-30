#!/bin/bash
# clean — remove regenerable build output.
#
#   scripts/clean.sh          build artifacts (Rust target, packed .cart files)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

for arg in "$@"; do
  echo "unknown option: $arg" >&2
  exit 2
done

echo "==> build artifacts"
rm -rf target
rm -f ./*.cart
echo "removed target, *.cart"
