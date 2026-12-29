import { useEffect, useState } from "react";
import { HardDrive, Keyboard, Monitor, Zap } from "lucide-react";
import { GaugeCluster, UsageHistory } from "../components/GaugeCluster";
import { daemonRpc } from "../lib/ipc";
import { isSkippedByAutoCo } from "../lib/autoCoGuard";
import {
  THERMAL_MODE_META,
  type HardwareCapabilities,
  type PowerSchemeInfo,
  type TelemetryFrame,
  type ThermalMode,
} from "../types/protocol";

const MODE_ORDER: number[] = [2, 0, 1, 3];
const MAX_HISTORY = 32;
const FOOT_BTN = "flex items-center gap-1.5 whitespace-nowrap text-slate-400 transition hover:text-white";

export function Dashboard({
  caps,
  telemetry,
  onNotify,
  onRefresh,
  machine,
  onOpenPlatform,
}: {
  caps: HardwareCapabilities | null;
  telemetry: TelemetryFrame | null;
  onNotify: (msg: string) => void;
  onRefresh: () => void;
  machine: string | null;
  onOpenPlatform: () => void;
}) {
  const [cpuHistory, setCpuHistory] = useState<number[]>(() => Array(MAX_HISTORY).fill(0));
  const [gpuHistory, setGpuHistory] = useState<number[]>(() => Array(MAX_HISTORY).fill(0));
  const [powerSchemes, setPowerSchemes] = useState<PowerSchemeInfo[]>([]);
  const [panel, setPanel] = useState<"details" | "power" | null>(null);

  const loadPowerSchemes = () => {
    daemonRpc<PowerSchemeInfo[]>({ op: "list_power_schemes" })
      .then(setPowerSchemes)
      .catch(() => {});
  };

  useEffect(() => {
    loadPowerSchemes();
  }, []);

  useEffect(() => {
    if (!telemetry) return;
    setCpuHistory((prev) => [...prev.slice(-(MAX_HISTORY - 1)), telemetry.cpuUsagePct]);
    setGpuHistory((prev) => [...prev.slice(-(MAX_HISTORY - 1)), telemetry.gpuUsagePct]);
  }, [telemetry]);

  const switchMode = async (mode: ThermalMode, label: string) => {
    try {
      const res = await daemonRpc({ op: "set_thermal_mode", payload: { mode } });
      if (isSkippedByAutoCo(res)) {
        onNotify("正在自动寻优，性能模式由寻优锁定为斗战，未切换");
        return;
      }
      onNotify(`已切换至 ${label}`);
      onRefresh();
    } catch (e) {
      onNotify(`切换失败: ${String(e)}`);
    }
  };

  const switchPowerScheme = async (ps: PowerSchemeInfo) => {
    setPanel(null);
    try {
      const res = await daemonRpc({ op: "set_power_scheme_by_guid", payload: { guid: ps.guid } });
      if (isSkippedByAutoCo(res)) {
        onNotify("正在自动寻优，电源计划已锁定，未切换");
        return;
      }
      onNotify(`电源计划已切换为「${ps.name}」`);
      loadPowerSchemes();
      onRefresh();
    } catch (e) {
      onNotify(`切换电源计划失败: ${String(e)}`);
    }
  };

  if (!telemetry) {
    return (
      <div className="flex h-full items-center justify-center text-sm text-slate-400">
        正在通过 Named Pipe 连接 dz-daemon...
      </div>
    );
  }

  const disk = diskStatus(telemetry.diskFreeGb, telemetry.diskTotalGb);
  const topology = caps?.perCoreTopology;
  const cores = topology ? `${topology.ccdCount * topology.coresPerCcd} 核` : "多核";
  const vram =
    telemetry.gpuVramTotalMb > 0
      ? `${(telemetry.gpuVramUsedMb / 1024).toFixed(1)} / ${(telemetry.gpuVramTotalMb / 1024).toFixed(1)} GB`
      : "--";
  const activeScheme =
    powerSchemes.find((p) => p.active)?.name ?? ["平衡", "高性能", "节能"][telemetry.powerPlan] ?? "平衡";

  return (
    <div className="flex h-full flex-col px-8 pb-5">
      <div className="min-h-0 flex-1">
        <GaugeCluster
          mode={THERMAL_MODE_META[telemetry.thermalMode]?.key ?? "office"}
          memUsedMb={telemetry.memUsedMb}
          memTotalMb={telemetry.memTotalMb}
          cpu={{
            tag: "CPU",
            usagePct: telemetry.cpuUsagePct,
            freqMhz: telemetry.cpuFreqMhz,
            maxFreqMhz: 5500,
            tempC: telemetry.cpuTempC,
            powerW: telemetry.cpuPowerW,
            fanLabel: "大风扇",
            fanRpm: telemetry.fanLargeRpm,
            fanMaxRpm: 4400,
          }}
          gpu={{
            tag: "GPU",
            usagePct: telemetry.gpuUsagePct,
            freqMhz: telemetry.gpuFreqMhz,
            maxFreqMhz: 2800,
            tempC: telemetry.gpuTempC,
            powerW: telemetry.gpuPowerW,
            fanLabel: "小风扇",
            fanRpm: telemetry.fanSmallRpm,
            fanMaxRpm: 8200,
          }}
        />
      </div>

      {/* 性能模式 */}
      <div className="mt-6 flex shrink-0 justify-center gap-16 border-b border-white/[0.08]">
        {MODE_ORDER.map((id) => {
          const meta = THERMAL_MODE_META[id];
          const active = telemetry.thermalMode === id;
          return (
            <button
              key={meta.key}
              aria-pressed={active}
              title={meta.desc}
              onClick={() => switchMode(meta.key, meta.label)}
              className={`mode-tab relative px-3 pb-5 pt-3 text-[15px] transition-colors ${
                active ? "font-bold text-white" : "text-slate-400 hover:text-slate-100"
              }`}
            >
              <span className="relative">{meta.label}</span>
            </button>
          );
        })}
      </div>

      {/* 机型与快捷状态 */}
      <div className="relative mt-5 flex shrink-0 items-center justify-between gap-6 text-[13px]">
        <div className="flex min-w-0 items-center gap-4">
          <span className="truncate text-[15px] text-slate-100">{machine ?? caps?.modelName ?? "斗战者"}</span>
          <button
            aria-expanded={panel === "details"}
            onClick={() => setPanel(panel === "details" ? null : "details")}
            className="shrink-0 border border-white/20 px-2.5 py-1 text-xs text-slate-400 transition hover:border-white/50 hover:text-white"
          >
            硬件详情
          </button>
        </div>

        <div className="flex shrink-0 items-center gap-6">
          <span className={`flex items-center gap-1.5 whitespace-nowrap ${disk.text}`} title="系统盘剩余空间">
            <HardDrive className="h-4 w-4" />
            系统盘 {telemetry.diskFreeGb} / {telemetry.diskTotalGb} G {disk.hint}
          </span>
          <button
            aria-expanded={panel === "power"}
            onClick={() => setPanel(panel === "power" ? null : "power")}
            className={FOOT_BTN}
            title="切换电源计划"
          >
            <Zap className="h-4 w-4" /> {activeScheme}
          </button>
          <button onClick={onOpenPlatform} className={FOOT_BTN} title="显卡输出模式">
            <Monitor className="h-4 w-4" />
            {["混合输出", "独显直连", "仅核显"][telemetry.gpuMode] ?? "混合输出"}
          </button>
          <button onClick={onOpenPlatform} className={FOOT_BTN} title="键盘背光">
            <Keyboard className="h-4 w-4" /> 背光 {telemetry.kbBacklight}
          </button>
        </div>

        {panel === "details" && (
          <div className="absolute inset-x-0 bottom-full z-20 mb-3 flex gap-10 border border-white/15 bg-surface-900 p-5 shadow-2xl">
            <UsageHistory title={caps?.cpuName || "处理器"} meta={`${cores} · 占用历史`} points={cpuHistory} />
            <UsageHistory title={caps?.gpuName || "显卡"} meta={`显存 ${vram} · 占用历史`} points={gpuHistory} />
          </div>
        )}

        {panel === "power" && powerSchemes.length > 0 && (
          <div className="absolute bottom-full right-0 z-20 mb-3 min-w-[200px] border border-white/15 bg-surface-900 py-1 shadow-2xl">
            {powerSchemes.map((ps) => (
              <button
                key={ps.guid}
                onClick={() => switchPowerScheme(ps)}
                className={`block w-full px-4 py-2 text-left transition hover:bg-white/[0.06] ${
                  ps.active ? "font-semibold text-accent-300" : "text-slate-300"
                }`}
              >
                {ps.name}
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

/** 系统盘剩余空间告警：低于 15% 变黄，低于 10% 变红 */
function diskStatus(freeGb: number, totalGb: number) {
  const freePct = totalGb > 0 ? (freeGb / totalGb) * 100 : 100;
  if (freePct < 10) return { text: "text-rose-400", hint: "空间不足" };
  if (freePct < 15) return { text: "text-amber-400", hint: "空间偏低" };
  return { text: "text-slate-400", hint: "" };
}
