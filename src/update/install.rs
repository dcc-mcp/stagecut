use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{client, file_lock, home, stable, Status, UpdatePolicy, CURRENT, RELEASES};

const SKILLS: [&str; 9] = [
    "dcc-demo-video",
    "pr-demo-video",
    "stagecut",
    "stagecut-capture-demo",
    "stagecut-capture-screenshot",
    "stagecut-plan-demo",
    "stagecut-pr-demo-settings",
    "stagecut-setup",
    "stagecut-share-demo",
];
const AGENT_SKILL_DIRS: [&str; 17] = [
    ".agents",
    ".codex",
    ".claude",
    ".cursor",
    ".codebuddy",
    ".workbuddy",
    ".gemini",
    ".github",
    ".copilot",
    ".cline",
    ".codeium/windsurf",
    ".opencode",
    ".roo",
    ".kiro",
    ".openhands",
    ".continue",
    ".openclaw",
];
const BUNDLE_LIMIT: u64 = 128 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4096;
const EXECUTABLE: &str = if cfg!(windows) {
    "stagecut.exe"
} else {
    "stagecut"
};

#[derive(Serialize)]
pub struct Report {
    previous_version: &'static str,
    version: String,
    updated: bool,
    policy: UpdatePolicy,
    update_command: Option<&'static str>,
    policy_command: &'static str,
    refreshes_skills: bool,
    skills_refreshed: usize,
    reload_required: bool,
    bundled_skills: Option<PathBuf>,
}

fn target() -> Result<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok(("windows-x86_64", "zip")),
        ("linux", "x86_64") => Ok(("linux-x86_64", "tar.gz")),
        ("macos", "aarch64") => Ok(("macos-arm64", "tar.gz")),
        _ => bail!("No official StageCut archive for this platform"),
    }
}

/// Turn a bare HTTP status error (most importantly a 404 for a release that
/// has no published assets yet) into a descriptive, user-facing message.
fn describe_fetch_error(err: ureq::Error, asset: &str) -> anyhow::Error {
    match err {
        ureq::Error::StatusCode(404) => anyhow::anyhow!(
            "Release asset '{asset}' is not published yet (HTTP 404). The release may still be building; run `stagecut update check` again later."
        ),
        err => anyhow::Error::new(err).context(format!("Download {asset}")),
    }
}

/// Fetch the release checksum manifest, reporting a missing/empty release with
/// a readable error instead of a bare HTTP 404.
fn fetch_sums(agent: &ureq::Agent, version: &str) -> Result<String> {
    let label = format!("v{version} SHA256SUMS.txt");
    let mut response = agent
        .get(format!("{RELEASES}/download/v{version}/SHA256SUMS.txt"))
        .header("User-Agent", "StageCut")
        .call()
        .map_err(|err| describe_fetch_error(err, &label))?;
    response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .context("Read SHA256SUMS.txt")
}

/// Confirm a checksum manifest lists exactly one archive entry for the current
/// platform. Unsupported platforms have no platform-specific asset and pass.
fn verify_sums_for_platform(manifest: &str, version: &str) -> Result<()> {
    let Ok((platform, ext)) = target() else {
        return Ok(());
    };
    let asset = format!("stagecut-{version}-{platform}.{ext}");
    checksum(manifest, &asset).map(|_| ())
}

/// Verify that an update target actually published a binary for this platform
/// before advertising it as available. A release with no assets (or one that
/// omits the current platform) produces a descriptive error rather than a bare
/// `http status: 404` at apply time.
pub(super) fn verify_release_assets(version: &str) -> Result<()> {
    if target().is_err() {
        return Ok(());
    }
    let agent = client(Duration::from_secs(10), 4);
    let sums = fetch_sums(&agent, version)?;
    verify_sums_for_platform(&sums, version)
}

fn checksum(manifest: &str, name: &str) -> Result<[u8; 32]> {
    let mut entries = manifest.lines().filter_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then_some(sum)
    });
    let hex = entries
        .next()
        .filter(|_| entries.next().is_none())
        .with_context(|| format!("Expected exactly one SHA256 entry for {name}"))?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Invalid SHA256 for {name}");
    }
    let mut hash = [0; 32];
    for (byte, offset) in hash.iter_mut().zip((0..64).step_by(2)) {
        *byte = u8::from_str_radix(&hex[offset..offset + 2], 16)?;
    }
    Ok(hash)
}

fn download(client: &ureq::Agent, url: &str, path: &Path, expected: [u8; 32]) -> Result<()> {
    let mut response = client.get(url).header("User-Agent", "StageCut").call()?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(BUNDLE_LIMIT)
        .reader();
    let mut out = File::create_new(path)?;
    io::copy(&mut reader, &mut out)?;
    drop(out);
    let mut sha = Sha256::new();
    io::copy(&mut File::open(path)?, &mut sha)?;
    if <[u8; 32]>::from(sha.finalize()) != expected {
        bail!("SHA256 mismatch for {}", path.display());
    }
    Ok(())
}

fn safe_path(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|component| {
            matches!(component, Component::Normal(name) if name.to_str().is_some_and(|s|
                !s.contains(['\\', ':']) && !s.ends_with(['.', ' '])
            ))
        })
}

fn extract_file(dir: &Path, path: &Path, input: &mut impl Read, left: &mut u64) -> Result<()> {
    if !safe_path(path) {
        bail!("Invalid release archive path");
    }
    let to = dir.join(path);
    fs::create_dir_all(to.parent().context("Find archive parent")?)?;
    let mut file = File::create_new(to)?;
    let size = io::copy(&mut input.take(*left + 1), &mut file)?;
    *left = left
        .checked_sub(size)
        .context("Release archive exceeds extraction budget")?;
    Ok(())
}

fn unpack_zip(archive: &Path, dir: &Path) -> Result<()> {
    let mut bundle = zip::ZipArchive::new(File::open(archive)?)?;
    if bundle.len() > MAX_ARCHIVE_ENTRIES {
        bail!("Release ZIP archive exceeds maximum entry count ({MAX_ARCHIVE_ENTRIES})");
    }
    let mut left = BUNDLE_LIMIT;
    for i in 0..bundle.len() {
        let mut entry = bundle.by_index(i)?;
        let path = entry.enclosed_name().context("Unsafe ZIP entry")?;
        if !safe_path(&path) || entry.is_symlink() {
            bail!("Unsupported release ZIP entry");
        }
        if !entry.is_dir() {
            extract_file(dir, &path, &mut entry, &mut left)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir.join(&path), fs::Permissions::from_mode(mode & 0o777))?;
            }
        }
    }
    Ok(())
}

fn unpack_tar(archive: &Path, dir: &Path) -> Result<()> {
    let mut bundle = tar::Archive::new(GzDecoder::new(File::open(archive)?));
    let mut left = BUNDLE_LIMIT;
    let mut aliases = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut entries = 0usize;
    for entry in bundle.entries()? {
        entries += 1;
        if entries > MAX_ARCHIVE_ENTRIES {
            bail!("Release tar archive exceeds maximum entry count ({MAX_ARCHIVE_ENTRIES})");
        }
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !safe_path(&path) || !names.insert(path.clone()) {
            bail!("Invalid or repeated tar entry");
        }
        let kind = entry.header().entry_type();
        if kind.is_file() {
            #[cfg(unix)]
            let mode = entry.header().mode()?;
            extract_file(dir, &path, &mut entry, &mut left)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir.join(&path), fs::Permissions::from_mode(mode & 0o777))?;
            }
        } else if kind.is_symlink() {
            let link = entry.link_name()?.context("Missing tar link target")?;
            if !safe_path(&link) || link.components().count() != 1 {
                bail!("Unexpected tar link target");
            }
            aliases.insert(
                path.clone(),
                path.parent().context("Find tar link parent")?.join(link),
            );
        } else if !kind.is_dir() {
            bail!("Unsupported release tar entry");
        }
    }
    for (alias, dest) in &aliases {
        let mut target = dest;
        for _ in 0..aliases.len() {
            let Some(next) = aliases.get(target) else {
                break;
            };
            target = next;
        }
        // The release uses relative aliases between versioned libraries.
        // Materialize them as files, so no archive link can escape staging.
        extract_file(dir, alias, &mut File::open(dir.join(target))?, &mut left)?;
    }
    Ok(())
}

fn linked(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn entry_info(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn ensure_directory(path: &Path) -> Result<()> {
    if let Some(meta) = entry_info(path)? {
        if !meta.is_dir() || linked(&meta) {
            bail!(
                "Update destination is not a regular directory: {}",
                path.display()
            );
        }
    } else {
        ensure_directory(path.parent().context("Find update parent")?)?;
        fs::create_dir(path)?;
    }
    Ok(())
}

fn write_atomic(src: &Path, dst: &Path) -> Result<()> {
    let parent = dst.parent().context("Find update file parent")?;
    ensure_directory(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut File::open(src)?, &mut file)?;
    file.as_file()
        .set_permissions(fs::metadata(src)?.permissions())?;
    file.persist(dst)?;
    Ok(())
}

enum Previous {
    Absent,
    File(PathBuf),
    #[cfg(unix)]
    Link(PathBuf),
}

struct Transaction {
    rollback: tempfile::TempDir,
    files: Vec<(PathBuf, Previous)>,
}

impl Transaction {
    fn replace(&mut self, src: &Path, dst: &Path) -> Result<()> {
        let saved = match entry_info(dst)? {
            None => Previous::Absent,
            #[cfg(unix)]
            Some(meta) if meta.file_type().is_symlink() => {
                let target = fs::read_link(dst)?;
                if !safe_path(&target) || target.components().count() != 1 {
                    bail!("Cannot replace external link {}", dst.display());
                }
                Previous::Link(target)
            }
            Some(meta) if meta.is_file() && !linked(&meta) => {
                let path = self.rollback.path().join(self.files.len().to_string());
                fs::copy(dst, &path)?;
                Previous::File(path)
            }
            Some(_) => bail!("Cannot replace non-regular file {}", dst.display()),
        };
        write_atomic(src, dst)?;
        self.files.push((dst.to_owned(), saved));
        Ok(())
    }

    fn restore(self) -> Result<()> {
        let mut failures = Vec::new();
        for (dst, saved) in self.files.iter().rev() {
            let result = match saved {
                Previous::File(file) => write_atomic(file, dst),
                Previous::Absent => match fs::remove_file(dst) {
                    Ok(()) => Ok(()),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(err) => Err(err.into()),
                },
                #[cfg(unix)]
                Previous::Link(target) => (|| {
                    let temp = tempfile::tempdir_in(dst.parent().context("Find link parent")?)?;
                    let link = temp.path().join("library-link");
                    std::os::unix::fs::symlink(target, &link)?;
                    fs::rename(link, dst)?;
                    Ok(())
                })(),
            };
            if let Err(error) = result {
                failures.push(format!("{}: {error}", dst.display()));
            }
        }
        if !failures.is_empty() {
            let saved = self.rollback.keep();
            bail!(
                "Rollback failed for {} file(s) ({}). Backups are in {}",
                failures.len(),
                failures.join("; "),
                saved.display()
            );
        }
        Ok(())
    }
}

fn copy_files(src: &Path, dst: &Path, txn: &mut Transaction) -> Result<()> {
    ensure_directory(dst)?;
    for item in fs::read_dir(src)? {
        let item = item?;
        let path = item.path();
        let dest = dst.join(item.file_name());
        if item.file_type()?.is_dir() {
            copy_files(&path, &dest, txn)?;
        } else {
            txn.replace(&path, &dest)?;
        }
    }
    Ok(())
}

fn unquote(value: &str) -> &str {
    let trimmed = value.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|v| v.strip_suffix('\''))
        })
        .unwrap_or(trimmed)
        .trim()
}

fn skill_version(dir: &Path, name: &str) -> Result<Option<String>> {
    let Some(meta) = entry_info(dir)? else {
        return Ok(None);
    };
    if !meta.is_dir() || linked(&meta) {
        return Ok(None);
    }
    let doc = dir.join("SKILL.md");
    let Some(meta) = entry_info(&doc)? else {
        return Ok(None);
    };
    if !meta.is_file() || linked(&meta) || meta.len() > 64 * 1024 {
        return Ok(None);
    }
    let text = fs::read_to_string(doc)?;
    let Some(frontmatter) = text.split("---").nth(1) else {
        return Ok(None);
    };
    let has_name = frontmatter.lines().any(|l| {
        l.trim()
            .strip_prefix("name:")
            .is_some_and(|v| unquote(v) == name)
    });
    let expected_homepage = format!(
        "https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/{name}/SKILL.md"
    );
    let has_homepage = frontmatter.lines().any(|l| {
        l.trim()
            .strip_prefix("homepage:")
            .is_some_and(|v| unquote(v) == expected_homepage)
    });
    if !has_name || !has_homepage {
        return Ok(None);
    }
    Ok(frontmatter.lines().find_map(|l| {
        let s = unquote(l.trim().strip_prefix("version:")?);
        stable(s).ok().map(|v| v.to_string())
    }))
}

fn env_abs_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn installed_skill_roots_from(
    home_dir: Option<&Path>,
    codex_home: Option<&Path>,
    claude_config_dir: Option<&Path>,
    xdg_config_home: Option<&Path>,
) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::new();
    if let Some(home) = home_dir {
        for agent in AGENT_SKILL_DIRS {
            let mut path = home.to_path_buf();
            for segment in agent.split('/') {
                path.push(segment);
            }
            path.push("skills");
            roots.insert(path);
        }
    }
    for dir in [codex_home, claude_config_dir].into_iter().flatten() {
        if dir.is_absolute() {
            roots.insert(dir.join("skills"));
        }
    }
    if let Some(xdg) = xdg_config_home.filter(|p| p.is_absolute()) {
        roots.insert(xdg.join("opencode").join("skills"));
        roots.insert(xdg.join("agents").join("skills"));
    } else if let Some(home) = home_dir {
        let config = home.join(".config");
        roots.insert(config.join("opencode").join("skills"));
        roots.insert(config.join("agents").join("skills"));
    }
    roots
}

fn installed_skill_roots() -> BTreeSet<PathBuf> {
    installed_skill_roots_from(
        home().as_deref(),
        env_abs_path("CODEX_HOME").as_deref(),
        env_abs_path("CLAUDE_CONFIG_DIR").as_deref(),
        env_abs_path("XDG_CONFIG_HOME").as_deref(),
    )
}

fn stale_skills_in(
    roots: &BTreeSet<PathBuf>,
    version: &str,
) -> Result<BTreeMap<PathBuf, &'static str>> {
    let target = stable(version)?;
    let mut stale = BTreeMap::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for skill in SKILLS {
            let dir = root.join(skill);
            // Local discovery is best-effort. A foreign or unreadable
            // manifest cannot establish ownership and must never be replaced.
            let Ok(Some(old)) = skill_version(&dir, skill) else {
                continue;
            };
            if stable(&old)? < target {
                if let Ok(path) = dir.canonicalize() {
                    stale.insert(path, skill);
                }
            }
        }
    }
    Ok(stale)
}

pub(super) fn stale_skills(version: &str) -> Result<usize> {
    Ok(stale_skills_in(&installed_skill_roots(), version)?.len())
}

fn skills_install_in(
    src: &Path,
    dest: &Path,
    version: &str,
    roots: &BTreeSet<PathBuf>,
    txn: &mut Transaction,
) -> Result<usize> {
    let stale = stale_skills_in(roots, version)?;
    for skill in SKILLS {
        copy_files(&src.join(skill), &dest.join(skill), txn)?;
    }
    for (installed, name) in &stale {
        copy_files(&src.join(name), installed, txn)?;
    }
    Ok(stale.len())
}

fn skills_install(src: &Path, dest: &Path, version: &str, txn: &mut Transaction) -> Result<usize> {
    skills_install_in(src, dest, version, &installed_skill_roots(), txn)
}

fn smoke(bin: &Path, version: &str) -> Result<()> {
    let output = Command::new(bin)
        .arg("--version")
        .env("STAGECUT_NO_UPDATE_CHECK", "1")
        .output()?;
    if !output.status.success()
        || String::from_utf8(output.stdout)?.trim() != format!("stagecut {version}")
    {
        bail!("Verified executable did not report the expected version");
    }
    Ok(())
}

fn replace_with_backup(
    exe_path: &Path,
    backup_path: &Path,
    replace_fn: impl FnOnce() -> Result<()>,
) -> Result<()> {
    fs::copy(exe_path, backup_path).context("Back up current StageCut executable")?;
    if let Err(err) = replace_fn() {
        if !exe_path.exists() {
            if let Err(restore_err) = write_atomic(backup_path, exe_path) {
                return Err(err).context(format!(
                    "Executable replacement failed and backup restore to {} failed: {restore_err}",
                    exe_path.display()
                ));
            }
        }
        return Err(err);
    }
    Ok(())
}

pub(super) fn apply(status: Status) -> Result<Report> {
    let mut report = Report {
        previous_version: CURRENT,
        version: CURRENT.into(),
        updated: false,
        policy: status.policy,
        update_command: status.update_command,
        policy_command: status.policy_command,
        refreshes_skills: true,
        skills_refreshed: 0,
        reload_required: false,
        bundled_skills: None,
    };
    let skills_only =
        !status.update_available && status.latest_version == CURRENT && status.outdated_skills > 0;
    if !status.update_available && !skills_only {
        return Ok(report);
    }

    let (platform, ext) = target()?;
    let path = std::env::current_exe()?.canonicalize()?;
    let dir = path
        .parent()
        .context("Find the current StageCut installation")?;
    if !dir.join("sources.lock.json").is_file() {
        bail!("Install StageCut from its official platform archive to enable in-place updates");
    }
    let _lock = file_lock(&dir.join(".stagecut-update.lock"))?;
    smoke(&path, CURRENT)
        .context("The installed executable changed. Restart StageCut before updating")?;
    let temp = tempfile::Builder::new()
        .prefix(".stagecut-update-")
        .tempdir_in(dir)?;
    let base = format!("{RELEASES}/download/v{}", status.latest_version);
    let agent = client(Duration::from_secs(45), 4);
    let sums = fetch_sums(&agent, &status.latest_version)?;
    let folder = format!("stagecut-{}-{platform}", status.latest_version);
    let archive = format!("{folder}.{ext}");
    let get_package = |name: &str| -> Result<PathBuf> {
        let path = temp.path().join(name);
        download(
            &agent,
            &format!("{base}/{name}"),
            &path,
            checksum(&sums, name)?,
        )?;
        Ok(path)
    };

    if skills_only {
        // Recheck ownership and versions after taking the installation lock.
        // Stage and verify only the required archives. Leave the CLI/DLLs alone.
        let stale = stale_skills_in(&installed_skill_roots(), CURRENT)?;
        let mut txn = Transaction {
            rollback: tempfile::tempdir_in(dir)?,
            files: Vec::new(),
        };
        let names = stale.values().copied().collect::<BTreeSet<_>>();
        for name in names {
            let package = get_package(&format!("{name}-{CURRENT}.zip"))?;
            let source = temp.path().join(name);
            unpack_zip(&package, &source)?;
            if skill_version(&source, name)?.as_deref() != Some(CURRENT) {
                bail!("Official {name} package version does not match the runtime");
            }
        }
        for (installed, name) in stale {
            if let Err(err) = copy_files(&temp.path().join(name), &installed, &mut txn) {
                txn.restore()
                    .with_context(|| format!("Skill refresh failed: {err}"))?;
                return Err(err);
            }
            report.skills_refreshed += 1;
        }
        report.reload_required = report.skills_refreshed > 0;
        report.update_command = None;
        return Ok(report);
    }

    let runtime = get_package(&archive)?;
    let unpacked = temp.path().join("runtime");
    if ext == "zip" {
        unpack_zip(&runtime, &unpacked)?
    } else {
        unpack_tar(&runtime, &unpacked)?
    }
    let staged = unpacked.join(folder);
    let new_exe = staged.join(EXECUTABLE);
    smoke(&new_exe, &status.latest_version)?;
    let doctor = Command::new(&new_exe)
        .args(["doctor", "--json"])
        .env_remove("STAGECUT_FFMPEG_DIR")
        .env("STAGECUT_NO_UPDATE_CHECK", "1")
        .output()?;
    let modes = serde_json::from_slice::<serde_json::Value>(&doctor.stdout)
        .ok()
        .and_then(|v| v["video_formats"].as_array().cloned());
    if !doctor.status.success()
        || !modes.is_some_and(|a| a.iter().any(|v| v == "mp4") && a.iter().any(|v| v == "webm"))
    {
        bail!("The downloaded runtime failed the StageCut MP4 and WebM doctor check");
    }
    let skills = temp.path().join("skills");
    for skill in SKILLS {
        let package = get_package(&format!("{skill}-{}.zip", status.latest_version))?;
        let dir = skills.join(skill);
        unpack_zip(&package, &dir)?;
        if skill_version(&dir, skill)?.as_deref() != Some(&status.latest_version) {
            bail!("Official {skill} package version does not match the runtime");
        }
    }

    let dest = dir.join("stagecut-skills");
    let mut txn = Transaction {
        rollback: tempfile::Builder::new()
            .prefix(".stagecut-backup-")
            .tempdir_in(dir)?,
        files: Vec::new(),
    };
    let exe_backup = txn.rollback.path().join(format!("{EXECUTABLE}.bak"));
    let commit = (|| -> Result<usize> {
        for entry in fs::read_dir(&staged)? {
            let entry = entry?;
            if entry.file_name() == EXECUTABLE {
                continue;
            }
            let target = dir.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_files(&entry.path(), &target, &mut txn)?;
            } else {
                txn.replace(&entry.path(), &target)?;
            }
        }
        let refreshed = skills_install(&skills, &dest, &status.latest_version, &mut txn)?;
        replace_with_backup(&path, &exe_backup, || {
            self_replace::self_replace(&new_exe).map_err(Into::into)
        })?;
        Ok(refreshed)
    })();
    match commit {
        Ok(refreshed) => {
            report.version = status.latest_version;
            report.updated = true;
            report.update_command = None;
            report.skills_refreshed = refreshed;
            report.reload_required = refreshed > 0;
            report.bundled_skills = Some(dest);
            Ok(report)
        }
        Err(error) => {
            txn.restore()
                .with_context(|| format!("Update failed: {error}"))?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_exact_unique_asset() {
        let manifest = format!("{}  runtime.zip\n", "ab".repeat(32));
        assert_eq!(checksum(&manifest, "runtime.zip").unwrap(), [0xab; 32]);
        assert!(checksum(&manifest, "other.zip").is_err());
        assert!(checksum(&manifest.repeat(2), "runtime.zip").is_err());
    }

    #[test]
    fn platform_archive_membership_uses_current_target() {
        let version = "9.8.7";
        let (platform, ext) = target().unwrap();
        let asset = format!("stagecut-{version}-{platform}.{ext}");
        let manifest = format!("{}  {asset}\n", "cd".repeat(32));
        verify_sums_for_platform(&manifest, version).unwrap();

        // A release that published no archive for this platform must be rejected.
        let empty = "";
        let err = verify_sums_for_platform(empty, version).unwrap_err();
        assert!(err.to_string().contains(&asset), "{err}");

        // An archive name for a different version must not satisfy the check.
        let wrong = format!("{}  stagecut-0.0.0-{platform}.{ext}\n", "cd".repeat(32));
        assert!(verify_sums_for_platform(&wrong, version).is_err());
    }

    #[test]
    fn missing_asset_fetch_is_descriptive() {
        let err = describe_fetch_error(ureq::Error::StatusCode(404), "v1.2.3 SHA256SUMS.txt");
        let msg = err.to_string();
        assert!(msg.contains("HTTP 404"), "{msg}");
        assert!(msg.contains("SHA256SUMS.txt"), "{msg}");
        assert!(!msg.contains("http status: 404"), "{msg}");
    }

    #[test]
    fn restores_previous_contents_on_failed_update() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        let replacement = root.path().join("replacement");
        fs::write(&first, "original").unwrap();
        fs::write(&replacement, "new").unwrap();
        let mut transaction = Transaction {
            rollback: tempfile::tempdir().unwrap(),
            files: Vec::new(),
        };
        transaction.replace(&replacement, &first).unwrap();
        transaction.replace(&replacement, &second).unwrap();
        transaction.restore().unwrap();
        assert_eq!(fs::read_to_string(first).unwrap(), "original");
        assert!(!second.exists());
    }

    #[test]
    fn collects_all_17_agent_skill_roots_plus_env_overrides() {
        let root = tempfile::tempdir().unwrap();
        let home_dir = root.path().join("home");
        let codex_home = root.path().join("custom-codex");
        let claude_dir = root.path().join("custom-claude");
        let xdg_dir = root.path().join("xdg-config");

        let roots = installed_skill_roots_from(
            Some(&home_dir),
            Some(&codex_home),
            Some(&claude_dir),
            Some(&xdg_dir),
        );

        for agent in AGENT_SKILL_DIRS {
            let mut expected = home_dir.clone();
            for segment in agent.split('/') {
                expected.push(segment);
            }
            expected.push("skills");
            assert!(roots.contains(&expected), "missing root for {agent}");
        }
        assert!(roots.contains(&codex_home.join("skills")));
        assert!(roots.contains(&claude_dir.join("skills")));
        assert!(roots.contains(&xdg_dir.join("opencode").join("skills")));
        assert!(roots.contains(&xdg_dir.join("agents").join("skills")));
        assert_eq!(roots.len(), 17 + 4);
    }

    #[test]
    fn refreshes_older_matching_skills_and_tracks_reload() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dest = root.path().join("bundled");
        let windsurf_skills = root
            .path()
            .join("home")
            .join(".codeium")
            .join("windsurf")
            .join("skills");
        let openclaw_skills = root.path().join("home").join(".openclaw").join("skills");

        for skill in SKILLS {
            let sdir = src.join(skill);
            fs::create_dir_all(&sdir).unwrap();
            fs::write(
                sdir.join("SKILL.md"),
                format!(
                    "---\nname: {skill}\nmetadata:\n  dcc-mcp:\n    version: \"0.6.0\"\n  openclaw:\n    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/{skill}/SKILL.md\n---\nnew\n"
                ),
            )
            .unwrap();
        }

        let old_stagecut = windsurf_skills.join("stagecut");
        fs::create_dir_all(&old_stagecut).unwrap();
        fs::write(
            old_stagecut.join("SKILL.md"),
            "---\nname: stagecut\nmetadata:\n  dcc-mcp:\n    version: \"0.5.0\"\n  openclaw:\n    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md\n---\nold\n",
        )
        .unwrap();

        let unrelated = openclaw_skills.join("stagecut");
        fs::create_dir_all(&unrelated).unwrap();
        fs::write(
            unrelated.join("SKILL.md"),
            "---\nname: stagecut\nmetadata:\n  dcc-mcp:\n    version: \"0.5.0\"\n  openclaw:\n    homepage: https://example.com/other\n---\nother\n",
        )
        .unwrap();

        let mut roots = BTreeSet::new();
        roots.insert(windsurf_skills.clone());
        roots.insert(openclaw_skills.clone());

        let impostor_root = root.path().join("home").join(".cursor").join("skills");
        let impostor = impostor_root.join("stagecut");
        fs::create_dir_all(&impostor).unwrap();
        fs::write(
            impostor.join("SKILL.md"),
            "---\nname: impostor-skill\nmetadata:\n  dcc-mcp:\n    version: \"0.5.0\"\n  openclaw:\n    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md\n---\nimpostor\n",
        )
        .unwrap();
        roots.insert(impostor_root);

        let quoted_root = root.path().join("home").join(".claude").join("skills");
        let quoted = quoted_root.join("stagecut");
        fs::create_dir_all(&quoted).unwrap();
        fs::write(
            quoted.join("SKILL.md"),
            "---\nname: 'stagecut'\nmetadata:\n  dcc-mcp:\n    version: '0.5.0'\n  openclaw:\n    homepage: 'https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md'\n---\nquoted\n",
        )
        .unwrap();
        roots.insert(quoted_root);

        let mut txn = Transaction {
            rollback: tempfile::tempdir().unwrap(),
            files: Vec::new(),
        };
        assert_eq!(stale_skills_in(&roots, "0.6.0").unwrap().len(), 2);
        let damaged = openclaw_skills.join("pr-demo-video");
        fs::create_dir_all(&damaged).unwrap();
        fs::write(damaged.join("SKILL.md"), [0xff, 0xfe]).unwrap();
        assert!(skill_version(&damaged, "pr-demo-video").is_err());
        assert_eq!(stale_skills_in(&roots, "0.6.0").unwrap().len(), 2);
        let refreshed = skills_install_in(&src, &dest, "0.6.0", &roots, &mut txn).unwrap();
        assert!(stale_skills_in(&roots, "0.6.0").unwrap().is_empty());
        assert_eq!(refreshed, 2);
        assert_eq!(fs::read(damaged.join("SKILL.md")).unwrap(), [0xff, 0xfe]);
        assert!(fs::read_to_string(old_stagecut.join("SKILL.md"))
            .unwrap()
            .contains("0.6.0"));
        assert!(fs::read_to_string(quoted.join("SKILL.md"))
            .unwrap()
            .contains("0.6.0"));
        assert!(fs::read_to_string(unrelated.join("SKILL.md"))
            .unwrap()
            .contains("other"));
        assert!(fs::read_to_string(impostor.join("SKILL.md"))
            .unwrap()
            .contains("impostor"));

        let report = Report {
            previous_version: CURRENT,
            version: "0.6.0".into(),
            updated: true,
            policy: UpdatePolicy::Auto,
            update_command: None,
            policy_command: super::super::policy::POLICY_COMMAND,
            refreshes_skills: true,
            skills_refreshed: refreshed,
            reload_required: refreshed > 0,
            bundled_skills: Some(dest),
        };
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["reload_required"], true);
        assert_eq!(json["skills_refreshed"], 2);
        assert_eq!(json["policy"], "auto");
        assert_eq!(json["refreshes_skills"], true);
    }

    #[test]
    fn restore_continues_on_error_and_preserves_backup_dir() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        let third = root.path().join("third");
        let replacement = root.path().join("replacement");
        fs::write(&first, "orig-1").unwrap();
        fs::write(&second, "orig-2").unwrap();
        fs::write(&third, "orig-3").unwrap();
        fs::write(&replacement, "new").unwrap();

        let mut txn = Transaction {
            rollback: tempfile::tempdir().unwrap(),
            files: Vec::new(),
        };
        txn.replace(&replacement, &first).unwrap();
        txn.replace(&replacement, &second).unwrap();
        txn.replace(&replacement, &third).unwrap();

        // Break the backup for `second` so restoring `second` fails mid-rollback.
        if let Previous::File(ref backup_second) = txn.files[1].1 {
            fs::remove_file(backup_second).unwrap();
        }
        let backup_root = txn.rollback.path().to_path_buf();
        let err = txn.restore().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("second"), "{msg}");
        assert!(
            backup_root.exists(),
            "rollback directory should be preserved"
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "orig-1");
        assert_eq!(fs::read_to_string(&third).unwrap(), "orig-3");
        let _ = fs::remove_dir_all(backup_root);
    }

    #[test]
    fn restores_missing_exe_backup_if_self_replace_fails() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join(EXECUTABLE);
        let backup = root.path().join(format!("{EXECUTABLE}.bak"));
        fs::write(&exe, b"original-exe").unwrap();

        let err = replace_with_backup(&exe, &backup, || {
            fs::remove_file(&exe).unwrap();
            bail!("simulated self_replace failure");
        })
        .unwrap_err();
        assert!(err.to_string().contains("simulated self_replace failure"));
        assert_eq!(fs::read(&exe).unwrap(), b"original-exe");
    }

    #[test]
    fn unpack_zip_rejects_archives_exceeding_max_entries() {
        use std::io::Write as _;
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("many.zip");
        let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for i in 0..=MAX_ARCHIVE_ENTRIES {
            writer.start_file(format!("f{i}.txt"), opts).unwrap();
            writer.write_all(b"x").unwrap();
        }
        writer.finish().unwrap();

        let err = unpack_zip(&archive, &root.path().join("out")).unwrap_err();
        assert!(err.to_string().contains("maximum entry count"));
    }
}
