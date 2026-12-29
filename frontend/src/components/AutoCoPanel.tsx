import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, Pause, Play, RotateCcw, Sparkles } from "lucide-react";
import { daemonRpc } from "../lib/ipc";
import type { AutoCoStatus } from "../types/protocol";

export function AutoCoPanel({
  onApplyRecommended,
  onNotify,
  onRunningChange,
}: {
  onApplyRecommended: (values: number[]) => void;
  onNotify: (msg: string) => void;
  onRunningChange?: (running: boolean) => void;
}) {
  const [status, setStatus] = useState<AutoCoStatus | null>(null);
  const [pausing, setPausing] = useState(false);
  const [stepMv, setStepMv] = useState(5);
  const [minMv, setMinMv] = useState(-30);
  const [durationSec, setDurationSec] = useState(360);
  const [marginMv, setMarginMv] = useState(5);

  const poll = () => {
    daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" })
      .then((s) => {
        setStatus(s);
        onRunningChange?.(s.running);
      })
      .catch(() => {});
  };

  useEffect(() => {
    let disposed = false;
    daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" })
      .then((s) => {
        if (disposed) return;
        setStatus(s);
        onRunningChange?.(s.running);
      })
      .catch(() => {});
    return () => {
      disposed = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 收尾结束后清除本地 pausing 标志
  useEffect(() => {
    if (!status?.running) setPausing(false);
  }, [status?.running]);

  useEffect(() => {
    if (!status?.running) return;
    let disposed = false;
    const timer = setInterval(() => {
      daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" })
        .then((s) => {
          if (disposed) return;
          setStatus(s);
          onRunningChange?.(s.running);
        })
        .catch(() => {});
    }, 800);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status?.running]);

  const startTune = async (resume = false) => {
    setPausing(false);
    try {
      await daemonRpc({
        op: "start_auto_co",
        payload: {
          stepMv,
          minMv,
          durationPerStepSec: durationSec,
          safetyMarginMv: marginMv,
          resume,
        },
      });
      onNotify(
        resume
          ? "已从断点继续，整机切到斗战模式"
          : "已开始寻优，整机切到斗战模式，结束后自动恢复"
      );
      poll();
    } catch (e) {
      onNotify(`启动失败: ${String(e)}`);
      poll();
    }
  };

  const pauseTune = async () => {
    setPausing(true);
    try {
      await daemonRpc({ op: "stop_auto_co" });
    } catch (e) {
      setPausing(false);
      onNotify(`暂停失败: ${String(e)}`);
      return;
    }
    onNotify("正在暂停并保存进度，之后可从断点继续");
    poll();
  };

  const applyResults = () => {
    if (!status || status.cores.length === 0) return;
    if (unfinished || !status.verified) {
      onNotify("要先测完所有核心并通过全核综合验证，才能应用推荐值");
      return;
    }
    const values = status.cores.map((c) => c.bestMv);
    onApplyRecommended(values);
  };

  const doneStatus = (s: string) => s === "limit" || s === "capped30" || s === "failed";
  const unfinished = Boolean(status && status.cores.some((c) => !doneStatus(c.status)));
  const hasResults = Boolean(status && status.cores.some((c) => doneStatus(c.status)));
  const canResume = Boolean(
    status &&
      !status.running &&
      !status.verified &&
      (status.completedCores > 0 || status.cores.some((c) => c.note !== "等待测试"))
  );

  return (
    <div className="mt-4 space-y-4 rounded-xl border border-accent-400/20 bg-surface-950/70 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <Sparkles className="h-4 w-4 text-accent-400" />
          <div>
            <div className="text-sm font-semibold text-slate-100">
              全自动分核降压寻优
            </div>
            <div className="text-xs text-slate-400">
              以通过 VT3 + BKT + FPU 为稳定。先短测圈出范围，再长测确认，最后全核综合验证。1 档约 3–5 mV
            </div>
            <div className="mt-0.5 text-xs text-amber-200/90">
              测试时切到斗战模式，测极限可能死机重启。请先保存文件，并关闭占用 CPU 的程序
            </div>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {status?.running || pausing ? (
            <button
              type="button"
              onClick={pauseTune}
              disabled={pausing}
              className={`inline-flex items-center gap-1.5 rounded-lg bg-amber-500/90 px-3.5 py-1.5 text-xs font-medium text-slate-950 hover:bg-amber-400 ${
                pausing ? "cursor-wait opacity-70" : ""
              }`}
            >
              <Pause className="h-3.5 w-3.5" /> {pausing ? "正在暂停…" : "暂停并保存"}
            </button>
          ) : canResume ? (
            <>
              <button type="button" onClick={() => startTune(true)} className="btn-primary py-1.5 text-xs">
                <Play className="h-3.5 w-3.5" /> {unfinished ? "继续" : "继续综合验证"}
              </button>
              <button type="button" onClick={() => startTune(false)} className="btn-ghost py-1.5 text-xs">
                <RotateCcw className="h-3.5 w-3.5" /> 重新全测
              </button>
            </>
          ) : (
            <button type="button" onClick={() => startTune(false)} className="btn-primary py-1.5 text-xs">
              <Play className="h-3.5 w-3.5" /> {hasResults ? "重新全测" : "开始全自动测试"}
            </button>
          )}
          {status?.verified && !status.running && (
            <button type="button" onClick={applyResults} className="btn-ghost py-1.5 text-xs">
              <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" /> 填入并应用推荐值
            </button>
          )}
        </div>
      </div>

      {/* 参数行 */}
      <div className="grid grid-cols-2 gap-3 text-xs sm:grid-cols-4">
        <label className="space-y-1">
          <span className="text-slate-400">每步降压</span>
          <select
            disabled={status?.running}
            value={stepMv}
            onChange={(e) => setStepMv(Number(e.target.value))}
            className="w-full rounded-lg border border-white/10 bg-surface-900 px-2.5 py-1.5 text-slate-100"
          >
            <option value={2}>-2 档（精细）</option>
            <option value={5}>-5 档（推荐）</option>
            <option value={10}>-10 档（快速）</option>
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-slate-400">目标下限</span>
          <select
            disabled={status?.running}
            value={minMv}
            onChange={(e) => setMinMv(Number(e.target.value))}
            className="w-full rounded-lg border border-white/10 bg-surface-900 px-2.5 py-1.5 text-slate-100"
          >
            <option value={-25}>-25 档（保守）</option>
            <option value={-30}>-30 档（最低）</option>
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-slate-400">长测时长</span>
          <select
            disabled={status?.running}
            value={durationSec}
            onChange={(e) => setDurationSec(Number(e.target.value))}
            className="w-full rounded-lg border border-white/10 bg-surface-900 px-2.5 py-1.5 text-slate-100"
          >
            <option value={180}>180 秒（较快，可能漏掉偶发错误）</option>
            <option value={360}>360 秒（推荐）</option>
            <option value={600}>600 秒（严格）</option>
            <option value={900}>900 秒（深度）</option>
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-slate-400">安全余量</span>
          <select
            disabled={status?.running}
            value={marginMv}
            onChange={(e) => setMarginMv(Number(e.target.value))}
            className="w-full rounded-lg border border-white/10 bg-surface-900 px-2.5 py-1.5 text-slate-100"
          >
            <option value={0}>+0 档（不留余量）</option>
            <option value={3}>+3 档（推荐保稳）</option>
            <option value={5}>+5 档（高稳）</option>
          </select>
        </label>
      </div>

      {/* 崩溃自动回退提示 */}
      {status?.crashRecoveredNote && (
        <div className="flex items-start gap-2 rounded-lg border border-amber-400/30 bg-amber-500/10 p-2.5 text-xs text-amber-200">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-400" />
          <span>{status.crashRecoveredNote}</span>
        </div>
      )}

      {/* 实时状态与进度条 */}
      {status && (
        <div className="space-y-2">
          <div className="flex items-center justify-between text-xs">
            <span className="text-slate-300">{status.message}</span>
            <span className="font-mono text-accent-300">
              {status.completedCores} / {status.totalCores} 核
              {status.running && status.currentMhz ? ` · ${(status.currentMhz / 1000).toFixed(2)} GHz` : ""}
              {status.running ? ` · 当前档 ${status.stepProgressPct}%` : ""}
            </span>
          </div>
          {status.running && (
            <div className="h-1.5 overflow-hidden rounded-full bg-surface-800">
              <div
                className="h-full rounded-full bg-gradient-to-r from-accent-500 to-accent-300 transition-all duration-300"
                style={{ width: `${status.stepProgressPct}%` }}
              />
            </div>
          )}

          {/* 16 核状态网格 */}
          <div className="grid grid-cols-2 gap-2 pt-1 sm:grid-cols-4">
            {status.cores.map((c) => {
              const badgeColor =
                c.status === "testing"
                  ? "border-accent-400/70 bg-accent-400/15 text-accent-200"
                  : c.status === "limit"
                    ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-300"
                    : c.status === "capped30"
                      ? "border-cyan-400/40 bg-cyan-400/10 text-cyan-200"
                      : c.status === "failed"
                        ? "border-rose-500/40 bg-rose-500/10 text-rose-300"
                        : "border-white/[0.06] bg-surface-900/70 text-slate-400";
              return (
                <div
                  key={`${c.ccd}-${c.core}`}
                  className={`rounded-lg border px-2.5 py-2 text-[11px] ${badgeColor}`}
                >
                  <div className="flex items-center justify-between font-mono font-semibold">
                    <span>
                      CCD{c.ccd}·C{c.core}
                    </span>
                    <span>
                      {c.status === "testing"
                        ? `${c.testingMv} 档`
                        : c.status === "pending"
                          ? "--"
                          : `${c.bestMv} 档`}
                    </span>
                  </div>
                  <div title={c.note} className="mt-0.5 text-[10px] leading-snug opacity-80">{c.note}</div>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
