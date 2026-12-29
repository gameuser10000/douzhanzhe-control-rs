import { describe, expect, it } from "vitest";
import { isBlockedByAutoCo, isSkippedByAutoCo, shouldFollowActiveMode } from "./autoCoGuard";

describe("寻优期间的前端自动下发守卫", () => {
  it("寻优时拦截自动功耗下发、逐核写入、归零与模式/电源切换", () => {
    for (const op of [
      "apply_cpu_power",
      "apply_per_core_co",
      "reset_per_core_co",
      "set_thermal_mode",
      "set_power_plan",
      "set_power_scheme_by_guid",
      "save_control_state",
      "save_control_state_for_mode",
    ] as const) {
      expect(isBlockedByAutoCo(op, true)).toBe(true);
      expect(isBlockedByAutoCo(op, false)).toBe(false);
    }
  });

  it("寻优时仍放行状态读取、寻优启停与无关外设控制", () => {
    for (const op of [
      "get_auto_co_status",
      "start_auto_co",
      "stop_auto_co",
      "get_control_state_for_mode",
      "get_control_state",
      "get_fmax_status",
      "get_telemetry",
      "probe_per_core_co",
      "set_kb_backlight",
    ] as const) {
      expect(isBlockedByAutoCo(op, true)).toBe(false);
    }
  });

  it("只把后端 skipped:auto_co 标记识别为跳过，不吞掉普通返回值", () => {
    expect(isSkippedByAutoCo({ applied: false, skipped: "auto_co" })).toBe(true);
    expect(isSkippedByAutoCo(true)).toBe(false);
    expect(isSkippedByAutoCo(null)).toBe(false);
    expect(isSkippedByAutoCo(undefined)).toBe(false);
    expect(isSkippedByAutoCo({ applied: true })).toBe(false);
  });

  it("寻优期间 activeMode 变成斗战时不让编辑标签跟随", () => {
    expect(shouldFollowActiveMode(true, true)).toBe(false);
    expect(shouldFollowActiveMode(true, false)).toBe(true);
    expect(shouldFollowActiveMode(false, false)).toBe(false);
  });
});
