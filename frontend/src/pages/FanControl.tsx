import { useEffect, useState } from "react";
import { AlertTriangle, ChevronDown, Fan, ListFilter, RotateCcw, Save } from "lucide-react";
import { SectionHeader, SliderRow, Toggle } from "../components/Controls";
import { daemonRpc } from "../lib/ipc";
import type { FanCurveConfig, FanCurvePoint, FanCurveStatus } from "../types/protocol";

interface FanPreset {
  id: "silent" | "office" | "beast" | "gaming";
  shortChar: string;
  name: string;
  desc: string;
  gradient: string;
  points: FanCurvePoint[];
}

const FAN_PRESETS: FanPreset[] = [
  {
    id: "silent",
    shortChar: "静",
    name: "安静",
    desc: "内置风扇方案 · 最高 2200 / 2000 RPM（低噪优先，不降性能模式）",
    gradient: "from-violet-500 to-accent-400",
    points: [
      { tempC: 40, largeRpm: 1900, smallRpm: 1700 },
      { tempC: 55, largeRpm: 2000, smallRpm: 1800 },
      { tempC: 68, largeRpm: 2200, smallRpm: 2000 },
      { tempC: 78, largeRpm: 2200, smallRpm: 2000 },
      { tempC: 88, largeRpm: 2600, smallRpm: 2800 },
      { tempC: 95, largeRpm: 3200, smallRpm: 4500 },
    ],
  },
  {
    id: "office",
    shortChar: "衡",
    name: "均衡",
    desc: "内置风扇方案 · 最高 2900 / 6400 RPM（日常温控与噪音平衡）",
    gradient: "from-accent-500 to-accent-300",
    points: [
      { tempC: 40, largeRpm: 1900, smallRpm: 1700 },
      { tempC: 55, largeRpm: 2200, smallRpm: 2600 },
      { tempC: 65, largeRpm: 2600, smallRpm: 4400 },
      { tempC: 75, largeRpm: 2900, smallRpm: 5800 },
      { tempC: 85, largeRpm: 2900, smallRpm: 6400 },
      { tempC: 95, largeRpm: 3500, smallRpm: 6900 },
    ],
  },
  {
    id: "beast",
    shortChar: "兽",
    name: "野兽",
    desc: "内置风扇方案 · 最高 3500 / 6900 RPM（高负载游戏强散热）",
    gradient: "from-amber-500 to-orange-500",
    points: [
      { tempC: 40, largeRpm: 2200, smallRpm: 2400 },
      { tempC: 55, largeRpm: 2600, smallRpm: 4200 },
      { tempC: 65, largeRpm: 3000, smallRpm: 5600 },
      { tempC: 75, largeRpm: 3300, smallRpm: 6400 },
      { tempC: 85, largeRpm: 3500, smallRpm: 6900 },
      { tempC: 95, largeRpm: 3800, smallRpm: 7200 },
    ],
  },
  {
    id: "gaming",
    shortChar: "战",
    name: "斗战",
    desc: "内置风扇方案 · 最高 4300 / 8000 RPM（极限满速散热）",
    gradient: "from-rose-500 to-red-600",
    points: [
      { tempC: 40, largeRpm: 2400, smallRpm: 3000 },
      { tempC: 55, largeRpm: 3000, smallRpm: 5200 },
      { tempC: 65, largeRpm: 3600, smallRpm: 6600 },
      { tempC: 75, largeRpm: 4000, smallRpm: 7500 },
      { tempC: 85, largeRpm: 4300, smallRpm: 8000 },
      { tempC: 95, largeRpm: 4400, smallRpm: 8200 },
    ],
  },
];

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function FanControl({ onNotify }: { onNotify: (msg: string) => void }) {
  const [status, setStatus] = useState<FanCurveStatus | null>(null);
  const [config, setConfig] = useState<FanCurveConfig | null>(null);
  const [activePresetId, setActivePresetId] = useState<FanPreset["id"]>("office");
  const [menuOpen, setMenuOpen] = useState(false);
  const [manualLarge, setManualLarge] = useState(2200);
  const [manualSmall, setManualSmall] = useState(2000);

  useEffect(() => {
    daemonRpc<FanCurveStatus>({ op: "get_fan_curve" }).then((s) => {
      setStatus(s);
      setConfig(s.config);
      // 根据曲线最高点大致反推当前对应档位
      const maxL = Math.max(...s.config.points.map((p) => p.largeRpm), 0);
      if (maxL <= 3300) setActivePresetId("silent");
      else if (maxL <= 3600) setActivePresetId("office");
      else if (maxL <= 3900) setActivePresetId("beast");
      else setActivePresetId("gaming");
    });
  }, []);

  // 只刷新状态，不覆盖正在编辑的曲线
  const refreshStatus = async () => {
    const s = await daemonRpc<FanCurveStatus>({ op: "get_fan_curve" });
    setStatus(s);
    return s;
  };

  useEffect(() => {
    const timer = setInterval(() => void refreshStatus().catch(() => {}), 2000);
    return () => clearInterval(timer);
  }, []);

  const activePreset = FAN_PRESETS.find((p) => p.id === activePresetId) ?? FAN_PRESETS[1];

  const saveCurve = async (next: FanCurveConfig, msg?: string) => {
    setConfig(next);
    try {
      await daemonRpc({ op: "update_fan_curve", payload: next });
      onNotify(
        msg ?? (next.enabled ? "自定义风扇曲线已保存并激活" : "已关闭自定义曲线，交还 EC 自动温控")
      );
    } catch (e) {
      onNotify(`风扇设置失败: ${errorText(e)}`);
    }
    // 后台会把超出范围的转速夹到上下限，以实际生效的配置为准
    await refreshStatus()
      .then((s) => setConfig(s.config))
      .catch(() => {});
  };

  const selectFanPreset = async (preset: FanPreset) => {
    setActivePresetId(preset.id);
    setMenuOpen(false);
    if (!config) return;
    // 开关没开时只切换预设不接管风扇；开关已开时立即生效
    await saveCurve(
      {
        ...config,
        enabled: config.enabled,
        // 关键：保持当前性能模式不变，只切换风扇策略
        keepCurrentThermalMode: true,
        points: preset.points,
      },
      config.enabled
        ? `已切换风扇方案为「${preset.name}」（当前性能模式保持不变）`
        : `已选择「${preset.name}风扇」（开关未开，当前仍由 BIOS 自动控温）`
    );
  };

  const applyManual = async (fanType: 0 | 1, rpm: number) => {
    try {
      await daemonRpc({
        op: "set_fan_manual",
        payload: { fanType, enable: true, speedRpm100: Math.round(rpm / 100) },
      });
      onNotify(`已手动设定${fanType === 0 ? "大风扇" : "小风扇"}目标转速 ${rpm} RPM`);
    } catch (e) {
      onNotify(`手动定速失败: ${errorText(e)}`);
    }
    await refreshStatus().catch(() => {});
  };

  const restoreAuto = async () => {
    // 两个风扇都要尝试，不能因为第一个失败就跳过第二个
    const results = await Promise.allSettled(
      [0, 1].map((fanType) =>
        daemonRpc({ op: "set_fan_manual", payload: { fanType, enable: false } })
      )
    );
    const failed = results.find((r) => r.status === "rejected");
    onNotify(failed ? `恢复自动失败: ${errorText(failed.reason)}` : "两个风扇已交还 BIOS 自动控制");
    await refreshStatus().catch(() => {});
  };

  if (!config) return <div className="card text-sm text-slate-400">正在加载风扇曲线配置...</div>;

  const protection = status?.protection;
  const takenOver = config.enabled && !protection;
  const manualText = [
    status?.manualLargeRpm ? `大风扇 ${status.manualLargeRpm} RPM` : "",
    status?.manualSmallRpm ? `小风扇 ${status.manualSmallRpm} RPM` : "",
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="space-y-5">
      {(protection || status?.releasePending) && (
        <section
          role="alert"
          className="flex items-center gap-3 rounded-xl border border-rose-500/50 bg-rose-500/10 p-4"
        >
          <AlertTriangle className="h-5 w-5 shrink-0 text-rose-400" />
          <div className="min-w-0 flex-1">
            <div className="text-sm font-semibold text-rose-300">
              {status?.releasePending
                ? "风扇交还 BIOS 失败，后台正在持续重试"
                : "风扇保护已触发，已交还 BIOS 自动控制"}
            </div>
            <div className="text-xs text-slate-300">
              {protection && `原因：${protection}。`}
              {status?.releasePending
                ? "请降低负载并留意温度，必要时重启电脑。"
                : "确认温度正常后，可以重新启用。"}
            </div>
          </div>
          {protection && config.enabled && !status?.releasePending && (
            <button
              onClick={() => saveCurve(status?.config ?? config, "已重新接管风扇")}
              className="btn-ghost shrink-0"
            >
              重新接管
            </button>
          )}
        </section>
      )}
      {status?.deviationAlert && (
        <section
          role="alert"
          className="flex items-center gap-3 rounded-xl border border-amber-400/50 bg-amber-400/10 p-4 text-sm text-amber-200"
        >
          <AlertTriangle className="h-5 w-5 shrink-0 text-amber-400" />
          实际转速持续偏离目标，可能是当前性能模式限制了风扇上限，或风扇异常。
        </section>
      )}

      {/* 独立风扇方案切换顶栏（开关关闭时不接管，交由 BIOS 自动温控） */}
      <section className="card relative flex items-center justify-between gap-4">
        <div className="flex items-center gap-3.5">
          <div
            className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-lg font-bold transition ${
              config.enabled
                ? `bg-gradient-to-br ${activePreset.gradient} text-slate-950 shadow-glow`
                : "border border-white/10 bg-white/[0.06] text-slate-400"
            }`}
          >
            {activePreset.shortChar}
          </div>
          <div>
            <div className="flex items-center gap-2">
              <span className={`text-base font-semibold ${config.enabled ? "text-slate-100" : "text-slate-400"}`}>
                {activePreset.name}风扇
              </span>
              {takenOver ? (
                <span className="rounded-full bg-accent-400/15 px-2 py-0.5 text-[11px] font-medium text-accent-300">
                  已接管
                </span>
              ) : (
                <span className="rounded-full bg-white/[0.07] px-2 py-0.5 text-[11px] text-slate-400">
                  {status?.releasePending
                    ? "正在交还 BIOS"
                    : protection
                      ? "保护中 · BIOS 自动"
                      : manualText
                        ? "手动定速中"
                        : "未启用 · BIOS 自动"}
                </span>
              )}
            </div>
            <div className="text-xs text-slate-400">
              {config.enabled
                ? activePreset.desc
                : manualText
                  ? `曲线未启用，当前手动定速：${manualText}`
                  : "开关未开启，当前由系统 BIOS/EC 自动温控（不使用自定义风扇方案）"}
            </div>
          </div>
        </div>

        <div className="flex items-center gap-3">
          <div className="relative">
            <button
              type="button"
              onClick={() => setMenuOpen((v) => !v)}
              className="btn-ghost gap-2 py-2"
            >
              <ListFilter className="h-4 w-4 text-slate-300" />
              <span>切换风扇</span>
              <ChevronDown className={`h-4 w-4 transition ${menuOpen ? "rotate-180" : ""}`} />
            </button>

            {menuOpen && (
              <div className="absolute right-0 z-30 mt-2 w-52 overflow-hidden rounded-xl border border-white/15 bg-surface-900 shadow-2xl">
                {FAN_PRESETS.map((preset) => {
                  const selected = preset.id === activePresetId;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      onClick={() => selectFanPreset(preset)}
                      className={`flex w-full items-center justify-between px-4 py-2.5 text-sm transition ${
                        selected
                          ? "bg-accent-400/15 font-semibold text-accent-300"
                          : "text-slate-200 hover:bg-white/[0.06]"
                      }`}
                    >
                      <span>{preset.name}</span>
                      <span className="rounded-full bg-white/10 px-2 py-0.5 text-[10px] text-slate-400">
                        内置
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="flex items-center gap-2 border-l border-white/10 pl-3">
            <span className="text-xs text-slate-400">{config.enabled ? "已开启" : "已关闭"}</span>
            <Toggle
              checked={config.enabled}
              onChange={(enabled) =>
                saveCurve(
                  { ...config, enabled, keepCurrentThermalMode: true },
                  enabled
                    ? `已开启「${activePreset.name}风扇」方案（当前性能模式保持不变）`
                    : "已关闭自定义风扇方案，交还 BIOS/EC 自动温控"
                )
              }
            />
          </div>
        </div>
      </section>

      <section className="card">
        <SectionHeader
          icon={<Fan className="h-5 w-5" />}
          title="自定义温度-转速曲线"
          subtitle={`后台引擎每 ${config.intervalMs / 1000}s 评估一次 · 降温回差 ${config.hysteresisC}°C · 独立风扇策略`}
          right={
            <div className="flex items-center gap-3">
              <span className="text-xs text-slate-400">启用曲线</span>
              <Toggle
                checked={config.enabled}
                onChange={(enabled) => saveCurve({ ...config, enabled })}
              />
            </div>
          }
        />

        {/* SVG 双风扇曲线可视化 */}
        <div className="mb-4 rounded-xl border border-white/[0.06] bg-surface-950 p-4">
          <svg viewBox="0 0 600 180" className="h-44 w-full">
            {[40, 60, 80, 100].map((t) => {
              const x = ((t - 35) / 65) * 540 + 40;
              return (
                <g key={t}>
                  <line x1={x} y1={15} x2={x} y2={155} stroke="rgba(255,255,255,0.06)" strokeDasharray="3 3" />
                  <text x={x} y={172} textAnchor="middle" fill="#64748b" fontSize="10">
                    {t}°C
                  </text>
                </g>
              );
            })}
            <polyline
              fill="none"
              stroke="#38bdf8"
              strokeWidth="2.5"
              points={config.points
                .map((p) => {
                  const x = ((p.tempC - 35) / 65) * 540 + 40;
                  const y = 155 - (p.largeRpm / 4600) * 135;
                  return `${x},${y}`;
                })
                .join(" ")}
            />
            <polyline
              fill="none"
              stroke="#34d399"
              strokeWidth="2.5"
              strokeDasharray="5 3"
              points={config.points
                .map((p) => {
                  const x = ((p.tempC - 35) / 65) * 540 + 40;
                  const y = 155 - (p.smallRpm / 8500) * 135;
                  return `${x},${y}`;
                })
                .join(" ")}
            />
          </svg>
          <div className="mt-2 flex items-center justify-between text-xs text-slate-400">
            <div className="flex gap-4">
              <span className="flex items-center gap-1.5">
                <i className="inline-block h-2 w-4 rounded bg-sky-400" /> 大风扇 (0~4400 RPM)
              </span>
              <span className="flex items-center gap-1.5">
                <i className="inline-block h-2 w-4 rounded bg-emerald-400" /> 小风扇 (0~8200 RPM)
              </span>
            </div>
            {status && (
              <span className="font-mono text-slate-300">
                热点 {status.lastHotspotC}°C · 性能模式 #{status.routedMode}
              </span>
            )}
          </div>
        </div>

        {/* 曲线点编辑表格 */}
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3">
          {config.points.map((pt, idx) => (
            <div key={pt.tempC} className="rounded-lg border border-white/[0.07] bg-surface-850 p-3 text-xs">
              <div className="mb-2 font-mono font-semibold text-accent-300">{pt.tempC}°C 节点</div>
              <div className="space-y-2">
                <label className="flex items-center justify-between gap-2">
                  <span className="text-slate-400">大扇</span>
                  <input
                    type="number"
                    min={1700}
                    max={4400}
                    step={100}
                    value={pt.largeRpm}
                    onChange={(e) => {
                      const points = [...config.points];
                      points[idx] = { ...pt, largeRpm: Number(e.target.value) };
                      setConfig({ ...config, points });
                    }}
                    className="w-24 rounded border border-white/10 bg-surface-950 px-2 py-1 font-mono text-slate-100"
                  />
                </label>
                <label className="flex items-center justify-between gap-2">
                  <span className="text-slate-400">小扇</span>
                  <input
                    type="number"
                    min={1500}
                    max={8200}
                    step={100}
                    value={pt.smallRpm}
                    onChange={(e) => {
                      const points = [...config.points];
                      points[idx] = { ...pt, smallRpm: Number(e.target.value) };
                      setConfig({ ...config, points });
                    }}
                    className="w-24 rounded border border-white/10 bg-surface-950 px-2 py-1 font-mono text-slate-100"
                  />
                </label>
              </div>
            </div>
          ))}
        </div>

        <div className="mt-4 flex justify-end">
          <button onClick={() => saveCurve(config)} className="btn-primary">
            <Save className="h-4 w-4" /> 保存并应用曲线
          </button>
        </div>
      </section>

      {/* 手动锁速 */}
      <section className="card">
        <div className="mb-2 flex items-center justify-between gap-4">
          <div>
            <div className="text-sm font-semibold">手动定速（与曲线互斥）</div>
            <div className="text-xs text-slate-400">
              {manualText ? `当前定速：${manualText}` : "达到 95°C 或读不到温度时，会自动交还 BIOS"}
            </div>
          </div>
          <button disabled={takenOver} onClick={restoreAuto} className="btn-ghost shrink-0">
            <RotateCcw className="h-4 w-4" /> 恢复 BIOS 自动
          </button>
        </div>
        <div className="divide-y divide-dashed divide-white/[0.08]">
          <div className="flex items-end gap-4 py-2">
            <div className="flex-1">
              <SliderRow
                label="大风扇目标转速"
                value={manualLarge}
                min={1900}
                max={4400}
                step={100}
                unit="RPM"
                onChange={setManualLarge}
                disabled={config.enabled}
              />
            </div>
            <button
              disabled={config.enabled}
              onClick={() => applyManual(0, manualLarge)}
              className="btn-ghost mb-2"
            >
              写入大扇
            </button>
          </div>
          <div className="flex items-end gap-4 py-2">
            <div className="flex-1">
              <SliderRow
                label="小风扇目标转速"
                value={manualSmall}
                min={1700}
                max={8200}
                step={100}
                unit="RPM"
                onChange={setManualSmall}
                disabled={config.enabled}
              />
            </div>
            <button
              disabled={config.enabled}
              onClick={() => applyManual(1, manualSmall)}
              className="btn-ghost mb-2"
            >
              写入小扇
            </button>
          </div>
        </div>
      </section>
    </div>
  );
}
