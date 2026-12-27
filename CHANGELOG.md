# Changelog

## v0.1.0 — 2026-12-27

首个公开版本（非官方 OnePlus ACE Pro / PGP110 / `taro` 移植，基于 Skyward 0.5.1）。对应内部开发迭代 v34。

### 功能

- 显示与触摸：1080×2412 120Hz 面板、`synaptics_tcm2` 触摸、ColorOS 风格状态栏（20dp 边距）；
- 震动：`qcom-hv-haptics` 后端，频率读取失败时回退 170Hz；
- Data 解密：A17 KeyMint HIDL + Gatekeeper + 已装系统 A17 servicemanager，`/data` f2fs 挂载、`/sdcard` 绑定、时区/语言/用户列表恢复；
- WLAN：`qca6490` / `cnss` 驱动与固件（`WCNSS_qcom_cfg.ini`、`bdwlan.b0c`）、`wpa_supplicant` 连接并能完成联网探测；
- 充电与电量：拉起 ADSP 后 charging gauge 可用，状态栏显示电池/充电状态；
- 日志加固：跨启动日志裁剪、`/dev/kmsg` 失败不阻断、子进程日志写入 `/skyward/across/programs/`；
- 完整中英文 README、移植说明、构建文档与可复现构建脚本。

### 内置修复（自早期内部版本累积）

- 修复 A17 servicemanager 的 SELinux `execute_no_trans` 失败：改用 init 服务 `servicemanager.installed`；
- 修复 runtime APEX 找不到、loop EIO：选路 `/mnt/system/system/apex`、payload 抽取至 `/tmp` tmpfs、全程 SELinux permissive；
- 兼容新旧 binder 头标记（`SYST` / `RECO`）：`AGREED_MARK` 缓存 + `remember_mark(MARK_SYSTEM)`；
- 适配旧恢复服务（boot / health / fastboot）：runtime linker + A17 库栈，恢复注册；
- `my_manifest` 属性读取与 security patch 采纳（修复 KeyMint 拒绝旧 build）；
- Gatekeeper 轮询改用 `listByInterface`，消除 `ctl.interface_start` 告警；
- 脚本库序修复（VNDK32 → ramdisk → vendor → 已装系统 → bundle → a37 最后）与 vndk32 `libbase`/`libprocessgroup` 修复 qcv；
- 清理 qcv 对只读属性 `ro.vendor.qti.soc_name` 的重复设置警告；
- 电池读取容忍 `ENODEV`；ADSP remoteproc 配置；
- 上游 `.github/` 工作流移除，本版本不带 CI。

### 已知限制

- SELinux 全程 permissive；
- 仅启动 ADSP，不启动 modem/mss；
- AIDL gatekeeper 的 VINTF fallback 仍产生非阻断告警；
- 未验证 fastboot 刷入、recovery_b 写入与 ColorOS 升级后的属性变化；
- 仅针对 OnePlus ACE Pro / PGP110 (taro)，其它机型不在支持范围。

更多背景、根因与验证结论见 `TARO-PORT.md`。
