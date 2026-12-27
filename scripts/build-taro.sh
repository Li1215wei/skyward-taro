#!/usr/bin/env bash
# Build the Skyward recovery image for OnePlus ACE Pro (PGP110 / taro).
# Usage: bash scripts/build-taro.sh [output.img]   (or ./scripts/build-taro.sh on a host that has /usr/bin/env)
# Run from anywhere inside the repository; all defaults are relative to the repo root.
#
# Prerequisite binaries (build these first; see docs/taro/BUILD.md):
#   target/release/skyward-pack                    (host packer)
#   target/aarch64-linux-android/release/skyward  (cross build on a PC)   or target/release/skyward
#   target/system-init/aarch64-linux-android/release/system-init          (or target/system-init/release/system-init)
# Optional environment overrides:
#   TARO_SKYWARD_BIN  TARO_PACK_BIN  TARO_SYSTEM_INIT_BIN
#   TARO_STOCK_IMG    TARO_STOCK_ZST TARO_PREBUILT_DIR    TARO_OUT
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

OUT="${1:-${TARO_OUT:-out/skyward-taro-v0.1.0.img}}"
PREBUILT="${TARO_PREBUILT_DIR:-prebuilt}"
STOCK_ZST="${TARO_STOCK_ZST:-stock/los23-recovery-stock.img.zst}"
STOCK_IMG="${TARO_STOCK_IMG:-}"

STOCK_SHA="28ea5633b94752b84e4760a06ae5a50d39c7db4ae084f28673bd71c3a1e55cf9"
STOCK_ZST_SHA="334796d693fd5f7b32ed01da02d71a876195b5a75f6a013c96c1f358b62347fb"

die() { echo "build-taro: $*" >&2; exit 1; }

hash_file() {
  local path="$1" line
  if command -v sha256sum >/dev/null 2>&1; then
    line="$(sha256sum "$path")"
  elif command -v shasum >/dev/null 2>&1; then
    line="$(shasum -a 256 "$path")"
  else
    die "sha256sum or shasum is required to verify input hashes"
  fi
  printf "%s\n" "${line%% *}"
}

verify_sha() {
  local path="$1" expected="$2" label="$3" got
  got="$(hash_file "$path")"
  if [ "$got" != "$expected" ]; then
    die "${label}: expected SHA-256 ${expected}, got ${got} (${path})"
  fi
}

pick_bin() {
  local candidate
  for candidate in "$@"; do
    if [ -x "$candidate" ]; then printf "%s\n" "$candidate"; return 0; fi
  done
  return 1
}

if [ -z "$STOCK_IMG" ]; then
  if [ -f stock/los23-recovery-stock.img ]; then
    STOCK_IMG="stock/los23-recovery-stock.img"
  else
    [ -f "$STOCK_ZST" ] || die "missing stock base: $STOCK_ZST"
    command -v zstd >/dev/null 2>&1 || die "zstd is required to unpack $STOCK_ZST"
    verify_sha "$STOCK_ZST" "$STOCK_ZST_SHA" "compressed stock"
    TMP_STOCK="$(mktemp -d "${TMPDIR:-/tmp}/skyward-taro-stock.XXXXXX")"
    cleanup() { rm -rf "$TMP_STOCK"; }
    trap cleanup EXIT
    zstd -d -q -c "$STOCK_ZST" > "$TMP_STOCK/los23-recovery-stock.img"
    STOCK_IMG="$TMP_STOCK/los23-recovery-stock.img"
  fi
fi
verify_sha "$STOCK_IMG" "$STOCK_SHA" "stock recovery image"

if [ "$PREBUILT" = "prebuilt" ] && [ -f prebuilt/SHA256SUMS ]; then
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c --quiet prebuilt/SHA256SUMS || die "prebuilt/SHA256SUMS verification failed"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 -c prebuilt/SHA256SUMS >/dev/null || die "prebuilt/SHA256SUMS verification failed"
  fi
fi

if [ -z "${TARO_SKYWARD_BIN:-}" ]; then
  TARO_SKYWARD_BIN="$(pick_bin target/aarch64-linux-android/release/skyward target/release/skyward)" || die "skyward binary not found; build it first (see docs/taro/BUILD.md)"
fi
if [ -z "${TARO_PACK_BIN:-}" ]; then
  TARO_PACK_BIN="$(pick_bin target/release/skyward-pack target/aarch64-linux-android/release/skyward-pack)" || die "skyward-pack binary not found; build it first (see docs/taro/BUILD.md)"
fi
if [ -z "${TARO_SYSTEM_INIT_BIN:-}" ]; then
  TARO_SYSTEM_INIT_BIN="$(pick_bin target/system-init/aarch64-linux-android/release/system-init target/system-init/release/system-init target/release/system-init)" || die "system-init binary not found; build it first (see docs/taro/BUILD.md)"
fi
[ -x "$TARO_SKYWARD_BIN" ] || die "skyward binary is not executable: $TARO_SKYWARD_BIN"
[ -x "$TARO_PACK_BIN" ] || die "skyward-pack binary is not executable: $TARO_PACK_BIN"
[ -x "$TARO_SYSTEM_INIT_BIN" ] || die "system-init binary is not executable: $TARO_SYSTEM_INIT_BIN"
[ -f devices/taro.toml ] || die "missing devices/taro.toml"

RUNTIME_LIBS=(
  libhardware
  libion
  libdmabufheap
  libvndksupport
  libdl_android
  libxml2
  libcurl
  libhardware_legacy
  libnetutils
  android.system.suspend-V1-ndk
  libaconfig_storage_read_api_cc
  server_configurable_flags
)

LIB_ARGS=()
for L in "${RUNTIME_LIBS[@]}"; do
  LIB_ARGS+=(--library "$PREBUILT/runtime-libs/${L}.so")
done

VNDK_LIBS=(
  android.hardware.security.keymint-V1-ndk_platform
  android.hardware.security.secureclock-V1-ndk_platform
  android.hardware.security.sharedsecret-V1-ndk_platform
  android.system.keystore2-V1-ndk_platform
  libandroidicu
  libicui18n
  libicuuc
)
VNDK_ARGS=()
for L in "${VNDK_LIBS[@]}"; do
  VNDK_ARGS+=(--library "$PREBUILT/bundle18/${L}.so")
  VNDK_ARGS+=(--vndk-library "$PREBUILT/bundle18/${L}.so")
done

LIB_ARGS+=(--library "$PREBUILT/bundle18-extra/libc++.so")

HIDL_LIBS=(
  libapexsupport.so
  libbase.so
  libbinder.so
  libbinder_ndk.so
  libc++.so
  libc.so
  libcgrouprc.so
  libcrypto.so
  libcutils.so
  libdl.so
  libdl_android.so
  libdmabufheap.so
  libhardware.so
  libhidlbase.so
  libion.so
  liblog.so
  libm.so
  libnetd_client.so
  libprocessgroup.so
  libutils.so
  libvndksupport.so
)
HIDL_ARGS=()
for L in "${HIDL_LIBS[@]}"; do
  HIDL_ARGS+=(--hidl-library "$PREBUILT/hidl-a37/lib/${L}")
done

mkdir -p "$(dirname "$OUT")"

"$TARO_PACK_BIN" recovery \
  --stock "$STOCK_IMG" \
  --binary "$TARO_SKYWARD_BIN" \
  --system-init "$TARO_SYSTEM_INIT_BIN" \
  --config devices/taro.toml \
  --font resources/fonts/MiSansVF.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  "${VNDK_ARGS[@]}" \
  "${LIB_ARGS[@]}" \
  "${HIDL_ARGS[@]}" \
  --vndk32-library "$PREBUILT/vndk32/libbase.so" \
  --vndk32-library "$PREBUILT/vndk32/libprocessgroup.so" \
  --openssl "$PREBUILT/openssl/libcrypto.so" \
  --openssl "$PREBUILT/openssl/libssl.so" \
  --out "$OUT"

echo "packed: $OUT"
echo "size: $(wc -c < "$OUT" | tr -d " ")"
echo "sha256: $(hash_file "$OUT")"
