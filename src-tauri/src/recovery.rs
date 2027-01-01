//! Recovery never streams into the live server. Only a locally recorded whole
//! backup can be activated, after a complete restore on another loopback port.
use crate::{
    config::{atomic_write, Layout, Result},
    durability,
    manager::Manager,
    process,
};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn metadata(layout: &Layout, name: &str) -> PathBuf {
    layout
        .data
        .join("backup-history")
        .join(format!("{name}.json"))
}
fn read(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}
fn write(path: &Path, value: &Value) -> Result<()> {
    fs::create_dir_all(path.parent().ok_or("Invalid history path.")?).map_err(err)?;
    atomic_write(path, &serde_json::to_vec(value).map_err(err)?)
}
fn digest(file: &mut File) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut bytes = [0; 65536];
    loop {
        let n = file.read(&mut bytes).map_err(err)?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    file.rewind().map_err(err)?;
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
pub fn record(
    layout: &Layout,
    path: &Path,
    reason: &str,
    scope: &str,
    expected: Option<Vec<String>>,
) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Invalid backup name.")?;
    let sha = digest(&mut File::open(path).map_err(err)?)?;
    let family = if path.extension().is_some_and(|v| v == "sql") {
        Some(crate::database::runtime_family(layout)?)
    } else {
        None
    };
    write(
        &metadata(layout, name),
        &json!({"expected":expected,"sha":sha,"scope":scope,"reason":reason,"time":now(),"family":family}),
    )
}
fn safe_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        || name.starts_with('.')
    {
        return Err("Select a completed backup.".into());
    }
    Ok(())
}
fn list(layout: &Layout) -> Result<Vec<Value>> {
    let mut entries = vec![];
    for entry in fs::read_dir(layout.data.join("backups")).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if safe_name(&name).is_err() {
            continue;
        }
        let kind = entry.file_type().map_err(err)?;
        let format = if kind.is_file() && name.ends_with(".sql") {
            "SQL"
        } else if kind.is_file() && name.ends_with(".sqlite") {
            "SQLite"
        } else if kind.is_dir() && name.starts_with("mysql-") && name.contains("-before-") {
            "Physical upgrade"
        } else {
            continue;
        };
        let info = entry.metadata().map_err(err)?;
        let meta = read(&metadata(layout, &name));
        let time = info
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default()
            .as_secs();
        entries.push(json!({"name":name,"format":format,"bytes":info.len(),"time":time,"scope":meta["scope"],"reason":meta["reason"],"family":meta["family"],"verified":meta["verified"],"restorable":meta["scope"]=="All databases" && name.starts_with("fairway-") && meta["sha"].is_string()}));
    }
    entries.sort_by_key(|v| std::cmp::Reverse(v["time"].as_u64()));
    Ok(entries)
}
fn policy(layout: &Layout) -> PathBuf {
    layout.data.join("backup-schedule.json")
}
pub fn scheduled(manager: &mut Manager) -> Result<()> {
    let mut config = read(&policy(&manager.layout));
    let days = config["days"].as_u64().unwrap_or(0);
    if !matches!(days, 1 | 7)
        || now().saturating_sub(config["last"].as_u64().unwrap_or(0)) < days * 86400
    {
        return Ok(());
    }
    if !manager.health().iter().any(|s| s.id == "mysql" && s.ready) {
        return Ok(());
    }
    let path = manager.backup_for("Scheduled", &|| false)?;
    config["last"] = json!(now());
    config["error"] = Value::Null;
    write(&policy(&manager.layout), &config)?;
    let keep = config["keep"].as_u64().unwrap_or(0);
    if keep >= 3 && Path::new(&path).is_file() {
        let mut scheduled: Vec<_> = list(&manager.layout)?
            .into_iter()
            .filter(|v| v["reason"] == "Scheduled" && v["restorable"] == true)
            .collect();
        scheduled
            .sort_by_key(|v| std::cmp::Reverse(v["name"].as_str().unwrap_or_default().to_owned()));
        for entry in scheduled.into_iter().skip(keep as usize) {
            let name = entry["name"].as_str().ok_or("Missing backup name.")?;
            let old = manager.layout.data.join("backups").join(name);
            let receipt = metadata(&manager.layout, name);
            if !old.is_symlink()
                && read(&receipt)["sha"] == digest(&mut File::open(&old).map_err(err)?)?
            {
                fs::remove_file(old).map_err(err)?;
                let _ = fs::remove_file(receipt);
            }
        }
    }
    Ok(())
}
pub fn schedule_error(layout: &Layout, message: String) {
    let mut config = read(&policy(layout));
    if config.is_object() {
        config["error"] = json!(message);
        let _ = write(&policy(layout), &config);
    }
}
fn checked(layout: &Layout, name: &str) -> Result<(File, Value)> {
    safe_name(name)?;
    let path = layout.data.join("backups").join(name);
    let meta = read(&metadata(layout, name));
    if !name.ends_with(".sql")
        || !name.starts_with("fairway-")
        || path.is_symlink()
        || !path.is_file()
        || meta["scope"] != "All databases"
    {
        return Err("Choose a full backup made by this installation.".into());
    }
    if meta["family"] != crate::database::runtime_family(layout)? {
        return Err("Use the matching MySQL family to recover this backup.".into());
    }
    let mut file = File::open(path).map_err(err)?;
    if meta["sha"] != digest(&mut file)? {
        return Err("The backup has changed. Nothing was restored.".into());
    }
    Ok((file, meta))
}
fn staging_server(live: &Layout, recovering: bool) -> Result<(PathBuf, Manager)> {
    let root = live
        .data
        .join("recovery")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).map_err(err)?;
    let layout = Layout::at(
        root.join("home"),
        root.join("profile"),
        live.runtime.clone(),
    );
    layout.initialize()?;
    if recovering {
        atomic_write(&layout.data.join("credentials"), live.secret()?.as_bytes())?;
    }
    atomic_write(&layout.data.join("isolated-restore"), b"1")?;
    let mut ports = live.ports()?;
    loop {
        let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(err)?;
        let candidate = socket.local_addr().map_err(err)?.port();
        if !ports.values().contains(&candidate) {
            ports.mysql = candidate;
            break;
        }
    }
    layout.save_ports(&ports)?;
    Ok((root, Manager::new(layout)?))
}

// Use a new password, an empty database and the ordinary project importer.
// No administrative SQL from a selected file is executed, even on the test server.
pub(crate) fn preview(
    live: &Layout,
    database: &str,
    path: &Path,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value> {
    let (root, mut stage) = staging_server(live, false)?;
    let outcome = (|| -> Result<Value> {
        stage.start("mysql")?;
        let request = |r| crate::data_browser::execute(&stage.layout, r, cancel.clone());
        if !database.eq_ignore_ascii_case("fairway") {
            request(json!({"op":"create_database","database":database}))?;
        }
        request(json!({"op":"import","database":database,"sqlFile":path,"confirmed":true}))?;
        let result = request(json!({"op":"tables","database":database}))?;
        Ok(json!({"database":database,"tables":result["tables"]}))
    })();
    stage.stop_all()?;
    fs::remove_dir_all(root).map_err(err)?;
    outcome.map_err(|e| {
        let diagnostic = e
            .lines()
            .filter(|line| !line.contains("Backup saved:"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("Test import failed on the empty server. No live databases changed. {diagnostic}")
    })
}
fn restore_stage(live: &Layout, name: &str) -> Result<(PathBuf, Value)> {
    let (input, mut meta) = checked(live, name)?;
    let (root, mut stage) = staging_server(live, true)?;
    let restore = (|| -> Result<Value> {
        stage.start("mysql")?;
        // A fresh instance starts with an empty teaching schema. Do not add it to an empty backup.
        process::sql(
            stage.database_command("mysql", true),
            "DROP DATABASE IF EXISTS fairway",
        )?;
        let mut cmd = stage.database_command("mysql", true);
        cmd.args([
            "--binary-mode",
            "--local-infile=0",
            "--default-character-set=utf8mb4",
        ]);
        crate::command_output::run_file(cmd, process::BACKUP_TIMEOUT, input)?;
        let mut cmd = stage.database_command("mysql", true);
        cmd.args(["--batch","--raw","--skip-column-names","--default-character-set=utf8mb4","-e",
            "SELECT COALESCE(JSON_ARRAYAGG(SCHEMA_NAME),JSON_ARRAY()) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('sys','mysql','performance_schema','information_schema')"]);
        let mut schemas: Vec<String> = serde_json::from_str(&process::output(cmd)?).map_err(err)?;
        schemas.sort();
        if meta["expected"].is_array() && meta["expected"] != json!(schemas) {
            return Err(
                "The recovered database list differs from the backup. The original is unchanged."
                    .into(),
            );
        }
        for schema in &schemas {
            crate::data_browser::execute(
                &stage.layout,
                json!({"op":"project_access","database":schema}),
                Default::default(),
            )?;
        }
        Ok(json!(schemas))
    })();
    stage.stop_all()?;
    let schemas = restore.inspect_err(|_| {
        let _ = fs::remove_dir_all(&root);
    })?;
    meta["verified"] = json!(now());
    meta["schemas"] = schemas;
    write(&metadata(live, name), &meta)?;
    Ok((root, meta))
}
fn journal(layout: &Layout) -> PathBuf {
    layout.data.join("restore-in-progress")
}
pub fn interrupted(layout: &Layout) -> Result<()> {
    let marker = journal(layout);
    if !marker.try_exists().map_err(err)? {
        return Ok(());
    }
    let old = fs::read_to_string(&marker).map_err(err)?;
    safe_name(&old)?;
    if !old.starts_with("previous-") {
        return Err("Invalid recovery journal. Data has been preserved.".into());
    }
    let previous = layout.data.join("recovery").join(old);
    let current = layout.data.join("mysql");
    if !current.join("mysql").is_dir() {
        if !previous.join("mysql").is_dir() {
            return Err(
                "Recovery was interrupted. Check the recovery folder before starting MySQL.".into(),
            );
        }
        if current.is_dir() {
            fs::remove_dir(&current).map_err(err)?;
        }
        durability::publish(&previous, &current)?;
    }
    fs::remove_file(marker).map_err(err)?;
    durability::sync_directory(&layout.data)
}
fn activate(layout: &Layout, root: &Path) -> Result<PathBuf> {
    switch_directories(layout, root, durability::publish)
}
fn switch_directories(
    layout: &Layout,
    root: &Path,
    publish: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<PathBuf> {
    let old = format!("previous-{:032x}", rand::random::<u128>());
    let target = layout.data.join("recovery").join(&old);
    let current = layout.data.join("mysql");
    let ready = root.join("profile/mysql");
    if current.is_symlink()
        || ready.is_symlink()
        || layout.data.join("mysql.pid").exists()
        || fs::read_to_string(layout.data.join("database-version"))
            .map_err(err)?
            .trim()
            != crate::database::runtime_family(layout)?
        || !ready.join("mysql").is_dir()
        || !current.join("mysql").is_dir()
        || !layout.data.join("database-ready").is_file()
    {
        return Err("Initialize MySQL and stop it before activating a recovery.".into());
    }
    durability::sync_tree(&ready)?;
    atomic_write(&journal(layout), old.as_bytes())?;
    durability::sync_directory(&layout.data)?;
    let result = publish(&current, &target).and_then(|_| {
        durability::sync_directory(&layout.data)?;
        publish(&ready, &current)?;
        durability::sync_directory(ready.parent().unwrap())
    });
    interrupted(layout)?;
    result?;
    Ok(target)
}
fn copy_to(layout: &Layout, name: &str, folder: &Path) -> Result<()> {
    safe_name(name)?;
    let source = layout.data.join("backups").join(name);
    if !folder.is_absolute()
        || !folder.is_dir()
        || source.is_symlink()
        || !source.is_file()
        || !(name.ends_with(".sql") || name.ends_with(".sqlite"))
    {
        return Err("Choose a completed SQL or SQLite backup and an existing folder.".into());
    }
    let target = folder.join(name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut input = File::open(source).map_err(err)?;
    let mut output = options
        .open(&target)
        .map_err(|e| format!("Could not create a copy. Existing files are kept. {e}"))?;
    let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if let Err(e) = result {
        let _ = fs::remove_file(&target);
        return Err(err(e));
    }
    durability::sync_directory(folder)
}
pub fn execute(manager: &mut Manager, req: Value) -> Result<Value> {
    let layout = &manager.layout;
    let name = req["name"].as_str().unwrap_or_default();
    match req["op"].as_str() {
        Some("copy") => {
            copy_to(
                layout,
                name,
                Path::new(req["folder"].as_str().unwrap_or_default()),
            )?;
            Ok(json!({"message":"Backup copied. Keep the copy private."}))
        }
        Some("history") => Ok(json!({"entries":list(layout)?,"schedule":read(&policy(layout))})),
        Some("schedule") => {
            let days = req["days"].as_u64().ok_or("Select backup interval.")?;
            let keep = req["keep"].as_u64().ok_or("Choose retention.")?;
            if !matches!(days, 0 | 1 | 7) || !matches!(keep, 0 | 3 | 7 | 14 | 30) {
                return Err("Unsupported backup policy.".into());
            }
            write(
                &policy(layout),
                &json!({"days":days,"keep":keep,"last":read(&policy(layout))["last"]}),
            )?;
            Ok(json!({"message":"Schedule saved."}))
        }
        Some("verify" | "restore") => {
            let activate_now = req["op"] == "restore";
            if activate_now
                && (req["confirm"] != name
                    || manager.has_services()
                    || !layout.data.join("database-ready").is_file()
                    || layout.data.join("mysql.pid").exists())
            {
                return Err(
                    "Stop all services and confirm the backup filename before restoring.".into(),
                );
            }
            if activate_now && !checked(layout, name)?.1["verified"].is_number() {
                return Err("Verify the full backup first.".into());
            }
            let (root, meta) = restore_stage(layout, name)?;
            let mut result = if activate_now {
                let previous = activate(layout, &root).inspect_err(|_| {
                    if !journal(layout).exists() && layout.data.join("mysql/mysql").is_dir() {
                        let _ = fs::remove_dir_all(&root);
                    }
                })?;
                json!({"message":format!("Recovered. Start MySQL to use the restored data. Previous data kept in {}",previous.display()),"schemas":meta["schemas"]})
            } else {
                json!({"message":"Verified on a separate MySQL instance.","schemas":meta["schemas"]})
            };
            // This directory was freshly created for this operation and its server has stopped.
            if let Err(e) = fs::remove_dir_all(&root) {
                result["message"] = json!(format!(
                    "{} Remove unused staging files in {} after quitting. {e}",
                    result["message"].as_str().unwrap_or_default(),
                    root.display()
                ));
            }
            Ok(result)
        }
        _ => Err("Unknown recovery action.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Layout {
        let root = std::env::temp_dir().join(format!("recovery-{:032x}", rand::random::<u128>()));
        let layout = Layout::at(root.join("home"), root.join("data"), root.join("runtime"));
        layout.initialize().unwrap();
        fs::create_dir_all(&layout.runtime).unwrap();
        fs::write(
            layout.runtime.join("manifest.json"),
            br#"{"mysql":"9.7.1"}"#,
        )
        .unwrap();
        layout
    }
    #[test]
    fn no_space_during_activation_returns_the_original_database() {
        let layout = fixture();
        let staged = layout.data.join("recovery/staged");
        let original = layout.data.join("mysql/mysql");
        fs::create_dir_all(&original).unwrap();
        fs::write(original.join("proof"), "original").unwrap();
        fs::create_dir_all(staged.join("profile/mysql/mysql")).unwrap();
        for marker in ["database-ready", "database-version"] {
            fs::write(layout.data.join(marker), "9.7").unwrap();
        }
        let result = switch_directories(&layout, &staged, |from, to| {
            if from.starts_with(&staged) {
                return Err("No space left on device".into());
            }
            durability::publish(from, to)
        });
        assert!(result.unwrap_err().contains("No space"));
        assert!(!journal(&layout).exists());
        assert_eq!(
            fs::read_to_string(original.join("proof")).unwrap(),
            "original"
        );
        fs::remove_dir_all(layout.data.parent().unwrap()).unwrap();
    }
    #[test]
    fn interrupted_move_restores_original_when_new_server_is_absent() {
        let l = fixture();
        let old = l.data.join("recovery/previous-test/mysql");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("proof"), "original").unwrap();
        fs::write(journal(&l), "previous-test").unwrap();
        interrupted(&l).unwrap();
        interrupted(&l).unwrap();
        assert_eq!(
            fs::read_to_string(l.data.join("mysql/mysql/proof")).unwrap(),
            "original"
        );
        fs::remove_dir_all(l.data.parent().unwrap()).unwrap();
    }
    #[test]
    fn verify_rejects_corruption_and_mismatched_versions_and_copy_never_overwrites() {
        let l = fixture();
        let name = "fairway-abc.sql";
        let dump = l.data.join("backups").join(name);
        fs::write(&dump, "SELECT 1").unwrap();
        record(&l, &dump, "Manual", "All databases", Some(vec![])).unwrap();
        assert!(checked(&l, name).is_ok());
        assert!(checked(&l, "../fairway-abc.sql").is_err());
        copy_to(&l, name, &l.data).unwrap();
        fs::write(&dump, "SELECT 2").unwrap();
        assert!(copy_to(&l, name, &l.data).is_err());
        assert_eq!(fs::read_to_string(l.data.join(name)).unwrap(), "SELECT 1");
        assert!(checked(&l, name).unwrap_err().contains("changed"));
        fs::write(l.runtime.join("manifest.json"), br#"{"mysql":"8.4.7"}"#).unwrap();
        assert!(checked(&l, name).unwrap_err().contains("matching"));
        fs::remove_dir_all(l.data.parent().unwrap()).unwrap();
    }
}
