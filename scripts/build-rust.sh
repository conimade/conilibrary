#!/usr/bin/env bash
# Cross-compile the Rust core (vplib-ffi) for Android ABIs with cargo-ndk.
# Usage:
#   ./scripts/build-rust.sh                 # arm64-v8a + armeabi-v7a (release)
#   ./scripts/build-rust.sh arm64-v8a       # only arm64-v8a
#   ./scripts/build-rust.sh --debug         # debug profile
# Produces app/src/main/jniLibs/<abi>/librust_core.so and warns when a
# shared library exceeds the 10 MB size threshold.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
RUST_DIR="$REPO_ROOT/rust-core"
JNI_DIR="$REPO_ROOT/app/src/main/jniLibs"
CRATE="vplib-ffi"
ARTIFACT_NAME="libvplib_ffi.so"
OUTPUT_NAME="librust_core.so"
ANDROID_API=26
SIZE_WARN_BYTES=$((10 * 1024 * 1024))

usage() {
  cat <<'EOF'
Usage: build-rust.sh [options] [abi ...]

Options:
  --release        Build optimized release libraries (default)
  --debug          Build debug libraries
  -h, --help       Show this help

ABIs (default: arm64-v8a armeabi-v7a):
  arm64-v8a        Primary target (aarch64-linux-android)
  armeabi-v7a      Secondary target (armv7-linux-androideabi)

Environment:
  ANDROID_NDK_HOME / ANDROID_NDK_ROOT  Android NDK path
  ANDROID_HOME     Android SDK path (newest installed NDK is used)
EOF
}

PROFILE="release"
TARGETS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --release) PROFILE="release"; shift ;;
    --debug)   PROFILE="debug"; shift ;;
    -h|--help) usage; exit 0 ;;
    arm64-v8a|armeabi-v7a) TARGETS+=("$1"); shift ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done
if [[ ${#TARGETS[@]} -eq 0 ]]; then
  TARGETS=(arm64-v8a armeabi-v7a)
fi

declare -A ABI_TO_RUST_TARGET=(
  [arm64-v8a]=aarch64-linux-android
  [armeabi-v7a]=armv7-linux-androideabi
)

resolve_ndk() {
  local candidates=()
  [[ -n "${ANDROID_NDK_HOME:-}" ]] && candidates+=("$ANDROID_NDK_HOME")
  [[ -n "${ANDROID_NDK_ROOT:-}" ]] && candidates+=("$ANDROID_NDK_ROOT")
  local sdk
  for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}"; do
    [[ -n "$sdk" && -d "$sdk/ndk" ]] || continue
    local d
    while IFS= read -r d; do
      [[ -n "$d" ]] && candidates+=("$d")
    done < <(find "$sdk/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V -r)
  done
  local c
  for c in "${candidates[@]}"; do
    if [[ -d "$c/toolchains/llvm/prebuilt" && -f "$c/source.properties" ]]; then
      (cd "$c" && pwd)
      return 0
    fi
  done
  return 1
}

file_size() {
  if stat -c %s "$1" >/dev/null 2>&1; then
    stat -c %s "$1"
  else
    wc -c < "$1" | tr -d '[:space:]'
  fi
}

echo "[build-rust] Repo root : $REPO_ROOT"
echo "[build-rust] ABIs      : ${TARGETS[*]}"
echo "[build-rust] Profile   : $PROFILE"

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found in PATH. Install the Rust toolchain first." >&2
  exit 1
fi
if ! cargo ndk --version >/dev/null 2>&1; then
  echo "error: cargo-ndk subcommand not found. Install it with: cargo install cargo-ndk --locked" >&2
  exit 1
fi

NDK_PATH="$(resolve_ndk || true)"
if [[ -z "$NDK_PATH" ]]; then
  echo "error: Android NDK not found. Set ANDROID_NDK_HOME (or ANDROID_HOME) to a valid NDK installation." >&2
  exit 1
fi
export ANDROID_NDK_HOME="$NDK_PATH"
echo "[build-rust] NDK       : $NDK_PATH"

# Ensure the Rust Android targets are installed.
if command -v rustup >/dev/null 2>&1; then
  installed="$(rustup target list --installed)"
  for abi in "${TARGETS[@]}"; do
    triple="${ABI_TO_RUST_TARGET[$abi]}"
    if ! grep -qx "$triple" <<<"$installed"; then
      echo "[build-rust] Installing Rust target $triple ..."
      rustup target add "$triple"
    fi
  done
fi

mkdir -p "$JNI_DIR"

cargo_args=(ndk --platform "$ANDROID_API")
for abi in "${TARGETS[@]}"; do
  cargo_args+=(-t "$abi")
done
cargo_args+=(-o "$JNI_DIR" build -p "$CRATE")
[[ "$PROFILE" == "release" ]] && cargo_args+=(--release)

echo "[build-rust] Running: cargo ${cargo_args[*]}"
(cd "$RUST_DIR" && cargo "${cargo_args[@]}")

failed=0
for abi in "${TARGETS[@]}"; do
  abi_dir="$JNI_DIR/$abi"
  src="$abi_dir/$ARTIFACT_NAME"
  dst="$abi_dir/$OUTPUT_NAME"
  if [[ ! -f "$src" ]]; then
    echo "error: expected artifact not found: $src" >&2
    failed=1
    continue
  fi
  mv -f "$src" "$dst"
  size="$(file_size "$dst")"
  size_mb="$(awk -v s="$size" 'BEGIN { printf "%.2f", s / 1048576 }')"
  if (( size > SIZE_WARN_BYTES )); then
    echo "WARNING: $dst size ${size_mb} MB exceeds the 10 MB warning threshold" >&2
  fi
  echo "[build-rust] OK $abi -> $dst (${size_mb} MB)"
done

if [[ "$failed" -ne 0 ]]; then
  exit 1
fi
echo "[build-rust] Done."
