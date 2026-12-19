//! The recorder reads a local snapshot at launch and at publication. Neither
//! read starts network I/O, scans skills or installs software.
use serde::Serialize;
use std::fmt;

use super::{cache_dir, policy, stable, Cache, CURRENT};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    Disabled,
    Unknown,
    Current,
    Ahead,
    Unverified,
    Available,
}

#[derive(Clone, Debug, Serialize)]
pub struct RuntimeInfo {
    pub current_version: &'static str,
    pub latest_version: Option<String>,
    pub update_status: UpdateState,
    pub update_available: Option<bool>,
}

impl RuntimeInfo {
    fn snapshot(enabled: bool, cache: Option<Cache>) -> Self {
        use UpdateState::*;
        let mut info = Self {
            current_version: env!("STAGECUT_BUILD_VERSION"),
            latest_version: None,
            update_status: if enabled { Unknown } else { Disabled },
            update_available: None,
        };
        let Some(cache) = cache.filter(|c| enabled && c.fresh()) else {
            return info;
        };
        let Some(latest) = cache.latest.as_deref().and_then(|v| stable(v).ok()) else {
            return info;
        };
        let Ok(current) = stable(CURRENT) else {
            return info;
        };
        info.update_status = if latest == current {
            Current
        } else if latest < current {
            Ahead
        } else if cache.verified_for_host() {
            Available
        } else {
            Unverified
        };
        info.latest_version = cache.latest;
        info.update_available =
            (info.update_status != Unverified).then_some(info.update_status == Available);
        info
    }
}

pub fn runtime_info() -> RuntimeInfo {
    let enabled = policy::automatic_enabled();
    let cache = if enabled {
        cache_dir().and_then(|dir| Cache::load(&dir))
    } else {
        None
    };
    RuntimeInfo::snapshot(enabled, cache)
}

impl fmt::Display for RuntimeInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StageCut v{} | ", self.current_version)?;
        if let Some(latest) = &self.latest_version {
            write!(f, "latest v{latest} | ")?;
        }
        f.write_str(match self.update_status {
            UpdateState::Disabled => "update checks disabled",
            UpdateState::Unknown => "latest version unknown",
            UpdateState::Current => "up to date",
            UpdateState::Ahead => "ahead of latest release",
            UpdateState::Unverified => "platform package unverified",
            UpdateState::Available => "update available",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::{install, now};

    #[test]
    fn capture_never_implies_a_failed_or_disabled_check_is_current() {
        let snapshot = |enabled, version: &str, time| {
            RuntimeInfo::snapshot(
                enabled,
                Some(Cache {
                    checked_at: time,
                    latest: Some(version.into()),
                    verified_for: None,
                }),
            )
        };
        let off = snapshot(false, CURRENT, now());
        assert_eq!(off.update_status, UpdateState::Disabled);
        assert!(off.latest_version.is_none());
        for info in [
            snapshot(true, CURRENT, 0),
            snapshot(true, "bad", now()),
            RuntimeInfo::snapshot(true, None),
        ] {
            assert_eq!(info.update_status, UpdateState::Unknown);
            assert_eq!(info.update_available, None);
            assert!(info.latest_version.is_none());
        }
        let current = snapshot(true, CURRENT, now());
        assert_eq!(current.current_version, env!("STAGECUT_BUILD_VERSION"));
        assert_eq!(current.update_available, Some(false));
        assert_eq!(current.update_status, UpdateState::Current);
        assert!(current.to_string().contains("up to date"));
        assert_eq!(
            snapshot(true, "0.0.0", now()).update_status,
            UpdateState::Ahead
        );
    }

    #[test]
    fn only_a_matching_platform_manifest_enables_update_notices() {
        let mut cache: Cache = serde_json::from_value(serde_json::json!({
            "checked_at": now(), "latest": "9000.0.0"
        }))
        .unwrap();
        assert!(cache.usable_status().is_none());
        cache.verified_for = Some("different-platform".into());
        assert!(cache.usable_status().is_none());
        let info = RuntimeInfo::snapshot(true, Some(cache));
        assert_eq!(info.latest_version.as_deref(), Some("9000.0.0"));
        assert_eq!(info.update_status, UpdateState::Unverified);
        assert_eq!(info.update_available, None);
        if let Ok((platform, _)) = install::target() {
            let info = RuntimeInfo::snapshot(
                true,
                Some(Cache {
                    checked_at: now(),
                    latest: Some("9000.0.0".into()),
                    verified_for: Some(platform.into()),
                }),
            );
            assert_eq!(info.update_available, Some(true));
            assert_eq!(info.update_status, UpdateState::Available);
        }
    }
}
