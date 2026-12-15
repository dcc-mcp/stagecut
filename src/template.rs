//! Load a data-only screenplay. Every external file is explicitly supplied by the caller.
use crate::screenplay::Screenplay;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_SIZE: u64 = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    version: u32,
    name: String,
    screenplay: Value,
}

#[derive(Serialize)]
pub struct Report {
    name: String,
    sha256: String,
    inputs: BTreeSet<String>,
    output: Option<PathBuf>,
}

fn https(source: &str) -> bool {
    source
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

fn read(source: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if https(source) {
        let uri = format!("https://{}", &source[8..])
            .parse::<ureq::http::Uri>()
            .context("Invalid template URL")?;
        let authority = uri.authority().context("Missing template host")?;
        if authority.as_str().contains('@') || uri.host().is_none() {
            bail!("Use a direct HTTPS URL without credentials");
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let mut response = agent
            .get(uri)
            .call()
            .map_err(|_| anyhow::anyhow!("Cannot fetch template. Check HTTPS URL and access"))?;
        if !response.status().is_success() {
            bail!("Expected a direct HTTPS template, redirects are disabled");
        }
        response
            .body_mut()
            .as_reader()
            .take(MAX_SIZE + 1)
            .read_to_end(&mut bytes)?;
    } else {
        if source.contains("://") || source.starts_with("//") || source.starts_with(r"\\") {
            bail!("Templates require a local file or direct HTTPS URL");
        }
        File::open(source)?
            .take(MAX_SIZE + 1)
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() as u64 > MAX_SIZE {
        bail!("Template exceeds 2 MiB");
    }
    Ok(bytes)
}

fn visit_assets(
    value: &mut Value,
    visit: &mut impl FnMut(&mut String) -> Result<()>,
) -> Result<()> {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                if matches!(
                    key.as_str(),
                    "path" | "image" | "logo" | "font_path" | "lut_path" | "directory"
                ) {
                    if let Value::String(path) = field {
                        visit(path)?;
                        continue;
                    }
                }
                visit_assets(field, visit)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                visit_assets(item, visit)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Bind existing relative assets to the originating document, not the new
/// project or export directory. Never write machine-specific paths in templates.
pub fn resolve_project_assets(story: &Screenplay, base: &Path) -> Result<Screenplay> {
    let mut value = serde_json::to_value(story)?;
    if let Some(Value::String(path)) = value.pointer_mut("/edit/style/font_path") {
        *path = path.trim().to_owned();
    }
    visit_assets(&mut value, &mut |path| {
        if !path.is_empty() && !Path::new(path).is_absolute() && !path.contains("://") {
            let source = base.join(&*path);
            if source.exists() {
                *path = std::path::absolute(source)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| {
                        anyhow::anyhow!("Project asset path cannot be represented as UTF-8")
                    })?;
            }
        }
        Ok(())
    })?;
    Ok(serde_json::from_value(value)?)
}

fn substitute(
    value: &mut Value,
    bindings: &BTreeMap<String, String>,
    slots: &mut BTreeSet<String>,
) -> Result<()> {
    if value.pointer("/recording/path").and_then(Value::as_str) == Some("")
        && value
            .pointer("/edit/scenes")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    {
        value["recording"].as_object_mut().unwrap().remove("path");
    }
    visit_assets(value, &mut |path| {
        let slot = path
            .strip_prefix("slot:")
            .context("Use slot:NAME for every template file")?;
        if slot.is_empty()
            || slot.len() > 64
            || !slot
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            bail!("Invalid template slot");
        }
        slots.insert(slot.to_owned());
        if let Some(binding) = bindings.get(slot) {
            path.clone_from(binding);
        }
        Ok(())
    })
}

/// Inspection does not resolve media, run commands, save a file or trigger rendering.
pub fn load(
    source: &str,
    digest: Option<&str>,
    inputs: &[String],
    output: Option<&Path>,
) -> Result<Report> {
    if https(source) && output.is_some() && digest.is_none() {
        bail!("Remote materialization requires --sha256 from a trusted source");
    }
    if output.is_none() && !inputs.is_empty() {
        bail!("--input requires -o");
    }
    let bytes = read(source)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    if digest.is_some_and(|expected| !sha256.eq_ignore_ascii_case(expected)) {
        bail!("Template SHA-256 mismatch");
    }
    let mut template: Template = serde_json::from_slice(&bytes)?;
    if template.version != 1 || template.name.trim().is_empty() || template.name.len() > 160 {
        bail!("Expected template version 1 and a short name");
    }
    let mut bindings = BTreeMap::new();
    for entry in inputs {
        let (key, path) = entry
            .split_once('=')
            .context("Expected --input NAME=FILE")?;
        if path.is_empty() || bindings.insert(key.to_owned(), path.to_owned()).is_some() {
            bail!("Missing or duplicate input {key}");
        }
    }
    let mut slots = BTreeSet::new();
    substitute(&mut template.screenplay, &bindings, &mut slots)?;
    let screenplay: Screenplay = serde_json::from_value(template.screenplay.clone())?;
    if screenplay.version != 1 {
        bail!("Unsupported screenplay version");
    }
    if let Some(path) = output {
        if bindings.keys().ne(slots.iter()) {
            bail!("Provide exactly these --input names: {slots:?}");
        }
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            bail!("Choose a .json screenplay destination");
        }
        let parent = path
            .parent()
            .filter(|s| !s.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut tmp, &template.screenplay)?;
        tmp.write_all(b"\n")?;
        tmp.persist_noclobber(path)
            .context("Publish screenplay without overwriting")?;
    }
    Ok(Report {
        name: template.name,
        sha256,
        inputs: slots,
        output: output.map(Path::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_are_explicit_and_output_is_immutable() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("source.json");
        let dest = d.path().join("story.json");
        let name = src.to_str().unwrap();
        let doc = r#"{"name":"demo","version":1,"screenplay":{"version":1,"edit":{"scenes":[{"kind":"image","duration_ms":250,"path":"slot:hero"}]}}}"#;
        std::fs::write(&src, doc).unwrap();
        let digest = load(name, None, &[], None).unwrap().sha256;
        let bindings = ["hero=example.png".into()];
        assert!(load(name, Some("bad"), &bindings, Some(&dest)).is_err());
        assert!(load(name, None, &[], Some(&dest)).is_err());
        assert!(!dest.exists());
        load(name, Some(&digest), &bindings, Some(&dest)).unwrap();
        assert!(std::fs::read_to_string(&dest)
            .unwrap()
            .contains("example.png"));
        assert!(load(name, None, &bindings, Some(&dest)).is_err());
        std::fs::write(&src, doc.replace("slot:hero", "../other.png")).unwrap();
        assert!(load(name, None, &[], None).is_err());
        assert!(load("http://example.invalid/demo", None, &[], None).is_err());
        assert!(load("https://example.invalid/demo", None, &[], Some(&dest)).is_err());
    }

    #[test]
    fn remote_scheme_and_scene_defaults() {
        assert!(https("HtTpS://example.invalid/template.json"));
        assert!(!https("http://example.invalid"));
        let mut value = serde_json::json!({
            "recording":{"path":""},
            "edit":{"scenes":[{"kind":"image","path":"slot:poster","duration_ms":250}]}
        });
        let mut slots = BTreeSet::new();
        substitute(&mut value, &BTreeMap::new(), &mut slots).unwrap();
        assert_eq!(slots, BTreeSet::from(["poster".to_string()]));
        let mut invalid = serde_json::json!({"edit":{"color":{"lut_path":"private.cube"}}});
        assert!(substitute(&mut invalid, &BTreeMap::new(), &mut slots).is_err());
    }
}
