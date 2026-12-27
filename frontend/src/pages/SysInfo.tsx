import {
  BatteryCharging,
  Bluetooth,
  Box,
  CheckCircle2,
  CircuitBoard,
  Fingerprint,
  Cpu,
  HardDrive,
  Keyboard,
  Laptop,
  MemoryStick,
  Monitor,
  Network,
  RefreshCw,
  ShieldCheck,
  Volume2,
  XCircle,
  type LucideIcon,
} from "lucide-react";
import { SectionHeader } from "../components/Controls";
import { buildInventory, type HardwareSection, type HardwareSectionId, type RawInventory } from "../lib/inventory";
import type { HardwareCapabilities } from "../types/protocol";

const ICONS: Record<HardwareSectionId, LucideIcon> = {
  system: Laptop,
  cpu: Cpu,
  gpu: CircuitBoard,
  memory: MemoryStick,
  disk: HardDrive,
  monitor: Monitor,
  network: Network,
  audio: Volume2,
  battery: BatteryCharging,
  input: Keyboard,
  bluetooth: Bluetooth,
  virtual: Box,
};

export function SysInfo({
  caps,
  inventory,
  loading,
  error,
  nvidiaVramMb,
  onRefresh,
}: {
  caps: HardwareCapabilities | null;
  inventory: RawInventory | null;
  loading: boolean;
  error: string | null;
  nvidiaVramMb: number;
  onRefresh: () => void;
}) {
  const sections = inventory ? buildInventory(inventory, nvidiaVramMb) : [];

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-4">
        <span className="text-xs text-slate-400">
          {loading ? "正在读取硬件信息…" : error ? `读取失败：${error}` : "本机全部硬件"}
        </span>
        <button onClick={onRefresh} disabled={loading} className="btn-ghost py-1.5 text-xs">
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} /> 重新读取
        </button>
      </div>

      {sections.length > 0 && (
        <div className="gap-5 md:columns-2">
          {sections.map((s) => (
            <HardwareCard key={s.id} section={s} />
          ))}
        </div>
      )}

      {caps && <FeatureSupport caps={caps} />}
    </div>
  );
}

function HardwareCard({ section }: { section: HardwareSection }) {
  const Icon = ICONS[section.id];
  return (
    <section className="card mb-5 break-inside-avoid">
      <div className="mb-3 flex items-center gap-3">
        <Icon className="h-5 w-5 shrink-0 text-accent-400" />
        <h2 className="text-base font-semibold text-slate-100">{section.title}</h2>
        {section.summary && <span className="ml-auto text-xs text-slate-400">{section.summary}</span>}
      </div>
      <ul className="divide-y divide-white/[0.06]">
        {section.items.map((item, i) => (
          <li key={`${item.name}-${i}`} className="py-2.5 last:pb-0">
            <div className="break-words text-sm text-slate-100">{item.name}</div>
            {item.details.length > 0 && (
              <div className="mt-0.5 flex flex-wrap gap-x-3 gap-y-0.5 text-xs text-slate-400">
                {item.details.map((d) => (
                  <span key={d}>{d}</span>
                ))}
              </div>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

function FeatureSupport({ caps }: { caps: HardwareCapabilities }) {
  const matrix: Array<[string, boolean]> = [
    ["PawnIO 内核驱动就绪", caps.pawnIoReady],
    ["WMI ACPI MICommonInterface", caps.wmiReady],
    ["NVIDIA NVAPI 原生直连", caps.nvapiReady],
    ["STAPM / PL1 功耗墙", caps.supportsStapmLimit],
    ["PPT Fast / Slow (PL2)", caps.supportsFastSlowLimit],
    ["Tctl 温度墙控制", caps.supportsTempLimit],
    ["全核 Curve Optimizer", caps.supportsCurveOptimizerAll],
    ["逐核 Curve Optimizer", caps.supportsCurveOptimizerPerCore],
    ["自定义双风扇曲线", caps.supportsFanCurve],
    ["MUX 显卡直连切换", caps.supportsMuxSwitch],
    ["EC 键盘背光直写", caps.supportsEcBacklight],
    ["NVAPI 独显超频", caps.supportsGpuOc],
  ];

  return (
    <section className="card">
      <SectionHeader
        icon={<ShieldCheck className="h-5 w-5" />}
        title="控制台支持的功能"
        subtitle="由后台服务检测，未支持的功能不会显示控制项"
      />
      <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
        {matrix.map(([label, supported]) => (
          <div
            key={label}
            className="flex items-center justify-between rounded-lg border border-white/[0.07] bg-surface-850 px-3 py-2.5 text-xs"
          >
            <span className="text-slate-200">{label}</span>
            {supported ? (
              <CheckCircle2 className="h-4 w-4 text-emerald-400" />
            ) : (
              <XCircle className="h-4 w-4 text-slate-600" />
            )}
          </div>
        ))}
      </div>
      <div className="mt-4 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-slate-400">
        <Fingerprint className="h-4 w-4" />
        <span>硬件签名（备份导入时核对机型）</span>
        <span className="break-all font-mono text-slate-300">{caps.hardwareSignature}</span>
      </div>
    </section>
  );
}
