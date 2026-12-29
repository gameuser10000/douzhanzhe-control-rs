import type { IpcRequest } from "../types/protocol";

/**
 * 寻优期间会被跳过的自动下发操作：
 * - apply_cpu_power / apply_per_core_co / reset_per_core_co：直接改 CPU 电压或功耗墙
 * - set_thermal_mode / set_power_plan / set_power_scheme_by_guid：切模式/电源计划会重置 SMU 功耗墙
 * - save_control_state / save_control_state_for_mode：寻优自动切档时滑块 state 的变化
 *   不应被当作“用户修改了该档位存档”写入 state.json
 */
export function isBlockedByAutoCo(
  op: IpcRequest["op"],
  autoCoRunning: boolean
): boolean {
  if (!autoCoRunning) return false;
  switch (op) {
    case "apply_cpu_power":
    case "apply_per_core_co":
    case "reset_per_core_co":
    case "set_thermal_mode":
    case "set_power_plan":
    case "set_power_scheme_by_guid":
    case "save_control_state":
    case "save_control_state_for_mode":
      return true;
    default:
      return false;
  }
}

/**
 * 守护进程对寻优期间被跳过的冲突请求返回 `{ applied: false, skipped: "auto_co" }`。
 * 识别该返回值，避免前端把「没生效」误报成「已下发成功」。
 */
export function isSkippedByAutoCo(result: unknown): boolean {
  return (
    typeof result === "object" &&
    result !== null &&
    (result as { skipped?: unknown }).skipped === "auto_co"
  );
}

/**
 * 寻优结束瞬间不要把寻优期间临时切到的斗战标签写进滑块 state：
 * 非寻优期间才允许 activeMode 驱动 editingMode；寻优期间冻结当前编辑标签。
 */
export function shouldFollowActiveMode(
  activeModeChanged: boolean,
  autoCoRunning: boolean
): boolean {
  return activeModeChanged && !autoCoRunning;
}
