import { useEffect, useState } from "react";
import { Gamepad2, Plus, Trash2 } from "lucide-react";
import { SectionHeader, Toggle } from "../components/Controls";
import { daemonRpc } from "../lib/ipc";
import type { GameRule } from "../types/protocol";

export function Games({ onNotify }: { onNotify: (msg: string) => void }) {
  const [rules, setRules] = useState<GameRule[]>([]);
  const [name, setName] = useState("");
  const [exeName, setExeName] = useState("");
  const [profileId, setProfileId] = useState("gaming");

  useEffect(() => {
    daemonRpc<GameRule[]>({ op: "list_game_rules" }).then(setRules);
  }, []);

  const persist = async (next: GameRule[], msg: string) => {
    setRules(next);
    await daemonRpc({ op: "save_game_rules", payload: { rules: next } });
    onNotify(msg);
  };

  const addRule = () => {
    if (!name.trim() || !exeName.trim()) return;
    const rule: GameRule = {
      id: `rule-${Date.now()}`,
      name: name.trim(),
      exeName: exeName.trim(),
      profileId,
      enabled: true,
    };
    setName("");
    setExeName("");
    void persist([...rules, rule], `已添加游戏规则：${rule.name}`);
  };

  return (
    <div className="space-y-5">
      <section className="card">
        <SectionHeader
          icon={<Gamepad2 className="h-5 w-5" />}
          title="游戏进程自动切换规则"
          subtitle="后台守护进程检测到对应游戏启动时自动切换性能预设，退出后恢复"
        />

        <div className="mb-4 grid grid-cols-1 gap-3 sm:grid-cols-4">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="游戏名称（如 Elden Ring）"
            className="rounded-lg border border-white/10 bg-surface-850 px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-accent-400 focus:outline-none"
          />
          <input
            value={exeName}
            onChange={(e) => setExeName(e.target.value)}
            placeholder="进程名（如 eldenring.exe）"
            className="rounded-lg border border-white/10 bg-surface-850 px-3 py-2 font-mono text-sm text-slate-100 placeholder:text-slate-500 focus:border-accent-400 focus:outline-none"
          />
          <select
            value={profileId}
            onChange={(e) => setProfileId(e.target.value)}
            className="rounded-lg border border-white/10 bg-surface-850 px-3 py-2 text-sm text-slate-100"
          >
            <option value="gaming">斗战模式</option>
            <option value="beast">野兽模式</option>
            <option value="office">均衡模式</option>
            <option value="silent">安静模式</option>
          </select>
          <button onClick={addRule} className="btn-primary">
            <Plus className="h-4 w-4" /> 添加规则
          </button>
        </div>

        <div className="divide-y divide-dashed divide-white/[0.08]">
          {rules.map((r) => (
            <div key={r.id} className="flex items-center justify-between gap-4 py-3">
              <div>
                <div className="text-sm font-medium text-slate-100">{r.name}</div>
                <div className="font-mono text-xs text-slate-400">
                  {r.exeName} → 预设: {r.profileId}
                </div>
              </div>
              <div className="flex items-center gap-3">
                <Toggle
                  checked={r.enabled}
                  onChange={(enabled) =>
                    persist(
                      rules.map((x) => (x.id === r.id ? { ...x, enabled } : x)),
                      `${r.name} 规则已${enabled ? "启用" : "停用"}`
                    )
                  }
                />
                <button
                  onClick={() =>
                    persist(
                      rules.filter((x) => x.id !== r.id),
                      `已删除规则：${r.name}`
                    )
                  }
                  className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-500/20 hover:text-rose-400"
                >
                  <Trash2 className="h-4 w-4" />
                </button>
              </div>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
