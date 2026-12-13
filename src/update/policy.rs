use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use semver::Version;
use serde::{Deserialize, Serialize};

use super::{home, now};

pub const SCHEMA_VERSION: u32 = 1;
pub const POLICY_FILE: &str = "update-policy.json";
pub const POLICY_COMMAND: &str = "stagecut update policy set auto --yes";
const MAX_POLICY_BYTES: usize = 4096;

#[cfg(test)]
std::thread_local! {
    static TEST_CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePolicy {
    #[default]
    Ask,
    Auto,
    Off,
}

impl UpdatePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}

impl fmt::Display for UpdatePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyState {
    pub schema_version: u32,
    pub policy: UpdatePolicy,
    pub updated_at: u64,
}

impl Default for PolicyState {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            policy: UpdatePolicy::Ask,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicyReport {
    pub schema_version: u32,
    pub policy: UpdatePolicy,
    pub updated_at: u64,
    pub automatic_enabled: bool,
    pub path: Option<PathBuf>,
}

pub(super) fn config_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_CONFIG_DIR.with(|cell| cell.borrow().clone()) {
        return Some(dir);
    }

    let var = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        var("LOCALAPPDATA")
            .or_else(home)
            .map(|root| root.join("StageCut"))
    } else {
        var("XDG_CONFIG_HOME")
            .or_else(|| Some(home()?.join(".config")))
            .map(|root| root.join("stagecut"))
    }
}

#[cfg(test)]
pub(super) fn with_test_config_dir<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<PathBuf>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_CONFIG_DIR.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_CONFIG_DIR.with(|cell| cell.borrow_mut().replace(dir.to_path_buf()));
    let _reset = Reset(prev);
    f()
}

pub fn load_from_dir(dir: &Path) -> Result<PolicyState> {
    let path = dir.join(POLICY_FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(PolicyState::default()),
        Err(err) => {
            return Err(err)
                .with_context(|| format!("Read StageCut update policy from {}", path.display()))
        }
    };
    let mut buf = Vec::new();
    file.take((MAX_POLICY_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .with_context(|| format!("Read StageCut update policy from {}", path.display()))?;
    if buf.len() > MAX_POLICY_BYTES {
        bail!(
            "StageCut update policy file {} exceeds {} bytes",
            path.display(),
            MAX_POLICY_BYTES
        );
    }
    let state: PolicyState = serde_json::from_slice(&buf)
        .with_context(|| format!("Parse StageCut update policy in {}", path.display()))?;
    if state.schema_version != SCHEMA_VERSION {
        bail!(
            "Unsupported StageCut update policy schema_version {} in {}",
            state.schema_version,
            path.display()
        );
    }
    Ok(state)
}

pub fn save_to_dir(dir: &Path, policy: UpdatePolicy, yes: bool) -> Result<PolicyState> {
    if policy == UpdatePolicy::Auto && !yes {
        bail!("Setting update policy to `auto` requires `--yes` (run `{POLICY_COMMAND}`)");
    }
    fs::create_dir_all(dir)
        .with_context(|| format!("Create StageCut config directory {}", dir.display()))?;
    let state = PolicyState {
        schema_version: SCHEMA_VERSION,
        policy,
        updated_at: now(),
    };
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut temp, &state)?;
    temp.persist(dir.join(POLICY_FILE))
        .map_err(|err| err.error)
        .with_context(|| format!("Persist StageCut update policy in {}", dir.display()))?;
    Ok(state)
}

pub fn current() -> UpdatePolicy {
    config_dir()
        .and_then(|dir| load_from_dir(&dir).ok())
        .map(|state| state.policy)
        .unwrap_or(UpdatePolicy::Ask)
}

pub fn show() -> Result<PolicyReport> {
    let dir = config_dir().context("Locate StageCut configuration directory")?;
    let state = load_from_dir(&dir)?;
    Ok(PolicyReport {
        schema_version: state.schema_version,
        policy: state.policy,
        updated_at: state.updated_at,
        automatic_enabled: automatic_enabled_with_policy(state.policy),
        path: Some(dir.join(POLICY_FILE)),
    })
}

pub fn set(policy: UpdatePolicy, yes: bool) -> Result<PolicyReport> {
    if policy == UpdatePolicy::Auto && !yes {
        bail!("Setting update policy to `auto` requires `--yes` (run `{POLICY_COMMAND}`)");
    }
    let dir = config_dir().context("Locate StageCut configuration directory")?;
    let state = save_to_dir(&dir, policy, yes)?;
    Ok(PolicyReport {
        schema_version: state.schema_version,
        policy: state.policy,
        updated_at: state.updated_at,
        automatic_enabled: automatic_enabled_with_policy(state.policy),
        path: Some(dir.join(POLICY_FILE)),
    })
}

fn is_truthy(value: Option<&str>) -> bool {
    matches!(
        value.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

pub fn automatic_enabled_with(
    ci: Option<&str>,
    stagecut_no_update_check: Option<&str>,
    dcc_mcp_disable_update_check: Option<&str>,
    policy: UpdatePolicy,
) -> bool {
    !is_truthy(ci)
        && !is_truthy(stagecut_no_update_check)
        && !is_truthy(dcc_mcp_disable_update_check)
        && policy != UpdatePolicy::Off
}

pub fn automatic_enabled_with_policy(policy: UpdatePolicy) -> bool {
    let ci = std::env::var("CI").ok();
    let stagecut_no_check = std::env::var("STAGECUT_NO_UPDATE_CHECK").ok();
    let dcc_mcp_disable = std::env::var("DCC_MCP_DISABLE_UPDATE_CHECK").ok();
    automatic_enabled_with(
        ci.as_deref(),
        stagecut_no_check.as_deref(),
        dcc_mcp_disable.as_deref(),
        policy,
    )
}

pub fn automatic_enabled() -> bool {
    automatic_enabled_with_policy(current())
}

/// Same-major guard for automatic updates: requires matching major version,
/// strictly newer version, and stable semver (no pre-release or build metadata).
pub fn same_major_upgrade(current: &Version, latest: &Version) -> bool {
    current.pre.is_empty()
        && current.build.is_empty()
        && latest.pre.is_empty()
        && latest.build.is_empty()
        && latest.major == current.major
        && latest > current
}

pub fn allows_auto_apply(policy: UpdatePolicy, current: &Version, latest: &Version) -> bool {
    policy == UpdatePolicy::Auto && same_major_upgrade(current, latest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_ask_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let state = load_from_dir(dir.path()).unwrap();
        assert_eq!(state.schema_version, 1);
        assert_eq!(state.policy, UpdatePolicy::Ask);
        assert_eq!(state.updated_at, 0);

        with_test_config_dir(dir.path(), || {
            assert_eq!(current(), UpdatePolicy::Ask);
        });
    }

    #[test]
    fn setting_auto_requires_yes_and_persists_schema_v1() {
        let dir = tempfile::tempdir().unwrap();
        let err = save_to_dir(dir.path(), UpdatePolicy::Auto, false).unwrap_err();
        assert!(err.to_string().contains("--yes"));

        let saved = save_to_dir(dir.path(), UpdatePolicy::Auto, true).unwrap();
        assert_eq!(saved.schema_version, 1);
        assert_eq!(saved.policy, UpdatePolicy::Auto);
        assert!(saved.updated_at > 0);

        let raw: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.path().join(POLICY_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["schema_version"], 1);
        assert_eq!(raw["policy"], "auto");
        assert!(raw["updated_at"].as_u64().unwrap() > 0);

        with_test_config_dir(dir.path(), || {
            assert_eq!(current(), UpdatePolicy::Auto);
            let report = show().unwrap();
            assert_eq!(report.policy, UpdatePolicy::Auto);
            assert_eq!(report.path, Some(dir.path().join(POLICY_FILE)));

            let updated = set(UpdatePolicy::Off, false).unwrap();
            assert_eq!(updated.policy, UpdatePolicy::Off);
            assert!(!updated.automatic_enabled);
        });
    }

    #[test]
    fn same_major_guard_blocks_cross_major_and_prerelease() {
        let current = Version::parse("0.5.0").unwrap();
        let patch = Version::parse("0.5.1").unwrap();
        let minor = Version::parse("0.6.0").unwrap();
        let major = Version::parse("1.0.0").unwrap();
        let pre = Version::parse("0.6.0-rc.1").unwrap();

        assert!(same_major_upgrade(&current, &patch));
        assert!(same_major_upgrade(&current, &minor));
        assert!(!same_major_upgrade(&current, &current));
        assert!(!same_major_upgrade(&current, &major));
        assert!(!same_major_upgrade(&current, &pre));

        assert!(allows_auto_apply(UpdatePolicy::Auto, &current, &minor));
        assert!(!allows_auto_apply(UpdatePolicy::Ask, &current, &minor));
        assert!(!allows_auto_apply(UpdatePolicy::Off, &current, &minor));
        assert!(!allows_auto_apply(UpdatePolicy::Auto, &current, &major));
    }

    #[test]
    fn rejects_oversized_policy_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(POLICY_FILE),
            vec![b' '; MAX_POLICY_BYTES + 1],
        )
        .unwrap();
        let err = load_from_dir(dir.path()).unwrap_err();
        assert!(err.to_string().contains("exceeds 4096 bytes"));
    }

    #[test]
    fn automatic_enabled_honors_env_and_off_policy() {
        assert!(automatic_enabled_with(None, None, None, UpdatePolicy::Ask));
        assert!(automatic_enabled_with(None, None, None, UpdatePolicy::Auto));
        assert!(!automatic_enabled_with(None, None, None, UpdatePolicy::Off));
        assert!(!automatic_enabled_with(
            Some("true"),
            None,
            None,
            UpdatePolicy::Auto
        ));
        assert!(!automatic_enabled_with(
            Some("1"),
            None,
            None,
            UpdatePolicy::Ask
        ));
        assert!(!automatic_enabled_with(
            None,
            Some("YES"),
            None,
            UpdatePolicy::Auto
        ));
        assert!(!automatic_enabled_with(
            None,
            None,
            Some("On"),
            UpdatePolicy::Auto
        ));
        assert!(automatic_enabled_with(
            Some("false"),
            Some("0"),
            Some("off"),
            UpdatePolicy::Ask
        ));
    }
}
