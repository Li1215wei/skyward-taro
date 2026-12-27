# NOTICE — 来源、修改与第三方组件

## 上游项目

本仓库是 **Skyward** 的社区非官方移植，只面向 OnePlus ACE Pro / PGP110（代号 `taro`）。

- 上游项目：Skyward — <https://github.com/kirklin/skyward>
- 基线版本：0.5.1（上游提交 `43ec6da19402cf344b966bbb8c85c04fd2ffdcad`）
- 上游许可证：GNU General Public License v3.0 or later（SPDX: `GPL-3.0-or-later`），全文见仓库根目录 `LICENSE`

本仓库不保留上游 git 提交历史，而是以初始提交发布（按发布者要求）；上游的 `LICENSE` 文件与版权声明按 GPL 要求原样保留。本仓库的修改同样以 GPL-3.0-or-later 发布。

## 本仓库的修改

主要修改发生在 2026 年 11–12 月，集中于在 Android 17 / ColorOS 17 的 OnePlus ACE Pro 上运行 Skyward recovery：

- 新增 `devices/taro.toml` 设备配置与 taro 的库/固件/服务列表；
- Android 17 servicemanager / KeyMint / Gatekeeper / VNDK32 库栈、APEX tmpfs 抽取与 SELinux permissive 启动路径；
- binder `SYST`/`RECO` 头标记兼容、HIDL `listByInterface` 探测、旧恢复服务适配；
- WLAN `qca6490`/`cnss` 固件与服务、校准目录权限、ADSP 拉起与电池读取容忍；
- UI 状态栏 inset 支持、震动频率回退、日志裁剪与日志机制修复；
- 移除上游 `.github/` 工作流（本版本不启用 CI）、新增构建脚本、预置库与压缩 stock 基底说明。

完整逐项说明见 `TARO-PORT.md` 与 `CHANGELOG.md`；源码改动全部位于 `crates/` 与 `devices/taro.toml`。

## 第三方二进制与材料

本仓库为可复现构建收录了以下非源代码材料，它们不因本仓库的 GPL 声明而改变各自原有的许可：

1. **`prebuilt/` 预置库（45 个 `.so`）**
   - 包括 Android 17 系统库（`hidl-a37/lib`、`runtime-libs`）、VNDK32 库、旧版 openssl 及 bundle 库；
   - 来源、分组与 SHA-256 见 `prebuilt/README.md` 与 `prebuilt/SHA256SUMS`；
   - 这些文件提取自目标设备已安装的 Android 17 / ColorOS 17 系统镜像，仅作为构建本机型 recovery 的链接/运行依赖；原版权归各自权利人所有。若需再分发到其它场景，请自行确认适用许可。
2. **`stock/los23-recovery-stock.img.zst`**
   - LineageOS 23 recovery 镜像的 zstd 压缩副本（解压后 104,857,600 字节）；
   - 用于 `skyward-pack` 作为 recovery 基底；压缩/解压 SHA-256 与说明见 `stock/README.md` 与 `stock/SHA256SUMS*`；
   - 不使用、不分发原厂 ColorOS recovery 镜像（其 SHA-256 仅为 `6f928a0b66924d7de090fbdec8d623179e2615f3e8ed82fa04acaa615f5cbab9`，供来源核对）。
3. **`resources/fonts/`**
   - `MiSansVF.ttf`、`KirkMono-Regular.ttf` 来自上游 Skyward 仓库；`KirkMono-OFL.txt` 随附保留；
   - `assets/`、`slides/` 等界面素材同样沿用上游仓库内容。

## 声明

- 本仓库不是 OnePlus / OPPO / Qualcomm / LineageOS / Skyward 上游的官方项目，也未获得其背书。
- 使用本仓库镜像可能失去设备保修、导致数据丢失或设备无法启动；请自行备份并确认风险。
- 若你是上述任何材料的版权持有人并认为本仓库的收录方式不妥，请通过仓库 Issue 联系，我们会按许可证要求处理。
