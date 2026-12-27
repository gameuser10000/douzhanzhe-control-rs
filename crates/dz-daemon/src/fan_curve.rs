//! 自定义散热曲线引擎（移植并优化原 BellatorFanControl 逻辑）：
//! - 回差策略：升温即时响应，降温需超过 `hysteresis_c` 才降速，避免风扇频繁起停。
//! - ITSM 路由：自动根据目标转速选择能覆盖该上限的散热模式，突破固件锁速。
//! - 失控保护：曲线与手动定速共用。温度读不到、过热或写入失败时交还 BIOS/EC 自动控制，
//!   并保持交还状态，直到用户重新操作（或服务重启）。

use dz_hal::ec::{FAN_LARGE_MAX_RPM, FAN_SMALL_MAX_RPM};
use dz_hal::HalController;
use dz_protocol::{FanCurveConfig, FanCurveStatus, ThermalMode};
use std::time::{Duration, Instant};

/// 达到该温度即交还 BIOS
const OVERHEAT_C: u8 = 95;
/// 超过该值视为读数错误（而非真实温度）
const MAX_PLAUSIBLE_C: u8 = 110;
/// GPU 上次有效温度不低于该值时，突然读到 0 才算异常；否则视为独显已休眠断电
const GPU_WARM_C: u8 = 60;
const MAX_BAD_READS: u8 = 3;
const IO_ATTEMPTS: u8 = 3;
const IO_RETRY_DELAY: Duration = Duration::from_millis(100);
const OVERHEAT_CONFIRM_DELAY: Duration = Duration::from_millis(300);
/// 接管风扇期间，安全检查的最长间隔
const MAX_POLL_MS: u64 = 2000;
/// 连续多少次安全检查都偏离目标转速才告警（留出风扇加减速时间）
const DEVIATION_POLLS: u8 = 6;

const FAN_LARGE_MIN_RPM: u16 = 1700;
const FAN_SMALL_MIN_RPM: u16 = 1500;

/// 风扇引擎所需的硬件操作（抽象出来以便用模拟硬件测试保护逻辑）
pub trait FanHardware {
    /// (CPU, GPU) 温度，读取失败为 0
    fn temps(&self) -> (u8, u8);
    /// (大风扇, 小风扇) 实际转速
    fn rpms(&self) -> Option<(u16, u16)>;
    fn set_fan(&self, fan: u8, rpm100: u8) -> Result<(), String>;
    fn release_fan(&self, fan: u8) -> Result<(), String>;
    fn thermal_mode(&self) -> u8;
    fn set_mode(&self, mode: u8) -> Result<(), String>;
}

impl FanHardware for HalController {
    fn temps(&self) -> (u8, u8) {
        let (cpu, gpu, _) = self.read_hotspot_temp();
        (cpu, gpu)
    }
    fn rpms(&self) -> Option<(u16, u16)> {
        self.read_fan_rpms()
    }
    fn set_fan(&self, fan: u8, rpm100: u8) -> Result<(), String> {
        self.set_fan_manual(fan, true, Some(rpm100))
    }
    fn release_fan(&self, fan: u8) -> Result<(), String> {
        self.set_fan_manual(fan, false, None)
    }
    fn thermal_mode(&self) -> u8 {
        self.get_itsm_mode()
    }
    fn set_mode(&self, mode: u8) -> Result<(), String> {
        self.set_thermal_mode(ThermalMode::from_u8(mode))
    }
}

pub struct FanCurveEngine {
    config: FanCurveConfig,
    last_hotspot: Option<u8>,
    last_eval: Option<Instant>,
    /// 当前由本程序接管的目标转速（RPM/100），索引 0=大风扇 1=小风扇；None 表示由 BIOS 控制
    targets: [Option<u8>; 2],
    routed_mode: u8,
    /// 自动路由前的散热模式，触发保护时恢复
    mode_before_routing: Option<u8>,
    last_gpu_c: u8,
    bad_reads: u8,
    deviation_polls: u8,
    deviation_alert: bool,
    /// 触发保护的原因；Some 时不再写入风扇
    protection: Option<String>,
    /// 交还 BIOS 的指令尚未成功，后台持续重试
    release_pending: bool,
}

impl FanCurveEngine {
    pub fn new(config: FanCurveConfig) -> Self {
        Self {
            config: sanitize_curve(config),
            last_hotspot: None,
            last_eval: None,
            targets: [None, None],
            routed_mode: 0,
            mode_before_routing: None,
            last_gpu_c: 0,
            bad_reads: 0,
            deviation_polls: 0,
            deviation_alert: false,
            protection: None,
            release_pending: false,
        }
    }

    /// 服务启动时先交还一次，清除上次异常退出可能残留的手动定速
    pub fn release_on_start(&mut self, hal: &dyn FanHardware) {
        if let Err(e) = self.release(hal) {
            tracing::warn!("[Fan] 启动时交还 BIOS 失败，后台将继续重试: {e}");
        }
    }

    pub fn update_config(&mut self, hal: &dyn FanHardware, next: FanCurveConfig) -> Result<(), String> {
        let was_enabled = self.config.enabled;
        self.config = sanitize_curve(next);

        if self.config.enabled {
            self.reset_guard();
            self.last_hotspot = None;
            self.last_eval = None;
            return Ok(());
        }
        if was_enabled {
            // 退出手动风扇模式，交还 EC 自动 PID
            self.reset_guard();
            self.release(hal)
                .map_err(|e| format!("曲线已关闭，但交还 BIOS 失败，后台会继续重试: {e}"))?;
            tracing::info!("[FanCurve] 已关闭自定义曲线并交还 EC 自动控制");
        }
        Ok(())
    }

    /// 手动定速（受同样的温度保护）；`rpm100 = None` 表示恢复 BIOS 自动
    pub fn set_manual(&mut self, hal: &dyn FanHardware, fan: u8, rpm100: Option<u8>) -> Result<(), String> {
        if fan > 1 {
            return Err(format!("未知风扇编号 {fan}"));
        }
        if self.config.enabled && self.protection.is_none() {
            return Err("自定义曲线正在接管风扇，请先关闭曲线".into());
        }
        let Some(raw) = rpm100 else {
            self.targets[fan as usize] = None;
            if let Err(e) = retry(|| hal.release_fan(fan)) {
                self.release_pending = true;
                return Err(format!("交还 BIOS 失败，后台会继续重试: {e}"));
            }
            if self.targets == [None, None] && !self.config.enabled {
                self.reset_guard();
            }
            return Ok(());
        };
        if self.config.enabled {
            return Err("风扇保护已触发，请先关闭曲线再手动定速".into());
        }

        let (cpu, gpu) = hal.temps();
        if !plausible(cpu) {
            return Err("读不到 CPU 温度，为安全起见不允许手动定速".into());
        }
        if cpu.max(gpu) >= OVERHEAT_C {
            return Err(format!("当前温度 {}°C 过高，不允许手动定速", cpu.max(gpu)));
        }
        let target = clamp_rpm100(fan, raw);
        self.reset_guard();
        self.release_pending = false;
        if let Err(e) = retry(|| hal.set_fan(fan, target)) {
            self.trip(hal, format!("手动定速写入失败（{e}）"));
            return Err(self.protection.clone().unwrap_or_default());
        }
        self.targets[fan as usize] = Some(target);
        Ok(())
    }

    pub fn status(&self, hal: &dyn FanHardware) -> FanCurveStatus {
        let rpm = |fan: usize| self.targets[fan].map(|v| v as u16 * 100);
        let manual = |fan: usize| if self.config.enabled { None } else { rpm(fan) };
        FanCurveStatus {
            active: self.config.enabled && self.protection.is_none(),
            routed_mode: self.routed_mode,
            current_itsm: hal.thermal_mode(),
            last_large_target_rpm: rpm(0).unwrap_or(0),
            last_small_target_rpm: rpm(1).unwrap_or(0),
            last_hotspot_c: self.last_hotspot.unwrap_or(0),
            deviation_alert: self.deviation_alert,
            protection: self.protection.clone(),
            release_pending: self.release_pending,
            manual_large_rpm: manual(0),
            manual_small_rpm: manual(1),
            config: self.config.clone(),
        }
    }

    pub fn config(&self) -> &FanCurveConfig {
        &self.config
    }

    /// 安全检查间隔：整除曲线评估间隔，且不超过 2 秒
    pub fn poll_interval(&self) -> Duration {
        let interval = self.config.interval_ms as u64;
        Duration::from_millis(interval / interval.div_ceil(MAX_POLL_MS))
    }

    /// 执行一次安全检查；到达评估间隔时再按曲线更新转速
    pub fn tick(&mut self, hal: &dyn FanHardware) {
        if self.release_pending {
            match self.release(hal) {
                Ok(()) => tracing::info!("[Fan] 重试成功，风扇已交还 BIOS"),
                Err(_) => return,
            }
        }
        let controlling = self.config.enabled || self.targets != [None, None];
        if self.protection.is_some() || !controlling {
            return;
        }

        let Some(mut hotspot) = self.read_hotspot(hal) else {
            self.bad_reads += 1;
            if self.bad_reads >= MAX_BAD_READS {
                self.trip(hal, format!("连续 {MAX_BAD_READS} 次读不到有效温度"));
            }
            return;
        };
        if hotspot >= OVERHEAT_C {
            // 再读一次，排除单次错误读数
            std::thread::sleep(OVERHEAT_CONFIRM_DELAY);
            match self.read_hotspot(hal) {
                Some(t) if t >= OVERHEAT_C => {
                    self.trip(hal, format!("温度达到 {t}°C"));
                    return;
                }
                Some(t) => hotspot = t,
                None => {
                    self.bad_reads += 1;
                    return;
                }
            }
        }
        self.bad_reads = 0;

        let due = self
            .last_eval
            .map_or(true, |t| t.elapsed().as_millis() as u64 >= self.config.interval_ms as u64);
        if self.config.enabled && due {
            self.last_eval = Some(Instant::now());
            self.evaluate_curve(hal, hotspot);
        }
        if self.protection.is_none() {
            self.check_deviation(hal);
        }
    }

    fn evaluate_curve(&mut self, hal: &dyn FanHardware, hotspot: u8) {
        let (target_large, target_small) = self.interpolate(hotspot);
        let l100 = clamp_rpm100(0, (target_large / 100).min(255) as u8);
        let s100 = clamp_rpm100(1, (target_small / 100).min(255) as u8);

        let should_write = match self.last_hotspot {
            None => true,
            Some(prev) => {
                self.targets != [Some(l100), Some(s100)]
                    && (hotspot >= prev || prev - hotspot >= self.config.hysteresis_c)
            }
        };
        if !should_write {
            return;
        }

        if !self.config.keep_current_thermal_mode {
            let routed = route_thermal_mode(l100, s100);
            if self.mode_before_routing.is_none() || routed != self.routed_mode {
                let before = hal.thermal_mode();
                match hal.set_mode(routed) {
                    Ok(()) => {
                        self.mode_before_routing.get_or_insert(before);
                        self.routed_mode = routed;
                    }
                    Err(e) => tracing::warn!("[FanCurve] 切换散热模式失败: {e}"),
                }
            }
        } else {
            self.routed_mode = hal.thermal_mode();
        }

        for (fan, target) in [(0u8, l100), (1u8, s100)] {
            if let Err(e) = retry(|| hal.set_fan(fan, target)) {
                self.trip(hal, format!("风扇转速写入失败（{e}）"));
                return;
            }
            self.targets[fan as usize] = Some(target);
        }
        self.last_hotspot = Some(hotspot);
        self.deviation_polls = 0;
    }

    /// 返回可信的热点温度；CPU 必须有效，GPU 读到 0 时区分「休眠」与「传感器异常」
    fn read_hotspot(&mut self, hal: &dyn FanHardware) -> Option<u8> {
        let (cpu, gpu) = hal.temps();
        if !plausible(cpu) || gpu > MAX_PLAUSIBLE_C {
            return None;
        }
        if gpu == 0 {
            return (self.last_gpu_c < GPU_WARM_C).then_some(cpu);
        }
        self.last_gpu_c = gpu;
        Some(cpu.max(gpu))
    }

    fn check_deviation(&mut self, hal: &dyn FanHardware) {
        let Some((large, small)) = hal.rpms() else { return };
        let off = |target: Option<u8>, actual: u16| {
            target.is_some_and(|t| {
                let target = t as u16 * 100;
                actual.abs_diff(target) > (target / 4).max(500)
            })
        };
        if off(self.targets[0], large) || off(self.targets[1], small) {
            self.deviation_polls = self.deviation_polls.saturating_add(1);
            if self.deviation_polls >= DEVIATION_POLLS && !self.deviation_alert {
                self.deviation_alert = true;
                tracing::warn!("[Fan] 实际转速 {large}/{small} 持续偏离目标 {:?}", self.targets);
            }
        } else {
            self.deviation_polls = 0;
            self.deviation_alert = false;
        }
    }

    /// 触发保护：恢复散热模式、交还 BIOS，并停止接管直到用户重新操作
    fn trip(&mut self, hal: &dyn FanHardware, reason: String) {
        tracing::error!("[Fan] 触发保护: {reason}");
        if let Some(mode) = self.mode_before_routing.take() {
            if mode <= 3 {
                let _ = hal.set_mode(mode);
            }
        }
        if let Err(e) = self.release(hal) {
            tracing::error!("[Fan] 交还 BIOS 失败，将持续重试: {e}");
        }
        self.deviation_alert = false;
        self.protection = Some(reason);
    }

    /// 两个风扇都尝试交还；任何一个失败都会标记为待重试
    fn release(&mut self, hal: &dyn FanHardware) -> Result<(), String> {
        self.targets = [None, None];
        let large = retry(|| hal.release_fan(0));
        let small = retry(|| hal.release_fan(1));
        let result = large.and(small);
        self.release_pending = result.is_err();
        result
    }

    fn reset_guard(&mut self) {
        self.protection = None;
        self.mode_before_routing = None;
        self.last_gpu_c = 0;
        self.bad_reads = 0;
        self.deviation_polls = 0;
        self.deviation_alert = false;
    }

    fn interpolate(&self, temp_c: u8) -> (u16, u16) {
        let pts = &self.config.points;
        if temp_c <= pts[0].temp_c {
            return (pts[0].large_rpm, pts[0].small_rpm);
        }
        let last = &pts[pts.len() - 1];
        if temp_c >= last.temp_c {
            return (last.large_rpm, last.small_rpm);
        }
        for pair in pts.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if temp_c >= a.temp_c && temp_c <= b.temp_c {
                let span = (b.temp_c - a.temp_c).max(1) as f32;
                let t = (temp_c - a.temp_c) as f32 / span;
                let large = a.large_rpm as f32 + (b.large_rpm as f32 - a.large_rpm as f32) * t;
                let small = a.small_rpm as f32 + (b.small_rpm as f32 - a.small_rpm as f32) * t;
                return (large.round() as u16, small.round() as u16);
            }
        }
        (last.large_rpm, last.small_rpm)
    }
}

fn plausible(temp_c: u8) -> bool {
    (1..=MAX_PLAUSIBLE_C).contains(&temp_c)
}

fn clamp_rpm100(fan: u8, rpm100: u8) -> u8 {
    let (min, max) = if fan == 0 {
        (FAN_LARGE_MIN_RPM, FAN_LARGE_MAX_RPM)
    } else {
        (FAN_SMALL_MIN_RPM, FAN_SMALL_MAX_RPM)
    };
    rpm100.clamp((min / 100) as u8, (max / 100) as u8)
}

fn retry(mut op: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    let mut attempt = 1;
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) if attempt >= IO_ATTEMPTS => return Err(e),
            Err(_) => std::thread::sleep(IO_RETRY_DELAY),
        }
        attempt += 1;
    }
}

/// 把曲线限制在硬件允许的范围内：节点按温度排序去重，转速与间隔夹到上下限
pub fn sanitize_curve(mut cfg: FanCurveConfig) -> FanCurveConfig {
    if cfg.points.is_empty() {
        cfg.points = FanCurveConfig::default().points;
    }
    for p in &mut cfg.points {
        p.temp_c = p.temp_c.min(100);
        p.large_rpm = p.large_rpm.clamp(FAN_LARGE_MIN_RPM, FAN_LARGE_MAX_RPM);
        p.small_rpm = p.small_rpm.clamp(FAN_SMALL_MIN_RPM, FAN_SMALL_MAX_RPM);
    }
    cfg.points.sort_by_key(|p| p.temp_c);
    cfg.points.dedup_by_key(|p| p.temp_c);
    cfg.interval_ms = cfg.interval_ms.clamp(1000, 30000);
    cfg.hysteresis_c = cfg.hysteresis_c.min(15);
    cfg
}

/// 路由表（与原版实测区间一致，RPM/100 单位）：
/// - 安静(2): 大扇<=29, 小扇<=64
/// - 均衡(0): 大扇<=35, 小扇<=69
/// - 野兽(1): 大扇<=38, 小扇<=72
/// - 斗战(3): 大扇<=44, 小扇<=82
pub fn route_thermal_mode(large_rpm100: u8, small_rpm100: u8) -> u8 {
    if large_rpm100 <= 29 && small_rpm100 <= 64 {
        2 // Silent
    } else if large_rpm100 <= 35 && small_rpm100 <= 69 {
        0 // Office
    } else if large_rpm100 <= 38 && small_rpm100 <= 72 {
        1 // Beast
    } else {
        3 // Gaming
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dz_protocol::FanCurvePoint;
    use std::cell::{Cell, RefCell};

    struct Mock {
        temps: Cell<(u8, u8)>,
        rpms: Cell<(u16, u16)>,
        mode: Cell<u8>,
        fail_set: Cell<bool>,
        fail_release: Cell<bool>,
        /// 硬件侧状态：None = BIOS 自动
        fans: RefCell<[Option<u8>; 2]>,
    }

    impl Mock {
        fn new(cpu: u8, gpu: u8) -> Self {
            Self {
                temps: Cell::new((cpu, gpu)),
                rpms: Cell::new((3000, 5000)),
                mode: Cell::new(3),
                fail_set: Cell::new(false),
                fail_release: Cell::new(false),
                fans: RefCell::new([None, None]),
            }
        }
        fn auto(&self) -> bool {
            *self.fans.borrow() == [None, None]
        }
    }

    impl FanHardware for Mock {
        fn temps(&self) -> (u8, u8) {
            self.temps.get()
        }
        fn rpms(&self) -> Option<(u16, u16)> {
            Some(self.rpms.get())
        }
        fn set_fan(&self, fan: u8, v: u8) -> Result<(), String> {
            if self.fail_set.get() {
                return Err("mock".into());
            }
            self.fans.borrow_mut()[fan as usize] = Some(v);
            Ok(())
        }
        fn release_fan(&self, fan: u8) -> Result<(), String> {
            if self.fail_release.get() {
                return Err("mock".into());
            }
            self.fans.borrow_mut()[fan as usize] = None;
            Ok(())
        }
        fn thermal_mode(&self) -> u8 {
            self.mode.get()
        }
        fn set_mode(&self, mode: u8) -> Result<(), String> {
            self.mode.set(mode);
            Ok(())
        }
    }

    fn curve(keep: bool) -> FanCurveConfig {
        FanCurveConfig { enabled: true, keep_current_thermal_mode: keep, ..Default::default() }
    }

    #[test]
    fn test_route_thermal_mode() {
        assert_eq!(route_thermal_mode(22, 30), 2);
        assert_eq!(route_thermal_mode(34, 65), 0);
        assert_eq!(route_thermal_mode(37, 70), 1);
        assert_eq!(route_thermal_mode(42, 80), 3);
    }

    #[test]
    fn curve_takes_over_then_releases_on_disable() {
        let hw = Mock::new(70, 50);
        let mut e = FanCurveEngine::new(curve(true));
        e.tick(&hw);
        assert_eq!(*hw.fans.borrow(), [Some(35), Some(64)]);
        assert!(e.update_config(&hw, FanCurveConfig { enabled: false, ..curve(true) }).is_ok());
        assert!(hw.auto());
    }

    #[test]
    fn start_clears_leftover_manual_speed() {
        let hw = Mock::new(50, 0);
        *hw.fans.borrow_mut() = [Some(19), Some(17)];
        FanCurveEngine::new(FanCurveConfig::default()).release_on_start(&hw);
        assert!(hw.auto());
    }

    #[test]
    fn cpu_sensor_loss_trips_even_if_gpu_is_fine() {
        let hw = Mock::new(70, 45);
        let mut e = FanCurveEngine::new(curve(true));
        e.tick(&hw);
        let before = *hw.fans.borrow();
        hw.temps.set((0, 45));
        e.tick(&hw);
        e.tick(&hw);
        assert_eq!(*hw.fans.borrow(), before, "异常读数期间不得降速");
        e.tick(&hw);
        assert!(hw.auto());
        assert!(e.status(&hw).protection.is_some());
        // 温度恢复后也不自动重新接管
        hw.temps.set((60, 45));
        e.tick(&hw);
        assert!(hw.auto());
        // 用户重新启用后恢复接管
        e.update_config(&hw, curve(true)).unwrap();
        e.tick(&hw);
        assert!(!hw.auto());
    }

    #[test]
    fn single_bad_read_does_not_trip() {
        let hw = Mock::new(70, 45);
        let mut e = FanCurveEngine::new(curve(true));
        for t in [(70, 45), (0, 0), (255, 45), (70, 45), (0, 45), (70, 45)] {
            hw.temps.set(t);
            e.tick(&hw);
        }
        assert!(e.status(&hw).protection.is_none());
    }

    #[test]
    fn sleeping_gpu_is_ok_but_hot_gpu_vanishing_trips() {
        let hw = Mock::new(60, 0);
        let mut e = FanCurveEngine::new(curve(true));
        (0..5).for_each(|_| e.tick(&hw));
        assert!(e.status(&hw).protection.is_none());
        hw.temps.set((60, 80));
        e.tick(&hw);
        hw.temps.set((60, 0));
        (0..3).for_each(|_| e.tick(&hw));
        assert!(e.status(&hw).protection.is_some());
    }

    #[test]
    fn overheat_trips_and_restores_mode() {
        let hw = Mock::new(45, 40);
        let mut e = FanCurveEngine::new(curve(false));
        e.tick(&hw);
        assert_eq!(hw.mode.get(), 2, "低转速曲线会路由到安静模式");
        hw.temps.set((95, 40));
        e.tick(&hw);
        assert!(hw.auto());
        assert_eq!(hw.mode.get(), 3, "保护触发后应恢复原散热模式");
    }

    #[test]
    fn manual_speed_is_supervised_clamped_and_releasable() {
        let hw = Mock::new(50, 40);
        let mut e = FanCurveEngine::new(FanCurveConfig::default());
        e.set_manual(&hw, 0, Some(0)).unwrap();
        e.set_manual(&hw, 1, Some(200)).unwrap();
        assert_eq!(*hw.fans.borrow(), [Some(17), Some(82)]);
        assert_eq!(e.status(&hw).manual_large_rpm, Some(1700));
        // 恢复自动
        e.set_manual(&hw, 0, None).unwrap();
        e.set_manual(&hw, 1, None).unwrap();
        assert!(hw.auto());
        // 过热时自动交还，且过热期间拒绝再次定速
        e.set_manual(&hw, 0, Some(19)).unwrap();
        hw.temps.set((96, 40));
        e.tick(&hw);
        assert!(hw.auto());
        assert!(e.set_manual(&hw, 0, Some(19)).is_err());
        assert!(hw.auto());
    }

    #[test]
    fn manual_is_rejected_while_curve_active() {
        let hw = Mock::new(50, 40);
        let mut e = FanCurveEngine::new(curve(true));
        assert!(e.set_manual(&hw, 0, Some(30)).is_err());
        assert!(e.set_manual(&hw, 2, Some(30)).is_err());
    }

    #[test]
    fn write_failure_trips() {
        let hw = Mock::new(70, 40);
        hw.fail_set.set(true);
        let mut e = FanCurveEngine::new(curve(true));
        e.tick(&hw);
        assert!(hw.auto());
        assert!(e.status(&hw).protection.is_some());
    }

    #[test]
    fn failed_release_is_reported_and_retried() {
        let hw = Mock::new(70, 40);
        let mut e = FanCurveEngine::new(curve(true));
        e.tick(&hw);
        hw.fail_release.set(true);
        assert!(e.update_config(&hw, FanCurveConfig { enabled: false, ..curve(true) }).is_err());
        assert!(e.status(&hw).release_pending);
        hw.fail_release.set(false);
        e.tick(&hw);
        assert!(hw.auto());
        assert!(!e.status(&hw).release_pending);
    }

    #[test]
    fn persistent_rpm_deviation_raises_alert() {
        let hw = Mock::new(70, 40);
        hw.rpms.set((0, 0));
        let mut e = FanCurveEngine::new(curve(true));
        (0..DEVIATION_POLLS).for_each(|_| e.tick(&hw));
        assert!(e.status(&hw).deviation_alert);
        hw.rpms.set((3500, 6400));
        e.tick(&hw);
        assert!(!e.status(&hw).deviation_alert);
    }

    #[test]
    fn sanitize_clamps_and_sorts() {
        let p = |temp_c, large_rpm, small_rpm| FanCurvePoint { temp_c, large_rpm, small_rpm };
        let c = sanitize_curve(FanCurveConfig {
            interval_ms: 0,
            points: vec![p(90, 0, 65535), p(50, 2000, 2000)],
            ..Default::default()
        });
        assert_eq!((c.points[0].temp_c, c.points[1].temp_c), (50, 90));
        assert_eq!((c.points[1].large_rpm, c.points[1].small_rpm), (1700, 8200));
        assert_eq!(c.interval_ms, 1000);
        assert!(!sanitize_curve(FanCurveConfig { points: vec![], ..Default::default() }).points.is_empty());
    }
}
