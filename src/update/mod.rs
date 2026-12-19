use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

mod install;
pub mod policy;
mod runtime;

pub use policy::UpdatePolicy;
pub use runtime::{runtime_info, RuntimeInfo, UpdateState};

const RELEASES: &str = "https://github.com/dcc-mcp/stagecut/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const WORKER: &str = "__update-check-worker";
const CACHE: &str = "latest-release.json";
const APPLY: &str = "stagecut update apply";
const CHECK_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Deserialize, Serialize)]
struct Cache {
    checked_at: u64,
    latest: Option<String>,
    // Older caches contained just the redirect tag, even for empty releases.
    #[serde(default)]
    verified_for: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Status {
    current_version: &'static str,
    latest_version: String,
    update_available: bool,
    outdated_skills: usize,
    same_major: bool,
    auto_eligible: bool,
    policy: UpdatePolicy,
    update_command: Option<&'static str>,
    policy_command: &'static str,
    refreshes_skills: bool,
    skills_refreshed: usize,
    reload_required: bool,
}

impl Cache {
    fn load(root: &Path) -> Option<Self> {
        let reader = File::open(root.join(CACHE)).ok()?.take(2048);
        serde_json::from_reader(reader).ok()
    }

    fn fresh(&self) -> bool {
        let ttl = if self
            .latest
            .as_deref()
            .is_some_and(|v| v == CURRENT || self.verified_for_host())
        {
            86_400
        } else {
            3_600
        };
        now()
            .checked_sub(self.checked_at)
            .is_some_and(|age| age < ttl)
    }

    fn verified_for_host(&self) -> bool {
        install::target().is_ok_and(|(name, _)| Some(name) == self.verified_for.as_deref())
    }

    fn usable_status(&self) -> Option<Status> {
        let check = status(self.latest.clone()?).ok()?;
        if check.update_available && !self.verified_for_host() {
            return None;
        }
        Some(check)
    }

    fn write(root: &Path, latest: Option<String>, verified: bool) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(
            &mut file,
            &Self {
                checked_at: now(),
                latest,
                verified_for: if verified {
                    Some(install::target()?.0.to_owned())
                } else {
                    None
                },
            },
        )?;
        file.persist(root.join(CACHE))?;
        Ok(())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let variable = "USERPROFILE";
    #[cfg(not(windows))]
    let variable = "HOME";
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn cache_dir() -> Option<PathBuf> {
    let var = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        var("LOCALAPPDATA")
            .or_else(home)
            .map(|root| root.join("StageCut").join("cache"))
    } else {
        var("XDG_CACHE_HOME")
            .or_else(|| Some(home()?.join(".cache")))
            .map(|root| root.join("stagecut"))
    }
}

fn stable(s: &str) -> Result<Version> {
    let parsed = Version::parse(s)?;
    if !parsed.pre.is_empty() || !parsed.build.is_empty() {
        bail!("Expected a stable StageCut release version");
    }
    Ok(parsed)
}

fn status(latest: String) -> Result<Status> {
    let current_ver = stable(CURRENT)?;
    let latest_ver = stable(&latest)?;
    let update_available = latest_ver > current_ver;
    let same_major = latest_ver.major == current_ver.major;
    let policy = policy::current();
    let auto_eligible = policy::allows_auto_apply(policy, &current_ver, &latest_ver);
    Ok(Status {
        current_version: CURRENT,
        latest_version: latest,
        update_available,
        outdated_skills: 0,
        same_major,
        auto_eligible,
        policy,
        update_command: update_available.then_some(APPLY),
        policy_command: policy::POLICY_COMMAND,
        refreshes_skills: true,
        skills_refreshed: 0,
        reload_required: false,
    })
}

fn client(timeout: Duration, redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(redirects)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn version_from_location(location: &str) -> Result<Version> {
    let tag = location
        .strip_prefix(&format!("{RELEASES}/tag/v"))
        .context("GitHub did not redirect to the official StageCut release tag")?;
    stable(tag)
}

fn latest_version() -> Result<String> {
    let response = client(CHECK_TIMEOUT, 0)
        .get(format!("{RELEASES}/latest"))
        .header("User-Agent", "StageCut")
        .call()
        .context("Check GitHub for the latest StageCut release")?;
    if !response.status().is_redirection() {
        bail!("GitHub did not return a StageCut release redirect");
    }
    let location = response
        .headers()
        .get("location")
        .context("Missing release location")?
        .to_str()?;
    Ok(version_from_location(location)?.to_string())
}

fn file_lock(path: &Path) -> Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.try_lock()
        .map_err(|err| anyhow::anyhow!("Another StageCut update may be running: {err}"))?;
    Ok(lock)
}

fn refresh_cache_with(dir: &Path, latest: Option<String>, verified: bool) -> Result<()> {
    if !verified
        && Cache::load(dir).is_some_and(|cache| cache.fresh() && cache.usable_status().is_some())
    {
        return Ok(());
    }
    Cache::write(dir, latest, verified)
}

fn refresh() -> Result<()> {
    let dir = cache_dir().context("Locate StageCut update cache")?;
    fs::create_dir_all(&dir)?;
    let _lock = file_lock(&dir.join("check.lock"))?;
    if !Cache::load(&dir).is_some_and(|cache| cache.fresh()) {
        let latest = latest_version().ok();
        let verified = latest.as_deref().is_some_and(|v| {
            status(v.to_owned()).is_ok_and(|s| s.update_available && ensure_installable(v).is_ok())
        });
        refresh_cache_with(&dir, latest, verified)?;
    }
    Ok(())
}

pub fn handle_worker(args: &[String]) -> bool {
    if args == [WORKER] {
        if policy::automatic_enabled() {
            let _ = refresh();
        }
        true
    } else {
        false
    }
}

pub fn cached_status() -> Option<Status> {
    if !policy::automatic_enabled() {
        return None;
    }
    let dir = cache_dir()?;
    let cache = Cache::load(&dir);
    if !cache.as_ref().is_some_and(Cache::fresh) {
        let mut worker = Command::new(std::env::current_exe().ok()?);
        worker
            .arg(WORKER)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            worker.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        if let Ok(mut child) = worker.spawn() {
            let _ = std::thread::Builder::new().spawn(move || child.wait());
        }
    }
    cache.filter(Cache::fresh)?.usable_status()
}

pub fn report_notice(check: Option<&Status>, json: bool) {
    let Some(check) = check.filter(|s| s.update_available) else {
        return;
    };
    let mut output = std::io::stderr().lock();
    if json {
        let _ = writeln!(output, "{}", serde_json::json!({"stagecut_update": check}));
        return;
    }
    if check.auto_eligible {
        let _ = writeln!(
            output,
            "StageCut update available: v{} → v{} (policy: auto, same-major). Run `{}` to update the runtime and skills.",
            CURRENT, check.latest_version, APPLY
        );
    } else if check.policy == UpdatePolicy::Ask && check.same_major {
        let _ = writeln!(
            output,
            "StageCut update available: v{} → v{}. Run `{}` to update the runtime and skills, or `{}` to enable automatic same-major updates.",
            CURRENT, check.latest_version, APPLY, policy::POLICY_COMMAND
        );
    } else {
        let _ = writeln!(
            output,
            "StageCut update available: v{} → v{}. Run `{}` to update the runtime and skills.",
            CURRENT, check.latest_version, APPLY
        );
    }
}

/// Confirm the release actually published an archive for this platform before
/// reporting an update as available. Avoids advertising a release whose assets
/// are still building (or missing entirely), which would fail at apply time.
fn ensure_installable(version: &str) -> Result<()> {
    install::verify_release_assets(version).with_context(|| {
        format!("Update to v{version} is unavailable for this platform. No files were changed.")
    })
}

pub fn check() -> Result<Status> {
    let latest = latest_version()?;
    let mut result = status(latest)?;
    let verification = if result.update_available {
        ensure_installable(&result.latest_version)
    } else {
        Ok(())
    };
    if let Some(dir) = cache_dir() {
        if fs::create_dir_all(&dir).is_ok() {
            let _ = Cache::write(
                &dir,
                Some(result.latest_version.clone()),
                result.update_available && verification.is_ok(),
            );
        }
    }
    verification?;
    // Only an explicit check scans local installs. Keep normal startup independent
    // of the number of agents and preserve the runtime-only meaning of update_available.
    if result.latest_version == CURRENT {
        result.outdated_skills = install::stale_skills(CURRENT)?;
        if result.outdated_skills > 0 {
            result.update_command = Some(APPLY);
            result.auto_eligible = result.policy == UpdatePolicy::Auto;
        }
    }
    Ok(result)
}

fn validate_auto_apply(status: &Status) -> Result<()> {
    if status.policy != UpdatePolicy::Auto {
        bail!(
            "Automatic update refused because update policy is `{}` (not `auto`). Ask the user for approval before running `{APPLY}`.",
            status.policy
        );
    }
    if status.update_available {
        let current_ver = stable(CURRENT)?;
        let latest_ver = stable(&status.latest_version)?;
        if !policy::allows_auto_apply(status.policy, &current_ver, &latest_ver) {
            bail!(
                "Automatic update refused for v{} → v{} (same_major={}). Ask the user for explicit approval and run `{APPLY}` without `--auto`.",
                CURRENT,
                status.latest_version,
                status.same_major
            );
        }
    }
    Ok(())
}

pub fn apply(auto: bool) -> Result<install::Report> {
    let available = check()?;
    if auto {
        validate_auto_apply(&available)?;
    }
    install::apply(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_stable_official_redirects() {
        assert_eq!(
            version_from_location(&format!("{RELEASES}/tag/v1.2.3"))
                .unwrap()
                .to_string(),
            "1.2.3"
        );
        for uri in [
            "https://example.com/dcc-mcp/stagecut/releases/tag/v1.2.3",
            "https://github.com/dcc-mcp/stagecut/releases/tag/v1.2.3-rc.1",
            "https://github.com/dcc-mcp/stagecut/releases/tag/v1.2.3/../latest",
        ] {
            assert!(version_from_location(uri).is_err(), "{uri}");
        }
    }

    #[test]
    fn cache_detects_newer_version_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = tempfile::tempdir().unwrap();
        policy::with_test_config_dir(cfg.path(), || {
            Cache::write(dir.path(), Some("9000.0.0".into()), false).unwrap();
            let mut cache = Cache::load(dir.path()).unwrap();
            assert!(cache.fresh());
            let major_status = status(cache.latest.take().unwrap()).unwrap();
            assert!(major_status.update_available);
            assert!(!major_status.same_major);
            assert!(!major_status.auto_eligible);
            assert_eq!(major_status.policy, UpdatePolicy::Ask);
            assert_eq!(major_status.update_command, Some(APPLY));
            assert_eq!(major_status.policy_command, policy::POLICY_COMMAND);
            assert!(major_status.refreshes_skills);
            assert_eq!(major_status.skills_refreshed, 0);
            assert!(!major_status.reload_required);

            cache.checked_at = 0;
            assert!(!cache.fresh());
            let current_status = status(CURRENT.into()).unwrap();
            assert!(!current_status.update_available);
            assert!(current_status.same_major);
            assert!(!current_status.auto_eligible);
            assert_eq!(current_status.skills_refreshed, 0);
            assert!(!current_status.reload_required);
        });
    }

    #[test]
    fn status_reports_same_major_and_policy() {
        let cfg = tempfile::tempdir().unwrap();
        policy::with_test_config_dir(cfg.path(), || {
            let cur = stable(CURRENT).unwrap();
            let next_patch = format!("{}.{}.{}", cur.major, cur.minor, cur.patch + 1);
            let ask_status = status(next_patch.clone()).unwrap();
            assert!(ask_status.update_available);
            assert!(ask_status.same_major);
            assert!(!ask_status.auto_eligible);
            assert_eq!(ask_status.policy, UpdatePolicy::Ask);
            assert!(validate_auto_apply(&ask_status).is_err());

            policy::set(UpdatePolicy::Auto, true).unwrap();
            let s = status(next_patch).unwrap();
            assert!(s.update_available);
            assert!(s.same_major);
            assert!(s.auto_eligible);
            assert_eq!(s.policy, UpdatePolicy::Auto);
            assert_eq!(s.update_command, Some("stagecut update apply"));
            assert_eq!(s.policy_command, "stagecut update policy set auto --yes");
            assert!(s.refreshes_skills);
            assert_eq!(s.skills_refreshed, 0);
            assert!(!s.reload_required);
            assert!(validate_auto_apply(&s).is_ok());

            let up_to_date = status(CURRENT.into()).unwrap();
            assert!(validate_auto_apply(&up_to_date).is_ok());

            let cross_major = format!("{}.0.0", cur.major + 1);
            let major_auto = status(cross_major).unwrap();
            assert!(major_auto.update_available);
            assert!(!major_auto.same_major);
            assert!(!major_auto.auto_eligible);
            let err = validate_auto_apply(&major_auto).unwrap_err();
            assert!(err.to_string().contains("Ask the user"));
        });
    }

    #[test]
    fn failed_worker_refresh_does_not_clobber_fresh_cache() {
        let dir = tempfile::tempdir().unwrap();
        Cache::write(dir.path(), Some("0.6.0".into()), false).unwrap();
        refresh_cache_with(dir.path(), None, false).unwrap();
        let loaded = Cache::load(dir.path()).unwrap();
        assert_eq!(loaded.latest.as_deref(), Some("0.6.0"));
    }
}
