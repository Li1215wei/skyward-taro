# OnePlus ACE Pro (PGP110 / taro) 移植说明

> 非官方移植：本仓库基于 Skyward 0.5.1（上游 `kirklin/skyward`，提交 `43ec6da19402cf344b966bbb8c85c04fd2ffdcad`）修改，仅面向 OnePlus ACE Pro / PGP110（代号 `taro`）。上游项目不在本仓库维护范围内；上游许可证为 GPL-3.0-or-later，本移植继续以同一许可证发布，详见 [NOTICE.md](NOTICE.md) 与 [LICENSE](LICENSE)。

## 1. 概览

| 项目 | 内容 |
| --- | --- |
| 设备 | OnePlus ACE Pro / PGP110，代号 `taro`（与 OnePlus 10T 同平台） |
| SoC / 平台 | Qualcomm SM8475（Snapdragon 8+ Gen 1），A/B 分区 |
| 系统基线 | ColorOS 17 / Android 17（SDK 37），VNDK 32 |
| recovery 分区 | 104,857,600 字节（recovery_a / recovery_b） |
| 构建基底 | LineageOS 23 recovery（`stock/los23-recovery-stock.img.zst`） |
| 发布版本 | v0.1.0（对应开发迭代 v34 的源码状态） |
| 已验证能力 | 显示/触摸、震动、Data 解密与挂载、/sdcard、WLAN、关机充电状态、完整回归 |

本移植在真机（Android 17 / ColorOS 17 已装系统在位）上完成了从启动、服务目录接管，到 KeyMint / Gatekeeper 就绪、`/data` 解密挂载、`/sdcard` 绑定、WLAN 连接、联网探测、UI 与截图写入的整条链路验证。SELinux 保持 permissive（见 §4.5 与 §9）。

## 2. 平台特点与移植难点

回收机器（recovery）与已装系统的 Android 版本差了一代以上时，常规 Skyward 配置会同时遇到以下几个问题：

1. **服务目录（servicemanager）代际不匹配**。基底 ramdisk 自带的 A16 时代 servicemanager 只认旧 binder 协议头标记 `RECO`，而 Android 17 的 KeyMint、system 服务等只认 `SYST`；必须让已装系统里的 A17 servicemanager 接管，同时保留原厂 recovery 自己需要的旧服务。
2. **Android 17 的动态链接环境**。A17 的 `servicemanager`、`keymint` 等依赖 A17 的 linker/APEX 运行时和 `/system/lib64` 库；而 recovery 的 rootfs、ramdisk 仍是旧版。静态链接不可行，需要精确控制动态链接器的库搜索顺序。
3. **APEX 动态分区的 loop 限制**。在 recovery 中把动态分区（super）上的 APEX 文件直接 loop 挂载会返回 EIO；需要把 `apex_payload.img` 复制到 init 挂载的 tmpfs（`/tmp`）再 loop，同时应对 SELinux 对 loop backing fd 的 `fd` 类检查。
4. **旧恢复服务与新服务目录共存**。原厂恢复流程自带 bootctl / health / fastboot 等旧 HIDL/AIDL 服务；它们必须活下来（不能为了最小化而全部丢掉），因此需要适配它们的链接器与库栈，并处理好 binder 头标记的兼容。
5. **安全补丁日期（security_patch）不一致**。KeyMint / TEE 会把 key 的生成 build 与当前 `ro.vendor.build.security_patch` 比对。recovery 默认读到 `/vendor/build.prop` 的旧日期会被拒；应从 `/my_manifest/build.prop` 读取真实值。
6. **WLAN / 外设固件与模块**。本机内核模块多为动态加载（`vendor_dlkm`），WLAN 是 `qca6490` + `cnss` 架构，BDF、`WCNSS_qcom_cfg.ini` 都有本机特有路径；触摸、震动、电池 gauge、ADSP 也各有依赖。
7. **UI 细节与启动后服务**。状态栏边距要匹配 ColorOS 的排版；电池需要 ADSP gauge 起来后才出现；传感器前还要容忍 power_supply 的 `ENODEV`。

## 3. 启动链路与整体思路

本移植基本沿用 Skyward 现有的启动时序，但把“接管服务目录”改成针对 A17 的两阶段方案：

1. `mount_partitions(slot)` 之前先调用 `leave_rules_unenforced()`，把 SELinux 置为 permissive 并贯穿 recovery 全程（原因见 §4.5）。
2. 按设备表挂载 system、vendor、product、system_ext、my_manifest 等分区并读取属性；属性读取顺序把 `my_manifest` 放最后，优先覆盖 security patch。
3. **runtime APEX**（`com.android.runtime`）与 **VNDK v32 APEX** 从只读的已装系统分区抽取 `apex_payload.img` 到 `/tmp/skyward-apex-payloads`，再 loop 挂到 `/apex/...`。
4. 准备服务目录：把已装系统的 `plat_service_contexts` / `plat_keystore2_key_contexts` 复制进 ramdisk 的服务上下文目录，设置 `servicemanager.ready`、`vendor.gatekeeper.disable_spu`、`crypto.ready` 等属性。
5. 写入 `phone.xml` 等 VINTF 声明后启动/切换 `servicemanager`：先停掉 ramdisk 的 stock servicemanager，再由 init 启动 `servicemanager.installed`（已装系统的 A17 二进制、`u:r:servicemanager:s0`），并改用 runtime linker。
6. 之后拉起本机自己的硬件服务与恢复工具：KeyMint（qseecomd / ssgtzd / keymint / hwservicemanager / gatekeeper）、旧的 boot / health / fastboot 服务（改用 A17 runtime linker 和 A17 库）、WLAN 相关服务（vndservicemanager / qrtr-ns / cnss-daemon / wpa_supplicant）。
7. KeyMint 协商出“1 of the secure world agreed on the key it signs its notes with”，随后解码 `/data`、绑定 `/sdcard`，再完成 UI、截图与选项保存。

### 3.1 关键设计原则

- **不修改 vendor / stock 分区**：打包只生成 recovery 分区镜像；运行时所需属性、服务描述、库搜索顺序由 Skyward 在内存/ramdisk 中准备。
- **不依赖专有新 SELinux 规则**：permissive 是 v0.1.0 的明确取舍，避免为了启动 A17 组件而重写 vendor policy；代价与限制见 §9。
- **库顺序按用途分开**：A17 硬件服务（KeyMint 等）使用 `/skyward/hidl/a37/lib` 的 A17 库；已装系统的旧工具/脚本则反而应先用其自带 VNDK32 / ramdisk 库；不同程序的 `LD_LIBRARY_PATH` 由 `skyward-programs` 按路径和场景分别生成。
- **所有新增逻辑有宿主单测**：宿主（host）上可验证的路径计算、协议解析、文案、配置解析都单独抽函数测试；依赖真机的 loop/wipe 测试仍保留为 `on_the_phone` 测试，不把宿主失败当作功能回归。
- **诊断日志优先**：关键失败点输出到 kmsg / skyward.log，且 `/dev/kmsg` 写入失败不会反过来中断启动；跨启动的 kernel.log 会裁剪上限，避免写满日志分区。

## 4. 核心问题与解决过程

### 4.1 服务目录：A17 servicemanager 接管与 `RECO` / `SYST` 兼容

**现象**：起先直接把已装系统 A17 的 servicemanager 用 shell wrapper 包起来执行，init 以 `status 126` 不断退出；kernel 日志出现 `avc: denied { execute_no_trans } ... path=/mnt/system/system/bin/servicemanager`。原因是 wrapper 已经在 `u:r:servicemanager:s0` 域里，再 exec 另一个 label 为 `servicemanager_exec` 的文件需要 `execute_no_trans`，recovery 的 SELinux policy 不允许。

**解决**：
- 不再使用 wrapper，也不覆盖 ramdisk 里的 stock servicemanager。打包时读取 `system/etc/init/servicemanager.recovery.rc`，保留原服务块，幂等追加第二个服务 `servicemanager.installed`，指向 `/mnt/system/system/bin/servicemanager`，并设置 `LD_LIBRARY_PATH=/mnt/system/system/lib64`（后来改用 runtime linker 时再次调整启动方式）。详见 `crates/skyward-config/src/lib.rs` 的 `service_directory`。
- 把已装系统的 `plat_service_contexts` 与 `plat_keystore2_key_contexts` 复制到 `/system/etc/selinux`，避免 A17 servicemanager 因缺少服务上下文而拒绝注册。
- A17 servicemanager 最初还会因 ramdisk 旧 linker 而启动失败；最终让 `servicemanager.installed` 以 `/apex/com.android.runtime/bin/linker64` 启动，并设置 5 个目录的库搜索顺序（bootstrap、已装 system lib64、system_ext、vndk32、bundle）。
- v29 曾因 `STOP_TIMEOUT` 只有 5 秒，停 stock servicemanager 偶发超时；v30 起把超时调到 20 秒并记录耗时。
- **binder 头标记兼容（v29/v31）**：A17 servicemanager 期望 binder 事务头标记 `SYST`（`0x53595354`），旧 recovery 库写的是 `RECO`（`0x5245434f`）。v29 已在 `skyward-binder` 里加入 `AGREED_MARK` 进程级缓存；v31 又新增 `remember_mark(MARK_SYSTEM)`，在切换到已装系统服务目录后主动把后续事务头标记设为 `SYST`，避免第一次尝试的 `header mismatch` 与重试。相关代码在 `crates/skyward-binder/src/driver.rs`、`crates/skyward-binder/src/parcel.rs`、`crates/skyward/src/secure.rs` 的 `publish_descriptions()` 分支。
- **旧恢复服务也要活下来**：原厂 recovery 的 boot / health / fastboot 服务在 v26 前会因为 libbinder 标记不兼容而崩溃。v27 先在切换时跳过阻塞的 `register_again`，v28 再彻底适配：让旧服务通过 runtime linker / A17 库栈运行，并恢复 `register_again`，使新旧服务都能向 A17 目录注册。
- **轮询硬件服务时不触发懒加载**：A17 servicemanager 的 `get` 未命中会触发 `ctl.interface_start` 懒启动，导致 log 中反复“找不到 gatekeeper”的噪声。v31 先用 `getTransport` 查询，但仍不够；v32 在 `crates/skyward-binder/src/hidl.rs` 新增 `listed()`（`listByInterface`，事务号 5），只有列表里确实有该 instance 才继续 `find` / `describes`，彻底消除了该告警。

### 4.2 属性读取与 `/my_manifest/build.prop`

根因不是 blob 太老，而是 recovery 报的 `ro.vendor.build.security_patch` 是旧值（例如 `2026-07-01`），TEE 认为 key 是在它不认识的 build 下生成的。已装系统实际使用的值来自 `/my_manifest/build.prop`（例如 `2026-12-01`），而不是 `/vendor/build.prop`。

改动：
- `crates/skyward-info/src/lib.rs`：`PROP_ORDER` 末尾新增 `my_manifest`；对每个分区的读取顺序固定为 `build.prop` 再 `etc/build.prop`，并新增宿主单测验证 `my_manifest` 排在最后且从分区根目录读取。
- `crates/skyward/src/main.rs` 的 `adopt_installed_version()` 在启动早期把 `ro.build.version.release`、`ro.build.version.security_patch`、`ro.vendor.build.security_patch` 以及 v31 起新增的 `ro.vndk.version` 采纳为已装系统的值并写入属性。

### 4.3 APEX 与库栈

1. **路径纠正**：已装系统的 system 分区挂在 `/mnt/system`，其中 APEX 实际在 `/mnt/system/system/apex`，而不是 `/mnt/system/apex`（后者只是空挂载点）。`skyward-config/src/lib.rs` 新增 `apex::DIRS` 选路顺序。已装系统的 vndk32 APEX 在 `/system_ext/apex`；v31 起 `adopt_installed_version` 同时采纳 `ro.vndk.version`，令 `secure::libraries()` 能选中 VNDK32 库目录。
2. **payload 抽取到 tmpfs**（`crates/skyward/src/apex_image.rs`）：动态分区上的 APEX 直接 loop 会 EIO；recovery 自己的 rootfs 文件也不行，因为 loop 会持有 backing 文件。实现改为把 APEX zip 里 `CompressionMethod::Stored` 的 `apex_payload.img` 逐个复制到 `/tmp/skyward-apex-payloads`（必须是 tmpfs，`TMPFS_MAGIC=0x01021994`），0700 目录、0600 私有文件、`O_NOFOLLOW`、512 MiB 上限、失败清理文件并 `LOOP_CLR_FD`（`loopdev::detach_owned`）。
3. **SELinux permissive**：即使 backing 文件已在 tmpfs，内核 loop 线程读取 recovery 持有的 fd 仍受 `tclass=fd` 的 SELinux 检查，日志表现为 loop 挂载 EIO。因此 `crates/skyward/src/secure.rs` 的 `leave_rules_unenforced()` 在挂载分区前写入 permissive，并且不恢复 enforcing。
4. **A17 程序库**：v21 新增 `--hidl-library`，把 21 个 A17 库打进 `/skyward/hidl/a37/lib`（清单见 `prebuilt/README.md` 与 `prebuilt/SHA256SUMS`）。`crates/skyward-programs/src/secure.rs` 的 `libraries_of()` 在有该目录时对 vendor/odm 硬件程序优先使用 a37 库，再 vendor 库、已装 system 库、VNDK bundle、ramdisk 库；对 system 程序使用已装系统的库路径。
5. **VNDK32 库**：v31 增加 `vndk32/libbase.so`（供 `/vendor/bin/toolbox` 的 `android::base::Trim`），v33 增加 `vndk32/libprocessgroup.so`。它们只用于脚本/工具的 `libraries_of_script()`，且脚本库序为：`/skyward/vndk32/lib` → 其他基序 → `a37` 放最后（v32 修正；一开始把 a37 放最前导致脚本里 `cat` / `toolbox` 加载错误的 libc 而失败）。
6. **`init.qti.qcv.sh` 的 setprop 清理**（v34）：命名脚本中会 `setprop ro.vendor.qti.soc_name`，但该属性已被 Skyward 预置为只读，重复设置会生成 `PROP_ERROR_READ_ONLY_PROPERTY` 警告；v34 改为只在属性未被预置时由 Skyward 的 `keys::name_the_build()` 兜底设置，脚本正常执行后日志不再出现只读属性报错。

### 4.4 KeyMint / Gatekeeper / Data 解密

- KeyMint 走 A17 KeyMint HIDL（`android.hardware.keymaster@4.1::IKeymasterDevice/default`）；`crates/skyward-crypto/src/keymaster.rs` 新增旧布局兼容封装（`INTERFACE_41` / `INTERFACE_40`），把解密操作编号并绑定到同一设备。
- 密钥链库栈由 `devices/taro.toml` 和 `secure.rs` 决定：qseecomd / ssgtzd / keymint 使用 A17 系统库；`/skyward/hidl/a37/lib` 服务于硬件服务；VNDK32 的 `keymint`/`secureclock`/`sharedsecret` stub 库来自 bundle。
- 成功验收日志：`1 of the secure world agreed on the key it signs its notes with`，随后 `/data` f2fs 挂载成功、users 列表从 `[0]` 变为 `[]`、时区恢复。
- AIDL gatekeeper 在 VINTF fallback 时仍有 2 条 `permissive=1` 的查找失败，是非阻塞告警（v31–v34 均存在）；HIDL gatekeeper 的 `ctl.interface_start` 已在 v32 后消除。

### 4.5 WLAN 与连接性

- 驱动 `qca_cld3_qca6490` 动态加载；写出 `/sys/kernel/cnss/fs_ready = 1` 打开冷启动校准。
- 固件由 `devices/taro.toml` 的 `[wlan].firmware` 配置：`wlan/WCNSS_qcom_cfg.ini` 优先取 persist 分区、回退 `/vendor/etc/wifi/qca6490/WCNSS_qcom_cfg.ini`，统一落到 driver 实际请求的路径；`qca6490/bdwlan.b0c` 来自 `/odm/etc/wifi/qca6490/bdwlan.b0c`；`wlan_mac.bin` 是可选项。
- 用户态服务：`vndservicemanager`、`qrtr-ns -f`、`cnss-daemon -n -l`；`wpa_supplicant` 使用 `/system/lib64/openssl` 旧版 libssl/libcrypto（新版删除了 `CBS_init` / `sk_dup`），并排好 A17 libbinder 等依赖。
- v31 起 `wlan::calibration()` 在创建 `/data/vendor/wifi` / `sockets`（0770 wifi:wifi）前显式设置中间目录权限，解决 cnss-daemon 早期 `Permission denied` / 反复退出；v31 首测后 cnss 5 秒稳定、`wlan0` 获得 IPv4 地址、联网探测通过。

### 4.6 UI、显示、触摸、震动、电量

- **状态栏边距**：`Display.status_bar_inset`（`devices/taro.toml` 设为 20.0dp）由 `skyward-ui` 的 `Theme::with_status_inset()` 应用到 `status_x` / `status_right` / `status_bolt_right`；v34 首测对照 ColorOS 截图的左右边界（左时钟 x≈63、右图标 x≈1020）确认生效。
- **电量显示**：`skyward-info` 读取 `/sys/class/power_supply`，遇到 `ENODEV (os error 19)` 的 supply（如 `wireless/online`）不再让整个电池读取失败；同时 `devices/taro.toml` 的 `[firmware].remoteprocs = ["adsp"]` 让 `main.rs::start_remoteprocs()` 拉起 ADSP，OPPO 充电驱动才会注册 gauge。v34 首测 `healthd` 行出现 `battery l=96 ...`，截图显示电池与充电指示。
- **震动**：保留 `[haptics]` click=0、`resonance=/sys/class/qcom-haptics/lra_frequency_hz`、strength 0.25–0.75；若读到的频率为 0 Hz 或不可解析，回退 170Hz（`haptics.rs` 的 `RESONANCE_FALLBACK_HZ`）。
- **显示**：`devices/taro.toml` 指定 1080×2412、density 480、120Hz；v34 首测显示模式正常。

### 4.7 日志机制

为了让真机问题可分析而把日志机制一起做了加固：
- `/dev/kmsg` 写入失败不中断启动；kmsg 每行 flush + sync。
- `kernel.log` 与 `skyward.log` 跨启动保留时有大小上限，后台每 20 秒裁剪；`skyward-sys` 新增 `also_keep_log_at_most` / `trim_kept_logs`。
- `tools` / 程序子进程输出按程序名写入 `/skyward/across/programs/<basename>.log`，append 并保留尾部 256 KiB；init 服务的 stderr 进入 kmsg（rc 的 `file /dev/kmsg w`，并在运行时 `stdio_to_kmsg`）。

## 5. 改动文件一览

以下改动均位于 Skyward 0.5.1 源码树内（相对仓库根）：

| 路径 | 改动内容 |
| --- | --- |
| `crates/skyward-binder/src/driver.rs`, `parcel.rs`, `hidl.rs` | `AGREED_MARK` 与 `remember_mark`；`SYST`/`RECO` 标记兼容；`hidl::listed()`（`listByInterface`）与 `transport` / `texts` 解析；`Answer` 新方法 |
| `crates/skyward-block/src/{lib.rs,loopdev.rs,mount.rs}` | `O_NOFOLLOW` 常量、`filesystem_type`（`statfs`）、`loopdev::detach_owned`、loop 挂载辅助 |
| `crates/skyward-bootimg/src/ramdisk.rs` | ramdisk 处理与 v21+ 打包格式适配 |
| `crates/skyward-config/src/lib.rs` | `apex::DIRS`、`HIDL_LIBRARIES`、`service_directory`（installed 服务模板）、`FirmwarePartition.remoteprocs`、`Display.status_bar_inset` 及校验/测试 |
| `crates/skyward-crypto/src/{lib.rs,data.rs,keymint.rs,keystore.rs}` | KeyMint 4.0/4.1 兼容、解密流程、Gatekeeper 严格校验、A17 keymint 支持 |
| `crates/skyward-info/src/lib.rs` | `my_manifest` 属性顺序、`battery()` 对 `ENODEV` 的容忍、传感器/网络信息采集调整 |
| `crates/skyward-pack/src/main.rs`, `mtp.rc` | `--hidl-library`、VNDK32/openssl 打包、设备配置附加、服务 rc 修改 |
| `crates/skyward-programs/src/{secure.rs,naming.rs,phone.rs,script.rs}` | 按程序场景生成库序（A17 / 已装系统 / 脚本 VNDK32）、`init.qti.qcv.sh` 命名逻辑、服务运行封装 |
| `crates/skyward/src/apex_image.rs`（新增） | APEX payload 安全抽取到 tmpfs、失败清理与单测 |
| `crates/skyward/src/{secure.rs,services.rs,keys.rs,main.rs,wlan.rs,ui.rs,haptics.rs,input.rs,decrypt.rs,settings.rs}` | 服务目录接管、runtime linker、APEX/库/bundle、属性采纳、KeyMint 协商、WLAN、校准目录权限、ADSP、UI 状态栏、震动回退、日志与属性 |
| `crates/skyward-ui/src/{theme.rs,app/mod.rs,widgets.rs,surface.rs}` | 状态栏 inset 支持、电池/图标布局、界面绘制调整 |
| `crates/skyward-binder`, `skyward-sys`, `skyward-vab`, `skyward-install` 等 | binder 头标记/超时、日志裁剪、ueventd/usb、boot 分区与安装相关修复 |
| `devices/taro.toml`（新增） | taro 设备配置：显示、模块、固件、震动、WLAN、服务、ADSP、状态栏 inset |
| `Cargo.lock` | 依赖锁定更新 |

上游 `.github/` 工作流已在本仓库移除；本项目暂不配置 CI（`devices/taro.toml` 的构建需要额外的 `--library` / `--vndk-library` / `--hidl-library` / `--vndk32-library` / `--openssl` 参数，不能直接套用上游通用矩阵）。

## 6. 版本演进（v21 → v34）

| 版本 | 主要改动与发现 |
| --- | --- |
| v21 | 新增 21 个 A17 HIDL 库与 `--hidl-library`；`my_manifest` security patch 生效；wlan/震动回归；卡在 SELinux `execute_no_trans`（servicemanager wrapper） |
| v22 | 改为 init 服务 `servicemanager.installed`（stock 二进制保留、无 wrapper、无新 policy）；随后因 A17 程序依赖 runtime linker 而启动失败 |
| v23 | APEX 选路改为 `/mnt/system/system/apex`；installed rc 加 `file /dev/kmsg w` |
| v24 | 新增 `apex_image.rs`，抽取 `apex_payload.img` 到 rootfs 后 loop；仍 EIO |
| v25 | payload 改存 `/tmp` tmpfs，补 O_NOFOLLOW/权限/容量限制；installed 用 bootstrap 库、`stdio_to_kmsg`；仍因 SELinux loop fd 限制 EIO |
| v26 | `leave_rules_unenforced()`（permissive 且不恢复）；installed 改 runtime linker `/apex/com.android.runtime/bin/linker64`；runtime APEX 成功挂载；发现旧服务 RECO/SYST 头标记冲突 |
| v27 | switching 时跳过阻塞式 `register_again`；boot-service 注册超时 20 秒 |
| v28 | 旧恢复服务（boot/health/fastboot）走 runtime linker + A17 库栈并恢复注册；**Data 解密首次打通** |
| v29 | binder `AGREED_MARK` 缓存；gatekeeper describes 严格校验；WLAN BDF 路径；首测发现停 SM 超时（5s）和 WCNSS ini 路径错误 |
| v30 | `STOP_TIMEOUT` 20s；WCNSS 配置路径与 persist/fallback、保留 `bdwlan.b0c`；Data/WiFi/截图全通 |
| v31 | `remember_mark(MARK_SYSTEM)` 清除 header mismatch；`wlan::calibration` 显式权限；采纳 `ro.vndk.version`；a37 库被排到脚本最前埋下 qcv 问题 |
| v32 | 脚本库序修正（VNDK32 优先、a37 最后）；gatekeeper 探测改 `listByInterface`（`hidl::listed`），消除 `ctl.interface_start` |
| v33 | 新增 vndk32 `libprocessgroup.so` 修复 `qcv`；只剩 `ro.vendor.qti.soc_name` 只读属性警告 |
| v34 | 清理只读属性警告（Skyward 仅在脚本未设置时兜底）；状态栏 `status_bar_inset=20`；电池 `ENODEV` 容忍与 ADSP 拉起；四项判据全部通过 |

## 7. 构建与打包

完整命令、依赖和可选离线环境说明见 [docs/taro/BUILD.md](docs/taro/BUILD.md)。最短路径：

```sh
# 1) 构建二进制（可用 Android 本机或 PC 交叉编译，详见 BUILD.md）
cargo build --release -p skyward-pack
#   skyward 与 system-init 的构建见 BUILD.md

# 2) 从仓库内文件和压缩基底构建发布镜像
bash scripts/build-taro.sh
# 输出 out/skyward-taro-v0.1.0.img 并打印大小与 SHA-256
```

`scripts/build-taro.sh` 默认校验：`prebuilt/SHA256SUMS`（45 个库文件）；`stock/los23-recovery-stock.img.zst` 的压缩与解压 SHA-256；随后调用 `skyward-pack recovery`，参数与 v34 的 `tools/pack-v34.sh` 等价（库列表、VNDK32、openssl、字体与 `devices/taro.toml`）。可通过 `TARO_SKYWARD_BIN` / `TARO_PACK_BIN` / `TARO_SYSTEM_INIT_BIN` 指定已构建的二进制。

## 8. 刷入与回滚

> 以下操作有风险：解锁 bootloader、刷错分区、覆盖其他槽位都可能导致设备无法启动。以下命令请在确认目标分区后手动执行，本项目验证流程只写 `recovery_a`。

### 8.1 刷入 recovery_a

1. 在已 root 的系统中确认槽位和分区：`getprop ro.boot.slot_suffix`（`_a` 时目标为 `recovery_a`）、`ls -l /dev/block/by-name/recovery_a`。本机 `recovery_a` 是 `/dev/block/sde28`，大小 104,857,600 字节；`recovery_b` 是 `/dev/block/sde57`，不要动。
2. **备份**当前 recovery_a 到可访问存储并核对 SHA-256（例如 `dd if=/dev/block/by-name/recovery_a of=/sdcard/Download/recovery_a-before.img bs=1048576 count=100`）。
3. 写入并 sync：

   ```sh
   dd if=out/skyward-taro-v0.1.0.img of=/dev/block/by-name/recovery_a bs=1048576 count=100
   sync
   ```

4. 回读校验：`dd if=/dev/block/by-name/recovery_a ...` 或比较 SHA-256 与 `out/skyward-taro-v0.1.0.img` 一致；同时确认 `recovery_b` 未变。
5. 重启到 recovery：`adb reboot recovery` 或在关机状态下按音量键 + 电源键选择 Recovery（不同系统版本按键组合可能不同）。

也可在 fastboot 模式下执行 `fastboot flash recovery_a skyward-taro-v0.1.0.img`，但需自行确认槽位；本项目实际验证使用的是系统内 `dd` 到 `recovery_a`。

### 8.2 回滚

- 用备份镜像写回 `recovery_a`：`dd if=/sdcard/Download/recovery_a-before.img of=/dev/block/by-name/recovery_a bs=1048576 count=100 && sync`，回读 SHA 与备份一致。
- 若需恢复到原厂 ColorOS recovery，请使用自己此前备份的原厂镜像；本仓库不包含原厂 ColorOS recovery（其 SHA-256 仅为 `6f928a0b66924d7de090fbdec8d623179e2615f3e8ed82fa04acaa615f5cbab9`，供确认来源，不复现）。
- Skyward 运行时不需要改动 `recovery_b`；不要刷 `boot`、`vendor`、`system` 等分区。

## 9. 验证结果、边界与已知限制

### 9.1 已完成的验证

- **宿主测试**：`skyward-config`、`skyward-info`、`skyward-ui`、`skyward-binder`、`skyward-crypto`、`skyward-programs`、`skyward-sys` 全过；`skyward` 的 33 个宿主测试通过，3 个依赖真机 loop/wipe 的 `on_the_phone` 测试在宿主必然失败（记录在案，非回归）。
- **ELF 闭包检查**：对 keymint / gatekeeper / qseecomd / ssgtzd / hwservicemanager / 旧 boot / health / fastboot 服务、wpa_supplicant、vndservicemanager、qrtr-ns、cnss-daemon 与 A17 servicemanager 做了库依赖闭包检查（0 缺库、0 缺符号；VNDK 提前会导致 ssgtzd 缺 OpenSSL 符号，因此保持 A17 优先）。
- **镜像静态验收**：104,857,600 B；ramdisk 中包含 21 个 a37 库与 2 个 vndk32 库（SHA 与 prebuilt 一致）、stock servicemanager 原样、rc 含两个服务且保留 `file /dev/kmsg w`、`device.toml` 与配置文件一致、AVB footer 在末尾、旧镜像/基底哈希未变。
- **真机首测（v34）四判据全部通过**：
  1. `qcv` 不再出现链接错误或只读属性报错，`init.qti.qcv.sh` 退出码 0，`ro.boot.product.vendor.sku` 正确得到 `cape`；
  2. 电池可见（`healthd` battery 读数、充电状态、ADSP/gauge 正常启动），截图显示电量与充电图标；
  3. 状态栏左右边距与 ColorOS 一致（`status_bar_inset=20.0`，截图左/右边界与目标对齐）；
  4. 回归全部通过：属性（release 17 / security patch 2026-12-01 / vndk 32）、runtime APEX 与 vndk32 挂载、服务目录切换与服务唤醒、KeyMint 协商、Data 解密与 f2fs、WLAN 连接与联网、截图写入 `/sdcard/DCIM/Screenshots/`、时区与语言。

### 9.2 已知限制

- **SELinux 全程 permissive**：为绕过 loop backing fd、旧域 exec 等限制而选择，不符合生产安全基线；若要改为 enforcing，需要针对 `servicemanager`、A17 服务、loop fd 等补充/移植 SELinux 策略。
- **仅拉起 ADSP**：`[firmware].remoteprocs = ["adsp"]` 只启动 ADSP 供充电 gauge 使用，不启动 modem / mss；recovery 中不使用蜂窝通信。
- **AIDL gatekeeper VINTF fallback 告警**：仍有 2 条 `permissive=1` 的 “Could not find android.hardware.gatekeeper.IGatekeeper/default in the VINTF manifest”，功能不受影响，尚未完全消除。
- **WLAN 可选固件缺项**：`wlan-connection-roaming*.ini`、`qca6490/qdss_trace_config_v2.cfg`、`wlan_mac.bin` 缺失时会有非致命告警；核心 `amss20.bin`、`regdb.bin`、`m3.bin`、`bdwlan.b0c`、`WCNSS_qcom_cfg.ini` 正常。
- **原厂 recovery 的旧服务**：boot/health/fastboot 已适配并验证；其它未使用的 recovery 专有服务/工具不在本版本支持范围。
- **VNDK32 库来源**：prebuilt 下的库来自已验证的 Android 17 / VNDK32 系统镜像（见 `prebuilt/README.md`）；不保证与其它系统版本混用。
- **未验证**：fastboot 刷入路径、recovery_b、ColorOS 升级后的 security_patch 变化、其它 SELinux 策略下的行为。

## 10. 许可、来源与第三方二进制

- 代码许可证：GPL-3.0-or-later，见 `LICENSE`。本仓库保留上游 LICENSE 文件与原版权声明，并在 [NOTICE.md](NOTICE.md) 记录上游来源、修改说明与第三方二进制来源。
- `prebuilt/` 中的 45 个 `.so` 是构建本机型 recovery 所需的预置库（A17 / VNDK32 / openssl / runtime 等），不含原厂 APK 或完整固件；具体分组、来源与校验见 `prebuilt/README.md` 与 `prebuilt/SHA256SUMS`。
- `stock/los23-recovery-stock.img.zst` 是 LineageOS 23 recovery 镜像的 zstd 压缩副本（解压后 104,857,600 B），用于构建时作为基底；来源与 SHA-256 见 `stock/README.md`。本项目不分发原厂 ColorOS recovery 镜像。
- 字体：`resources/fonts/MiSansVF.ttf` 与 `resources/fonts/KirkMono-Regular.ttf` 沿用上游 Skyward 仓库中的文件及其许可证（`KirkMono-OFL.txt` 等）。
