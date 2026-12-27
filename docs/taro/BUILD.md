# 构建 OnePlus ACE Pro (taro) 镜像

本文所有命令均以仓库根目录为工作目录。构建只依赖仓库内 `prebuilt/` 与 `stock/`（以及系统上安装的 Rust/NDK 工具链），不访问网络、不读取本机绝对路径。

## 1. 依赖

- Rust 1.100（`rust-toolchain.toml` 指定）；`rustup target add aarch64-linux-android`。
- 交叉编译 `skyward` / `skyward-system-init` 需要 Android NDK r29（或兼容版本）及 `cargo-ndk`。本机（Android host 环境）自带目标为 `aarch64-linux-android` 的 Rust 时可以直接 `cargo build --release`。
- 打包脚本需要 `zstd`（解压 `stock/los23-recovery-stock.img.zst`）、`sha256sum`（或 `shasum`）、`bash`。
- 仅 `cargo test` 不需要 NDK；`skyward-pack` 可在 host（x86_64 或 aarch64）上运行。

## 2. 构建二进制

### 2.1 PC 交叉编译（推荐）

```sh
# 打包器（host 可执行）
cargo build --release -p skyward-pack

# recovery 主程序（arm64 Android）
cargo ndk -t arm64-v8a --platform 30 build --release -p skyward

# 第二系统首个程序：静态链接，输出到 target/system-init
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo ndk -t arm64-v8a --platform 30 build --release -p skyward-system-init \
  --target-dir target/system-init
```

构建后二进制位置：
- `target/aarch64-linux-android/release/skyward`
- `target/release/skyward-pack`
- `target/system-init/aarch64-linux-android/release/system-init`

### 2.2 Android 本机直接构建（可选）

当 Rust 的 host 目标就是 `aarch64-linux-android`（例如在设备上的 Termux/Android 工具链中）时，不需要 NDK 交叉编译：

```sh
cargo build --release --offline
```

输出在 `target/release/skyward`、`target/release/skyward-pack`、`target/release/system-init`。`scripts/build-taro.sh` 会自动识别这两套路径，也可用 `TARO_SKYWARD_BIN` / `TARO_PACK_BIN` / `TARO_SYSTEM_INIT_BIN` 显式指定。

## 3. 构建镜像

仓库根执行：

```sh
bash scripts/build-taro.sh
```

默认输出 `out/skyward-taro-v0.1.0.img`（104,857,600 字节，与 recovery 分区大小一致），并打印大小与 SHA-256。脚本会：

1. 解压 `stock/los23-recovery-stock.img.zst` 到临时目录（或直接使用已解压的 `stock/los23-recovery-stock.img`），校验压缩与解压后的 SHA-256：
   - 压缩文件：`334796d693fd5f7b32ed01da02d71a876195b5a75f6a013c96c1f358b62347fb`
   - 解压后：`28ea5633b94752b84e4760a06ae5a50d39c7db4ae084f28673bd71c3a1e55cf9`
2. 校验 `prebuilt/SHA256SUMS` 中全部 45 个预置库；
3. 调用 `skyward-pack recovery`，传入与开发迭代 v34 相同的参数：
   - `--config devices/taro.toml`；`--font resources/fonts/MiSansVF.ttf`；`--mono resources/fonts/KirkMono-Regular.ttf`；`--mono-license resources/fonts/KirkMono-OFL.txt`；
   - 12 个 `runtime-libs`；7 个 bundle18 的 `--library` 与 `--vndk-library`；`bundle18-extra/libc++.so`；
   - 21 个 `hidl-a37/lib/*.so` 作为 `--hidl-library`；
   - `vndk32/libbase.so`、`vndk32/libprocessgroup.so` 作为 `--vndk32-library`；
   - `openssl/libcrypto.so`、`openssl/libssl.so` 作为 `--openssl`；
   - `--stock` 指向校验后的 LOS23 基底镜像。

> 说明：脚本 shebang 为 `#!/usr/bin/env bash`，在常见 PC 上也可直接 `./scripts/build-taro.sh`；在 Android 本机等没有 `/usr/bin/env` 的环境请按上面写法用 `bash` 启动。

可用环境变量：

| 变量 | 作用 |
| --- | --- |
| `TARO_OUT` 或第一个参数 | 输出路径（默认 `out/skyward-taro-v0.1.0.img`） |
| `TARO_STOCK_IMG` | 已解压的 stock 镜像路径 |
| `TARO_STOCK_ZST` | 压缩 stock 路径（默认 `stock/los23-recovery-stock.img.zst`） |
| `TARO_PREBUILT_DIR` | 预置库目录（默认 `prebuilt`） |
| `TARO_SKYWARD_BIN` / `TARO_PACK_BIN` / `TARO_SYSTEM_INIT_BIN` | 指定已构建二进制 |

例：

```sh
TARO_OUT=out/skyward-taro-v0.1.0.img ./scripts/build-taro.sh
```

## 4. 校验与测试

### 4.1 宿主测试

```sh
cargo test --offline -p skyward-config -p skyward-info -p skyward-ui
cargo test --offline -p skyward-binder -p skyward-programs -p skyward-sys -p skyward-crypto
cargo test --offline -p skyward
```

预期：前两组全部通过；`skyward` 的宿主测试有 3 个依赖真机 loop/wipe 的 `on_the_phone` 用例在宿主上失败（`partwork` 1 个、`wipe` 2 个），属于环境依赖而不是回归；在真机 Skyward 环境中运行 `cargo ndk ... test ... on_the_phone` 可通过。

### 4.2 镜像检查

```sh
sha256sum out/skyward-taro-v0.1.0.img
target/release/skyward-pack list out/skyward-taro-v0.1.0.img | head
target/release/skyward-pack cat out/skyward-taro-v0.1.0.img skyward/device.toml | diff - devices/taro.toml
```

`skyward-pack list` 应列出 670 余行条目，包含 `skyward/hidl/a37/lib/` 的 21 个库以及 `skyward/vndk32/lib/libbase.so`、`libprocessgroup.so`；`skyward/device.toml` 应与仓库内 `devices/taro.toml` 一致。

## 5. 生成 Release 资产

保持仓库内 `out/` 不提交（`.gitignore` 已忽略）。发布时把镜像复制到 Release 附件目录，并写 `SHA256SUMS`：

```sh
mkdir -p out/release
cp out/skyward-taro-v0.1.0.img out/release/
(cd out/release && sha256sum skyward-taro-v0.1.0.img > SHA256SUMS)
```

在 GitHub 创建 Release（tag 使用 `taro-v0.1.0`，避免与上游 `v0.1.0` 标签冲突），上传 `skyward-taro-v0.1.0.img`、`SHA256SUMS` 与 release notes。刷入/回滚步骤见 [TARO-PORT.md](../../TARO-PORT.md)。
