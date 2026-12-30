#!/usr/bin/env bash
# Release performance and packaging gate (T34).
#
# Runs, in order:
#   1. Rust workspace tests.
#   2. library_bench: 5,000 synthetic books L1 cold start <= 2.5 s and a
#      >10 MiB Chinese novel reader first page <= 150 ms.
#   3. Release arm64-v8a libvplib_library.so build, size <= 10 MB.
#   4. Android unit tests, including the Room migration / lossless data tests.
#   5. Signed installable Release APK build and signature verification.
#
# Signing: uses keystore.properties (gitignored) or VPLIB_RELEASE_* env vars
# when provided. Otherwise a local self-signed release keystore is generated
# under app-library/build/release-signing/ (gitignored build output).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
RUST_DIR="$REPO_ROOT/rust-core"
ANDROID_APP="$REPO_ROOT/app-library"
JNI_SO="$ANDROID_APP/src/main/jniLibs/arm64-v8a/libvplib_library.so"
RELEASE_APK="$ANDROID_APP/build/outputs/apk/release/app-library-release.apk"
MAX_SO_BYTES=$((10 * 1024 * 1024))

step() { printf '\n[release-check] == %s ==\n' "$*"; }
pass() { printf '[release-check] [PASS] %s\n' "$*"; }
fail() { printf '[release-check] [FAIL] %s\n' "$*" >&2; exit 1; }

to_native_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -m "$1"
  else
    printf '%s\n' "$1"
  fi
}

run_gradle() {
  if [[ -x "$REPO_ROOT/gradlew" ]]; then
    (cd "$REPO_ROOT" && ./gradlew "$@")
  else
    (cd "$REPO_ROOT" && bash ./gradlew "$@")
  fi
}

prop_value() {
  local file="$1" key="$2"
  sed -n "s/^[[:space:]]*${key}[[:space:]]*=[[:space:]]*//p" "$file" | tail -n1 | tr -d '\r'
}

resolve_store_path() {
  local raw="$1" base_dir="$2"
  if [[ "$raw" =~ ^[A-Za-z]:[\\/] ]]; then
    to_native_path "$raw"
  elif [[ "$raw" = /* ]]; then
    to_native_path "$raw"
  elif [[ -f "$REPO_ROOT/$raw" ]]; then
    to_native_path "$REPO_ROOT/$raw"
  elif [[ -f "$base_dir/$raw" ]]; then
    to_native_path "$base_dir/$raw"
  else
    to_native_path "$REPO_ROOT/$raw"
  fi
}

find_keytool() {
  if command -v keytool >/dev/null 2>&1; then
    command -v keytool
    return 0
  fi
  local cand dirs=()
  if [[ -n "${JAVA_HOME:-}" ]]; then
    dirs+=("$JAVA_HOME/bin")
  fi
  if command -v java >/dev/null 2>&1; then
    local java_home
    java_home="$(java -XshowSettings:properties -version 2>&1 |
      sed -n 's/.*java\.home = //p' | head -n1 | tr -d '\r')"
    if [[ -n "$java_home" ]]; then
      if command -v cygpath >/dev/null 2>&1; then
        java_home="$(cygpath -u "$java_home" 2>/dev/null || printf '%s' "$java_home")"
      fi
      dirs+=("$java_home/bin")
    fi
  fi
  for dir in "${dirs[@]}"; do
    for cand in "$dir/keytool" "$dir/keytool.exe"; do
      if [[ -x "$cand" ]]; then
        printf '%s\n' "$cand"
        return 0
      fi
    done
  done
  return 1
}

find_apksigner() {
  if command -v apksigner >/dev/null 2>&1; then
    command -v apksigner
    return 0
  fi
  local sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
  [[ -n "$sdk" ]] || return 1
  local sdk_dir="$sdk"
  if command -v cygpath >/dev/null 2>&1; then
    sdk_dir="$(cygpath -u "$sdk" 2>/dev/null || printf '%s' "$sdk")"
  fi
  local build_tools="$sdk_dir/build-tools"
  [[ -d "$build_tools" ]] || return 1
  local version_dir
  version_dir="$(find "$build_tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n1)"
  [[ -n "$version_dir" ]] || return 1
  for name in apksigner apksigner.bat apksigner.cmd; do
    if [[ -x "$version_dir/$name" || -f "$version_dir/$name" ]]; then
      printf '%s\n' "$version_dir/$name"
      return 0
    fi
  done
  return 1
}

# ---------------------------------------------------------------------------
# 1. Rust workspace tests
# ---------------------------------------------------------------------------
step "1/5 Rust workspace tests"
# Serialize tests so the 10 MB novel timing test is not skewed by parallel test load.
(cd "$RUST_DIR" && cargo test --workspace -- --test-threads=1) || fail "cargo test --workspace"
pass "Rust workspace tests"

# ---------------------------------------------------------------------------
# 2. 5,000-book L1 cold start + 10 MB novel first-page benchmark
# ---------------------------------------------------------------------------
step "2/5 Library benchmark (5,000 books + >10 MiB novel)"
bench_output=""
if ! bench_output="$(cd "$RUST_DIR" && cargo bench -p vplib-scene --bench library_bench 2>&1)"; then
  printf '%s\n' "$bench_output" >&2
  fail "library_bench exceeded a performance budget or failed to run"
fi
printf '%s\n' "$bench_output" | grep '^\[bench\]' || true
printf '%s\n' "$bench_output" | grep -Fq '[bench] [PASS] L1 cold start' ||
  fail "library_bench did not report a passing L1 cold-start check"
printf '%s\n' "$bench_output" | grep -Fq '[bench] [PASS] 10 MB novel first page' ||
  fail "library_bench did not report a passing 10 MB novel first-page check"
printf '%s\n' "$bench_output" | grep -Fq '[bench] [PASS] library_bench thresholds satisfied' ||
  fail "library_bench did not report passing thresholds"
pass "L1 cold start <= 2.5 s with 5,000 books and reader first page <= 150 ms for >10 MiB novel"

# ---------------------------------------------------------------------------
# 3. Release .so size
# ---------------------------------------------------------------------------
step "3/5 Release Rust core .so (<= 10 MB)"
(cd "$REPO_ROOT" && bash "$SCRIPT_DIR/build-rust.sh") || fail "release Rust core build failed"
[[ -f "$JNI_SO" ]] || fail "missing release shared library: app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so"
so_size="$(wc -c <"$JNI_SO" | tr -d '[:space:]')"
so_size_mb="$(awk -v bytes="$so_size" 'BEGIN { printf "%.2f", bytes / 1048576 }')"
if (( so_size > MAX_SO_BYTES )); then
  fail "release libvplib_library.so is ${so_size_mb} MB (${so_size} bytes), exceeds 10.00 MB"
fi
pass "release libvplib_library.so is ${so_size_mb} MB (${so_size} bytes) <= 10.00 MB"

# ---------------------------------------------------------------------------
# 4. Room migration and Android unit tests
# ---------------------------------------------------------------------------
step "4/5 Room migration and Android unit tests"
run_gradle testDebugUnitTest --console=plain || fail "./gradlew testDebugUnitTest"
pass "Room migration and Android unit tests (./gradlew testDebugUnitTest)"

# ---------------------------------------------------------------------------
# 5. Signed Release APK
# ---------------------------------------------------------------------------
step "5/5 Signed installable Release APK"

sign_store_file=""
sign_store_password=""
sign_key_alias=""
sign_key_password=""
signing_origin=""

if [[ -f "$REPO_ROOT/keystore.properties" ]]; then
  props_file="$REPO_ROOT/keystore.properties"
  sign_store_file="$(prop_value "$props_file" "storeFile")"
  sign_store_password="$(prop_value "$props_file" "storePassword")"
  sign_key_alias="$(prop_value "$props_file" "keyAlias")"
  sign_key_password="$(prop_value "$props_file" "keyPassword")"
  sign_store_file="$(resolve_store_path "$sign_store_file" "$REPO_ROOT")"
  signing_origin="keystore.properties"
elif [[ -n "${VPLIB_RELEASE_STORE_FILE:-}" && -n "${VPLIB_RELEASE_STORE_PASSWORD:-}" &&
  -n "${VPLIB_RELEASE_KEY_ALIAS:-}" && -n "${VPLIB_RELEASE_KEY_PASSWORD:-}" ]]; then
  sign_store_file="$(resolve_store_path "$VPLIB_RELEASE_STORE_FILE" "$REPO_ROOT")"
  sign_store_password="$VPLIB_RELEASE_STORE_PASSWORD"
  sign_key_alias="$VPLIB_RELEASE_KEY_ALIAS"
  sign_key_password="$VPLIB_RELEASE_KEY_PASSWORD"
  signing_origin="VPLIB_RELEASE_* environment"
else
  SIGN_DIR="$ANDROID_APP/build/release-signing"
  KEYSTORE_POSIX="$SIGN_DIR/vplib-release.jks"
  SIGN_PROPS="$SIGN_DIR/keystore.properties"
  if [[ ! -f "$KEYSTORE_POSIX" ]]; then
    mkdir -p "$SIGN_DIR"
    keytool_bin="$(find_keytool || true)"
    [[ -n "$keytool_bin" ]] ||
      fail "keytool not found; set JAVA_HOME or provide keystore.properties / VPLIB_RELEASE_* env vars for signing"
    generated_password="$(od -An -N18 -tx1 /dev/urandom | tr -d ' \n')"
    keytool_native_keystore="$(to_native_path "$KEYSTORE_POSIX")"
    (
      umask 077
      "$keytool_bin" -genkeypair \
        -keystore "$keytool_native_keystore" \
        -storetype PKCS12 \
        -alias vplib-release \
        -keyalg RSA \
        -keysize 2048 \
        -validity 10000 \
        -storepass "$generated_password" \
        -keypass "$generated_password" \
        -dname "CN=VPLib Local Release, OU=Release Check, O=VPLib, L=Local, S=Local, C=CN" \
        -noprompt >/dev/null
      {
        printf 'storeFile=%s\n' "$keytool_native_keystore"
        printf 'storePassword=%s\n' "$generated_password"
        printf 'keyAlias=vplib-release\n'
        printf 'keyPassword=%s\n' "$generated_password"
      } >"$SIGN_PROPS"
    )
  else
    [[ -f "$SIGN_PROPS" ]] ||
      fail "found app-library/build/release-signing/vplib-release.jks without keystore.properties; configure keystore.properties or VPLIB_RELEASE_* env vars"
  fi
  sign_store_file="$(resolve_store_path "$(prop_value "$SIGN_PROPS" "storeFile")" "$SIGN_DIR")"
  sign_store_password="$(prop_value "$SIGN_PROPS" "storePassword")"
  sign_key_alias="$(prop_value "$SIGN_PROPS" "keyAlias")"
  sign_key_password="$(prop_value "$SIGN_PROPS" "keyPassword")"
  signing_origin="local generated release keystore (app-library/build/release-signing)"
fi

[[ -n "$sign_store_file" && -n "$sign_store_password" && -n "$sign_key_alias" && -n "$sign_key_password" ]] ||
  fail "incomplete release signing configuration"

export VPLIB_RELEASE_STORE_FILE="$sign_store_file"
export VPLIB_RELEASE_STORE_PASSWORD="$sign_store_password"
export VPLIB_RELEASE_KEY_ALIAS="$sign_key_alias"
export VPLIB_RELEASE_KEY_PASSWORD="$sign_key_password"

run_gradle assembleRelease --console=plain || fail "./gradlew assembleRelease"
[[ -f "$RELEASE_APK" ]] ||
  fail "signed release APK not found at app-library/build/outputs/apk/release/app-library-release.apk"

APKSIGNER="$(find_apksigner || true)"
if [[ -n "$APKSIGNER" ]]; then
  apk_arg="$RELEASE_APK"
  if [[ "$APKSIGNER" == *.bat || "$APKSIGNER" == *.cmd ]]; then
    apk_arg="$(to_native_path "$RELEASE_APK")"
  fi
  "$APKSIGNER" verify --verbose "$apk_arg" >/dev/null 2>&1 ||
    fail "apksigner verification failed for app-release.apk"
else
  fail "apksigner not found (set ANDROID_HOME with build-tools) to verify the release APK signature"
fi

if command -v unzip >/dev/null 2>&1; then
  unzip -l "$RELEASE_APK" | grep -Fq 'lib/arm64-v8a/libvplib_library.so' ||
    fail "release APK does not contain lib/arm64-v8a/libvplib_library.so"
fi

apk_size="$(wc -c <"$RELEASE_APK" | tr -d '[:space:]')"
apk_size_mb="$(awk -v bytes="$apk_size" 'BEGIN { printf "%.2f", bytes / 1048576 }')"
pass "signed installable Release APK (${apk_size_mb} MB, signature verified, signing: ${signing_origin}) -> app-library/build/outputs/apk/release/app-library-release.apk"

printf '\n[release-check] [PASS] All release checks passed.\n'
