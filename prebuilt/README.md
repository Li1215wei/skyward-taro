# Prebuilt libraries

This directory holds the exact 64-bit Android shared libraries that `scripts/build-taro.sh` passes to
`skyward-pack recovery` for the OnePlus ACE Pro (taro) port. They are **not built from this repository**;
they are read-only copies of libraries found on the target Android 17 / ColorOS 17 installation and its
vendor interface. The packaging script adds them to the generated ramdisk at the paths and search order
described in `TARO-PORT.md`.

Do not rename or replace these files: the ELF `DT_NEEDED` names and the loader search order depend on
their exact basenames and contents.

## Layout

| Directory | Files | Purpose |
| --- | ---: | --- |
| `runtime-libs/` | 12 | Extra runtime libraries for vendor programs started from the recovery ramdisk (libcurl, libxml2, libhardware_legacy, libnetutils, libhardware/libion/libdmabufheap, suspend/aconfig helpers, ...). Passed via `--library`. |
| `bundle18/` | 7 | Platform/VNDK keymint/keyguard/ICU libraries. Passed twice as `--library` (ramdisk `/system/lib64`) and `--vndk-library` (ramdisk `/skyward/vndk` fallback). |
| `bundle18-extra/` | 1 | `libc++.so` used to replace the ramdisk copy under `/system/lib64`. |
| `hidl-a37/lib/` | 21 | Android 17 HAL/runtime libraries for the phone's A17 `servicemanager`, keymint and vendor HAL programs. Placed at `/skyward/hidl/a37/lib`. Originally copied read-only from the installed system's `/system/lib64` and `/system/lib64/bootstrap`. |
| `vndk32/` | 2 | `libbase.so` (non-template `android::base::Trim` / `Dirname`) and `libprocessgroup.so` (`WriteStringToFd`) from the Android 12 / VNDK 32 runtime set; placed at `/skyward/vndk32/lib` for old vendor programs and `init.qti.qcv.sh`. |
| `openssl/` | 2 | Older OpenSSL `libcrypto.so` and `libssl.so` needed by `wpa_supplicant` (`CBS_init`, `sk_dup`). Passed via `--openssl`, written to `/system/lib64/openssl`. |

All files are covered by `prebuilt/SHA256SUMS` (paths relative to the repository root). Verify from the
repository root with:

```sh
sha256sum -c prebuilt/SHA256SUMS
```

## Provenance and licensing

* Every file is a verbatim binary copied from the target device's installed Android 17 / ColorOS 17
  userland or its VNDK/APEX library set, except that the Android 12 / VNDK 32 `libbase.so` and
  `libprocessgroup.so` come from the `com.android.vndk.v32` runtime set.
* These binaries are not authored by Skyward or by this port. Their copyright and license terms belong
  to their upstream projects (AOSP, LLVM libc++, ICU, OpenSSL and other Android components). Keep this
  notice with any redistribution and check the upstream licenses if you republish them.
* The SHA-256 manifest here is generated from the exact files used to produce the v0.1.0 image; the old
  host-specific checksum notes with absolute paths are intentionally not included.
