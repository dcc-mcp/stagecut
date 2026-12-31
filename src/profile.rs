//! Standing user creative preferences persisted at `~/.stagecut/profile.json`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::screenplay::{CaptionPosition, CaptionTheme, DesktopPreset, RenderPreset};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreativeProfile {
    pub version: u32,
    #[serde(default)]
    pub default_backdrop: DesktopPreset,
    #[serde(default = "default_accent")]
    pub default_accent: String,
    #[serde(default)]
    pub caption_position: CaptionPosition,
    #[serde(default)]
    pub caption_theme: CaptionTheme,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_true")]
    pub sfx_enabled: bool,
    #[serde(default = "default_fps")]
    pub default_fps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_preset: Option<RenderPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_backdrop: Option<DesktopPreset>,
}

fn default_accent() -> String {
    "#4a8fff".to_string()
}

fn default_lang() -> String {
    "zh-CN".to_string()
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    30
}

impl Default for CreativeProfile {
    fn default() -> Self {
        Self {
            version: 1,
            default_backdrop: DesktopPreset::Dusk,
            default_accent: default_accent(),
            caption_position: CaptionPosition::Auto,
            caption_theme: CaptionTheme::Auto,
            language: default_lang(),
            sfx_enabled: true,
            default_fps: 30,
            default_preset: None,
            recent_backdrop: None,
        }
    }
}

pub fn profile_path() -> PathBuf {
    if let Ok(override_path) = std::env::var("STAGECUT_PROFILE_PATH") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".stagecut").join("profile.json")
}

pub fn load_profile() -> Result<CreativeProfile> {
    let path = profile_path();
    if !path.exists() {
        return Ok(CreativeProfile::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("Read creative profile {}", path.display()))?;
    let profile: CreativeProfile =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).context("Parse profile JSON")?;
    Ok(profile)
}

pub fn save_profile(profile: &CreativeProfile) -> Result<PathBuf> {
    let path = profile_path();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    let body = serde_json::to_string_pretty(profile)?;
    fs::write(&path, format!("{body}\n"))
        .with_context(|| format!("Write creative profile {}", path.display()))?;
    Ok(path)
}
