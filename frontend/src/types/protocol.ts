export type CpuVendor = "amd" | "intel" | "unknown";
export type ThermalMode = "office" | "beast" | "silent" | "gaming";
export type GpuMuxMode = "hybrid" | "discrete" | "integrated";
export type PowerPlan = "balanced" | "highPerformance" | "powerSaver";

export interface PerCoreCoTopology {
  ccdCount: number;
  coresPerCcd: number;
  minOffsetMv: number;
  maxOffsetMv: number;
}

export interface HardwareCapabilities {
  cpuVendor: CpuVendor;
  cpuName: string;
  gpuName: string;
  modelName: string;
  hardwareSignature: string;
  pawnIoReady: boolean;
  wmiReady: boolean;
  nvapiReady: boolean;
  supportsStapmLimit: boolean;
  supportsFastSlowLimit: boolean;
  supportsTempLimit: boolean;
  supportsCurveOptimizerAll: boolean;
  supportsCurveOptimizerPerCore: boolean;
  supportsFanCurve: boolean;
  supportsManualFan: boolean;
  supportsMuxSwitch: boolean;
  supportsEcBacklight: boolean;
  supportsKeyboardLocks: boolean;
  supportsGpuOc: boolean;
  perCoreTopology: PerCoreCoTopology | null;
}

export interface TelemetryFrame {
  timestampMs: number;
  cpuTempC: number;
  cpuUsagePct: number;
  cpuPowerW: number;
  cpuFreqMhz: number;
  gpuTempC: number;
  gpuUsagePct: number;
  gpuPowerW: number;
  gpuFreqMhz: number;
  gpuVramUsedMb: number;
  gpuVramTotalMb: number;
  memUsedMb: number;
  memTotalMb: number;
  diskUsedPct: number;
  diskFreeGb: number;
  diskTotalGb: number;
  fanLargeRpm: number;
  fanLargePct: number;
  fanSmallRpm: number;
  fanSmallPct: number;
  thermalMode: number;
  gpuMode: number;
  powerPlan: number;
  kbBacklight: number;
  fnLock: boolean;
  touchpadLock: boolean;
  ecCpuTempRaw: number;
  ecGpuTempRaw: number;
}

export interface CpuPowerConfig {
  stapmMw?: number;
  fastMw?: number;
  slowMw?: number;
  tempLimitC?: number;
  coAllMv?: number;
  turboDisabled?: boolean;
  maxCoresPct?: number;
  fmaxMhz?: number;
}

export interface FmaxStatus {
  supported: boolean;
  currentFmaxMhz: number | null;
  lastAppliedMhz: number | null;
  pmStapmW: number | null;
  pmStapmValueW: number | null;
  pmFastW: number | null;
  pmSlowW: number | null;
  pmTctlLimitC: number | null;
  pmTctlValueC: number | null;
}

export interface PerCoreCoEntry {
  ccd: number;
  core: number;
  mv: number;
}

export interface PerCoreCoProbeResult {
  ok: boolean;
  status: number;
  mailbox: string;
  args: number[];
  error?: string | null;
}

export interface AutoCoConfig {
  stepMv: number;
  minMv: number;
  durationPerStepSec: number;
  safetyMarginMv: number;
  resume?: boolean;
}

export interface CoreTuneState {
  ccd: number;
  core: number;
  status: "pending" | "testing" | "passed" | "failed" | "capped" | "floor" | string;
  bestMv: number;
  testingMv: number;
  note: string;
}

export interface AutoCoStatus {
  running: boolean;
  currentCcd: number | null;
  currentCore: number | null;
  currentMv: number;
  stepProgressPct: number;
  completedCores: number;
  totalCores: number;
  message: string;
  crashRecoveredNote: string | null;
  /** 当前推荐值是否已通过全核综合验证 */
  verified: boolean;
  /** 被测核心的实际频率 */
  currentMhz: number | null;
  cores: CoreTuneState[];
}

export interface ColorProfileInfo {
  id: string;
  name: string;
  fileName: string;
  recommended: boolean;
}

export interface DisplayColorStatus {
  panelId: string;
  activeProfile: string | null;
  profiles: ColorProfileInfo[];
}

export interface PowerSchemeInfo {
  guid: string;
  name: string;
  active: boolean;
}

export interface GpuOcConfig {
  coreLockMhz?: number;
  coreOffsetMhz?: number;
  memOffsetMhz?: number;
  tempLimitC?: number;
}

export interface FanCurvePoint {
  tempC: number;
  largeRpm: number;
  smallRpm: number;
}

export interface FanCurveConfig {
  enabled: boolean;
  intervalMs: number;
  hysteresisC: number;
  keepCurrentThermalMode?: boolean;
  points: FanCurvePoint[];
}

export interface FanCurveStatus {
  active: boolean;
  routedMode: number;
  currentItsm: number;
  lastLargeTargetRpm: number;
  lastSmallTargetRpm: number;
  lastHotspotC: number;
  deviationAlert: boolean;
  /** 失控保护触发原因；有值时风扇已停止接管并交还 BIOS */
  protection?: string | null;
  /** 交还 BIOS 的指令尚未成功，后台正在重试 */
  releasePending?: boolean;
  manualLargeRpm?: number | null;
  manualSmallRpm?: number | null;
  config: FanCurveConfig;
}

export interface GameRule {
  id: string;
  name: string;
  exeName: string;
  profileId: string;
  steamAppId?: string;
  enabled: boolean;
}

export interface ControlPanelState {
  stapmEnabled: boolean;
  stapmW: number;
  fastEnabled: boolean;
  fastW: number;
  slowEnabled: boolean;
  slowW: number;
  tempEnabled: boolean;
  tempLimit: number;
  limitCoresEnabled: boolean;
  activeCoresLimit: number;
  turboOff: boolean;
  allCoreCoEnabled: boolean;
  coAll: number;
  perCoreEnabled: boolean;
  perCore: number[];
  gpuLockEnabled: boolean;
  gpuLockMhz: number;
  gpuCoreOffsetEnabled: boolean;
  gpuCoreOffset: number;
  gpuMemOffsetEnabled: boolean;
  gpuMemFreq: number;
  gpuTempLimitEnabled: boolean;
  gpuTempLimit: number;
  fmaxEnabled: boolean;
  fmaxMhz: number;
}

export interface BackupBundle {
  version: string;
  hardwareSignature: string;
  exportedAt: string;
  categories: string[];
  fanCurve?: FanCurveConfig;
  gameRules?: GameRule[];
  hotkeys?: Record<string, string>;
  appearance?: Record<string, string>;
}

export type IpcRequest =
  | { op: "ping" }
  | { op: "get_capabilities" }
  | { op: "get_telemetry" }
  | { op: "set_ui_visible"; payload: { visible: boolean } }
  | { op: "set_thermal_mode"; payload: { mode: ThermalMode } }
  | { op: "set_power_plan"; payload: { plan: PowerPlan } }
  | { op: "list_power_schemes" }
  | { op: "set_power_scheme_by_guid"; payload: { guid: string } }
  | { op: "apply_cpu_power"; payload: CpuPowerConfig }
  | { op: "get_fmax_status" }
  | { op: "apply_per_core_co"; payload: { entries: PerCoreCoEntry[] } }
  | { op: "reset_per_core_co" }
  | { op: "probe_per_core_co" }
  | { op: "start_auto_co"; payload: AutoCoConfig }
  | { op: "stop_auto_co" }
  | { op: "get_auto_co_status" }
  | { op: "get_control_state" }
  | { op: "save_control_state"; payload: ControlPanelState }
  | { op: "get_control_state_for_mode"; payload: { mode: ThermalMode } }
  | { op: "save_control_state_for_mode"; payload: { mode: ThermalMode; state: ControlPanelState } }
  | { op: "get_all_control_states" }
  | { op: "apply_gpu_oc"; payload: GpuOcConfig }
  | { op: "set_fan_manual"; payload: { fanType: number; enable: boolean; speedRpm100?: number } }
  | { op: "get_fan_curve" }
  | { op: "update_fan_curve"; payload: FanCurveConfig }
  | { op: "set_gpu_mux_mode"; payload: { mode: GpuMuxMode } }
  | { op: "set_kb_backlight"; payload: { level: number } }
  | { op: "set_fn_lock"; payload: { enabled: boolean } }
  | { op: "set_touchpad_lock"; payload: { locked: boolean } }
  | { op: "get_display_color_status" }
  | { op: "auto_calibrate_display" }
  | { op: "apply_color_profile"; payload: { fileName: string } }
  | { op: "reset_color_profile" }
  | { op: "list_game_rules" }
  | { op: "save_game_rules"; payload: { rules: GameRule[] } }
  | { op: "export_backup"; payload: { categories: string[] } }
  | { op: "import_backup"; payload: BackupBundle };

export const THERMAL_MODE_META: Record<
  number,
  { key: ThermalMode; label: string; desc: string }
> = {
  2: { key: "silent", label: "安静模式", desc: "低噪节能，适合夜间与轻办公" },
  0: { key: "office", label: "均衡模式", desc: "性能与温控自动平衡" },
  1: { key: "beast", label: "野兽模式", desc: "高功耗释放，畅玩 3A 大作" },
  3: { key: "gaming", label: "斗战模式", desc: "极限满血释放与最高风扇上限" },
};
