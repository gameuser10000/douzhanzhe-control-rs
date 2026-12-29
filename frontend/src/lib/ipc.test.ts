import { describe, expect, it } from "vitest";
import { daemonRpc } from "./ipc";
import type { AutoCoStatus, BackupBundle, HardwareCapabilities, TelemetryFrame } from "../types/protocol";

describe("IPC 桥接与硬件签名校验", () => {
  it("应正确返回能力矩阵与遥测帧", async () => {
    const caps = await daemonRpc<HardwareCapabilities>({ op: "get_capabilities" });
    expect(caps.cpuVendor).toBe("amd");
    expect(caps.hardwareSignature.length).toBeGreaterThan(8);

    const frame = await daemonRpc<TelemetryFrame>({ op: "get_telemetry" });
    expect(frame.memTotalMb).toBeGreaterThan(0);
    expect(frame.fanLargeRpm).toBeGreaterThan(0);
  });

  it("硬件签名不一致时应拒绝导入备份", async () => {
    const bundle = await daemonRpc<BackupBundle>({
      op: "export_backup",
      payload: { categories: ["params", "games"] },
    });
    await expect(
      daemonRpc({
        op: "import_backup",
        payload: { ...bundle, hardwareSignature: "tampered-signature" },
      })
    ).rejects.toThrow("硬件签名不一致");
  });

  it("mock 寻优期间对自动功耗下发返回 skipped 而不是报错，暂停后恢复", async () => {
    await daemonRpc({ op: "stop_auto_co" });
    await daemonRpc({ op: "set_thermal_mode", payload: { mode: "office" } });
    await daemonRpc({
      op: "start_auto_co",
      payload: { stepMv: 5, minMv: -30, durationPerStepSec: 360, safetyMarginMv: 5, resume: false },
    });
    try {
      const st = await daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" });
      expect(st.running).toBe(true);

      // 寻优自动切到斗战后，前端若仍发出 apply_cpu_power，应拿到 skipped 标记而非抛错
      const skipped = await daemonRpc({
        op: "apply_cpu_power",
        payload: { maxCoresPct: 50, fmaxMhz: 4500, stapmMw: 35000 },
      });
      expect(skipped).toEqual({ applied: false, skipped: "auto_co" });

      // 寻优状态读取不受影响
      const st2 = await daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" });
      expect(st2.running).toBe(true);
    } finally {
      await daemonRpc({ op: "stop_auto_co" });
    }
    const stopped = await daemonRpc<AutoCoStatus>({ op: "get_auto_co_status" });
    expect(stopped.running).toBe(false);
  });
});
