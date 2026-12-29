import { useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronUp, Cpu, Gauge, RotateCcw, Search, Sliders } from "lucide-react";
import { AutoCoPanel } from "../components/AutoCoPanel";
import { Range, SectionHeader, SliderRow, Toggle } from "../components/Controls";
import { daemonRpc } from "../lib/ipc";
import {
  isBlockedByAutoCo,
  isSkippedByAutoCo,
  shouldFollowActiveMode,
} from "../lib/autoCoGuard";
import type {
  AutoCoStatus,
  ControlPanelState,
  FmaxStatus,
  HardwareCapabilities,
  PerCoreCoProbeResult,
  ThermalMode,
} from "../types/protocol";

const DEFAULT_FMAX_MHZ = 5350;
const FMAX_PRESETS = [4200, 4400, 4500, 4600, 4800];
const MODE_TABS: Array<{ key: ThermalMode; label: string; desc: string }> = [
  { key: "silent", label: "安静", desc: "低噪节能" },
  { key: "office", label: "均衡", desc: "日常默认" },
  { key: "beast", label: "野兽", desc: "插电游戏" },
  { key: "gaming", label: "斗战", desc: "满血释放" },
];
const THERMAL_MODE_TO_NUMBER: Record<ThermalMode, number> = {
  office: 0,
  beast: 1,
  silent: 2,
  gaming: 3,
};

export function ControlPanel({
  caps,
  onNotify,
  activeMode,
}: {
  caps: HardwareCapabilities | null;
  onNotify: (msg: string) => void;
  activeMode: ThermalMode;
}) {
  const ccdCount = caps?.perCoreTopology?.ccdCount ?? 2;
  const coresPerCcd = caps?.perCoreTopology?.coresPerCcd ?? 8;
  const totalCores = ccdCount * coresPerCcd;
  const minMv = caps?.perCoreTopology?.minOffsetMv ?? -30;
  const maxMv = caps?.perCoreTopology?.maxOffsetMv ?? 0;

  // CPU 各项完全独立开关，互不依赖，开启哪项只下发哪项
  const [stapmEnabled, setStapmEnabled] = useState(false);
  const [stapmW, setStapmW] = useState(65);
  const [fastEnabled, setFastEnabled] = useState(false);
  const [fastW, setFastW] = useState(95);
  const [slowEnabled, setSlowEnabled] = useState(false);
  const [slowW, setSlowW] = useState(80);
  const [tempEnabled, setTempEnabled] = useState(false);
  const [tempLimit, setTempLimit] = useState(90);
  const [limitCoresEnabled, setLimitCoresEnabled] = useState(false);
  const [activeCoresLimit, setActiveCoresLimit] = useState(totalCores);
  const [turboOff, setTurboOff] = useState(false);
  const [fmaxEnabled, setFmaxEnabled] = useState(false);
  const [fmaxMhz, setFmaxMhz] = useState(4500);
  const [fmaxStatus, setFmaxStatus] = useState<FmaxStatus | null>(null);

  // 全核降压 vs 逐核心降压（互斥）
  const [allCoreCoEnabled, setAllCoreCoEnabled] = useState(false);
  const [coAll, setCoAll] = useState(-10);
  const [perCoreEnabled, setPerCoreEnabled] = useState(true);
  const [batchMv, setBatchMv] = useState(-10);
  const [probeResult, setProbeResult] = useState<PerCoreCoProbeResult | null>(null);

  // GPU 频率与超频：4 项完全独立开关，范围与 RTX 5060 对齐
  const [gpuExpanded, setGpuExpanded] = useState(true);
  const [gpuLockEnabled, setGpuLockEnabled] = useState(false);
  const [gpuLockMhz, setGpuLockMhz] = useState(3100);
  const [gpuCoreOffsetEnabled, setGpuCoreOffsetEnabled] = useState(false);
  const [gpuCoreOffset, setGpuCoreOffset] = useState(0);
  const [gpuMemOffsetEnabled, setGpuMemOffsetEnabled] = useState(false);
  const [gpuMemFreq, setGpuMemFreq] = useState(12001);
  const [gpuTempLimitEnabled, setGpuTempLimitEnabled] = useState(false);
  const [gpuTempLimit, setGpuTempLimit] = useState(87);

  const [perCore, setPerCore] = useState<number[]>(() =>
    Array.from({ length: ccdCount * coresPerCcd }, () => -10)
  );

  // 寻优运行状态：寻优期间引擎会强制切到斗战模式，
  // 控制面板绝不能把这个被动切档当成用户改配置而重发功耗墙/存档。
  const [autoCoRunning, setAutoCoRunning] = useState(false);
  const autoCoRunningRef = useRef(false);
  const updateAutoCoRunning = (running: boolean) => {
    autoCoRunningRef.current = running;
    setAutoCoRunning(running);
  };

  useEffect(() => {
    let disposed = false;
    const poll = () => {
      daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" })
        .then((s) => {
          if (!disposed) {
            autoCoRunningRef.current = s.running;
            setAutoCoRunning(s.running);
          }
        })
        .catch(() => {});
    };
    poll();
    // 寻优期间 800ms 跟进；空闲时 3s 一次兜底热键/其它窗口启动寻优的情况
    const timer = setInterval(poll, autoCoRunning ? 800 : 3000);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [autoCoRunning]);

  // 从后台守护进程恢复已保存的开关与滑块状态（防重开窗口/重启重置）
  const [hydrated, setHydrated] = useState(false);
  const [editingMode, setEditingMode] = useState<ThermalMode>(activeMode);
  const hydratingRef = useRef(true);
  useEffect(() => {
    hydratingRef.current = true;
    setHydrated(false);
    daemonRpc<ControlPanelState>({ op: "get_control_state_for_mode", payload: { mode: editingMode } })
      .then((s) => {
        setStapmEnabled(s.stapmEnabled);
        setStapmW(s.stapmW);
        setFastEnabled(s.fastEnabled);
        setFastW(s.fastW);
        setSlowEnabled(s.slowEnabled);
        setSlowW(s.slowW);
        setTempEnabled(s.tempEnabled);
        setTempLimit(s.tempLimit);
        setLimitCoresEnabled(s.limitCoresEnabled);
        setActiveCoresLimit(Math.min(totalCores, Math.max(1, s.activeCoresLimit)));
        setTurboOff(s.turboOff);
        setFmaxEnabled(s.fmaxEnabled ?? false);
        setFmaxMhz(s.fmaxMhz ?? 4500);
        setAllCoreCoEnabled(s.allCoreCoEnabled);
        setCoAll(s.coAll);
        setPerCoreEnabled(s.perCoreEnabled);
        if (Array.isArray(s.perCore) && s.perCore.length === totalCores) {
          setPerCore(s.perCore);
        }
        setGpuLockEnabled(s.gpuLockEnabled);
        setGpuLockMhz(s.gpuLockMhz);
        setGpuCoreOffsetEnabled(s.gpuCoreOffsetEnabled);
        setGpuCoreOffset(s.gpuCoreOffset);
        setGpuMemOffsetEnabled(s.gpuMemOffsetEnabled);
        setGpuMemFreq(s.gpuMemFreq);
        setGpuTempLimitEnabled(s.gpuTempLimitEnabled);
        setGpuTempLimit(s.gpuTempLimit);
      })
      .catch(() => {})
      .finally(() => {
        setTimeout(() => {
          hydratingRef.current = false;
          setHydrated(true);
        }, 50);
      });
  }, [editingMode, totalCores]);

  // 仪表盘/用户切换性能模式时控制面板跟进当前档位；
  // 但寻优引擎自动切到斗战时不跟进，避免把测试临时模式当成用户编辑档位而重发配置。
  useEffect(() => {
    if (shouldFollowActiveMode(true, autoCoRunning)) {
      setEditingMode(activeMode);
    }
  }, [activeMode, autoCoRunning]);

  // 自动持久化控制面板状态到后台 state.json（开机自动恢复硬件写入 + 重开界面不丢状态）
  useEffect(() => {
    if (!hydrated || hydratingRef.current) return;
    if (isBlockedByAutoCo("save_control_state_for_mode", autoCoRunningRef.current)) return;
    const timer = setTimeout(() => {
      if (isBlockedByAutoCo("save_control_state_for_mode", autoCoRunningRef.current)) return;
      daemonRpc({
        op: "save_control_state_for_mode",
        payload: {
          mode: editingMode,
          state: {
          stapmEnabled,
          stapmW,
          fastEnabled,
          fastW,
          slowEnabled,
          slowW,
          tempEnabled,
          tempLimit,
          limitCoresEnabled,
          activeCoresLimit,
          turboOff,
          fmaxEnabled,
          fmaxMhz,
          allCoreCoEnabled,
          coAll,
          perCoreEnabled,
          perCore,
          gpuLockEnabled,
          gpuLockMhz,
          gpuCoreOffsetEnabled,
          gpuCoreOffset,
          gpuMemOffsetEnabled,
          gpuMemFreq,
          gpuTempLimitEnabled,
          gpuTempLimit,
          },
        },
      }).catch(() => {});
    }, 250);
    return () => clearTimeout(timer);
  }, [
    hydrated,
    autoCoRunning,
    editingMode,
    stapmEnabled,
    stapmW,
    fastEnabled,
    fastW,
    slowEnabled,
    slowW,
    tempEnabled,
    tempLimit,
    limitCoresEnabled,
    activeCoresLimit,
    turboOff,
    fmaxEnabled,
    fmaxMhz,
    allCoreCoEnabled,
    coAll,
    perCoreEnabled,
    perCore,
    gpuLockEnabled,
    gpuLockMhz,
    gpuCoreOffsetEnabled,
    gpuCoreOffset,
    gpuMemOffsetEnabled,
    gpuMemFreq,
    gpuTempLimitEnabled,
    gpuTempLimit,
  ]);

  // 独立监听：应用当前编辑档位的定频 / 核心数 / 功耗墙到硬件，切档时按该档位重新下发
  useEffect(() => {
    if (!hydrated || hydratingRef.current) return;
    if (isBlockedByAutoCo("apply_cpu_power", autoCoRunningRef.current)) return;
    const timer = setTimeout(async () => {
      if (isBlockedByAutoCo("apply_cpu_power", autoCoRunningRef.current)) return;
      const pct = limitCoresEnabled
        ? Math.max(5, Math.min(100, Math.round((activeCoresLimit / totalCores) * 100)))
        : 100;
      try {
        const res = await daemonRpc({ op: "apply_cpu_power", payload: {
          maxCoresPct: pct,
          turboDisabled: turboOff,
          fmaxMhz: fmaxEnabled ? fmaxMhz : DEFAULT_FMAX_MHZ,
          stapmMw: stapmEnabled ? stapmW * 1000 : undefined,
          fastMw: fastEnabled ? fastW * 1000 : undefined,
          slowMw: slowEnabled ? slowW * 1000 : undefined,
          tempLimitC: tempEnabled && caps?.supportsTempLimit ? tempLimit : undefined,
          coAllMv: allCoreCoEnabled && caps?.supportsCurveOptimizerAll ? coAll : undefined,
        } });
        if (isSkippedByAutoCo(res)) return;
        await refreshFmaxStatus();
      } catch (e) {
        onNotify(`应用「${MODE_TABS.find((m) => m.key === editingMode)?.label}」配置失败: ${String(e)}`);
      }
    }, 300);
    return () => clearTimeout(timer);
  }, [
    hydrated,
    autoCoRunning,
    editingMode,
    limitCoresEnabled,
    activeCoresLimit,
    totalCores,
    turboOff,
    fmaxEnabled,
    fmaxMhz,
    stapmEnabled,
    stapmW,
    fastEnabled,
    fastW,
    slowEnabled,
    slowW,
    tempEnabled,
    tempLimit,
    allCoreCoEnabled,
    coAll,
    caps?.supportsTempLimit,
    caps?.supportsCurveOptimizerAll,
    onNotify,
  ]);

  const refreshFmaxStatus = async () => {
    try {
      const status = await daemonRpc<FmaxStatus>({ op: "get_fmax_status" });
      setFmaxStatus(status);
      return status;
    } catch {
      return null;
    }
  };

  const selectMode = async (mode: ThermalMode) => {
    if (mode === editingMode) return;
    if (isBlockedByAutoCo("set_thermal_mode", autoCoRunningRef.current)) {
      onNotify("正在自动寻优（已锁定斗战模式），请先点「暂停并保存」再切换性能模式");
      return;
    }
    try {
      const res = await daemonRpc({ op: "set_thermal_mode", payload: { mode } });
      if (isSkippedByAutoCo(res)) {
        onNotify("正在自动寻优，已忽略本次切换请求");
        return;
      }
      setEditingMode(mode);
      onNotify(`已切换至「${MODE_TABS.find((m) => m.key === mode)?.label}」模式并加载独立控制面板`);
    } catch (e) {
      onNotify(`切换模式失败: ${String(e)}`);
    }
  };

  const toggleAllCore = (next: boolean) => {
    setAllCoreCoEnabled(next);
    if (next) setPerCoreEnabled(false);
  };

  const togglePerCore = (next: boolean) => {
    setPerCoreEnabled(next);
    if (next) setAllCoreCoEnabled(false);
  };

  const applyPerCore = async () => {
    if (isBlockedByAutoCo("apply_per_core_co", autoCoRunningRef.current)) {
      onNotify("正在自动寻优，手动降压已锁定，请先「暂停并保存」");
      return;
    }
    try {
      const entries = perCore.map((mv, idx) => ({
        ccd: Math.floor(idx / coresPerCcd),
        core: idx % coresPerCcd,
        mv,
      }));
      const res = await daemonRpc({ op: "apply_per_core_co", payload: { entries } });
      if (isSkippedByAutoCo(res)) {
        onNotify("正在自动寻优，已忽略逐核降压下发");
        return;
      }
      onNotify(`已下发 ${entries.length} 核逐核降压设置`);
    } catch (e) {
      onNotify(`逐核 CO 下发失败: ${String(e)}`);
    }
  };

  const resetPerCore = async () => {
    if (isBlockedByAutoCo("reset_per_core_co", autoCoRunningRef.current)) {
      onNotify("正在自动寻优，电压由寻优引擎接管，不能归零");
      return;
    }
    setPerCore(perCore.map(() => 0));
    setBatchMv(0);
    try {
      const res = await daemonRpc({ op: "reset_per_core_co" });
      if (isSkippedByAutoCo(res)) {
        onNotify("正在自动寻优，已忽略归零请求");
        return;
      }
      onNotify("已将全部核心 CO 归零");
    } catch (e) {
      onNotify(`归零失败: ${String(e)}`);
    }
  };

  const runProbe = async () => {
    try {
      const res = await daemonRpc<PerCoreCoProbeResult>({ op: "probe_per_core_co" });
      setProbeResult(res);
      onNotify(
        res.ok
          ? `只读探测成功 (${res.mailbox.toUpperCase()} status=0x${res.status.toString(16)})`
          : `只读探测失败: ${res.error ?? `status=0x${res.status.toString(16)}`}`
      );
    } catch (e) {
      onNotify(`探测异常: ${String(e)}`);
    }
  };

  const showPerCoreSection =
    caps?.supportsCurveOptimizerPerCore || caps?.cpuVendor === "amd" || caps === null;

  return (
    <div className="space-y-5">
      {/* 四档模式独立控制面板 */}
      <section className="card">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="text-sm font-semibold text-slate-100">按性能模式独立配置</div>
            <div className="text-xs text-slate-400">
              每个模式保存自己的定频、功耗墙、核心数与温度设置；切换模式时自动切换对应参数
            </div>
          </div>
          <span className="rounded-md bg-accent-400/10 px-2 py-1 text-[11px] text-accent-300">
            当前 ITSM: {THERMAL_MODE_TO_NUMBER[activeMode]}
          </span>
        </div>
        <div className="grid grid-cols-2 gap-2 lg:grid-cols-4">
          {MODE_TABS.map((m) => {
            const active = editingMode === m.key;
            const running = activeMode === m.key;
            return (
              <button
                key={m.key}
                type="button"
                onClick={() => void selectMode(m.key)}
                className={`rounded-xl border px-3 py-2.5 text-left transition ${
                  active
                    ? "border-accent-400/70 bg-accent-400/10 shadow-glow"
                    : "border-white/[0.08] bg-surface-850 hover:border-white/20"
                }`}
              >
                <div className="flex items-center justify-between">
                  <span className={`text-sm font-semibold ${active ? "text-accent-300" : "text-slate-200"}`}>
                    {m.label}
                  </span>
                  {running && <span className="text-[10px] text-emerald-400">运行中</span>}
                </div>
                <div className="mt-0.5 text-[11px] text-slate-400">{m.desc}</div>
              </button>
            );
          })}
        </div>
      </section>

      {/* CPU 功耗、核心数与温度控制（每项完全独立开关，互不影响） */}
      <section className="card">
        <SectionHeader
          icon={<Cpu className="h-5 w-5" />}
          title={`CPU 功耗与核心控制 · ${MODE_TABS.find((m) => m.key === editingMode)?.label ?? ""}模式 (${caps?.cpuVendor === "intel" ? "Intel MSR" : "AMD Ryzen SMU"})`}
          subtitle="每项独立开关，开启即自动生效，互不干扰"
        />

        <div className="divide-y divide-dashed divide-white/[0.08]">
          {/* 限制活跃核心数（置顶，随时直接开） */}
          <div className="py-3">
            <div className="flex items-center justify-between">
              <div>
                <div className="text-sm font-medium">限制活跃核心数</div>
                <div className="text-xs text-slate-400">
                  通过 Windows 核心停用 (CPMAXCORES) 限制最大活跃核心，关闭即恢复全核
                </div>
              </div>
              <Toggle checked={limitCoresEnabled} onChange={setLimitCoresEnabled} />
            </div>
            {limitCoresEnabled && (
              <div className="mt-2">
                <SliderRow
                  label="最大活跃核心数"
                  desc={`当前限制为 ${Math.round((activeCoresLimit / totalCores) * 100)}%（共 ${totalCores} 核）`}
                  value={activeCoresLimit}
                  min={2}
                  max={totalCores}
                  step={2}
                  unit="核"
                  onChange={setActiveCoresLimit}
                />
              </div>
            )}
          </div>

          <div className="flex items-center justify-between py-3">
            <div>
              <div className="text-sm font-medium">禁用睿频加速</div>
              <div className="text-xs text-slate-400">开启后锁定基础频率以换取极致低温与静音</div>
            </div>
            <Toggle checked={turboOff} onChange={setTurboOff} />
          </div>

          <div className="py-3">
            <div className="flex items-center justify-between">
              <div>
                <div className="text-sm font-medium">定频（频率上限 FMax）</div>
                <div className="text-xs text-slate-400">
                  限制最大加速频率，减少高负载发热与风扇噪声；空闲仍自动降频，关闭即恢复默认 {DEFAULT_FMAX_MHZ} MHz
                </div>
              </div>
              <Toggle checked={fmaxEnabled} onChange={setFmaxEnabled} />
            </div>
            {fmaxEnabled && (
              <div className="mt-2 space-y-2">
                <SliderRow
                  label="最大加速频率上限"
                  desc="满载封顶于此频率，轻载仍按负载自动降频"
                  value={fmaxMhz}
                  min={2200}
                  max={DEFAULT_FMAX_MHZ}
                  step={25}
                  unit="MHz"
                  onChange={setFmaxMhz}
                />
                <div className="flex flex-wrap items-center gap-2">
                  {FMAX_PRESETS.map((mhz) => (
                    <button
                      key={mhz}
                      type="button"
                      onClick={() => setFmaxMhz(mhz)}
                      className={`btn-ghost py-1 text-xs ${fmaxMhz === mhz ? "border-accent-400/50 text-accent-300" : ""}`}
                    >
                      {(mhz / 1000).toFixed(1)}G
                    </button>
                  ))}
                  <button
                    type="button"
                    onClick={() => setFmaxEnabled(false)}
                    className="btn-ghost py-1 text-xs"
                  >
                    恢复默认 {DEFAULT_FMAX_MHZ}
                  </button>
                </div>
              </div>
            )}
            <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs">
              <span className="text-slate-400">
                硬件实时回读频率上限：
                <span
                  className={`font-mono ${
                    fmaxEnabled && fmaxStatus?.currentFmaxMhz != null &&
                    Math.abs(fmaxStatus.currentFmaxMhz - fmaxMhz) > 50
                      ? "text-amber-400"
                      : "text-accent-300"
                  }`}
                >
                  {fmaxStatus?.currentFmaxMhz != null ? `${fmaxStatus.currentFmaxMhz} MHz` : "读取失败"}
                </span>
              </span>
              <button
                type="button"
                onClick={refreshFmaxStatus}
                className="text-slate-400 underline decoration-dashed hover:text-accent-300"
              >
                刷新
              </button>
              {fmaxStatus?.pmStapmW != null && (
                <span className="text-slate-500">
                  硬件功耗墙 {fmaxStatus.pmStapmW.toFixed(0)}/{fmaxStatus.pmFastW?.toFixed(0) ?? "-"}W ·
                  温度墙 {fmaxStatus.pmTctlLimitC?.toFixed(0) ?? "-"}°C
                </span>
              )}
            </div>
          </div>

          {caps?.supportsStapmLimit !== false && (
            <div className="py-3">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-sm font-medium">长时功耗墙 (STAPM / PL1)</div>
                  <div className="text-xs text-slate-400">持续高负载下的稳态功耗上限</div>
                </div>
                <Toggle checked={stapmEnabled} onChange={setStapmEnabled} />
              </div>
              {stapmEnabled && (
                <div className="mt-2">
                  <SliderRow label="STAPM 目标值" value={stapmW} min={15} max={125} unit="W" onChange={setStapmW} />
                </div>
              )}
            </div>
          )}

          {caps?.supportsFastSlowLimit !== false && (
            <>
              <div className="py-3">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-sm font-medium">短时爆发功耗 (PPT Fast / PL2)</div>
                    <div className="text-xs text-slate-400">瞬时睿频爆发功耗上限</div>
                  </div>
                  <Toggle checked={fastEnabled} onChange={setFastEnabled} />
                </div>
                {fastEnabled && (
                  <div className="mt-2">
                    <SliderRow label="PPT Fast 目标值" value={fastW} min={25} max={150} unit="W" onChange={setFastW} />
                  </div>
                )}
              </div>

              <div className="py-3">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-sm font-medium">中时功耗墙 (PPT Slow)</div>
                    <div className="text-xs text-slate-400">中长负载阶段的功耗上限</div>
                  </div>
                  <Toggle checked={slowEnabled} onChange={setSlowEnabled} />
                </div>
                {slowEnabled && (
                  <div className="mt-2">
                    <SliderRow label="PPT Slow 目标值" value={slowW} min={20} max={135} unit="W" onChange={setSlowW} />
                  </div>
                )}
              </div>
            </>
          )}

          {caps?.supportsTempLimit && (
            <div className="py-3">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-sm font-medium">温度墙 (Tctl Temp Limit)</div>
                  <div className="text-xs text-slate-400">达到该温度后触发平滑降频保护</div>
                </div>
                <Toggle checked={tempEnabled} onChange={setTempEnabled} />
              </div>
              {tempEnabled && (
                <div className="mt-2">
                  <SliderRow label="温度墙上限" value={tempLimit} min={65} max={100} unit="°C" onChange={setTempLimit} />
                </div>
              )}
            </div>
          )}
        </div>
      </section>

      {/* 电压调节 · 降压（全核 & 逐核心互斥） */}
      {showPerCoreSection && (
        <section className="card space-y-5">
          <div className="flex items-center justify-between border-b border-dashed border-white/[0.08] pb-4">
            <div>
              <div className="text-sm font-semibold text-slate-100">电压调节 · 降压（全核）</div>
              <div className="text-xs text-slate-400">统一调整全部核心 Curve Optimizer，与逐核心降压互斥</div>
            </div>
            <div className="flex items-center gap-3">
              <span className="text-xs text-slate-400">{allCoreCoEnabled ? "已启用" : "未启用"}</span>
              <Toggle checked={allCoreCoEnabled} onChange={toggleAllCore} />
            </div>
          </div>

          {allCoreCoEnabled && (
            <div className="border-b border-dashed border-white/[0.08] pb-4">
              <SliderRow
                label="全核 Curve Optimizer 负偏移"
                value={coAll}
                min={minMv}
                max={maxMv}
                unit="mV"
                onChange={setCoAll}
              />
            </div>
          )}

          <div className="space-y-4">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-3">
                <div className="flex h-9 w-9 items-center justify-center rounded-xl border border-accent-400/20 bg-accent-400/10 text-accent-400">
                  <Sliders className="h-4 w-4" />
                </div>
                <div>
                  <div className="text-sm font-semibold text-slate-100">逐核心降压</div>
                  <div className="text-xs text-slate-400">
                    逐核调节负偏移，与全核降压互斥 · CCD 0 / 1 · 每列 {coresPerCcd} 核；编号不等同于 Windows 逻辑处理器
                  </div>
                </div>
              </div>
              <div className="flex items-center gap-2.5">
                <span className={`text-xs ${perCoreEnabled ? "text-accent-400" : "text-slate-500"}`}>
                  {perCoreEnabled ? "已启用" : "未启用"}
                </span>
                <Toggle checked={perCoreEnabled} onChange={togglePerCore} />
              </div>
            </div>

            {perCoreEnabled && (
              <>
                <div className="grid grid-cols-1 gap-x-8 gap-y-2 md:grid-cols-2">
                  {Array.from({ length: ccdCount }, (_, ccd) => (
                    <div key={ccd} className="space-y-3">
                      <div className="text-xs font-semibold tracking-wider text-slate-400">
                        CCD {ccd}
                      </div>
                      {Array.from({ length: coresPerCcd }, (_, core) => {
                        const idx = ccd * coresPerCcd + core;
                        const val = perCore[idx] ?? 0;
                        return (
                          <div key={core} className="space-y-1">
                            <div className="flex items-center justify-between text-xs">
                              <span className="text-slate-200">核心 {core}</span>
                              <span className="font-mono text-slate-100">
                                {val} <span className="text-slate-400">mV</span>
                              </span>
                            </div>
                            <Range
                              min={minMv}
                              max={maxMv}
                              step={1}
                              value={val}
                              onChange={(e) => {
                                const next = [...perCore];
                                next[idx] = Number(e.target.value);
                                setPerCore(next);
                              }}
                              className="w-full"
                            />
                          </div>
                        );
                      })}
                    </div>
                  ))}
                </div>

                <div className="flex flex-wrap items-center gap-4 border-t border-dashed border-white/[0.08] pt-4">
                  <span className="text-xs text-slate-400">批量填入</span>
                  <Range
                    min={minMv}
                    max={maxMv}
                    step={1}
                    value={batchMv}
                    onChange={(e) => setBatchMv(Number(e.target.value))}
                    className="min-w-[180px] flex-1"
                  />
                  <span className="w-14 text-right font-mono text-xs text-slate-200">
                    {batchMv}mV
                  </span>
                  <button
                    type="button"
                    onClick={() => {
                      setPerCore(perCore.map(() => batchMv));
                      onNotify(`已将全部 ${perCore.length} 个核心填入 ${batchMv}mV`);
                    }}
                    className="btn-ghost py-1.5 text-xs"
                  >
                    填入全部
                  </button>
                </div>

                <div className="flex flex-wrap items-center gap-3 pt-1">
                  <button type="button" onClick={applyPerCore} className="btn-primary">
                    应用逐核设置
                  </button>
                  <button type="button" onClick={resetPerCore} className="btn-ghost">
                    <RotateCcw className="h-4 w-4" /> 全部归零
                  </button>
                  <button type="button" onClick={runProbe} className="btn-ghost">
                    <Search className="h-4 w-4" /> 只读探测
                  </button>
                  {probeResult && (
                    <span
                      className={`font-mono text-xs ${
                        probeResult.ok ? "text-emerald-400" : "text-amber-400"
                      }`}
                    >
                      [{probeResult.mailbox.toUpperCase()}] status=0x
                      {probeResult.status.toString(16).padStart(2, "0")}
                      {probeResult.args.length > 0 &&
                        ` arg0=0x${probeResult.args[0].toString(16)}`}
                      {probeResult.error ? ` (${probeResult.error})` : ""}
                    </span>
                  )}
                </div>

                {/* 全自动分核降压寻优引擎 */}
                <AutoCoPanel
                  onNotify={onNotify}
                  onRunningChange={updateAutoCoRunning}
                  onApplyRecommended={async (values) => {
                    setPerCore(values);
                    try {
                      const entries = values.map((mv, idx) => ({
                        ccd: Math.floor(idx / coresPerCcd),
                        core: idx % coresPerCcd,
                        mv,
                      }));
                      await daemonRpc({ op: "apply_per_core_co", payload: { entries } });
                      onNotify("已将全自动寻优推荐值填入并下发至全部 16 核");
                    } catch (e) {
                      onNotify(`应用推荐值失败: ${String(e)}`);
                    }
                  }}
                />
              </>
            )}
          </div>
        </section>
      )}

      {/* GPU 频率与超频（4 项独立开关，无需总开关） */}
      {caps?.supportsGpuOc !== false && (
        <section className="space-y-2">
          <div className="flex items-center gap-3 px-1">
            <span className="text-xs font-semibold tracking-wider text-slate-400">GPU</span>
            <div className="h-px flex-1 bg-white/[0.06]" />
          </div>
          <div className="card">
            <button
              type="button"
              onClick={() => setGpuExpanded((v) => !v)}
              className="flex w-full items-center justify-between gap-4 text-left"
            >
              <div className="flex items-center gap-3">
                <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-accent-400/20 bg-accent-400/10 text-accent-400">
                  <Gauge className="h-5 w-5" />
                </div>
                <div>
                  <h2 className="text-base font-semibold text-slate-100">GPU 频率与超频</h2>
                  <p className="text-xs text-slate-400">核心 / 显存频率偏移 · 每项独立开关自动生效</p>
                </div>
              </div>
              <span className="rounded-lg p-1.5 text-slate-400 hover:bg-white/5 hover:text-slate-200">
                {gpuExpanded ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
              </span>
            </button>

            {gpuExpanded && (
              <div className="mt-4 divide-y divide-dashed divide-white/[0.08]">
                {/* 核心频率 */}
                <div className="space-y-2.5 py-3.5">
                  <div className="flex items-center justify-between">
                    <span className="text-sm font-medium text-slate-100">核心频率</span>
                    <Toggle checked={gpuLockEnabled} onChange={setGpuLockEnabled} />
                  </div>
                  {gpuLockEnabled && (
                    <>
                      <div className="flex items-center justify-between gap-4">
                        <span className="text-xs text-slate-400">
                          GPU核心运行的最大频率，影响图形渲染和计算性能
                        </span>
                        <div className="flex shrink-0 items-center gap-2">
                          <span className="font-mono text-sm font-semibold text-slate-100">
                            {gpuLockMhz} <span className="text-xs font-normal text-slate-400">MHz</span>
                          </span>
                          <span className="rounded border border-white/15 bg-surface-850 px-2 py-0.5 text-[11px] text-slate-300">
                            锁定频率
                          </span>
                        </div>
                      </div>
                      <Range
                        min={600}
                        max={3100}
                        step={15}
                        value={gpuLockMhz}
                        onChange={(e) => setGpuLockMhz(Number(e.target.value))}
                        className="w-full"
                      />
                    </>
                  )}
                </div>

                {/* 核心偏移 */}
                <div className="space-y-2.5 py-3.5">
                  <div className="flex items-center justify-between">
                    <span className="text-sm font-medium text-slate-100">核心偏移</span>
                    <Toggle checked={gpuCoreOffsetEnabled} onChange={setGpuCoreOffsetEnabled} />
                  </div>
                  {gpuCoreOffsetEnabled && (
                    <>
                      <div className="flex items-center justify-between gap-4">
                        <span className="text-xs text-slate-400">
                          在默认频率基础上偏移的MHz值，正值超频负值降频
                        </span>
                        <span className="shrink-0 font-mono text-sm font-semibold text-slate-100">
                          {gpuCoreOffset > 0 ? `+${gpuCoreOffset}` : gpuCoreOffset}
                        </span>
                      </div>
                      <Range
                        min={-300}
                        max={300}
                        step={15}
                        value={gpuCoreOffset}
                        onChange={(e) => setGpuCoreOffset(Number(e.target.value))}
                        className="w-full"
                      />
                    </>
                  )}
                </div>

                {/* 显存频率 */}
                <div className="space-y-2.5 py-3.5">
                  <div className="flex items-center justify-between">
                    <span className="text-sm font-medium text-slate-100">显存频率</span>
                    <Toggle checked={gpuMemOffsetEnabled} onChange={setGpuMemOffsetEnabled} />
                  </div>
                  {gpuMemOffsetEnabled && (
                    <>
                      <div className="flex items-center justify-between gap-4">
                        <span className="text-xs text-slate-400">
                          显存运行频率等级，等级越高显存带宽越大
                        </span>
                        <span className="shrink-0 font-mono text-sm font-semibold text-slate-100">
                          {gpuMemFreq}
                        </span>
                      </div>
                      <Range
                        min={5001}
                        max={12001}
                        step={100}
                        value={gpuMemFreq}
                        onChange={(e) => setGpuMemFreq(Number(e.target.value))}
                        className="w-full"
                      />
                    </>
                  )}
                </div>

                {/* 温度限制 */}
                <div className="space-y-2.5 py-3.5">
                  <div className="flex items-center justify-between">
                    <span className="text-sm font-medium text-slate-100">温度限制</span>
                    <Toggle checked={gpuTempLimitEnabled} onChange={setGpuTempLimitEnabled} />
                  </div>
                  {gpuTempLimitEnabled && (
                    <>
                      <div className="flex items-center justify-between gap-4">
                        <span className="text-xs text-slate-400">
                          GPU温度达到此值后会自动降频保护
                        </span>
                        <span className="shrink-0 font-mono text-sm font-semibold text-slate-100">
                          {gpuTempLimit} <span className="text-xs font-normal text-slate-400">°C</span>
                        </span>
                      </div>
                      <Range
                        min={65}
                        max={95}
                        step={1}
                        value={gpuTempLimit}
                        onChange={(e) => setGpuTempLimit(Number(e.target.value))}
                        className="w-full"
                      />
                    </>
                  )}
                </div>
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
