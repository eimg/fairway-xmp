//! Read only known metadata. Project files are never sourced or executed.
use crate::{config::Result, manager::Manager, process};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path},
};
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Recipe {
    version: u8,
    web_root: String,
    front_controller: bool,
    php: String,
    extensions: Vec<String>,
    database: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed: Option<String>,
}
fn metadata(path: &Path) -> Result<Value> {
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(Value::Null);
    }
    if path.is_symlink() || !path.is_file() {
        return Err("Choose a regular project manifest.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("Project manifest exceeds 1 MiB.".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid project manifest. {e}"))
}
fn relative(root: &Path, item: &str) -> Result<std::path::PathBuf> {
    if item.is_empty()
        || item.contains(['\\', ':'])
        || item.contains('\0')
        || Path::new(item)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("A recipe must use paths within this project.".into());
    }
    let path = root
        .join(item)
        .canonicalize()
        .map_err(|_| "A recipe path is missing.")?;
    if !path.starts_with(root) {
        return Err("A recipe path points outside this project.".into());
    }
    Ok(path)
}
fn version(v: &str) -> Option<[u32; 3]> {
    let parts = v.split('.').collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut numbers = [0; 3];
    for (i, n) in parts.iter().enumerate() {
        numbers[i] = n.parse().ok()?;
    }
    Some(numbers)
}
// Recognize common Composer ranges. Leave unusual constraints to Composer.
fn accepts(installed: &str, requires: &str) -> Option<bool> {
    let current = version(installed)?;
    if requires.is_empty() || requires == "*" {
        return Some(true);
    }
    let mut any = false;
    for choice in requires.split("||") {
        let mut matches = true;
        if choice.trim().is_empty() {
            return None;
        }
        for condition in choice.split([',', ' ']).filter(|s| !s.is_empty()) {
            let number = condition.trim_start_matches(['^', '~', '>', '<', '=']);
            let op = &condition[..condition.len() - number.len()];
            if op.is_empty() && number.ends_with(".*") {
                matches &= installed.starts_with(&number[..number.len() - 1]);
                continue;
            }
            let n = version(number)?;
            matches &= match op {
                "^" if n[0] > 0 => current >= n && current[0] == n[0],
                "~" => {
                    current >= n
                        && current[0] == n[0]
                        && (number.matches('.').count() < 2 || current[1] == n[1])
                }
                ">=" => current >= n,
                ">" => current > n,
                "<" => current < n,
                "<=" => current <= n,
                "=" | "" => current == n,
                _ => return None,
            }
        }
        any |= matches;
    }
    Some(any)
}
fn inspect(manager: &Manager, path: &Path, export: bool) -> Result<Value> {
    if !path.is_absolute() || !path.is_dir() {
        return Err("Choose a project directory.".into());
    }
    let root = path.canonicalize().map_err(|e| e.to_string())?;
    let file = root.join("fairway.json");
    let composer = metadata(&root.join("composer.json"))?;
    let public = root.join("public/index.php").is_file();
    let saved = metadata(&file)?;
    let mut recipe: Recipe = if !saved.is_null() {
        serde_json::from_value(saved).map_err(|e| format!("Invalid fairway.json. {e}"))?
    } else {
        Recipe {
            version: 1,
            web_root: if public { "public" } else { "." }.into(),
            front_controller: public,
            php: composer["require"]["php"].as_str().unwrap_or("*").into(),
            extensions: vec![],
            database: if root.join("database/database.sqlite").is_file() {
                "sqlite"
            } else {
                "mysql"
            }
            .into(),
            seed: root.join("seed.sql").is_file().then(|| "seed.sql".into()),
        }
    };
    if recipe.version != 1
        || !matches!(recipe.database.as_str(), "mysql" | "sqlite" | "none")
        || recipe.php.len() > 128
        || !recipe
            .php
            .chars()
            .all(|c| c.is_ascii_digit() || ".^~<>=*, |-x".contains(c))
    {
        return Err("Check the recipe version, PHP constraint and database engine.".into());
    }
    if let Some(req) = composer["require"].as_object() {
        recipe.extensions.extend(
            req.keys()
                .filter_map(|s| s.strip_prefix("ext-").map(|e| e.to_ascii_lowercase())),
        );
    }
    recipe.extensions.sort();
    recipe.extensions.dedup();
    if recipe.extensions.iter().any(|e| {
        e.len() > 80
            || !e
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    }) {
        return Err("Invalid extension in recipe.".into());
    }
    let web = relative(&root, &recipe.web_root)?;
    if !web.is_dir() {
        return Err("Choose a folder for the web root.".into());
    }
    if let Some(seed) = &recipe.seed {
        if !seed.ends_with(".sql") || !relative(&root, seed)?.is_file() {
            return Err("Choose a project-local SQL seed file.".into());
        }
    }
    let manifest = metadata(&manager.layout.runtime.join("manifest.json"))?;
    let installed = manager.layout.php_version()?;
    let required = composer["require"]["php"].as_str().unwrap_or("*");
    let versions = manager.layout.php_versions()?;
    let compatible = |v: &str| Some(accepts(v, &recipe.php)? && accepts(v, required)?);
    let supports = versions[&installed].as_str().and_then(compatible);
    let matches: Vec<_> = versions
        .iter()
        .filter(|(_, v)| v.as_str().and_then(compatible) == Some(true))
        .map(|(k, _)| k)
        .collect();
    let missing: Vec<_> = recipe
        .extensions
        .iter()
        .filter(|e| {
            !matches!(
                e.as_str(),
                "core"
                    | "json"
                    | "date"
                    | "filter"
                    | "pcre"
                    | "reflection"
                    | "spl"
                    | "standard"
                    | "random"
                    | "session"
                    | "hash"
            ) && ![
                &manifest["extensions"],
                &manifest["platformExtensions"][std::env::consts::OS],
            ]
            .iter()
            .any(|list| {
                list.as_array()
                    .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(e)))
            })
        })
        .collect();
    if export {
        let bytes = serde_json::to_vec_pretty(&recipe).map_err(|e| e.to_string())?;
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .map_err(|e| {
                format!("Could not create fairway.json. Existing recipes are kept. {e}")
            })?;
        out.write_all(&bytes)
            .and_then(|_| out.sync_all())
            .map_err(|e| e.to_string())?;
    }
    let native_root = web.to_string_lossy();
    let url_root = if let Some(unc) = native_root.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        native_root.trim_start_matches(r"\\?\").to_string()
    };
    Ok(
        json!({"name":root.file_name().unwrap_or_default().to_string_lossy(),"path":path,"root":url_root,
        "hasRecipe":file.exists(),"recipe":recipe,"supports":supports,"matches":matches,"missing":missing,
        "composer":!composer.is_null(),"installed":root.join("vendor/autoload.php").is_file(),"env":root.join(".env").is_file(),
        "entry":web.join("index.php").is_file()||web.join("index.html").is_file()}),
    )
}
fn conflicts(manager: &mut Manager) -> Value {
    let status = manager.snapshot();
    let mut ports = status.ports.clone();
    let mut reserved = ports.values().to_vec();
    reserved.push(crate::tls::https_port());
    let mut changes = vec![];
    for (service, label, port) in [
        ("nginx", "Website", &mut ports.website),
        ("nginx", "phpMyAdmin", &mut ports.phpmyadmin),
        ("mysql", "MySQL", &mut ports.mysql),
        ("php", "PHP", &mut ports.php),
        ("mail", "Inbox", &mut ports.mail),
        ("mail", "SMTP", &mut ports.smtp),
    ] {
        if status.services.iter().any(|s| s.id == service && s.running) || process::available(*port)
        {
            continue;
        }
        if let Some(next) = port.checked_add(1).and_then(|first| {
            (first..=port.saturating_add(100))
                .find(|v| !reserved.contains(v) && process::available(*v))
        }) {
            changes.push(json!({"label":label,"old":*port,"next":next}));
            reserved.push(next);
            *port = next;
        }
    }
    json!({"ports":ports,"changes":changes,"running":manager.has_services()})
}
// Read only small, regular .env files for registered sites. Never return file contents.
fn teaching_reference(root: &Path) -> bool {
    let file = root.join(".env");
    if file.is_symlink() || !file.is_file() {
        return false;
    }
    let mut text = String::new();
    let Ok(input) = fs::File::open(file) else {
        return false;
    };
    if input.take(65536).read_to_string(&mut text).is_err() {
        return false;
    }
    text.lines()
        .filter_map(|line| line.split_once('='))
        .any(|(name, value)| {
            name.trim() == "DB_USERNAME" && value.trim().trim_matches(['\'', '"']) == "fairway"
        })
}
pub fn execute(manager: &mut Manager, req: Value) -> Result<Value> {
    match req["op"].as_str() {
        Some("inspect" | "recipe") => inspect(
            manager,
            Path::new(req["path"].as_str().unwrap_or_default()),
            req["op"] == "recipe",
        ),
        Some("teaching_projects") => {
            let projects: Vec<_> = manager
                .layout
                .registered_projects()?
                .into_iter()
                .filter(|site| {
                    teaching_reference(&site.root)
                        || (site.root.ends_with("public")
                            && site.root.parent().is_some_and(teaching_reference))
                })
                .map(|site| site.name)
                .collect();
            Ok(json!(projects))
        }
        Some("conflicts") => Ok(conflicts(manager)),
        Some("repair") => {
            let plan = conflicts(manager);
            if manager.has_services()
                || req["ports"] != plan["ports"]
                || plan["changes"] == json!([])
            {
                return Err("Stop services and check the suggested ports again.".into());
            }
            let previous = manager.ports.clone();
            manager.save_ports(
                serde_json::from_value(plan["ports"].clone()).map_err(|e| e.to_string())?,
            )?;
            if let Err(e) = manager.start_all() {
                manager
                    .save_ports(previous)
                    .map_err(|rollback| format!("{e} Restoring ports failed. {rollback}"))?;
                return Err(e);
            }
            Ok(json!({"message":"Ports updated and services started."}))
        }
        _ => crate::recovery::execute(manager, req),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composer_ranges() {
        assert_eq!(accepts("8.5.14", "^8.2"), Some(true));
        assert_eq!(accepts("8.5.14", ">=8.2 <8.5"), Some(false));
        assert_eq!(accepts("8.5.14", "8.2.* || ~8.5.2"), Some(true));
        assert_eq!(accepts("8.5.14", "dev-main"), None);
    }
    #[test]
    fn portable_paths() {
        for p in ["../home", "/Users/home", "C:\\Users", "./../root"] {
            assert!(relative(Path::new("."), p).is_err());
        }
    }
}
