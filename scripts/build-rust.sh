#!/usr/bin/env bash
# Cross-compile the Rust core (vplib-ffi) for Android ABIs with cargo-ndk.
#
# Usage:
#   ./scripts/build-rust.sh                 # both components, arm64-v8a (release)
#   ./scripts/build-rust.sh --debug
#   ./scripts/build-rust.sh --component reader
#
# Outputs:
#   app-library/src/main/jniLibs/<abi>/libvplib_library.so  (--features library)
#   app-reader/src/main/jniLibs/<abi>/libvplib_reader.so    (--features reader)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
RUST_DIR="$REPO_ROOT/rust-core"
CRATE="vplib-ffi"
ARTIFACT_NAME="libvplib_ffi.so"
ANDROID_API=26
SIZE_WARN_BYTES=$((10 * 1024 * 1024))

usage() {
  cat <<'EOF'
Usage: build-rust.sh [options]

Options:
  --release             Build optimized release libraries (default)
  --debug               Build debug libraries
  --component <name>    library | reader | all (default: all)
  -h, --help            Show this help

Environment:
  ANDROID_NDK_HOME / ANDROID_NDK_ROOT  Android NDK path
  ANDROID_HOME     Android SDK path (newest installed NDK is used)
EOF
}

PROFILE="release"
COMPONENT="all"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --release) PROFILE="release"; shift ;;
    --debug)   PROFILE="debug"; shift ;;
    --component)
      COMPONENT="${2:-}"
      [[ "$COMPONENT" == "library" || "$COMPONENT" == "reader" || "$COMPONENT" == "all" ]] || {
        echo "error: invalid --component: $COMPONENT" >&2; usage >&2; exit 2; }
      shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

ABIS=(arm64-v8a)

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
echo "[build-rust] ABIs      : ${ABIS[*]}"
echo "[build-rust] Component : $COMPONENT"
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

if command -v rustup >/dev/null 2>&1; then
  installed="$(rustup target list --installed)"
  if ! grep -qx "aarch64-linux-android" <<<"$installed"; then
    echo "[build-rust] Installing Rust target aarch64-linux-android ..."
    rustup target add aarch64-linux-android
  fi
fi

components=()
if [[ "$COMPONENT" == "all" ]]; then
  components=(library reader)
else
  components=("$COMPONENT")
fi

failed=0
for name in "${components[@]}"; do
  case "$name" in
    library)
      feature="library"
      output_name="libvplib_library.so"
      jni_dir="$REPO_ROOT/app-library/src/main/jniLibs"
      ;;
    reader)
      feature="reader"
      output_name="libvplib_reader.so"
      jni_dir="$REPO_ROOT/app-reader/src/main/jniLibs"
      ;;
  esac
  mkdir -p "$jni_dir"

  cargo_args=(ndk --platform "$ANDROID_API")
  for abi in "${ABIS[@]}"; do
    cargo_args+=(-t "$abi")
  done
  cargo_args+=(-o "$jni_dir" build -p "$CRATE" --no-default-features --features "$feature")
  [[ "$PROFILE" == "release" ]] && cargo_args+=(--release)

  echo "[build-rust] Running: cargo ${cargo_args[*]}"
  (cd "$RUST_DIR" && cargo "${cargo_args[@]}")

  for abi in "${ABIS[@]}"; do
    abi_dir="$jni_dir/$abi"
    src="$abi_dir/$ARTIFACT_NAME"
    dst="$abi_dir/$output_name"
    if [[ ! -f "$src" ]]; then
      echo "error: expected artifact not found: $src" >&2
      failed=1
      continue
    fi
    mv -f "$src" "$dst"
    case "$abi" in
      arm64-v8a) triple="aarch64-linux-android" ;;
      *) triple="" ;;
    esac
    if [[ -n "$triple" ]]; then
      prebuilt_dir="$(find "$NDK_PATH/toolchains/llvm/prebuilt" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
      cpp_shared="$prebuilt_dir/sysroot/usr/lib/$triple/libc++_shared.so"
      if [[ ! -f "$cpp_shared" ]]; then
        echo "error: NDK shared C++ runtime not found: $cpp_shared" >&2
        failed=1
        continue
      fi
      cp -f "$cpp_shared" "$abi_dir/libc++_shared.so"
    fi
    size="$(file_size "$dst")"
    size_mb="$(awk -v s="$size" 'BEGIN { printf "%.2f", s / 1048576 }')"
    if (( size > SIZE_WARN_BYTES )); then
      echo "WARNING: $dst size ${size_mb} MB exceeds the 10 MB warning threshold" >&2
    fi
    echo "[build-rust] OK $name $abi -> $dst (${size_mb} MB)"
  done
done

if [[ "$failed" -ne 0 ]]; then
  exit 1
fi
echo "[build-rust] Done."
