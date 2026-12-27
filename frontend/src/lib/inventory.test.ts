import { describe, expect, it } from "vitest";
import { buildInventory, machineName } from "./inventory";
import { sampleInventory } from "./inventory.sample";

const sections = buildInventory(sampleInventory, 8151);
const section = (id: string) => sections.find((s) => s.id === id)!;
const names = (id: string) => section(id).items.map((i) => i.name);

describe("硬件清单整理", () => {
  it("拼出机型名且不重复厂商", () => {
    expect(machineName(sampleInventory)).toBe("Lecoo Bellator N176");
    expect(machineName({ system: [{ Manufacturer: "Lecoo", Model: "Lecoo N176" }] })).toBe("Lecoo N176");
    expect(machineName(null)).toBeNull();
  });

  it("独显用驱动实报显存，并换算 NVIDIA 驱动版本", () => {
    expect(section("gpu").items[0].details).toEqual(["显存 8 GB", "驱动 621.24", "正在输出画面"]);
    expect(section("gpu").items[1].details[0]).toBe("显存 512 MB");
  });

  it("虚拟设备单独归类，不混入真实硬件", () => {
    expect(names("gpu")).toHaveLength(2);
    expect(names("network")).toEqual(["Realtek 8852BE WiFi 6", "Realtek PCIe GbE"]);
    expect(names("virtual")).toEqual(["Example Virtual Display Adapter", "Example TAP Adapter", "NVIDIA Virtual Audio Device"]);
  });

  it("内存显示实际与标称频率及总容量", () => {
    expect(section("memory").summary).toBe("共 24 GB");
    expect(section("memory").items[0]).toEqual({
      name: "JJ02HM002",
      details: ["12 GB DDR5", "5200 MT/s", "标称 5600", "通道 A"],
    });
  });

  it("合并同一键鼠的多个接口，忽略虚拟总线和蓝牙服务项", () => {
    expect(names("input")).toEqual(["Integrated Camera", "内置键盘", "内置触控板", "Example Gaming Mouse"]);
    expect(section("input").items[3].details).toEqual(["鼠标"]);
    expect(names("bluetooth")).toEqual(["Realtek Bluetooth Adapter", "Example Headset"]);
  });

  it("某类读取失败时不显示该类，也不报错", () => {
    expect(buildInventory({})).toEqual([]);
    expect(buildInventory({ cpu: sampleInventory.cpu }).map((s) => s.id)).toEqual(["cpu"]);
  });
});
