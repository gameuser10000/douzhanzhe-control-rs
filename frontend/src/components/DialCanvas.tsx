import { useEffect, useRef } from "react";
import { createDialRenderer, DURATION_MS, tween } from "../lib/dialRenderer";

type Rgb = [number, number, number];
/** 窗口不在前台时的帧间隔，约 30 帧 */
const IDLE_FRAME_MS = 33;
const HOT: Rgb = [1, 176 / 255, 32 / 255];

/** 覆盖在表盘 SVG 上的显卡绘制层。只在数值变化时播放，播完即停；前台跟随屏幕刷新率，后台降帧 */
export function DialCanvas({
  levels,
  cpuHot,
  gpuHot,
  mode,
  onUnavailable,
}: {
  levels: number[];
  cpuHot: boolean;
  gpuHot: boolean;
  mode: string;
  onUnavailable: () => void;
}) {
  const ref = useRef<HTMLCanvasElement>(null);
  const shown = useRef(levels);
  const target = useRef({ levels, cpuHot, gpuHot });
  target.current = { levels, cpuHot, gpuHot };
  const play = useRef<(animate: boolean) => void>(() => {});

  useEffect(() => {
    const canvas = ref.current!;
    const css = getComputedStyle(canvas);
    const color = (name: string) => css.getPropertyValue(name).trim().split(/\s+/).map((v) => Number(v) / 255) as Rgb;
    let render = createDialRenderer(canvas);
    if (!render) {
      onUnavailable();
      return;
    }
    let raf = 0;
    let timer = 0;
    const stop = () => {
      cancelAnimationFrame(raf);
      clearTimeout(timer);
    };

    play.current = (animate) => {
      stop();
      const from = shown.current;
      const { levels: to, cpuHot, gpuHot } = target.current;
      const still = !animate || document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
      let start = 0;
      let palette: { accent: Rgb; soft: Rgb } | null = null;
      const frame = (now: number) => {
        start ||= now;
        // 在首帧读取配色：此时模式切换后的主题已经生效
        palette ??= { accent: color("--accent"), soft: color("--accent-soft") };
        const t = still ? 1 : (now - start) / DURATION_MS;
        shown.current = tween(from, to, t);
        render?.({
          levels: shown.current,
          ...palette,
          cpuTemp: cpuHot ? HOT : palette.accent,
          gpuTemp: gpuHot ? HOT : palette.accent,
        });
        if (t >= 1) return;
        if (document.hasFocus()) raf = requestAnimationFrame(frame);
        else timer = window.setTimeout(() => (raf = requestAnimationFrame(frame)), IDLE_FRAME_MS);
      };
      raf = requestAnimationFrame(frame);
    };

    const resize = new ResizeObserver(() => {
      canvas.width = Math.round(canvas.clientWidth * devicePixelRatio);
      canvas.height = Math.round(canvas.clientHeight * devicePixelRatio);
      play.current(false);
    });
    resize.observe(canvas);

    // 切换独显/核显或驱动重置会丢失上下文，恢复后重建
    const lost = (e: Event) => {
      e.preventDefault();
      render = null;
    };
    const restored = () => {
      render = createDialRenderer(canvas);
      if (render) play.current(false);
      else onUnavailable();
    };
    canvas.addEventListener("webglcontextlost", lost);
    canvas.addEventListener("webglcontextrestored", restored);
    return () => {
      stop();
      resize.disconnect();
      canvas.removeEventListener("webglcontextlost", lost);
      canvas.removeEventListener("webglcontextrestored", restored);
      play.current = () => {};
    };
  }, [onUnavailable]);

  const key = levels.join();
  useEffect(() => play.current(true), [key, cpuHot, gpuHot, mode]);

  return <canvas ref={ref} aria-hidden className="pointer-events-none absolute inset-0 h-full w-full" />;
}
