#!/usr/bin/env sh
# Build RedHawk Phish: Rust hot-path library (phishcore), then the Go binary
# linked against it with cgo. Requires cargo (>= 1.78), go and a C compiler.
set -eu
cd "$(dirname "$0")"

for cmd in cargo go; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "$cmd is required to build redhawk-phish." >&2
    exit 1
  fi
done
CC="${CC:-cc}"
if ! command -v "$CC" >/dev/null 2>&1; then
  echo "C compiler '$CC' is required to build redhawk-phish." >&2
  exit 1
fi

cargo build --release --manifest-path rust/Cargo.toml
mkdir -p build
CGO_ENABLED=1 CC="$CC" go build -o build/redhawk-phish .
echo "Built: $PWD/build/redhawk-phish"
