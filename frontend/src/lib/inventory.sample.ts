import type { RawInventory } from "./inventory";

const codes = (s: string) => [...s].map((c) => c.charCodeAt(0)).concat(0, 0);

/** 浏览器预览与单元测试用的示例数据，字段格式与后端 WMI 返回一致 */
export const sampleInventory: RawInventory = {
  system: [{ Manufacturer: "Lecoo", Model: "Bellator N176" }],
  board: [{ Manufacturer: "Lecoo", Product: "Bellator N176" }],
  bios: [{ Manufacturer: "Lecoo", SMBIOSBIOSVersion: "N176DRLKV2727", ReleaseDate: "20260907000000.000000+000" }],
  os: [{ Caption: "Microsoft Windows 11 专业版", Version: "10.0.26200", OSArchitecture: "64-bit" }],
  cpu: [
    {
      Name: "AMD Ryzen 9 8940HX with Radeon Graphics        ",
      NumberOfCores: 16,
      NumberOfLogicalProcessors: 32,
      MaxClockSpeed: 2401,
      L2CacheSize: 16384,
      L3CacheSize: 65536,
      SocketDesignation: "FL1",
    },
  ],
  memory: ["A", "B"].map((ch) => ({
    Manufacturer: "Unknown",
    PartNumber: "JJ02HM002           ",
    Capacity: "12884901888",
    Speed: 5600,
    ConfiguredClockSpeed: 5200,
    SMBIOSMemoryType: 34,
    FormFactor: 12,
    DeviceLocator: "DIMM 0",
    BankLabel: `P0 CHANNEL ${ch}`,
  })),
  gpu: [
    { Name: "Example Virtual Display Adapter", DriverVersion: "1.0.0.0", AdapterRAM: null, PNPDeviceID: "ROOT\\DISPLAY\\0000" },
    {
      Name: "NVIDIA GeForce RTX 5060 Laptop GPU",
      DriverVersion: "32.0.16.2124",
      AdapterRAM: -1048576,
      PNPDeviceID: "PCI\\VEN_10DE&DEV_2D19",
      CurrentHorizontalResolution: 2560,
      CurrentVerticalResolution: 1600,
      CurrentRefreshRate: 180,
    },
    { Name: "AMD Radeon(TM) 610M", DriverVersion: "32.0.21038.6", AdapterRAM: 536870912, PNPDeviceID: "PCI\\VEN_1002&DEV_164E" },
  ],
  disk: [
    { FriendlyName: "Example NVMe SSD 1TB", Size: "1024209543168", MediaType: 4, BusType: 17, HealthStatus: 0, FirmwareVersion: "FW100" },
  ],
  volume: [{ DeviceID: "C:", VolumeName: "", Size: "322070114304", FreeSpace: "24727134208", FileSystem: "NTFS" }],
  monitor: [
    {
      UserFriendlyName: codes("Lecoo"),
      ManufacturerName: codes("BOE"),
      ProductCodeID: codes("0D5E"),
      YearOfManufacture: 2024,
      InstanceName: "DISPLAY\\BOE0D5E\\1_0",
    },
  ],
  monitorSize: [{ MaxHorizontalImageSize: 34, MaxVerticalImageSize: 22, InstanceName: "DISPLAY\\BOE0D5E\\1_0" }],
  network: [
    { Name: "Realtek 8852BE WiFi 6", NetConnectionID: "WLAN", Speed: "1201000000", PNPDeviceID: "PCI\\VEN_10EC", NetConnectionStatus: 2 },
    { Name: "Realtek PCIe GbE", NetConnectionID: "以太网", Speed: "0", PNPDeviceID: "PCI\\VEN_10EC", NetConnectionStatus: 7 },
    { Name: "Example TAP Adapter", NetConnectionID: "以太网 2", Speed: "100000000", PNPDeviceID: "ROOT\\NET\\0000", NetConnectionStatus: 7 },
  ],
  audio: [
    { Name: "Senary Audio", PNPDeviceID: "HDAUDIO\\FUNC_01" },
    { Name: "NVIDIA Virtual Audio Device", PNPDeviceID: "USB\\VID_0955" },
  ],
  battery: [{ Name: "4S1P", DesignVoltage: "15400", EstimatedChargeRemaining: 98 }],
  batteryFull: [{ FullChargedCapacity: 78000 }],
  batteryCycle: [{ CycleCount: 19 }],
  pnp: [
    { Name: "Integrated Camera", PNPClass: "Camera", PNPDeviceID: "USB\\VID_1BCF&PID_28C4" },
    { Name: "Standard PS/2 Keyboard", PNPClass: "Keyboard", PNPDeviceID: "ACPI\\KBC8042\\4" },
    { Name: "HID-compliant mouse", PNPClass: "Mouse", PNPDeviceID: "HID\\BLTP7853&COL01\\5" },
    { Name: "HID-compliant mouse", PNPClass: "Mouse", PNPDeviceID: "HID\\TENCENTMYAPPSHIDBUS&COL01\\1" },
    { Name: "Example Gaming Mouse", PNPClass: "Keyboard", PNPDeviceID: "HID\\VID_1532&PID_008A&MI_01\\7" },
    { Name: "Example Gaming Mouse", PNPClass: "Mouse", PNPDeviceID: "HID\\VID_1532&PID_008A&MI_00\\7" },
    { Name: "Realtek Bluetooth Adapter", PNPClass: "Bluetooth", PNPDeviceID: "USB\\VID_13D3&PID_3570\\0" },
    { Name: "Example Headset", PNPClass: "Bluetooth", PNPDeviceID: "BTHENUM\\DEV_001122334455\\7" },
    { Name: "Generic Attribute Profile", PNPClass: "Bluetooth", PNPDeviceID: "BTHLEDEVICE\\{00001801}\\8" },
  ],
};
