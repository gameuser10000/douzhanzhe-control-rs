import type {
  BackupBundle,
  FanCurveConfig,
  FanCurveStatus,
  GameRule,
  HardwareCapabilities,
  IpcRequest,
  TelemetryFrame,
  ThermalMode,
} from "../types/protocol";
import type { RawInventory } from "./inventory";
import { isBlockedByAutoCo } from "./autoCoGuard";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

// ============================================================================
// 浏览器开发模式下的本地状态模拟器（与 Rust Daemon 行为 1:1 对齐）
// ============================================================================

const mockCapabilities: HardwareCapabilities = {
  cpuVendor: "amd",
  cpuName: "AMD Ryzen 9 8940HX (Dragon Range)",
  gpuName: "NVIDIA GeForce RTX 4060 Laptop GPU",
  modelName: "DOUZHANZHE 战7000 锐龙版 2025",
  hardwareSignature: "d7000-8940hx-rtx4060-9f3a2c1b",
  pawnIoReady: true,
  wmiReady: true,
  nvapiReady: true,
  supportsStapmLimit: true,
  supportsFastSlowLimit: true,
  supportsTempLimit: true,
  supportsCurveOptimizerAll: true,
  supportsCurveOptimizerPerCore: true,
  supportsFanCurve: true,
  supportsManualFan: true,
  supportsMuxSwitch: true,
  supportsEcBacklight: true,
  supportsKeyboardLocks: true,
  supportsGpuOc: true,
  perCoreTopology: {
    ccdCount: 2,
    coresPerCcd: 8,
    minOffsetMv: -30,
    maxOffsetMv: 0,
  },
};

let mockThermalMode = 0;
const defaultMockControlState = {
  stapmEnabled: false,
  stapmW: 65,
  fastEnabled: false,
  fastW: 95,
  slowEnabled: false,
  slowW: 80,
  tempEnabled: false,
  tempLimit: 90,
  limitCoresEnabled: false,
  activeCoresLimit: 16,
  turboOff: false,
  allCoreCoEnabled: false,
  coAll: -10,
  perCoreEnabled: false,
  perCore: Array.from({ length: 16 }, () => -10),
  gpuLockEnabled: false,
  gpuLockMhz: 3100,
  gpuCoreOffsetEnabled: false,
  gpuCoreOffset: 0,
  gpuMemOffsetEnabled: false,
  gpuMemFreq: 12001,
  gpuTempLimitEnabled: false,
  gpuTempLimit: 87,
  fmaxEnabled: false,
  fmaxMhz: 4500,
};
let mockControlStatesByMode: Record<ThermalMode, typeof defaultMockControlState> = {
  office: structuredClone(defaultMockControlState),
  beast: structuredClone(defaultMockControlState),
  silent: structuredClone(defaultMockControlState),
  gaming: structuredClone(defaultMockControlState),
};
const mockActiveMode = (): ThermalMode =>
  (["office", "beast", "silent", "gaming"] as ThermalMode[])[mockThermalMode] ?? "office";
let mockGpuMode = 1;
let mockPowerPlan = 0;
let mockFmaxMhz = 5350;
let mockKbBacklight = 2;
let mockFnLock = false;
let mockTouchpadLock = false;

let mockFanCurve: FanCurveConfig = {
  enabled: true,
  intervalMs: 5000,
  hysteresisC: 3,
  points: [
    { tempC: 40, largeRpm: 1900, smallRpm: 1700 },
    { tempC: 50, largeRpm: 2200, smallRpm: 2000 },
    { tempC: 60, largeRpm: 2900, smallRpm: 4800 },
    { tempC: 70, largeRpm: 3500, smallRpm: 6400 },
    { tempC: 80, largeRpm: 4000, smallRpm: 7500 },
    { tempC: 90, largeRpm: 4400, smallRpm: 8200 },
  ],
};

let mockManualRpm: [number | null, number | null] = [null, null];

let mockGameRules: GameRule[] = [
  {
    id: "rule-cyberpunk",
    name: "Cyberpunk 2077",
    exeName: "Cyberpunk2077.exe",
    profileId: "gaming",
    steamAppId: "1091500",
    enabled: true,
  },
  {
    id: "rule-wukong",
    name: "黑神话：悟空",
    exeName: "b1-Win64-Shipping.exe",
    profileId: "beast",
    steamAppId: "2358720",
    enabled: true,
  },
];

function nextMockTelemetry(): TelemetryFrame {
  const jitter = (base: number, span: number) =>
    Math.round(base + (Math.random() - 0.5) * span);
  const cpuTemp = jitter(58 + mockThermalMode * 3, 4);
  const gpuTemp = jitter(52 + mockThermalMode * 2, 4);
  const largeRpm = jitter(2600 + mockThermalMode * 450, 120);
  const smallRpm = jitter(3800 + mockThermalMode * 900, 180);

  return {
    timestampMs: Date.now(),
    cpuTempC: cpuTemp,
    cpuUsagePct: jitter(24, 10),
    cpuPowerW: Number((34.5 + Math.random() * 6).toFixed(1)),
    cpuFreqMhz: jitter(4250, 200),
    gpuTempC: gpuTemp,
    gpuUsagePct: jitter(18, 8),
    gpuPowerW: Number((22.0 + Math.random() * 5).toFixed(1)),
    gpuFreqMhz: jitter(1890, 80),
    gpuVramUsedMb: 2480,
    gpuVramTotalMb: 8192,
    memUsedMb: 14200,
    memTotalMb: 32768,
    diskUsedPct: 62,
    diskFreeGb: 382,
    diskTotalGb: 1000,
    fanLargeRpm: largeRpm,
    fanLargePct: Math.min(100, Math.round((largeRpm / 4400) * 100)),
    fanSmallRpm: smallRpm,
    fanSmallPct: Math.min(100, Math.round((smallRpm / 8200) * 100)),
    thermalMode: mockThermalMode,
    gpuMode: mockGpuMode,
    powerPlan: mockPowerPlan,
    kbBacklight: mockKbBacklight,
    fnLock: mockFnLock,
    touchpadLock: mockTouchpadLock,
    ecCpuTempRaw: cpuTemp,
    ecGpuTempRaw: gpuTemp,
  };
}

let mockAutoCoRunning = false;
let mockAutoCoResumeMode = 0;
let mockAutoCoTimer: ReturnType<typeof setTimeout> | null = null;

function mockStopAutoCo() {
  mockAutoCoRunning = false;
  if (mockAutoCoTimer) {
    clearTimeout(mockAutoCoTimer);
    mockAutoCoTimer = null;
  }
  mockThermalMode = mockAutoCoResumeMode;
}

async function mockRpc(request: IpcRequest): Promise<unknown> {
  if (isBlockedByAutoCo(request.op, mockAutoCoRunning)) {
    return { applied: false, skipped: "auto_co" };
  }
  switch (request.op) {
    case "ping":
      return { status: "ok", version: "3.0.2-mock" };
    case "get_capabilities":
      return mockCapabilities;
    case "get_telemetry":
      return nextMockTelemetry();
    case "set_ui_visible":
      return true;
    case "set_thermal_mode": {
      const map = { office: 0, beast: 1, silent: 2, gaming: 3 };
      mockThermalMode = map[request.payload.mode];
      return true;
    }
    case "set_power_plan": {
      const map = { balanced: 0, highPerformance: 1, powerSaver: 2 };
      mockPowerPlan = map[request.payload.plan];
      return true;
    }
    case "list_power_schemes":
      return [
        { guid: "381b4222-f694-41f0-9685-ff5bb260df2e", name: "平衡", active: mockPowerPlan === 0 },
        { guid: "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", name: "高性能", active: mockPowerPlan === 1 },
        { guid: "a1841308-3541-4fab-bc81-f71556f20b4a", name: "节能", active: mockPowerPlan === 2 },
      ];
    case "set_power_scheme_by_guid":
      return true;
    case "apply_cpu_power":
      if (request.payload.fmaxMhz !== undefined) {
        mockFmaxMhz = request.payload.fmaxMhz;
      }
      return true;
    case "apply_gpu_oc":
      return true;
    case "set_fan_manual": {
      const { fanType, enable, speedRpm100 } = request.payload;
      mockManualRpm[fanType === 0 ? 0 : 1] = enable ? (speedRpm100 ?? 0) * 100 : null;
      return true;
    }
    case "get_fmax_status":
      return {
        supported: true,
        currentFmaxMhz: mockFmaxMhz,
        lastAppliedMhz: mockFmaxMhz,
        pmStapmW: 45,
        pmStapmValueW: 34.2,
        pmFastW: 55,
        pmSlowW: 50,
        pmTctlLimitC: 85,
        pmTctlValueC: 72.5,
      };
    case "apply_per_core_co":
      return request.payload.entries.map((e) => ({ ...e, status: 1, mailbox: "rsmu", arg: 0 }));
    case "reset_per_core_co":
      return [];
    case "probe_per_core_co":
      return { ok: true, status: 1, mailbox: "rsmu", args: [0x1235], error: null };
    case "start_auto_co": {
      if (mockAutoCoRunning) return true;
      mockAutoCoRunning = true;
      mockAutoCoResumeMode = mockThermalMode;
      mockThermalMode = 3; // 斗战
      mockAutoCoTimer = setTimeout(() => mockStopAutoCo(), 4000);
      return true;
    }
    case "stop_auto_co":
      mockStopAutoCo();
      return true;
    case "get_auto_co_status":
      return {
        running: mockAutoCoRunning,
        currentCcd: null,
        currentCore: null,
        currentMv: 0,
        stepProgressPct: 0,
        completedCores: 0,
        totalCores: 16,
        message: "就绪：点击开始将逐核绑核压测并自动寻找每核稳定降压值",
        crashRecoveredNote: null,
        verified: false,
        currentMhz: null,
        cores: Array.from({ length: 16 }, (_, i) => ({
          ccd: Math.floor(i / 8),
          core: i % 8,
          status: "pending",
          bestMv: 0,
          testingMv: 0,
          note: "等待测试",
        })),
      };
    case "get_control_state":
      return mockControlStatesByMode[mockActiveMode()];
    case "save_control_state":
      mockControlStatesByMode[mockActiveMode()] = request.payload;
      return true;
    case "get_control_state_for_mode":
      return mockControlStatesByMode[request.payload.mode];
    case "save_control_state_for_mode":
      mockControlStatesByMode[request.payload.mode] = request.payload.state;
      return true;
    case "get_all_control_states":
      return mockControlStatesByMode;
    case "get_fan_curve": {
      const status: FanCurveStatus = {
        active: mockFanCurve.enabled,
        routedMode: mockThermalMode,
        currentItsm: mockThermalMode,
        lastLargeTargetRpm: 2900,
        lastSmallTargetRpm: 4800,
        lastHotspotC: 60,
        deviationAlert: false,
        protection: null,
        releasePending: false,
        manualLargeRpm: mockManualRpm[0],
        manualSmallRpm: mockManualRpm[1],
        config: mockFanCurve,
      };
      return status;
    }
    case "update_fan_curve":
      if (mockFanCurve.enabled || request.payload.enabled) mockManualRpm = [null, null];
      mockFanCurve = request.payload;
      return true;
    case "set_gpu_mux_mode": {
      const map = { hybrid: 0, discrete: 1, integrated: 2 };
      mockGpuMode = map[request.payload.mode];
      return true;
    }
    case "set_kb_backlight":
      mockKbBacklight = request.payload.level;
      return true;
    case "set_fn_lock":
      mockFnLock = request.payload.enabled;
      return true;
    case "set_touchpad_lock":
      mockTouchpadLock = request.payload.locked;
      return true;
    case "get_display_color_status":
      return {
        panelId: "DISPLAY\\BOE0D5E",
        activeProfile: "BOE0D85.icc",
        profiles: [
          { id: "BOE0D85", name: "原厂京东方校色 (BOE0D85)", fileName: "BOE0D85.icc", recommended: true },
          { id: "TMA2092", name: "原厂天马校色 (TMA2092)", fileName: "TMA2092.icc", recommended: false },
        ],
      };
    case "auto_calibrate_display":
      return { panelId: "BOE0D5E", fileName: "BOE0D85.icc" };
    case "apply_color_profile":
    case "reset_color_profile":
      return true;
    case "list_game_rules":
      return mockGameRules;
    case "save_game_rules":
      mockGameRules = request.payload.rules;
      return true;
    case "export_backup": {
      const bundle: BackupBundle = {
        version: "3.0.2",
        hardwareSignature: mockCapabilities.hardwareSignature,
        exportedAt: new Date().toISOString(),
        categories: request.payload.categories,
        fanCurve: request.payload.categories.includes("params") ? mockFanCurve : undefined,
        gameRules: request.payload.categories.includes("games") ? mockGameRules : undefined,
      };
      return bundle;
    }
    case "import_backup":
      if (request.payload.hardwareSignature !== mockCapabilities.hardwareSignature) {
        throw new Error("硬件签名不一致，整份备份已拒绝");
      }
      if (request.payload.fanCurve) mockFanCurve = request.payload.fanCurve;
      if (request.payload.gameRules) mockGameRules = request.payload.gameRules;
      return true;
  }
}

/** 整机硬件清单，由界面进程直接只读查询 */
export async function fetchInventory(): Promise<RawInventory> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<RawInventory>("hardware_inventory");
  }
  return (await import("./inventory.sample")).sampleInventory;
}

export async function daemonRpc<T = unknown>(request: IpcRequest): Promise<T> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<T>("daemon_rpc", { request });
  }
  return (await mockRpc(request)) as T;
}

// ============================================================================
// OTA 更新（GitHub Releases）。浏览器开发模式下没有宿主进程，只走 mock。
// ============================================================================

export interface UpdateCheckResult {
  ok: boolean;
  available: boolean;
  current: string;
  latest: string;
  tag?: string;
  name?: string;
  notes?: string;
  publishedAt?: string;
  htmlUrl?: string;
  assetName?: string;
  assetUrl?: string;
  sizeBytes?: number;
  sha256?: string;
}

export interface UpdateDownloadResult extends UpdateCheckResult {
  archivePath?: string;
  packageDir?: string;
  setupScript?: string;
}

export interface UpdateProgress {
  type: "progress";
  stage: "check" | "download" | "verify" | "extract" | "ready" | string;
  percent: number;
  message: string;
}

const mockUpdateCheck: UpdateCheckResult = {
  ok: true,
  available: false,
  current: "3.0.2",
  latest: "3.0.2",
  name: "斗战者控制台 v3.0.2",
  notes: "浏览器开发模式下仅展示占位结果。",
  htmlUrl: "https://github.com/gameuser10000/douzhanzhe-control-rs/releases/latest",
};

/** 当前运行版本；宿主命令不可用时回落到前端常量 */
export async function fetchAppVersion(): Promise<string> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<string>("app_version");
  }
  return mockUpdateCheck.current;
}

export async function checkForUpdate(): Promise<UpdateCheckResult> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<UpdateCheckResult>("update_check");
  }
  return mockUpdateCheck;
}

export async function downloadUpdate(): Promise<UpdateDownloadResult> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<UpdateDownloadResult>("update_download");
  }
  return { ...mockUpdateCheck, packageDir: "" };
}

export async function applyUpdate(packageDir: string): Promise<void> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("update_apply", { packageDir });
    return;
  }
  throw new Error("浏览器模式下无法执行安装，请在桌面端使用");
}

/** 订阅下载进度，返回取消函数 */
export async function onUpdateProgress(
  handler: (progress: UpdateProgress) => void
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  const unlisten = await listen<UpdateProgress>("dz-update", (event) => handler(event.payload));
  return unlisten;
}
