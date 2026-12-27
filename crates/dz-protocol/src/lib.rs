//! 共享 IPC 协议、硬件能力声明（Capability-Driven）与配置数据模型。
//!
//! 所有前后端（UI <-> Daemon Named Pipe）交互均通过强类型 [`IpcRequest`] / [`IpcResponse`] 完成，
//! 彻底取代原版的无鉴权本地 HTTP/WS 端口。

use serde::{Deserialize, Serialize};

/// 默认命名管道路径（通过 Windows ACL 仅允许 SYSTEM 与当前交互式登录用户连接）
pub const PIPE_NAME: &str = r"\\.\pipe\DouzhanzheControlV3";

/// 协议版本号
pub const PROTOCOL_VERSION: u32 = 1;

// ============================================================================
// 硬件能力声明矩阵（前端据此动态渲染，不再硬编码机型判断）
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CpuVendor {
    Amd,
    Intel,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerCoreCoTopology {
    pub ccd_count: u8,
    pub cores_per_ccd: u8,
    pub min_offset_mv: i32,
    pub max_offset_mv: i32,
}

impl Default for PerCoreCoTopology {
    fn default() -> Self {
        Self {
            ccd_count: 2,
            cores_per_ccd: 8,
            min_offset_mv: -30,
            max_offset_mv: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareCapabilities {
    pub cpu_vendor: CpuVendor,
    pub cpu_name: String,
    pub gpu_name: String,
    pub model_name: String,
    pub hardware_signature: String,
    pub pawn_io_ready: bool,
    pub wmi_ready: bool,
    pub nvapi_ready: bool,
    pub supports_stapm_limit: bool,
    pub supports_fast_slow_limit: bool,
    pub supports_temp_limit: bool,
    pub supports_curve_optimizer_all: bool,
    pub supports_curve_optimizer_per_core: bool,
    pub supports_fan_curve: bool,
    pub supports_manual_fan: bool,
    pub supports_mux_switch: bool,
    pub supports_ec_backlight: bool,
    pub supports_keyboard_locks: bool,
    pub supports_gpu_oc: bool,
    pub per_core_topology: Option<PerCoreCoTopology>,
}

// ============================================================================
// 遥测数据结构（支持按需采样与差量心跳）
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThermalMode {
    Office = 0, // 均衡
    Beast = 1,  // 野兽
    Silent = 2, // 安静
    Gaming = 3, // 斗战
}

impl ThermalMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Office,
            1 => Self::Beast,
            2 => Self::Silent,
            3 => Self::Gaming,
            _ => Self::Office,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuMuxMode {
    Hybrid = 0,
    Discrete = 1,
    Integrated = 2,
}

impl GpuMuxMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Discrete,
            2 => Self::Integrated,
            _ => Self::Hybrid,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerPlan {
    Balanced = 0,
    HighPerformance = 1,
    PowerSaver = 2,
}

impl PowerPlan {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::HighPerformance,
            2 => Self::PowerSaver,
            _ => Self::Balanced,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryFrame {
    pub timestamp_ms: u64,
    pub cpu_temp_c: u8,
    pub cpu_usage_pct: u8,
    pub cpu_power_w: f32,
    pub cpu_freq_mhz: u32,
    pub gpu_temp_c: u8,
    pub gpu_usage_pct: u8,
    pub gpu_power_w: f32,
    pub gpu_freq_mhz: u32,
    pub gpu_vram_used_mb: u32,
    pub gpu_vram_total_mb: u32,
    pub mem_used_mb: u32,
    pub mem_total_mb: u32,
    pub disk_used_pct: u8,
    pub disk_free_gb: u32,
    pub disk_total_gb: u32,
    pub fan_large_rpm: u16,
    pub fan_large_pct: u8,
    pub fan_small_rpm: u16,
    pub fan_small_pct: u8,
    pub thermal_mode: u8,
    pub gpu_mode: u8,
    pub power_plan: u8,
    pub kb_backlight: u8,
    pub fn_lock: bool,
    pub touchpad_lock: bool,
    pub ec_cpu_temp_raw: u8,
    pub ec_gpu_temp_raw: u8,
}

// ============================================================================
// CPU / GPU / 风扇 控制请求载荷
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuPowerConfig {
    pub stapm_mw: Option<u32>,
    pub fast_mw: Option<u32>,
    pub slow_mw: Option<u32>,
    pub temp_limit_c: Option<u32>,
    pub co_all_mv: Option<i32>,
    pub turbo_disabled: Option<bool>,
    /// 限制最大活跃核心数百分比（1..=100，原生 powrprof CPMAXCORES）
    pub max_cores_pct: Option<u32>,
    /// 频率上限 FMax（MHz），通过 RSMU 0x70 下发；None 表示本次不修改频率上限
    #[serde(default)]
    pub fmax_mhz: Option<u32>,
}

/// 8940HX 实测固件默认 FMax（关闭定频时恢复此值，单位 MHz）
pub const DEFAULT_FMAX_MHZ: u32 = 5350;

/// 面板首次开启定频时的推荐目标频率（MHz），兼顾游戏性能与温度
const INITIAL_FMAX_MHZ: u32 = 4500;

fn default_fmax_mhz() -> u32 {
    INITIAL_FMAX_MHZ
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmaxStatus {
    /// 是否支持 FMax 读写（AMD SMU 可用且 0x6E 回读成功）
    pub supported: bool,
    /// 硬件实时回读的 FMax 上限（MHz），读取失败为 None
    pub current_fmax_mhz: Option<u32>,
    /// 守护进程最近一次成功下发并通过校验的 FMax（MHz）
    pub last_applied_mhz: Option<u32>,
    /// PM Table 实时回读的功耗/温度墙（诊断用，固件不支持时为空）
    pub pm_stapm_w: Option<f32>,
    pub pm_stapm_value_w: Option<f32>,
    pub pm_fast_w: Option<f32>,
    pub pm_slow_w: Option<f32>,
    pub pm_tctl_limit_c: Option<f32>,
    pub pm_tctl_value_c: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerCoreCoEntry {
    pub ccd: u8,
    pub core: u8,
    pub mv: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerCoreCoResult {
    pub ccd: u8,
    pub core: u8,
    pub mv: i32,
    pub status: u8,
    pub mailbox: String,
    pub arg: u32,
    /// 写入后 RSMU 0xD5 回读值；None 表示固件不支持回读或命令被拒绝
    #[serde(default)]
    pub readback: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerCoreCoProbeResult {
    pub ok: bool,
    pub status: u8,
    pub mailbox: String,
    pub args: Vec<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoCoConfig {
    /// 每次降压步进（正整数，如 5 表示每次 -5mV）
    pub step_mv: i32,
    /// 下限目标（负数，如 -30）
    pub min_mv: i32,
    /// 每个核心每档烤机秒数（如 15）
    pub duration_per_step_sec: u32,
    /// 找到临界值后自动回调的安全余量（正整数，如 3 表示 +3mV）
    pub safety_margin_mv: i32,
    /// 为 true 时跳过已完成的核心，从断点继续测试剩余核心
    #[serde(default)]
    pub resume: bool,
}

impl Default for AutoCoConfig {
    fn default() -> Self {
        Self {
            step_mv: 5,
            min_mv: -30,
            duration_per_step_sec: 360,
            safety_margin_mv: 5,
            resume: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreTuneState {
    pub ccd: u8,
    pub core: u8,
    /// pending | testing | passed | failed | capped
    pub status: String,
    pub best_mv: i32,
    pub testing_mv: i32,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoCoStatus {
    pub running: bool,
    pub current_ccd: Option<u8>,
    pub current_core: Option<u8>,
    pub current_mv: i32,
    pub step_progress_pct: u8,
    pub completed_cores: usize,
    pub total_cores: usize,
    pub message: String,
    pub crash_recovered_note: Option<String>,
    /// 当前推荐值是否已通过全核综合验证
    pub verified: bool,
    /// 被测核心的实际频率
    pub current_mhz: Option<u32>,
    pub cores: Vec<CoreTuneState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorProfileInfo {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayColorStatus {
    pub panel_id: String,
    pub active_profile: Option<String>,
    pub profiles: Vec<ColorProfileInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerSchemeInfo {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuOcConfig {
    pub core_lock_mhz: Option<u32>,
    pub core_offset_mhz: Option<i32>,
    pub mem_offset_mhz: Option<i32>,
    pub temp_limit_c: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanCurvePoint {
    pub temp_c: u8,
    pub large_rpm: u16,
    pub small_rpm: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanCurveConfig {
    pub enabled: bool,
    pub interval_ms: u32,
    pub hysteresis_c: u8,
    /// 为 true 时保持当前性能模式（如斗战满血功耗墙）不变，不因低目标转速自动降档回安静模式
    #[serde(default)]
    pub keep_current_thermal_mode: bool,
    pub points: Vec<FanCurvePoint>,
}

impl Default for FanCurveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_ms: 5000,
            hysteresis_c: 3,
            keep_current_thermal_mode: false,
            points: vec![
                FanCurvePoint { temp_c: 40, large_rpm: 1900, small_rpm: 1700 },
                FanCurvePoint { temp_c: 50, large_rpm: 2200, small_rpm: 2000 },
                FanCurvePoint { temp_c: 60, large_rpm: 2900, small_rpm: 4800 },
                FanCurvePoint { temp_c: 70, large_rpm: 3500, small_rpm: 6400 },
                FanCurvePoint { temp_c: 80, large_rpm: 4000, small_rpm: 7500 },
                FanCurvePoint { temp_c: 90, large_rpm: 4400, small_rpm: 8200 },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanCurveStatus {
    pub active: bool,
    pub routed_mode: u8,
    pub current_itsm: u8,
    pub last_large_target_rpm: u16,
    pub last_small_target_rpm: u16,
    pub last_hotspot_c: u8,
    pub deviation_alert: bool,
    /// 失控保护触发原因；有值时风扇已停止接管并交还 BIOS
    #[serde(default)]
    pub protection: Option<String>,
    /// 交还 BIOS 的指令尚未成功，后台正在重试
    #[serde(default)]
    pub release_pending: bool,
    /// 手动定速目标（未手动定速时为空）
    #[serde(default)]
    pub manual_large_rpm: Option<u16>,
    #[serde(default)]
    pub manual_small_rpm: Option<u16>,
    pub config: FanCurveConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRule {
    pub id: String,
    pub name: String,
    pub exe_name: String,
    pub profile_id: String,
    pub steam_app_id: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ControlPanelState {
    pub stapm_enabled: bool,
    pub stapm_w: u32,
    pub fast_enabled: bool,
    pub fast_w: u32,
    pub slow_enabled: bool,
    pub slow_w: u32,
    pub temp_enabled: bool,
    pub temp_limit: u32,
    pub limit_cores_enabled: bool,
    pub active_cores_limit: u32,
    pub turbo_off: bool,
    pub all_core_co_enabled: bool,
    pub co_all: i32,
    pub per_core_enabled: bool,
    pub per_core: Vec<i32>,
    pub gpu_lock_enabled: bool,
    pub gpu_lock_mhz: u32,
    pub gpu_core_offset_enabled: bool,
    pub gpu_core_offset: i32,
    pub gpu_mem_offset_enabled: bool,
    pub gpu_mem_freq: i32,
    pub gpu_temp_limit_enabled: bool,
    pub gpu_temp_limit: u32,
    /// 定频（频率上限 FMax）开关
    pub fmax_enabled: bool,
    /// 定频目标频率上限（MHz）
    #[serde(default = "default_fmax_mhz")]
    pub fmax_mhz: u32,
}

impl Default for ControlPanelState {
    fn default() -> Self {
        Self {
            stapm_enabled: false,
            stapm_w: 65,
            fast_enabled: false,
            fast_w: 95,
            slow_enabled: false,
            slow_w: 80,
            temp_enabled: false,
            temp_limit: 90,
            limit_cores_enabled: false,
            active_cores_limit: 16,
            turbo_off: false,
            all_core_co_enabled: false,
            co_all: -10,
            per_core_enabled: false,
            per_core: vec![-10; 16],
            gpu_lock_enabled: false,
            gpu_lock_mhz: 3100,
            gpu_core_offset_enabled: false,
            gpu_core_offset: 0,
            gpu_mem_offset_enabled: false,
            gpu_mem_freq: 12001,
            gpu_temp_limit_enabled: false,
            gpu_temp_limit: 87,
            fmax_enabled: false,
            fmax_mhz: INITIAL_FMAX_MHZ,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupBundle {
    pub version: String,
    pub hardware_signature: String,
    pub exported_at: String,
    pub categories: Vec<String>,
    pub fan_curve: Option<FanCurveConfig>,
    pub game_rules: Option<Vec<GameRule>>,
    pub hotkeys: Option<serde_json::Value>,
    pub appearance: Option<serde_json::Value>,
}

// ============================================================================
// Named Pipe JSON-Line RPC 请求与响应
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", content = "payload", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping,
    /// 优雅退出守护进程（供自动更新/热重启使用，无需外部 taskkill 强杀）
    Shutdown,
    GetCapabilities,
    GetTelemetry,
    /// 通知守护进程当前 UI 是否可见（不可见时自动降频采样，零唤醒浪费）
    SetUiVisible { visible: bool },
    SetThermalMode { mode: ThermalMode },
    SetPowerPlan { plan: PowerPlan },
    ListPowerSchemes,
    SetPowerSchemeByGuid { guid: String },
    ApplyCpuPower(CpuPowerConfig),
    GetFmaxStatus,
    ApplyPerCoreCo { entries: Vec<PerCoreCoEntry> },
    ResetPerCoreCo,
    ProbePerCoreCo,
    StartAutoCo(AutoCoConfig),
    StopAutoCo,
    GetAutoCoStatus,
    /// 兼容旧调用：返回当前 ITSM 模式对应的控制面板配置
    GetControlState,
    /// 兼容旧调用：保存当前 ITSM 模式对应的控制面板配置
    SaveControlState(ControlPanelState),
    /// 读取指定性能模式独立保存的控制面板配置
    GetControlStateForMode { mode: ThermalMode },
    /// 保存指定性能模式独立保存的控制面板配置
    SaveControlStateForMode { mode: ThermalMode, state: ControlPanelState },
    /// 一次性读取四档性能模式的控制面板配置（供界面切换时预载）
    GetAllControlStates,
    ApplyGpuOc(GpuOcConfig),
    SetFanManual { fan_type: u8, enable: bool, speed_rpm100: Option<u8> },
    GetFanCurve,
    UpdateFanCurve(FanCurveConfig),
    SetGpuMuxMode { mode: GpuMuxMode },
    SetKbBacklight { level: u8 },
    SetFnLock { enabled: bool },
    SetTouchpadLock { locked: bool },
    GetDisplayColorStatus,
    AutoCalibrateDisplay,
    ApplyColorProfile { file_name: String },
    ResetColorProfile,
    ListGameRules,
    SaveGameRules { rules: Vec<GameRule> },
    ExportBackup { categories: Vec<String> },
    ImportBackup(BackupBundle),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcEnvelope {
    pub id: u64,
    pub request: IpcRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcResponse {
    pub id: u64,
    pub ok: bool,
    pub data: Option<serde_json::Value>,
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn success<T: Serialize>(id: u64, value: T) -> Self {
        match serde_json::to_value(value) {
            Ok(v) => Self { id, ok: true, data: Some(v), error: None },
            Err(e) => Self::err(id, format!("serialize error: {e}")),
        }
    }

    pub fn err(id: u64, msg: impl Into<String>) -> Self {
        Self { id, ok: false, data: None, error: Some(msg.into()) }
    }
}
