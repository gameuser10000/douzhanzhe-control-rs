//! 配置持久化与带硬件签名的备份导入/导出。

use chrono::Utc;
use directories::ProjectDirs;
use dz_protocol::{BackupBundle, ControlPanelState, FanCurveConfig, GameRule, ThermalMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub fn mode_key(mode: ThermalMode) -> &'static str {
    match mode {
        ThermalMode::Office => "office",
        ThermalMode::Beast => "beast",
        ThermalMode::Silent => "silent",
        ThermalMode::Gaming => "gaming",
    }
}

pub const ALL_MODES: [ThermalMode; 4] = [
    ThermalMode::Silent,
    ThermalMode::Office,
    ThermalMode::Beast,
    ThermalMode::Gaming,
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    pub fan_curve: FanCurveConfig,
    /// 旧版单份全局控制面板配置，仅用于迁移兼容
    #[serde(default)]
    pub control_panel: ControlPanelState,
    /// 每个性能模式独立保存的控制面板配置
    #[serde(default)]
    pub control_panel_by_mode: BTreeMap<String, ControlPanelState>,
    pub game_rules: Vec<GameRule>,
    pub hotkeys: serde_json::Value,
    pub appearance: serde_json::Value,
}

impl PersistedState {
    /// 读取指定模式的配置，缺失时从旧版全局配置迁移
    pub fn control_panel_for(&self, mode: ThermalMode) -> ControlPanelState {
        self.control_panel_by_mode
            .get(mode_key(mode))
            .cloned()
            .unwrap_or_else(|| self.control_panel.clone())
    }

    /// 为指定模式写入独立配置，并同步旧版全局字段供旧客户端读取
    pub fn set_control_panel_for(&mut self, mode: ThermalMode, cp: ControlPanelState) {
        self.control_panel_by_mode
            .insert(mode_key(mode).to_string(), cp.clone());
        self.control_panel = cp;
    }

    /// 首次加载旧存档时，把原全局配置复制到全部四档，保证升级后行为不发生突变
    pub fn migrate_per_mode_control_panels(&mut self) -> bool {
        if !self.control_panel_by_mode.is_empty() {
            return false;
        }
        let legacy = self.control_panel.clone();
        for mode in ALL_MODES {
            self.control_panel_by_mode
                .insert(mode_key(mode).to_string(), legacy.clone());
        }
        true
    }
}

pub struct ConfigStore {
    file_path: PathBuf,
}

impl ConfigStore {
    pub fn open() -> Self {
        let dir = ProjectDirs::from("com", "Douzhanzhe", "DouzhanzheControlV3")
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("config"));
        let _ = std::fs::create_dir_all(&dir);
        Self {
            file_path: dir.join("state.json"),
        }
    }

    pub fn load(&self) -> PersistedState {
        let mut state: PersistedState = std::fs::read_to_string(&self.file_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if state.migrate_per_mode_control_panels() {
            if let Err(e) = self.save(&state) {
                tracing::warn!("[Config] 迁移每模式控制面板存档失败: {e}");
            } else {
                tracing::info!("[Config] 已将旧版全局控制面板配置迁移为四档独立配置");
            }
        }
        state
    }

    pub fn save(&self, state: &PersistedState) -> Result<(), String> {
        let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
        std::fs::write(&self.file_path, json).map_err(|e| e.to_string())
    }

    pub fn export_backup(
        &self,
        state: &PersistedState,
        hardware_signature: &str,
        categories: &[String],
    ) -> BackupBundle {
        let has = |k: &str| categories.iter().any(|c| c == k);
        BackupBundle {
            version: env!("CARGO_PKG_VERSION").to_string(),
            hardware_signature: hardware_signature.to_string(),
            exported_at: Utc::now().to_rfc3339(),
            categories: categories.to_vec(),
            fan_curve: if has("params") { Some(state.fan_curve.clone()) } else { None },
            game_rules: if has("games") { Some(state.game_rules.clone()) } else { None },
            hotkeys: if has("hotkeys") { Some(state.hotkeys.clone()) } else { None },
            appearance: if has("appearance") { Some(state.appearance.clone()) } else { None },
        }
    }

    pub fn import_backup(
        &self,
        state: &mut PersistedState,
        expected_signature: &str,
        bundle: BackupBundle,
    ) -> Result<(), String> {
        if bundle.hardware_signature != expected_signature {
            return Err(format!(
                "硬件签名不一致，整份备份已拒绝（期望 {}, 实际 {}）",
                expected_signature, bundle.hardware_signature
            ));
        }
        if let Some(fc) = bundle.fan_curve {
            state.fan_curve = fc;
        }
        if let Some(rules) = bundle.game_rules {
            state.game_rules = rules;
        }
        if let Some(hk) = bundle.hotkeys {
            state.hotkeys = hk;
        }
        if let Some(app) = bundle.appearance {
            state.appearance = app;
        }
        self.save(state)
    }
}
