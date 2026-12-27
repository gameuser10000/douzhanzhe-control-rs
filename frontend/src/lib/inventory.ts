/** 把后端返回的 WMI 原始字段整理成可展示的硬件清单 */

type Raw = Record<string, string | number | boolean | number[] | null | undefined>;
export type RawInventory = Record<string, Raw[] | undefined>;

export interface HardwareItem {
  name: string;
  details: string[];
}

export type HardwareSectionId =
  | "system"
  | "cpu"
  | "gpu"
  | "memory"
  | "disk"
  | "monitor"
  | "network"
  | "audio"
  | "battery"
  | "input"
  | "bluetooth"
  | "virtual";

export interface HardwareSection {
  id: HardwareSectionId;
  title: string;
  summary?: string;
  items: HardwareItem[];
}

const str = (v: Raw[string]) => (typeof v === "string" ? v.trim().replace(/\s+/g, " ") : "");
const num = (v: Raw[string]) => {
  const n = typeof v === "string" ? Number(v) : v;
  return typeof n === "number" && Number.isFinite(n) ? n : 0;
};
const compact = (parts: Array<string | false | 0 | null | undefined>) => parts.filter(Boolean) as string[];
const chars = (v: Raw[string]) =>
  Array.isArray(v) ? String.fromCharCode(...v.filter((c) => c > 0)).trim() : "";

const gib = (bytes: number) => `${Math.round(bytes / 1024 ** 3)} GB`;
/** 硬盘按厂商的十进制容量显示 */
const diskSize = (bytes: number) =>
  bytes >= 1e12 ? `${Number((bytes / 1e12).toFixed(1))} TB` : `${Math.round(bytes / 1e9)} GB`;
const cimDate = (v: string) => (/^\d{8}/.test(v) ? `${v.slice(0, 4)}-${v.slice(4, 6)}-${v.slice(6, 8)}` : "");

const MEMORY_TYPE: Record<number, string> = {
  24: "DDR3",
  26: "DDR4",
  29: "LPDDR3",
  30: "LPDDR4",
  34: "DDR5",
  35: "LPDDR5",
};
const DISK_BUS: Record<number, string> = { 3: "ATA", 7: "USB", 8: "RAID", 11: "SATA", 12: "SD", 17: "NVMe" };
const DISK_MEDIA: Record<number, string> = { 3: "机械硬盘", 4: "固态硬盘" };
const DISK_HEALTH: Record<number, string> = { 0: "健康", 1: "警告", 2: "异常" };

/** 软件创建的设备没有 PCI / USB 等真实总线，挂在 ROOT 或驱动自建的总线下 */
const isVirtual = (r: Raw) => /^(ROOT|SWD)\\|HIDBUS/i.test(str(r.PNPDeviceID)) || /virtual/i.test(str(r.Name));

/** NVIDIA 驱动的公开版本号是系统版本号的末五位，例如 32.0.15.6636 → 566.36 */
function driverVersion(name: string, version: string) {
  if (!/nvidia/i.test(name)) return version;
  const digits = version.split(".").slice(-2).join("").slice(-5);
  return digits.length === 5 ? `${digits.slice(0, 3)}.${digits.slice(3)}` : version;
}

function linkSpeed(bps: number) {
  if (bps >= 1e9) return `${Number((bps / 1e9).toFixed(1))} Gbps`;
  return `${Math.round(bps / 1e6)} Mbps`;
}

/** 厂商名 + 机型，例如 "Lecoo Bellator N176" */
export function machineName(raw: RawInventory | null): string | null {
  const s = raw?.system?.[0];
  if (!s) return null;
  const model = str(s.Model);
  const maker = str(s.Manufacturer);
  if (!model) return null;
  return !maker || model.toLowerCase().startsWith(maker.toLowerCase()) ? model : `${maker} ${model}`;
}

export function buildInventory(raw: RawInventory, nvidiaVramMb = 0): HardwareSection[] {
  const rows = (key: string) => raw[key] ?? [];
  const sections: HardwareSection[] = [];
  const add = (id: HardwareSectionId, title: string, items: HardwareItem[], summary?: string) => {
    if (items.length) sections.push({ id, title, items, summary });
  };

  const [board] = rows("board");
  const [bios] = rows("bios");
  const [os] = rows("os");
  const pnp = rows("pnp");
  const tpm = pnp.find((p) => str(p.PNPClass) === "SecurityDevices" && /trusted platform|受信任/i.test(str(p.Name)));
  const machine = machineName(raw);
  add(
    "system",
    "整机与主板",
    compact([machine]).length + rows("board").length + rows("bios").length + rows("os").length === 0
      ? []
      : [
          ...(machine ? [{ name: machine, details: ["整机型号"] }] : []),
          ...(board
            ? [{ name: compact([str(board.Manufacturer), str(board.Product)]).join(" "), details: ["主板"] }]
            : []),
          ...(bios
            ? [
                {
                  name: str(bios.SMBIOSBIOSVersion),
                  details: compact(["BIOS", cimDate(str(bios.ReleaseDate)) && `发布于 ${cimDate(str(bios.ReleaseDate))}`]),
                },
              ]
            : []),
          ...(os
            ? [{ name: str(os.Caption).replace(/^Microsoft /, ""), details: compact([str(os.Version), str(os.OSArchitecture)]) }]
            : []),
          ...(tpm ? [{ name: str(tpm.Name), details: ["安全芯片"] }] : []),
        ]
  );

  add(
    "cpu",
    "处理器",
    [
      ...rows("cpu").map((c) => ({
        name: str(c.Name),
        details: compact([
          `${num(c.NumberOfCores)} 核 ${num(c.NumberOfLogicalProcessors)} 线程`,
          num(c.MaxClockSpeed) && `基准 ${(num(c.MaxClockSpeed) / 1000).toFixed(1)} GHz`,
          num(c.L2CacheSize) && `L2 ${Math.round(num(c.L2CacheSize) / 1024)} MB`,
          num(c.L3CacheSize) && `L3 ${Math.round(num(c.L3CacheSize) / 1024)} MB`,
          str(c.SocketDesignation) && `插槽 ${str(c.SocketDesignation)}`,
        ]),
      })),
      ...pnp
        .filter((p) => str(p.PNPClass) === "ComputeAccelerator" && !isVirtual(p))
        .map((p) => ({ name: str(p.Name), details: ["AI 加速器"] })),
    ]
  );

  const gpus = rows("gpu").filter((g) => !isVirtual(g));
  add(
    "gpu",
    "显卡",
    gpus.map((g) => {
      const name = str(g.Name);
      // AdapterRAM 是 32 位字段，4GB 以上不可信；独显改用驱动实报容量
      const ram = num(g.AdapterRAM);
      const nvidia = /nvidia/i.test(name) && nvidiaVramMb > 0;
      const vram = nvidia
        ? `显存 ${Math.round(nvidiaVramMb / 1024)} GB`
        : ram > 0 && ram < 4e9
          ? `显存 ${ram >= 1024 ** 3 ? gib(ram) : `${Math.round(ram / 1024 ** 2)} MB`}`
          : "";
      return {
        name,
        details: compact([
          vram,
          str(g.DriverVersion) && `驱动 ${driverVersion(name, str(g.DriverVersion))}`,
          num(g.CurrentHorizontalResolution) > 0 && "正在输出画面",
        ]),
      };
    })
  );

  const sticks = rows("memory");
  const totalMemory = sticks.reduce((sum, m) => sum + num(m.Capacity), 0);
  add(
    "memory",
    "内存",
    sticks.map((m) => {
      const maker = str(m.Manufacturer);
      const running = num(m.ConfiguredClockSpeed);
      const rated = num(m.Speed);
      const channel = /channel\s*(\w+)/i.exec(str(m.BankLabel))?.[1];
      return {
        name: compact([!/^(unknown|未知)?$/i.test(maker) && maker, str(m.PartNumber) || "未知型号"]).join(" "),
        details: compact([
          compact([gib(num(m.Capacity)), MEMORY_TYPE[num(m.SMBIOSMemoryType)]]).join(" "),
          (running || rated) && `${running || rated} MT/s`,
          running > 0 && rated > running && `标称 ${rated}`,
          channel ? `通道 ${channel}` : str(m.DeviceLocator),
        ]),
      };
    }),
    totalMemory > 0 ? `共 ${gib(totalMemory)}` : undefined
  );

  const volumes = rows("volume");
  add(
    "disk",
    "硬盘",
    [
      ...rows("disk").map((d) => ({
        name: str(d.FriendlyName),
        details: compact([
          diskSize(num(d.Size)),
          compact([DISK_BUS[num(d.BusType)], DISK_MEDIA[num(d.MediaType)]]).join(" "),
          str(d.FirmwareVersion) && `固件 ${str(d.FirmwareVersion)}`,
          DISK_HEALTH[num(d.HealthStatus)],
        ]),
      })),
      ...volumes.map((v) => ({
        name: compact([str(v.DeviceID), str(v.VolumeName)]).join(" "),
        details: compact([
          `可用 ${(num(v.FreeSpace) / 1024 ** 3).toFixed(num(v.FreeSpace) < 10 * 1024 ** 3 ? 1 : 0)} / ${gib(num(v.Size))}`,
          str(v.FileSystem),
        ]),
      })),
    ]
  );

  const monitors = rows("monitor");
  const primary = gpus.find((g) => num(g.CurrentHorizontalResolution) > 0);
  add(
    "monitor",
    "屏幕",
    monitors.map((m) => {
      const size = rows("monitorSize").find((s) => str(s.InstanceName) === str(m.InstanceName));
      const diagonal = size ? Math.hypot(num(size.MaxHorizontalImageSize), num(size.MaxVerticalImageSize)) / 2.54 : 0;
      const panel = chars(m.ManufacturerName) + chars(m.ProductCodeID);
      return {
        name: compact([chars(m.UserFriendlyName), panel]).join(" · ") || "显示器",
        details: compact([
          diagonal > 0 && `约 ${Math.round(diagonal)} 英寸`,
          // 多屏时无法对应到具体屏幕，只在单屏时显示当前分辨率
          monitors.length === 1 &&
            primary &&
            `${num(primary.CurrentHorizontalResolution)} × ${num(primary.CurrentVerticalResolution)}`,
          monitors.length === 1 && primary && num(primary.CurrentRefreshRate) > 0 && `${num(primary.CurrentRefreshRate)} Hz`,
          num(m.YearOfManufacture) > 0 && `${num(m.YearOfManufacture)} 年生产`,
        ]),
      };
    })
  );

  const nics = rows("network").filter((n) => /^(PCI|USB)\\/i.test(str(n.PNPDeviceID)));
  add(
    "network",
    "网卡",
    nics.map((n) => {
      const connected = num(n.NetConnectionStatus) === 2;
      return {
        name: str(n.Name),
        details: compact([
          str(n.NetConnectionID),
          connected ? "已连接" : "未连接",
          connected && num(n.Speed) > 0 && linkSpeed(num(n.Speed)),
        ]),
      };
    })
  );

  add(
    "audio",
    "声卡",
    rows("audio")
      .filter((a) => !isVirtual(a))
      .map((a) => ({ name: str(a.Name), details: [] }))
  );

  const full = num(rows("batteryFull")[0]?.FullChargedCapacity);
  const cycles = rows("batteryCycle")[0];
  add(
    "battery",
    "电池",
    rows("battery").map((b, i) => ({
      name: str(b.Name) || "电池",
      details: compact([
        i === 0 && full > 0 && `满充 ${(full / 1000).toFixed(1)} Wh`,
        i === 0 && cycles && `循环 ${num(cycles.CycleCount)} 次`,
        num(b.DesignVoltage) > 0 && `${(num(b.DesignVoltage) / 1000).toFixed(1)} V`,
        `电量 ${num(b.EstimatedChargeRemaining)}%`,
      ]),
    }))
  );

  add("input", "键鼠与摄像头", inputDevices(pnp));

  const bt = pnp.filter((p) => str(p.PNPClass) === "Bluetooth");
  add("bluetooth", "蓝牙", [
    ...bt
      .filter((p) => /^(USB|PCI)\\/i.test(str(p.PNPDeviceID)))
      .map((p) => ({ name: str(p.Name), details: ["蓝牙适配器"] })),
    ...unique(bt.filter((p) => /^(BTHENUM|BTHLE)\\DEV_/i.test(str(p.PNPDeviceID))).map((p) => str(p.Name))).map((name) => ({
      name,
      details: ["已配对"],
    })),
  ]);

  add(
    "virtual",
    "虚拟设备",
    [
      ...rows("gpu").filter(isVirtual).map((d) => ({ name: str(d.Name), details: ["虚拟显卡"] })),
      ...rows("network")
        .filter((n) => /^ROOT\\/i.test(str(n.PNPDeviceID)))
        .map((d) => ({ name: str(d.Name), details: ["虚拟网卡"] })),
      ...rows("audio").filter(isVirtual).map((d) => ({ name: str(d.Name), details: ["虚拟声卡"] })),
    ],
    "由软件创建，非实体硬件"
  );

  return sections;
}

const unique = (names: string[]) => [...new Set(names.filter(Boolean))];

/** 同一设备会注册多个键盘/鼠标接口，这里按真实设备合并 */
function inputDevices(pnp: Raw[]): HardwareItem[] {
  const found = new Map<string, Set<string>>();
  const put = (name: string, kind: string) => {
    if (!found.has(name)) found.set(name, new Set());
    found.get(name)!.add(kind);
  };
  for (const p of pnp) {
    const cls = str(p.PNPClass);
    const id = str(p.PNPDeviceID);
    const name = str(p.Name);
    if (isVirtual(p)) continue;
    if (cls === "Camera" || cls === "Image") put(name, "摄像头");
    else if (cls === "Biometric") put(name, "生物识别");
    else if (cls === "Keyboard" && /^ACPI\\/i.test(id)) put("内置键盘", "键盘");
    else if (cls === "Mouse" && /^HID\\[A-Z]{4}\d{4}\b/i.test(id)) put("内置触控板", /^HID\\(\w+)/i.exec(id)![1]);
    else if ((cls === "Mouse" || cls === "Keyboard") && /VID_/i.test(id) && !/^HID[- ]/i.test(name)) {
      // 游戏鼠标常附带键盘接口，存在鼠标接口时只标鼠标
      put(name, cls === "Mouse" ? "鼠标" : "键盘");
    }
  }
  return [...found].map(([name, kinds]) => ({
    name,
    details: kinds.has("鼠标") ? ["鼠标"] : [...kinds],
  }));
}
