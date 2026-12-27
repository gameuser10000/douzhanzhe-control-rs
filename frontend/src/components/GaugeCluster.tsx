import { useCallback, useState, type ReactNode } from "react";
import { DialCanvas } from "./DialCanvas";
import type { ThermalMode } from "../types/protocol";

const ACCENT = "rgb(var(--accent))";
const SOFT = "rgb(var(--accent-soft))";
const TRACK = "#2a2f3a";
const MUTED = "#9aa3b2";
const HOT = "#ffb020";
const HOT_TEMP_C = 85;

// 主表盘：0% 在左下 142°，顺时针扫过 256° 到右下
const START = 142;
const SWEEP = 256;

const clamp = (v: number, max = 100) => Math.max(0, Math.min(max, v));

function polar(r: number, deg: number): [number, number] {
  const a = (deg * Math.PI) / 180;
  return [r * Math.cos(a), r * Math.sin(a)];
}

/** 以原点为圆心的圆弧；to < from 时逆时针 */
function arc(r: number, from: number, to: number) {
  const [x0, y0] = polar(r, from);
  const [x1, y1] = polar(r, to);
  const large = Math.abs(to - from) > 180 ? 1 : 0;
  return `M${x0} ${y0}A${r} ${r} 0 ${large} ${to > from ? 1 : 0} ${x1} ${y1}`;
}

/** 按百分比填充的圆弧 */
function FillArc({
  d,
  pct,
  width,
  stroke = ACCENT,
  className = "",
}: {
  d: string;
  pct: number;
  width: number;
  stroke?: string;
  className?: string;
}) {
  return (
    <path
      d={d}
      pathLength={100}
      fill="none"
      stroke={stroke}
      strokeWidth={width}
      strokeDasharray={`${clamp(pct)} 200`}
      className={className}
    />
  );
}

export interface DialData {
  tag: "CPU" | "GPU";
  usagePct: number;
  freqMhz: number;
  maxFreqMhz: number;
  tempC: number;
  powerW: number;
  fanLabel: string;
  fanRpm: number;
  fanMaxRpm: number;
}

/** 表盘各弧线的目标位置（百分比）：占用、频率、风扇、温度 */
function dialLevels(d: DialData): number[] {
  return [d.usagePct, (d.freqMhz / d.maxFreqMhz) * 100, (d.fanRpm / d.fanMaxRpm) * 100, d.tempC].map((v) => clamp(v));
}

/** 静态底图与读数。弧线和指针平时由 DialCanvas 绘制，levels 仅在显卡绘制不可用时传入 */
function MainDial({
  data,
  levels,
  x,
  y,
  side,
}: {
  data: DialData;
  levels?: number[];
  x: number;
  y: number;
  side: "left" | "right";
}) {
  const [usage, freqPct, fanPct, tempPct] = levels ?? [];
  const hot = data.tempC >= HOT_TEMP_C;
  const tempColor = hot ? HOT : ACCENT;
  // 温度弧在表盘外侧，均为自下而上填充
  const tempArc = side === "left" ? arc(183, 155, 204) : arc(183, 25, -24);
  const tempEdge = side === "left" ? arc(190, 155, 204) : arc(190, 25, -24);
  const tempX = side === "left" ? -166 : 166;
  const id = data.tag.toLowerCase();

  return (
    <g transform={`translate(${x} ${y})`}>
      {/* 外圈占用 */}
      <circle r={156} fill="url(#dial-face)" />
      <path d={arc(156, START - 4, START + SWEEP + 4)} fill="none" stroke="#3a404d" />
      <path d={arc(131, START, START + SWEEP)} fill="none" stroke="#1d222c" strokeWidth={24} />
      {levels && (
        <>
          <FillArc d={arc(127, START, START + SWEEP)} pct={usage} width={16} stroke="rgb(var(--accent) / 0.22)" />
          <FillArc d={arc(122, START, START + SWEEP)} pct={usage} width={4} className="dial-glow" />
        </>
      )}
      {Array.from({ length: 11 }, (_, i) => {
        const deg = START + (i / 10) * SWEEP;
        const [x0, y0] = polar(136, deg);
        const [x1, y1] = polar(142, deg);
        const [tx, ty] = polar(149, deg);
        return i % 2 ? (
          <line key={i} x1={x0} y1={y0} x2={x1} y2={y1} stroke="#6b7382" />
        ) : (
          <text key={i} x={tx} y={ty + 4} textAnchor="middle" fontSize={11} fill={MUTED}>
            {i * 10}
            {i > 0 && "%"}
          </text>
        );
      })}

      {/* 内圈分段频率 */}
      <circle r={108} fill="#0d0f14" />
      <circle r={82} fill="url(#dial-dots)" />
      <path d={arc(95, START, START + SWEEP)} fill="none" stroke={TRACK} strokeWidth={22} />
      {levels && (
        <>
          <mask id={`freq-${id}`} maskUnits="userSpaceOnUse" x={-120} y={-120} width={240} height={240}>
            <FillArc d={arc(97, START, START + SWEEP)} pct={freqPct} width={24} stroke="#fff" />
          </mask>
          <path
            d={arc(97, START, START + SWEEP)}
            fill="none"
            stroke={SOFT}
            strokeWidth={13}
            strokeDasharray="4 1.6"
            mask={`url(#freq-${id})`}
          />
          <g style={{ transform: `rotate(${START + (freqPct / 100) * SWEEP}deg)` }}>
            <path d="M84 -1.5L110 -3V3L84 1.5Z" fill={SOFT} className="dial-glow" />
          </g>
        </>
      )}

      {/* 中心读数 */}
      <g textAnchor="middle">
        <text y={-38} fontSize={23} fontWeight={700} fontStyle="italic" fontFamily="Arial" fill={SOFT}>
          {data.tag}
        </text>
        <text y={12} fontSize={48} fontWeight={700} fontFamily="Arial" fill="#fff">
          {Math.round(data.freqMhz)}
        </text>
        <text y={36} fontSize={14} fontStyle="italic" fill={MUTED}>
          MHz
        </text>
        <text y={64} fontSize={13} fill={MUTED}>
          占用 <tspan fill="#fff">{Math.round(clamp(data.usagePct))}%</tspan>
        </text>
        <text y={84} fontSize={13} fill={MUTED}>
          功耗 <tspan fill="#fff">{data.powerW.toFixed(1)} W</tspan>
        </text>
        <text y={123} fontSize={13} fill={MUTED}>
          {data.fanLabel} <tspan fill="#fff">{data.fanRpm}</tspan> RPM
        </text>
      </g>

      {/* 底部风扇弧 */}
      <path d={arc(146, 126, 54)} fill="none" stroke={TRACK} strokeWidth={6} />
      {levels && <FillArc d={arc(146, 126, 54)} pct={fanPct} width={6} className="dial-glow" />}

      {/* 侧边温度弧 */}
      <path d={tempEdge} fill="none" stroke={tempColor} strokeOpacity={0.6} />
      <path d={tempArc} fill="none" stroke={TRACK} strokeWidth={9} />
      {levels && (
        <>
          <mask id={`temp-${id}`} maskUnits="userSpaceOnUse" x={-200} y={-120} width={400} height={240}>
            <FillArc d={tempArc} pct={tempPct} width={12} stroke="#fff" />
          </mask>
          <path
            d={tempArc}
            fill="none"
            stroke={tempColor}
            strokeWidth={9}
            strokeDasharray="14 1.8"
            mask={`url(#temp-${id})`}
          />
        </>
      )}
      <text x={tempX} y={-92} textAnchor="middle" fontSize={15} fontWeight={600} fill={hot ? HOT : "#fff"}>
        {data.tempC}℃
      </text>
    </g>
  );
}

// 各模式的侧重示意（非实测数据），顺序：CPU、散热、节能、静音、GPU
const RADAR_LABELS = ["CPU", "散热", "节能", "静音", "GPU"];
const RADAR: Record<ThermalMode, number[]> = {
  silent: [0.45, 0.4, 0.92, 0.95, 0.42],
  office: [0.68, 0.62, 0.66, 0.66, 0.68],
  beast: [0.88, 0.86, 0.4, 0.36, 0.9],
  gaming: [1, 1, 0.22, 0.18, 1],
};

function ModeRadar({ mode, x, y }: { mode: ThermalMode; x: number; y: number }) {
  const r = 52;
  const pts = (scale: (i: number) => number) => RADAR_LABELS.map((_, i) => polar(r * scale(i), -90 + i * 72));
  const values = pts((i) => RADAR[mode][i]);
  return (
    <g transform={`translate(${x} ${y})`}>
      <title>当前模式的侧重示意，非实测数据</title>
      <polygon points={pts(() => 1).join(" ")} fill="#12151c" stroke="#4a5160" />
      <polygon points={values.join(" ")} fill="rgb(var(--accent) / 0.32)" stroke={ACCENT} strokeWidth={1.5} />
      {values.map(([px, py], i) => (
        <circle key={i} cx={px} cy={py} r={3} fill={ACCENT} />
      ))}
      {pts(() => 1.34).map(([px, py], i) => (
        <text key={i} x={px} y={py + 4} textAnchor="middle" fontSize={13} fill={MUTED}>
          {RADAR_LABELS[i]}
        </text>
      ))}
    </g>
  );
}

function MemoryDial({
  usedMb,
  totalMb,
  pct,
  x,
  y,
}: {
  usedMb: number;
  totalMb: number;
  pct?: number;
  x: number;
  y: number;
}) {
  const r = 84;
  return (
    <g transform={`translate(${x} ${y})`}>
      <path d={arc(r + 5, 180, 360)} fill="none" stroke="#4a5160" />
      <path d={arc(r - 6, 180, 360)} fill="none" stroke="#1d222c" strokeWidth={18} />
      {pct !== undefined && (
        <>
          <FillArc d={arc(r - 6, 180, 360)} pct={pct} width={16} stroke="rgb(var(--accent) / 0.2)" />
          <FillArc d={arc(r, 180, 360)} pct={pct} width={5} className="dial-glow" />
        </>
      )}
      {[0, 25, 50, 75, 100].map((v) => {
        const [tx, ty] = polar(58, 180 + v * 1.8);
        return (
          <text key={v} x={tx} y={v === 0 || v === 100 ? -3 : ty + 6} textAnchor="middle" fontSize={11} fill={MUTED}>
            {v}
          </text>
        );
      })}
      {pct !== undefined && (
        <g style={{ transform: `rotate(${(pct - 50) * 1.8}deg)` }}>
          <path d="M-4 0L-0.8 -44H0.8L4 0A4 4 0 0 1 -4 0Z" fill={SOFT} className="dial-glow" />
        </g>
      )}
      <text y={27} textAnchor="middle" fontSize={14} fill={MUTED}>
        内存{" "}
        <tspan fill="#fff" fontWeight={600}>
          {(usedMb / 1024).toFixed(1)} / {(totalMb / 1024).toFixed(0)} GB
        </tspan>
      </text>
    </g>
  );
}

/** 首页仪表组：左 CPU、右 GPU，中间为模式雷达与内存半圆表 */
export function GaugeCluster({
  cpu,
  gpu,
  mode,
  memUsedMb,
  memTotalMb,
}: {
  cpu: DialData;
  gpu: DialData;
  mode: ThermalMode;
  memUsedMb: number;
  memTotalMb: number;
}) {
  const memPct = memTotalMb > 0 ? clamp((memUsedMb / memTotalMb) * 100) : 0;
  const levels = [...dialLevels(cpu), ...dialLevels(gpu), memPct];
  const [gpuDrawn, setGpuDrawn] = useState(true);
  const fallback = useCallback(() => setGpuDrawn(false), []);
  return (
    <div className="relative h-full w-full">
      <svg viewBox="0 0 900 340" className="h-full w-full" role="img" aria-label="CPU、GPU 与内存实时仪表">
        <defs>
          <radialGradient id="dial-face">
            <stop offset="65%" stopColor="#14171f" />
            <stop offset="100%" stopColor="#1c212b" />
          </radialGradient>
          <pattern id="dial-dots" width="4" height="4" patternUnits="userSpaceOnUse">
            <rect width="4" height="4" fill="#0f1218" />
            <circle cx="2" cy="2" r="0.7" fill="#1e232d" />
          </pattern>
        </defs>
        <MainDial data={cpu} levels={gpuDrawn ? undefined : levels.slice(0, 4)} x={206} y={168} side="left" />
        <MainDial data={gpu} levels={gpuDrawn ? undefined : levels.slice(4, 8)} x={694} y={168} side="right" />
        <ModeRadar mode={mode} x={450} y={92} />
        <MemoryDial usedMb={memUsedMb} totalMb={memTotalMb} pct={gpuDrawn ? undefined : memPct} x={450} y={290} />
      </svg>
      {gpuDrawn && (
        <DialCanvas
          levels={levels}
          cpuHot={cpu.tempC >= HOT_TEMP_C}
          gpuHot={gpu.tempC >= HOT_TEMP_C}
          mode={mode}
          onUnavailable={fallback}
        />
      )}
    </div>
  );
}

/** 硬件详情里的占用历史曲线 */
export function UsageHistory({ title, meta, points }: { title: string; meta: ReactNode; points: number[] }) {
  const w = 300;
  const h = 56;
  const line = points
    .map((v, i) => `${((i / Math.max(1, points.length - 1)) * w).toFixed(1)},${(h - (clamp(v) / 100) * h).toFixed(1)}`)
    .join(" ");
  return (
    <div className="min-w-0 flex-1">
      <div className="truncate text-sm font-semibold text-slate-100">{title}</div>
      <div className="mt-1 text-xs text-slate-400">{meta}</div>
      <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" className="mt-3 h-14 w-full border-b border-white/10">
        <polygon points={`0,${h} ${line} ${w},${h}`} fill="rgb(var(--accent) / 0.16)" />
        <polyline points={line} fill="none" stroke={ACCENT} strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
      </svg>
    </div>
  );
}
