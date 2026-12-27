import { useCallback, useEffect, useState } from "react";
import {
  Cpu,
  Fan,
  Gamepad2,
  Home,
  Layers,
  Settings as SettingsIcon,
  Sliders,
} from "lucide-react";
import { PowerMark } from "./components/PowerMark";
import { TitleBar } from "./components/TitleBar";
import { machineName, type RawInventory } from "./lib/inventory";
import { daemonRpc, fetchInventory, isTauriRuntime } from "./lib/ipc";
import { ControlPanel } from "./pages/ControlPanel";
import { Dashboard } from "./pages/Dashboard";
import { FanControl } from "./pages/FanControl";
import { Games } from "./pages/Games";
import { PlatformControl } from "./pages/PlatformControl";
import { Settings } from "./pages/Settings";
import { SysInfo } from "./pages/SysInfo";
import type { HardwareCapabilities, TelemetryFrame } from "./types/protocol";
import { THERMAL_MODE_META } from "./types/protocol";

type TabId = "dashboard" | "control" | "fan" | "platform" | "games" | "sysinfo" | "settings";

const NAV_ITEMS: Array<{ id: TabId; label: string; icon: typeof Home }> = [
  { id: "dashboard", label: "仪表盘", icon: Home },
  { id: "control", label: "控制面板", icon: Sliders },
  { id: "fan", label: "风扇控制", icon: Fan },
  { id: "platform", label: "平台控制", icon: Layers },
  { id: "games", label: "游戏", icon: Gamepad2 },
  { id: "sysinfo", label: "系统信息", icon: Cpu },
  { id: "settings", label: "设置", icon: SettingsIcon },
];

export function App() {
  const [tab, setTab] = useState<TabId>("dashboard");
  const [caps, setCaps] = useState<HardwareCapabilities | null>(null);
  const [telemetry, setTelemetry] = useState<TelemetryFrame | null>(null);
  const [connected, setConnected] = useState(false);
  const [inventory, setInventory] = useState<RawInventory | null>(null);
  const [inventoryLoading, setInventoryLoading] = useState(false);
  const [inventoryError, setInventoryError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const notify = useCallback((msg: string) => {
    setToast(msg);
  }, []);

  const activeMode = THERMAL_MODE_META[telemetry?.thermalMode ?? 0]?.key ?? "office";

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 2800);
    return () => clearTimeout(t);
  }, [toast]);

  const fetchCapabilities = useCallback(async () => {
    try {
      const c = await daemonRpc<HardwareCapabilities>({ op: "get_capabilities" });
      setCaps(c);
      setConnected(true);
    } catch {
      setConnected(false);
    }
  }, []);

  const loadInventory = useCallback(async () => {
    setInventoryLoading(true);
    setInventoryError(null);
    try {
      setInventory(await fetchInventory());
    } catch (e) {
      setInventoryError(String(e));
    } finally {
      setInventoryLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadInventory();
  }, [loadInventory]);

  const fetchTelemetry = useCallback(async () => {
    try {
      const frame = await daemonRpc<TelemetryFrame>({ op: "get_telemetry" });
      setTelemetry(frame);
      setConnected(true);
    } catch {
      setConnected(false);
    }
  }, []);

  // 若服务热重启或首帧错过，一旦连上自动补拉 capabilities，避免按钮/滑块一直置灰
  useEffect(() => {
    if (connected && !caps) {
      void fetchCapabilities();
    }
  }, [connected, caps, fetchCapabilities]);

  useEffect(() => {
    void fetchCapabilities();
    void fetchTelemetry();
    const timer = setInterval(() => void fetchTelemetry(), 1000);
    return () => clearInterval(timer);
  }, [fetchCapabilities, fetchTelemetry]);

  const status = connected ? (isTauriRuntime() ? "已连接" : "模拟态") : "未连接";
  const pageTitle =
    tab === "dashboard" ? "斗战者控制台" : (NAV_ITEMS.find((i) => i.id === tab)?.label ?? "");

  return (
    <div data-mode={activeMode} className="app-bg flex h-screen text-slate-100">
      {/* 左侧图标栏：悬停或键盘聚焦时向右展开名称 */}
      <aside className="relative z-40 flex w-[76px] shrink-0 flex-col bg-gradient-to-b from-[#0f1117] to-black">
        <div data-tauri-drag-region className="flex h-[88px] shrink-0 items-center justify-center">
          <PowerMark className="pointer-events-none h-11 w-11" />
        </div>
        <nav>
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                aria-label={item.label}
                aria-current={active ? "page" : undefined}
                onClick={() => setTab(item.id)}
                className={`group relative flex h-[60px] w-full items-center justify-center transition-colors ${
                  active
                    ? "bg-gradient-to-r from-white/[0.14] to-white/[0.05] text-accent-300"
                    : "text-slate-400 hover:bg-[#1b1f28] hover:text-white"
                }`}
              >
                <Icon className="h-[22px] w-[22px]" strokeWidth={1.75} />
                <span className="pointer-events-none absolute left-full top-0 hidden h-full items-center whitespace-nowrap bg-[#1b1f28] pl-2 pr-6 text-[13px] text-white group-hover:flex group-focus-visible:flex">
                  {item.label}
                </span>
              </button>
            );
          })}
        </nav>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <TitleBar title={pageTitle} status={status} connected={connected} />

        <main className="relative min-h-0 flex-1">
          {tab === "dashboard" ? (
            <Dashboard
              caps={caps}
              telemetry={telemetry}
              onNotify={notify}
              onRefresh={fetchTelemetry}
              machine={machineName(inventory)}
              onOpenPlatform={() => setTab("platform")}
            />
          ) : (
            <div key={tab} className="h-full overflow-y-auto px-8 pb-8 pt-2">
              <div className="mx-auto max-w-5xl">
                {tab === "control" && (
                  <ControlPanel caps={caps} onNotify={notify} activeMode={activeMode} />
                )}
                {tab === "fan" && <FanControl onNotify={notify} />}
                {tab === "platform" && (
                  <PlatformControl
                    caps={caps}
                    telemetry={telemetry}
                    onNotify={notify}
                    onRefresh={fetchTelemetry}
                  />
                )}
                {tab === "games" && <Games onNotify={notify} />}
                {tab === "sysinfo" && (
                  <SysInfo
                    caps={caps}
                    inventory={inventory}
                    loading={inventoryLoading}
                    error={inventoryError}
                    nvidiaVramMb={telemetry?.gpuVramTotalMb ?? 0}
                    onRefresh={loadInventory}
                  />
                )}
                {tab === "settings" && <Settings onNotify={notify} />}
              </div>
            </div>
          )}

          {toast && (
            <div
              role="status"
              className="fixed right-8 top-16 z-50 border border-accent-400/40 bg-surface-850/95 px-4 py-2.5 text-sm text-white shadow-glow"
            >
              {toast}
            </div>
          )}
        </main>
      </div>
    </div>
  );
}
