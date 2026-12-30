# Douzhanzhe Control v3 (Rust Service + Tauri v2 + React 19 TS)

基于方案二对 `KanzakiK/DOUZHANZHE-Control` 的架构级重写版本。

> **声明**：本项目为非官方的个人开源项目，与联想及其关联公司无关，相关名称和商标归各自权利人所有。基于 [KanzakiK/DOUZHANZHE-Control](https://github.com/KanzakiK/DOUZHANZHE-Control)（GPL-3.0）重写，已获原作者许可。

> **风险提示**：本程序直接读写 EC、SMU 和功耗/电压设置，降压寻优过程中可能死机重启。仅在 Lecoo Bellator N176（Ryzen 9 8940HX + RTX 5060 Laptop）上测试过，其他机型请自行评估，后果自负。

## 主要功能

- 四种性能模式（安静 / 均衡 / 野兽 / 斗战），每种模式独立保存功耗墙、温度墙、频率上限和核心数限制
- CPU / GPU / 内存 / 风扇实时仪表，表盘由 WebGL 绘制，跟随屏幕刷新率
- 自定义风扇曲线
- 逐核降压（Curve Optimizer，0 至 -30 档），以及基于 y-cruncher（VT3 + BKT + SFTv4/FFTv4）的全自动分核寻优，支持死机后从断点继续
- 电源计划切换、独显直连、键盘背光等平台控制
- 整机硬件清单

## 核心架构升级

| 维度 | v2 原版 (C# + WebView2 + ASP.NET Core) | v3 重写版 (Rust + Tauri v2 + Named Pipe) |
| :--- | :--- | :--- |
| 后台常驻进程 | Shell + ASP.NET Core + WebView2 | 仅 `dz-daemon` (< 8 MB)，关闭窗口即销毁 WebView2 |
| 通信通道 | 本地 HTTP + WebSocket 端口 | Windows Named Pipe (`\\.\pipe\DouzhanzheControlV3`)，零端口冲突 |
| 权限隔离 | 高权 UI 与驱动混跑 | `LocalSystem` 守护服务 + 普通权限 UI 托盘宿主 |
| 硬件调用 | 混用 `powercfg` / `nvidia-smi` 子进程 | 全原生 Win32 (`powrprof` / `nvapi64.dll` / `DeviceIoControl` / COM WMI) |
| 前端工程 | 纯 JavaScript，硬编码机型判断 | 严格 TypeScript + React 19 + Capability-Driven 动态能力矩阵 |

## 目录结构

- `crates/dz-protocol` — 共享 IPC 强类型协议与 `HardwareCapabilities` 能力矩阵
- `crates/dz-hal` — 硬件抽象层（PawnIO / RyzenSMU / IntelMSR / EC / WMI / NVAPI / PowrProf / 原生遥测）
- `crates/dz-daemon` — 轻量 Rust 后台守护进程 + Named Pipe 服务 + 风扇曲线引擎 + 签名备份
- `crates/dz-ui` — Tauri v2 托盘宿主（关闭窗口彻底销毁 WebView2，点击托盘秒级重建）
- `frontend/` — TypeScript + React 19 + Tailwind CSS 3 + Vite 6
- `assets/PawnIO/` — PawnIO 内核驱动模块（来自 [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)，LGPL-2.1）
- `setup.ps1` — 一键安装/卸载/环境自检编排脚本（Release 包入口）
- `install.bat` — 双击运行的引导器，负责自动申请管理员权限
- `scripts/install-service.ps1` — 仅注册/卸载 Windows Service
- `scripts/make-release.ps1` — 组装发布包（内置 y-cruncher，输出 zip + SHA256SUMS）

## 下载安装

> **第一次用 / 发给朋友装机？** 直接看 **[新手一步步图文式教程（下载、解压、安装、OTA、寻优与死机恢复）](docs/新手使用教程.md)**。

从 v3.0.1 起 Release 包已内置 y-cruncher 烤机程序与 PawnIO 模块，解压后一键安装即可开箱使用，不需要再单独下载 y-cruncher。

1. 从 [Releases](https://github.com/gameuser10000/douzhanzhe-control-rs/releases) 下载 zip，完整解压到任意目录（不要只在压缩包里双击单个文件）。
2. 双击 `install.bat`，在 UAC 弹窗点「是」。脚本会依次：
   - 复制程序到 `C:\Program Files\DouzhanzheControl`（可用 `-InstallDir` 改）
   - 就位 y-cruncher 组件（包内自带；若缺失则从官网下载并校验 SHA256）
   - 检测并按需安装 [PawnIO](https://pawnio.eu/) 内核驱动
   - 注册并启动 LocalSystem 守护服务，创建开始菜单与桌面快捷方式，最后启动界面
3. 只想看环境状态、不做任何改动，可先跑自检（无需管理员）：
   ```powershell
   .\install.bat check
   ```
   或直接：`powershell -NoProfile -ExecutionPolicy Bypass -File .\setup.ps1 -Mode CheckOnly`

卸载：`powershell -NoProfile -ExecutionPolicy Bypass -File .\setup.ps1 -Mode Uninstall`，随后删除安装目录。

系统需有 WebView2 运行时（Windows 11 自带）。程序没有代码签名，SmartScreen 可能会提示未知发布者；可用 Release 页面的 SHA256 核对文件。第三方组件的许可证见包内 `THIRD-PARTY-NOTICES.md`。

### 在线更新（OTA）

设置页 →「关于」卡片的**检查更新**会查询 GitHub Releases，发现新版后下载、校验 SHA256、解包，再请求管理员权限执行包内 `install.bat` 覆盖安装（控制台会自动退出）。

实现上复用 PowerShell 而不是内置 HTTP 客户端：静态链接的 Rust TLS 栈不读 Windows 系统代理，而 `Invoke-WebRequest` / `HttpWebRequest` 走 WinINET，代理与系统证书环境下开箱可用。协议逻辑在 `scripts/update.ps1`，`dz-ui` 以 `include_str!` 内嵌后经 `#DZ#` 行协议解析进度与结果。校验优先取 GitHub API 的 `asset.digest`，缺失时回落到包内 `SHA256SUMS.txt`。

### 手动安装（开发者）
### 手动安装（开发者）

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install-service.ps1 -Action Install
```

卸载时把 `Install` 换成 `Uninstall`。

## 构建与运行

### 1. 前端开发预览（无需 Rust 即可在浏览器体验 Mock 模式）
```powershell
cd frontend
npm install
npm run dev
```

### 2. 编译 Rust 守护进程与 Tauri v2 桌面端
如本机尚未安装 Rust 工具链，先执行：
```powershell
winget install Rustlang.Rustup
```
安装完成后重启终端，执行：
```powershell
# 编译守护进程与 HAL 单元测试
cargo test --workspace
cargo build --release -p dz-daemon -p dz-ui

# 注册并启动后台硬件守护服务（需管理员权限）
.\scripts\install-service.ps1 -Action Install
```

### 3. 外部组件说明

- **y-cruncher**：自动分核降压的烤机程序，需要 `assets/y-cruncher/Binaries/` 下的 `05-A64 ~ Kasumi.exe`、`19-ZN2 ~ Kagari.exe`、`22-ZN4 ~ Kizuna.exe`，以及同目录的 `cilkrts20.dll`、`CilkWrapper.dll`、`tbb12.dll`、`TbbWrapper.dll`。仓库通过 `.gitignore` 不跟踪它，但 **Release 包已内置**；源码构建时若本机没有，可从 [官网](https://www.numberworld.org/y-cruncher/) 下载（其许可允许自由镜像与再分发）。缺少时只影响自动寻优。
- **屏幕校色文件**：放到 `assets/icc/`（`ApplyIcc.exe` 与对应面板的 `.icc`），属于厂商文件，请从本机官方软件获取。
- **PawnIO 驱动**：需先安装 [PawnIO](https://pawnio.eu/)，功耗、温度和降压等底层功能依赖它。

### 4. 生成本地发布包
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-release.ps1 -BinDir .\target\release
```
脚本会把主程序、PawnIO 模块、y-cruncher 组件与 `setup.ps1` / `install.bat` 一起打包成 zip 并输出 SHA256SUMS，打包后自检关键文件是否齐全。

## 许可证

本项目以 GPL-3.0-only 授权，见 [LICENSE](LICENSE)。第三方组件遵循各自的许可证。
