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

use super::{client, file_lock, home, stable, Status, CURRENT, RELEASES};

const SKILLS: [&str; 3] = ["stagecut", "pr-demo-video", "dcc-demo-video"];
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
    for entry in bundle.entries()? {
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
        for (dst, saved) in self.files.iter().rev() {
            let result = match saved {
                Previous::File(file) => write_atomic(file, dst),
                Previous::Absent => fs::remove_file(dst).map_err(Into::into),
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
                let saved = self.rollback.keep();
                bail!(
                    "Rollback failed for {}: {error}. Backups are in {}",
                    dst.display(),
                    saved.display()
                );
            }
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
    let homepage = format!("homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/{name}/SKILL.md");
    if !frontmatter.lines().any(|l| l.trim() == homepage) {
        return Ok(None);
    }
    Ok(frontmatter.lines().find_map(|l| {
        let s = l.trim().strip_prefix("version:")?.trim().trim_matches('"');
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

fn skills_install_in(
    src: &Path,
    dest: &Path,
    version: &str,
    roots: &BTreeSet<PathBuf>,
    txn: &mut Transaction,
) -> Result<usize> {
    let mut refreshed = 0;
    let mut physical = BTreeSet::new();
    for skill in SKILLS {
        let initial = src.join(skill);
        copy_files(&initial, &dest.join(skill), txn)?;
        for root in roots {
            let installed = root.join(skill);
            if let Some(old) = skill_version(&installed, skill)? {
                let installed = installed.canonicalize()?;
                if stable(&old)? < stable(version)? && physical.insert(installed.clone()) {
                    copy_files(&initial, &installed, txn)?;
                    refreshed += 1;
                }
            }
        }
    }
    Ok(refreshed)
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

pub(super) fn apply(status: Status) -> Result<Report> {
    let mut report = Report {
        previous_version: CURRENT,
        version: CURRENT.into(),
        updated: false,
        skills_refreshed: 0,
        reload_required: false,
        bundled_skills: None,
    };
    if !status.update_available {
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
    let mut sums = agent
        .get(format!("{base}/SHA256SUMS.txt"))
        .header("User-Agent", "StageCut")
        .call()?;
    let sums = sums
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()?;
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
        self_replace::self_replace(&new_exe)?;
        Ok(refreshed)
    })();
    match commit {
        Ok(refreshed) => {
            report.version = status.latest_version;
            report.updated = true;
            report.bundled_skills = Some(dest);
            report.skills_refreshed = refreshed;
            report.reload_required = refreshed > 0;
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

        let mut txn = Transaction {
            rollback: tempfile::tempdir().unwrap(),
            files: Vec::new(),
        };
        let refreshed = skills_install_in(&src, &dest, "0.6.0", &roots, &mut txn).unwrap();
        assert_eq!(refreshed, 1);
        assert!(fs::read_to_string(old_stagecut.join("SKILL.md"))
            .unwrap()
            .contains("0.6.0"));
        assert!(fs::read_to_string(unrelated.join("SKILL.md"))
            .unwrap()
            .contains("other"));

        let report = Report {
            previous_version: CURRENT,
            version: "0.6.0".into(),
            updated: true,
            skills_refreshed: refreshed,
            reload_required: refreshed > 0,
            bundled_skills: Some(dest),
        };
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["reload_required"], true);
        assert_eq!(json["skills_refreshed"], 1);
    }
}
