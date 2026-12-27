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
- `scripts/install-service.ps1` — 一键注册/卸载 Windows Service

## 下载安装

1. 先安装 [PawnIO](https://pawnio.eu/) 驱动。系统需有 WebView2 运行时（Windows 11 自带）。
2. 从 [Releases](https://github.com/gameuser10000/douzhanzhe-control-rs/releases) 下载 zip，解压到固定位置，建议 `C:\Program Files\DouzhanzheControl`。后台服务以 LocalSystem 权限运行，不要放在普通用户可随意改写的目录。
3. 用管理员 PowerShell 在解压目录里注册后台服务：
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install-service.ps1 -Action Install
   ```
4. 打开 `dz-ui.exe`。

卸载时把 `Install` 换成 `Uninstall` 执行一次，再删除目录。程序没有代码签名，SmartScreen 可能会提示未知发布者；可用 Release 页面的 SHA256 核对文件。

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

### 3. 可选组件（未随仓库提供）

- **y-cruncher**：自动分核降压需要它。从 [官网](https://www.numberworld.org/y-cruncher/) 下载后解压到 `assets/y-cruncher/`，确保存在 `assets/y-cruncher/Binaries/` 下的 `05-A64 ~ Kasumi.exe`、`19-ZN2 ~ Kagari.exe` 和 `22-ZN4 ~ Kizuna.exe`。缺少时只影响自动寻优。
- **屏幕校色文件**：放到 `assets/icc/`（`ApplyIcc.exe` 与对应面板的 `.icc`），属于厂商文件，请从本机官方软件获取。
- **PawnIO 驱动**：需先安装 [PawnIO](https://pawnio.eu/)，功耗、温度和降压等底层功能依赖它。

## 许可证

本项目以 GPL-3.0-only 授权，见 [LICENSE](LICENSE)。第三方组件遵循各自的许可证。
