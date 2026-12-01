#!/bin/bash
# build — build the FBNeo libretro core the cartridge ships, with The Cabinet's SOCD patch.
#
# Usage:
#   core/build.sh OUT_DIR
#
# Fetches libretro/FBNeo at the frozen revision, checks the SOCD rule (core/socd_test.cpp must
# fail on the stock header and pass once core/socd-neutral.patch is applied), then builds
# fbneo_libretro for this machine into OUT_DIR. On Windows, run it from an MSYS2 MINGW64 shell.
#
# FBNEO_WORK sets the checkout folder (default target/fbneo); JOBS sets make's job count.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REV=6bb3167a044e19e7106a5110d5531aa9c6afa96f
VERSION=6bb3167-cabinet1
DATE=260918

OUT="${1:?usage: core/build.sh OUT_DIR}"
WORK="${FBNEO_WORK:-$ROOT/target/fbneo}"
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)}"

mkdir -p "$OUT" "$WORK"
OUT="$(cd "$OUT" && pwd)"

if [ ! -d "$WORK/.git" ]; then
  git -C "$WORK" init -q
  git -C "$WORK" remote add origin https://github.com/libretro/FBNeo.git
fi
git -C "$WORK" -c core.autocrlf=false fetch -q --depth 1 origin "$REV"
git -C "$WORK" -c core.autocrlf=false checkout -q --force FETCH_HEAD
git -C "$WORK" clean -qfdx

HEADERS="$WORK/src/burn/devices"
c++ -std=c++11 -I "$HEADERS" "$ROOT/core/socd_test.cpp" -o "$WORK/socd_test_stock"
if "$WORK/socd_test_stock" >/dev/null; then
  echo "the stock core already passes the SOCD test; check the revision and the test" >&2
  exit 1
fi
git -C "$WORK" apply "$ROOT/core/socd-neutral.patch"
c++ -std=c++11 -I "$HEADERS" "$ROOT/core/socd_test.cpp" -o "$WORK/socd_test"
"$WORK/socd_test"

make -C "$WORK/src/burner/libretro" generate-files
make -C "$WORK/src/burner/libretro" -j"$JOBS" GIT_VERSION="$VERSION" GIT_DATE="$DATE"

built=""
for name in fbneo_libretro.dylib fbneo_libretro.so fbneo_libretro.dll; do
  if [ -f "$WORK/src/burner/libretro/$name" ]; then
    built="$name"
    cp "$WORK/src/burner/libretro/$name" "$OUT/$name"
  fi
done
if [ -z "$built" ]; then
  echo "no fbneo_libretro library was built" >&2
  exit 1
fi
echo "built $OUT/$built"
