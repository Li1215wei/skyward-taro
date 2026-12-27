# Stock base image

`los23-recovery-stock.img.zst` is the LineageOS 23 recovery partition image for OnePlus ACE Pro (taro)
used as the base by `skyward-pack recovery`. It is zstd level 19 compressed because GitHub rejects single
files of 100 MiB or more.

| Item | Value |
| --- | --- |
| Compressed file | `stock/los23-recovery-stock.img.zst` |
| Compressed size | 13,457,837 bytes |
| Compressed SHA-256 | `334796d693fd5f7b32ed01da02d71a876195b5a75f6a013c96c1f358b62347fb` |
| Uncompressed name | `los23-recovery-stock.img` |
| Uncompressed size | 104,857,600 bytes (204,800 × 512-byte sectors) |
| Uncompressed SHA-256 | `28ea5633b94752b84e4760a06ae5a50d39c7db4ae084f28673bd71c3a1e55cf9` |

`scripts/build-taro.sh` automatically decompresses this file to a temporary directory and checks both
hashes before packaging. To inspect it manually:

```sh
sha256sum -c stock/SHA256SUMS
# from the repository root:
mkdir -p /tmp/skyward-taro-stock
zstd -d -c stock/los23-recovery-stock.img.zst > /tmp/skyward-taro-stock/los23-recovery-stock.img
echo "28ea5633b94752b84e4760a06ae5a50d39c7db4ae084f28673bd71c3a1e55cf9  /tmp/skyward-taro-stock/los23-recovery-stock.img" | sha256sum -c -
```

The original ColorOS 15 recovery image is **not** the build base (its ramdisk lacks the AIDL slot
services and uses older linker/libc++ copies). Its SHA-256 is recorded only for reference in
`devices/taro.toml`. This LineageOS 23 recovery image is an external third-party binary and is not
authored by Skyward or this port; review its origin and redistribution terms before republishing it.
