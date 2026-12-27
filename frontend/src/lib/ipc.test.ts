import { describe, expect, it } from "vitest";
import { daemonRpc } from "./ipc";
import type { BackupBundle, HardwareCapabilities, TelemetryFrame } from "../types/protocol";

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
});
