import { useState } from "react";
import { Archive, Download, FileText, RefreshCw, Upload } from "lucide-react";
import { PowerMark } from "../components/PowerMark";
import { SectionHeader, Toggle } from "../components/Controls";
import { daemonRpc } from "../lib/ipc";
import type { BackupBundle } from "../types/protocol";

const BACKUP_ITEMS = [
  { id: "params", title: "配置参数", desc: "各预设的性能 / 功耗曲线" },
  { id: "games", title: "游戏规则", desc: "游戏绑定、自动切换规则与商店 ID" },
  { id: "hotkeys", title: "快捷键", desc: "全局热键绑定" },
  { id: "appearance", title: "外观与配色", desc: "主题模式与强调色" },
  { id: "covers", title: "游戏封面图", desc: "SGDB 下载 / 本地上传的封面" },
  { id: "autostart", title: "开机自启", desc: "自启与最小化到托盘启动" },
] as const;

export function Settings({ onNotify }: { onNotify: (msg: string) => void }) {
  const [globalHotkeys, setGlobalHotkeys] = useState(true);
  const [selected, setSelected] = useState<string[]>(["params", "games", "hotkeys", "appearance"]);

  const toggleItem = (id: string) => {
    setSelected((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const handleExport = async () => {
    try {
      const bundle = await daemonRpc<BackupBundle>({
        op: "export_backup",
        payload: { categories: selected },
      });
      const blob = new Blob([JSON.stringify(bundle, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `douzhanzhe-backup-${bundle.hardwareSignature.slice(0, 8)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      onNotify("配置备份已导出（已写入本机硬件签名）");
    } catch (e) {
      onNotify(`导出失败: ${String(e)}`);
    }
  };

  const handleImport = () => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "application/json";
    input.onchange = async () => {
      const file = input.files?.[0];
      if (!file) return;
      try {
        const bundle = JSON.parse(await file.text()) as BackupBundle;
        await daemonRpc({ op: "import_backup", payload: bundle });
        onNotify("硬件签名校验通过，备份已恢复");
      } catch (e) {
        onNotify(`导入失败: ${String(e)}`);
      }
    };
    input.click();
  };

  return (
    <div className="space-y-5">
      {/* 全局快捷键 */}
      <section className="card">
        <div className="divide-y divide-dashed divide-white/[0.08]">
          {[
            { title: "安静模式", desc: "切换到对应性能配置", key: "Ctrl + Shift + 3" },
            { title: "斗战模式", desc: "切换到对应性能配置", key: "Ctrl + Shift + 4" },
          ].map((row) => (
            <div key={row.title} className="flex items-center justify-between py-3 first:pt-0">
              <div>
                <div className="text-sm font-medium">{row.title}</div>
                <div className="text-xs text-slate-400">{row.desc}</div>
              </div>
              <div className="flex items-center gap-2">
                <kbd className="rounded-md border border-white/10 bg-surface-850 px-3 py-1 font-mono text-xs text-slate-300">
                  {row.key}
                </kbd>
                <button className="btn-ghost py-1 text-xs">录制</button>
              </div>
            </div>
          ))}
          <div className="flex items-center justify-between pt-3">
            <div>
              <div className="text-sm font-medium">启用全局快捷键</div>
              <div className="text-xs text-slate-400">关闭后上述所有组合键将失效</div>
            </div>
            <Toggle checked={globalHotkeys} onChange={setGlobalHotkeys} />
          </div>
        </div>
      </section>

      {/* 配置备份 */}
      <section className="card">
        <SectionHeader
          icon={<Archive className="h-5 w-5" />}
          title="配置备份"
          subtitle="按分类导出 / 导入，导出写入硬件签名，签名不一致整份拒绝"
        />

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {BACKUP_ITEMS.map((item) => {
            const checked = selected.includes(item.id);
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => toggleItem(item.id)}
                className={`flex items-start gap-3 rounded-xl border p-3.5 text-left transition ${
                  checked
                    ? "border-accent-400/50 bg-accent-400/[0.06]"
                    : "border-white/[0.08] bg-surface-850/70 hover:border-white/20"
                }`}
              >
                <input
                  type="checkbox"
                  readOnly
                  checked={checked}
                  className="mt-0.5 h-4 w-4 rounded accent-accent-400"
                />
                <div>
                  <div className="text-sm font-medium text-slate-100">{item.title}</div>
                  <div className="mt-0.5 text-xs text-slate-400">{item.desc}</div>
                </div>
              </button>
            );
          })}
        </div>

        <div className="mt-4 flex gap-3">
          <button onClick={handleExport} disabled={selected.length === 0} className="btn-primary">
            <Download className="h-4 w-4" /> 导出备份
          </button>
          <button onClick={handleImport} className="btn-ghost">
            <Upload className="h-4 w-4" /> 导入恢复
          </button>
        </div>
      </section>

      {/* 关于卡片 */}
      <section className="card flex flex-wrap items-center justify-between gap-4">
        <div className="flex items-center gap-4">
          <PowerMark className="h-12 w-12 shrink-0" />
          <div>
            <div className="text-base font-semibold">斗战者控制台</div>
            <div className="font-mono text-xs text-slate-400">
              v3.0.0 · Rust Service + Tauri v2 + React 19 (TS)
            </div>
            <div className="text-xs text-slate-500">
              Named Pipe IPC · 关闭窗口自动释放 WebView2 进程
            </div>
          </div>
        </div>
        <div className="flex gap-2">
          <button onClick={() => onNotify("当前已是最新版本 v3.0.0")} className="btn-ghost">
            <RefreshCw className="h-4 w-4" /> 检查更新
          </button>
          <button onClick={() => onNotify("守护进程日志路径: %APPDATA%\\DouzhanzheControlV3")} className="btn-ghost">
            <FileText className="h-4 w-4" /> 导出日志
          </button>
        </div>
      </section>
    </div>
  );
}
