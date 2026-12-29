import { useEffect, useState } from "react";
import { Flame, Keyboard, Layers, Lock, Palette, RotateCcw } from "lucide-react";
import { SectionHeader, Toggle } from "../components/Controls";
import { daemonRpc } from "../lib/ipc";
import { isSkippedByAutoCo } from "../lib/autoCoGuard";
import type {
  DisplayColorStatus,
  GpuMuxMode,
  HardwareCapabilities,
  PowerSchemeInfo,
  TelemetryFrame,
} from "../types/protocol";

export function PlatformControl({
  caps,
  telemetry,
  onNotify,
  onRefresh,
}: {
  caps: HardwareCapabilities | null;
  telemetry: TelemetryFrame | null;
  onNotify: (msg: string) => void;
  onRefresh: () => void;
}) {
  const [schemes, setSchemes] = useState<PowerSchemeInfo[]>([]);
  const [colorStatus, setColorStatus] = useState<DisplayColorStatus | null>(null);
  const [kbLevel, setKbLevel] = useState<number>(telemetry?.kbBacklight ?? 0);

  useEffect(() => {
    if (telemetry) {
      setKbLevel(telemetry.kbBacklight);
    }
  }, [telemetry?.kbBacklight]);

  const loadSchemes = () => {
    daemonRpc<PowerSchemeInfo[]>({ op: "list_power_schemes" })
      .then(setSchemes)
      .catch(() => {});
  };

  const loadColorStatus = () => {
    daemonRpc<DisplayColorStatus>({ op: "get_display_color_status" })
      .then(setColorStatus)
      .catch(() => {});
  };

  useEffect(() => {
    loadSchemes();
    loadColorStatus();
  }, []);

  const setMux = async (mode: GpuMuxMode, label: string) => {
    await daemonRpc({ op: "set_gpu_mux_mode", payload: { mode } });
    onNotify(`已切换显卡输出模式为「${label}」（重启后生效）`);
    onRefresh();
  };

  const setBacklight = async (level: number) => {
    setKbLevel(level);
    try {
      await daemonRpc({ op: "set_kb_backlight", payload: { level } });
      onNotify(`键盘背光已设为 Lv.${level}`);
      onRefresh();
    } catch (e) {
      onNotify(`设置背光失败: ${String(e)}`);
    }
  };

  return (
    <div className="space-y-5">
      <section className="card">
        <SectionHeader
          icon={<Flame className="h-5 w-5" />}
          title="Windows 电源计划（原生 powrprof.dll）"
          subtitle="自动枚举系统内置与全部自定义电源方案，点击立即切换"
        />
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {schemes.map((ps) => (
            <button
              key={ps.guid}
              onClick={async () => {
                try {
                  const res = await daemonRpc({
                    op: "set_power_scheme_by_guid",
                    payload: { guid: ps.guid },
                  });
                  if (isSkippedByAutoCo(res)) {
                    onNotify("正在自动寻优，电源计划已锁定，未切换");
                    return;
                  }
                  onNotify(`电源计划已切换为「${ps.name}」`);
                  loadSchemes();
                  onRefresh();
                } catch (e) {
                  onNotify(`切换失败: ${String(e)}`);
                }
              }}
              className={`rounded-xl border p-3.5 text-left transition ${
                ps.active
                  ? "border-accent-400/70 bg-accent-400/10 shadow-glow"
                  : "border-white/[0.08] bg-surface-850 hover:border-white/20"
              }`}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="truncate text-sm font-semibold text-slate-100">{ps.name}</span>
                {ps.active && (
                  <span className="shrink-0 rounded bg-accent-400/20 px-1.5 py-0.5 text-[10px] text-accent-300">
                    当前使用
                  </span>
                )}
              </div>
              <div className="mt-1 truncate font-mono text-[10px] text-slate-500">{ps.guid}</div>
            </button>
          ))}
        </div>
      </section>

      <section className="card">
        <SectionHeader
          icon={<Layers className="h-5 w-5" />}
          title="显卡输出模式（WMI MUX Switch）"
          subtitle="通过原生 COM 调用 MICommonInterface，切换后需重启生效"
        />
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          {(
            [
              { id: 0, mode: "hybrid", title: "混合输出", desc: "核显与独显智能协同，兼顾续航" },
              { id: 1, mode: "discrete", title: "独显直连", desc: "屏蔽核显转发，释放满血帧率" },
              { id: 2, mode: "integrated", title: "纯核显模式", desc: "彻底关闭独显，极致静音续航" },
            ] as const
          ).map((item) => {
            const active = telemetry?.gpuMode === item.id;
            return (
              <button
                key={item.mode}
                disabled={!caps?.supportsMuxSwitch}
                onClick={() => setMux(item.mode, item.title)}
                className={`rounded-xl border p-4 text-left transition ${
                  active
                    ? "border-accent-400/70 bg-accent-400/10 shadow-glow"
                    : "border-white/[0.08] bg-surface-850 hover:border-white/20"
                }`}
              >
                <div className="text-sm font-semibold text-slate-100">{item.title}</div>
                <div className="mt-1 text-xs text-slate-400">{item.desc}</div>
              </button>
            );
          })}
        </div>
      </section>

      <section className="card">
        <SectionHeader
          icon={<Palette className="h-5 w-5" />}
          title="屏幕颜色校准"
          subtitle={
            colorStatus
              ? `自动识别面板: ${colorStatus.panelId}${
                  colorStatus.activeProfile ? ` · 当前校色: ${colorStatus.activeProfile}` : " · 系统默认 sRGB"
                }`
              : "自动识别屏幕面板并应用出厂 ICC 校色文件"
          }
          right={
            <div className="flex items-center gap-2">
              <button
                onClick={async () => {
                  try {
                    const res = await daemonRpc<{ panelId: string; fileName: string }>({
                      op: "auto_calibrate_display",
                    });
                    onNotify(`已自动识别面板 ${res.panelId} 并完成校色 (${res.fileName})`);
                    loadColorStatus();
                  } catch (e) {
                    onNotify(`自动校色失败: ${String(e)}`);
                  }
                }}
                className="btn-primary py-1.5 text-xs"
              >
                一键自动校色
              </button>
              <button
                onClick={async () => {
                  try {
                    await daemonRpc({ op: "reset_color_profile" });
                    onNotify("已恢复系统默认 sRGB 色彩配置");
                    loadColorStatus();
                  } catch (e) {
                    onNotify(`恢复失败: ${String(e)}`);
                  }
                }}
                className="btn-ghost py-1.5 text-xs"
              >
                <RotateCcw className="h-3.5 w-3.5" /> 恢复默认
              </button>
            </div>
          }
        />
      </section>

      <section className="card">
        <SectionHeader
          icon={<Keyboard className="h-5 w-5" />}
          title="键盘背光（EC 0x9A 直写）"
          subtitle="点击档位立即切换 · 0 = 关闭 · 1~3 = 低/中/高亮度"
        />
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          {(
            [
              { level: 0, label: "关闭", desc: "Lv.0 · 无背光" },
              { level: 1, label: "低亮", desc: "Lv.1 · 夜间微光" },
              { level: 2, label: "中亮", desc: "Lv.2 · 日常舒适" },
              { level: 3, label: "高亮", desc: "Lv.3 · 最强亮度" },
            ] as const
          ).map((item) => {
            const active = kbLevel === item.level;
            return (
              <button
                key={item.level}
                type="button"
                disabled={caps !== null && !caps.supportsEcBacklight}
                onClick={() => setBacklight(item.level)}
                className={`rounded-xl border p-3.5 text-left transition ${
                  active
                    ? "border-accent-400/70 bg-accent-400/10 shadow-glow"
                    : "border-white/[0.08] bg-surface-850 hover:border-white/20"
                } disabled:opacity-40`}
              >
                <div className={`text-sm font-semibold ${active ? "text-accent-300" : "text-slate-100"}`}>
                  {item.label}
                </div>
                <div className="mt-1 text-xs text-slate-400">{item.desc}</div>
              </button>
            );
          })}
        </div>
      </section>

      <section className="card">
        <SectionHeader
          icon={<Lock className="h-5 w-5" />}
          title="防误触硬件锁"
          subtitle="游戏期间屏蔽快捷键与触控板误触"
        />
        <div className="divide-y divide-dashed divide-white/[0.08]">
          <div className="flex items-center justify-between py-3">
            <div>
              <div className="text-sm font-medium">Fn 功能键锁定</div>
              <div className="text-xs text-slate-400">开启后 F1-F12 默认触发功能键</div>
            </div>
            <Toggle
              checked={Boolean(telemetry?.fnLock)}
              disabled={!caps?.supportsKeyboardLocks}
              onChange={async (enabled) => {
                await daemonRpc({ op: "set_fn_lock", payload: { enabled } });
                onRefresh();
              }}
            />
          </div>
          <div className="flex items-center justify-between py-3">
            <div>
              <div className="text-sm font-medium">锁定触控板</div>
              <div className="text-xs text-slate-400">外接鼠标游戏时彻底禁用触控板</div>
            </div>
            <Toggle
              checked={Boolean(telemetry?.touchpadLock)}
              disabled={!caps?.supportsKeyboardLocks}
              onChange={async (locked) => {
                await daemonRpc({ op: "set_touchpad_lock", payload: { locked } });
                onRefresh();
              }}
            />
          </div>
        </div>
      </section>
    </div>
  );
}
