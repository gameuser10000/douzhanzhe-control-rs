import { Minus, Square, X } from "lucide-react";
import { isTauriRuntime } from "../lib/ipc";

const WINDOW_BTN = "flex h-8 w-9 items-center justify-center text-slate-400 transition hover:text-white";

export function TitleBar({ title, status, connected }: { title: string; status: string; connected: boolean }) {
  const handleWindow = async (action: "minimize" | "toggleMaximize" | "close") => {
    if (!isTauriRuntime()) return;
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const win = getCurrentWindow();
    if (action === "minimize") await win.minimize();
    if (action === "toggleMaximize") await win.toggleMaximize();
    if (action === "close") await win.close();
  };

  return (
    <header
      data-tauri-drag-region
      className="flex h-14 shrink-0 select-none items-center justify-between pl-8 pr-4"
    >
      <span className="pointer-events-none text-sm font-semibold text-slate-100">{title}</span>

      <div className="flex items-center">
        <span className="flex items-center gap-2 border-r border-white/15 pr-4 text-xs text-slate-400">
          <span className={`h-1.5 w-1.5 rounded-full ${connected ? "bg-emerald-400" : "bg-rose-500"}`} />
          {status}
        </span>
        <button onClick={() => handleWindow("minimize")} className={`ml-2 ${WINDOW_BTN}`} title="最小化">
          <Minus className="h-4 w-4" />
        </button>
        <button onClick={() => handleWindow("toggleMaximize")} className={WINDOW_BTN} title="最大化">
          <Square className="h-3 w-3" />
        </button>
        <button
          onClick={() => handleWindow("close")}
          className={`${WINDOW_BTN} hover:bg-rose-600`}
          title="关闭窗口（销毁 WebView2，守护进程驻留托盘）"
        >
          <X className="h-4 w-4" />
        </button>
      </div>
    </header>
  );
}
