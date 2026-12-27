import type { ComponentProps, CSSProperties, ReactNode } from "react";

/** 细轨道滑杆，按当前值填充主题色 */
export function Range({
  className = "",
  min,
  max,
  value,
  ...rest
}: Omit<ComponentProps<"input">, "min" | "max" | "value" | "type"> & {
  min: number;
  max: number;
  value: number;
}) {
  const fill = `${((value - min) / (max - min)) * 100}%`;
  return (
    <input
      {...rest}
      type="range"
      min={min}
      max={max}
      value={value}
      className={`range ${className}`}
      style={{ "--fill": fill } as CSSProperties}
    />
  );
}

export function Toggle({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full transition-colors ${
        checked ? "bg-accent-400" : "bg-surface-800 border border-white/10"
      } disabled:cursor-not-allowed disabled:opacity-40`}
    >
      <span
        className={`inline-block h-4 w-4 transform rounded-full transition-transform ${
          checked ? "translate-x-6 bg-slate-950" : "translate-x-1 bg-slate-300"
        }`}
      />
    </button>
  );
}

export function SliderRow({
  label,
  desc,
  value,
  min,
  max,
  step = 1,
  unit,
  onChange,
  disabled,
}: {
  label: string;
  desc?: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  unit: string;
  onChange: (val: number) => void;
  disabled?: boolean;
}) {
  return (
    <div className="space-y-2 py-2">
      <div className="flex items-center justify-between gap-4">
        <div>
          <div className="text-sm font-medium text-slate-100">{label}</div>
          {desc && <div className="text-xs text-slate-400">{desc}</div>}
        </div>
        <span className="rounded-md border border-white/10 bg-surface-850 px-2.5 py-0.5 font-mono text-xs text-accent-300">
          {value} {unit}
        </span>
      </div>
      <Range
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(Number(e.target.value))}
        className="w-full"
      />
    </div>
  );
}

export function SectionHeader({
  icon,
  title,
  subtitle,
  right,
}: {
  icon: ReactNode;
  title: string;
  subtitle?: string;
  right?: ReactNode;
}) {
  return (
    <div className="mb-4 flex items-center justify-between gap-4">
      <div className="flex items-center gap-3">
        <div className="flex h-6 w-6 shrink-0 items-center justify-center text-accent-400">
          {icon}
        </div>
        <div>
          <h2 className="text-base font-semibold text-slate-100">{title}</h2>
          {subtitle && <p className="text-xs text-slate-400">{subtitle}</p>}
        </div>
      </div>
      {right}
    </div>
  );
}
