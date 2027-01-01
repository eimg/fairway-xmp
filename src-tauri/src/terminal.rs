//! Two local PTYs, independent of the service manager. Output is drained in bounded
//! batches: a hidden/throttled WebView applies backpressure rather than growing
//! an unbounded IPC event queue. Output is never persisted; macOS optionally
//! saves bounded shell command history in an app-owned private file.
use crate::config::{Layout, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::time::Duration;
use std::{
    collections::{HashSet, VecDeque},
    io::{Read, Write},
    sync::{Arc, Condvar, Mutex},
};

const BUFFER_LIMIT: usize = 256 * 1024;
const READ_LIMIT: usize = 32 * 1024;
const INPUT_LIMIT: usize = 4096;

#[derive(Default)]
pub struct Terminals(Mutex<Workspace>);

#[derive(Default)]
struct Workspace {
    id: Option<String>,
    sessions: [Option<Arc<Session>>; 2],
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRequest {
    pub id: String,
    pub workspace: String,
    pub slot: usize,
    pub cols: u16,
    pub rows: u16,
    pub folder: Option<String>,
    #[serde(default)]
    pub remember_history: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalContext {
    default_directory: String,
    folders: Vec<String>,
    sites: Vec<SiteFolder>,
    history_supported: bool,
}

#[derive(Serialize)]
struct SiteFolder {
    folder: String,
    label: String,
}

struct Session {
    id: String,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Option<Box<dyn Child + Send + Sync>>>,
    output: Arc<Output>,
    #[cfg(windows)]
    job: Job,
}

#[derive(Default)]
struct Output {
    state: Mutex<OutputState>,
    drained: Condvar,
    readable: Condvar,
}

#[derive(Default)]
struct OutputState {
    bytes: VecDeque<u8>,
    eof: bool,
    stopped: bool,
    error: Option<String>,
    directory: DirectoryTracker,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    shell: &'static str,
    directory: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutput {
    data: Vec<u8>,
    exited: bool,
    exit_code: Option<u32>,
    error: Option<String>,
}

fn size(cols: u16, rows: u16) -> Result<PtySize> {
    if !(2..=500).contains(&cols) || !(1..=300).contains(&rows) {
        return Err("Terminal size is out of range.".into());
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

/// Separate launchers work even when persistent PATH integration is disabled.
/// Config regeneration updates these too, so a PHP switch applies to the next command.
pub fn prepare_tools(layout: &Layout) -> Result<std::path::PathBuf> {
    let mut tools = layout.clone();
    tools.bin = layout.data.join("terminal-bin");
    std::fs::create_dir_all(&tools.bin).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    crate::integration::write_unix_launchers(&tools)?;
    #[cfg(windows)]
    crate::integration::write_windows_launchers(&tools)?;
    Ok(tools.bin)
}

fn directory(layout: &Layout, folder: Option<&str>) -> Result<std::path::PathBuf> {
    use std::path::{Component, Path};
    // Site tokens resolve only persisted registrations, never arbitrary IPC paths.
    if let Some(token) = folder {
        let selection = token
            .strip_prefix("site:")
            .map(|domain| (domain, false))
            .or_else(|| {
                token
                    .strip_prefix("site-parent:")
                    .map(|domain| (domain, true))
            });
        if let Some((domain, parent)) = selection {
            let site = layout
                .registered_projects()?
                .into_iter()
                .find(|site| site.domain == domain)
                .ok_or("This site is no longer registered.")?;
            let root = std::fs::canonicalize(&site.root)
                .map_err(|_| "The site's web root folder is no longer available.".to_string())?;
            if !root.is_dir() {
                return Err("The site's web root is not a folder.".into());
            }
            let path = if parent {
                if site
                    .root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_none_or(|name| !name.eq_ignore_ascii_case("public"))
                {
                    return Err("Choose the web root for this site.".into());
                }
                let parent = site
                    .root
                    .parent()
                    .ok_or("The application folder is unavailable.")?;
                std::fs::canonicalize(parent).map_err(|e| e.to_string())?
            } else {
                root
            };
            return shell_directory(path);
        }
    }
    let root = std::fs::canonicalize(&layout.www).map_err(|e| e.to_string())?;
    let Some(folder) = folder else {
        return shell_directory(root);
    };
    let mut parts = Path::new(folder).components();
    if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
        return Err("Choose a folder directly inside the default folder.".into());
    }
    let path = std::fs::canonicalize(root.join(folder))
        .map_err(|_| "This folder is no longer available. Refresh the folder list.".to_string())?;
    if !path.starts_with(&root) || !path.is_dir() {
        return Err("Choose a folder inside the default folder.".into());
    }
    shell_directory(path)
}

fn shell_directory(path: std::path::PathBuf) -> Result<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next() {
            match prefix.kind() {
                Prefix::VerbatimDisk(drive) => {
                    // canonicalize returns \\?\ drive paths. cmd interprets
                    // these as UNC and silently falls back to C:\Windows.
                    let mut local = std::path::PathBuf::from(format!("{}:\\", drive as char));
                    for component in components {
                        if !matches!(component, Component::RootDir) {
                            local.push(component.as_os_str());
                        }
                    }
                    return Ok(local);
                }
                Prefix::UNC(..)
                | Prefix::VerbatimUNC(..)
                | Prefix::DeviceNS(..)
                | Prefix::Verbatim(..) => {
                    return Err("Windows Command Prompt requires a folder on a local drive.".into());
                }
                _ => (),
            }
        }
    }
    Ok(path)
}

pub fn context(layout: &Layout) -> Result<TerminalContext> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(&layout.www).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if let Some(name) = entry.file_name().to_str() {
            if directory(layout, Some(name)).is_ok() {
                folders.push(name.to_string());
            }
        }
    }
    folders.sort();
    let mut sites = Vec::new();
    for site in layout.registered_projects()? {
        for (prefix, label) in [("site", "web root"), ("site-parent", "app folder")] {
            let folder = format!("{prefix}:{}", site.domain);
            if directory(layout, Some(&folder)).is_ok() {
                sites.push(SiteFolder {
                    folder,
                    label: format!("{} — {label}", site.name),
                });
            }
        }
    }
    Ok(TerminalContext {
        default_directory: directory(layout, None)?.to_string_lossy().into_owned(),
        folders,
        sites,
        history_supported: cfg!(target_os = "macos"),
    })
}

#[cfg(target_os = "macos")]
fn prepare_history(layout: &Layout, remember: bool) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let root = layout.data.join("terminal-shell");
    let config = root.join(if remember { "history" } else { "private" });
    std::fs::create_dir_all(&config).map_err(|e| e.to_string())?;
    for path in [&root, &config] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let history = root.join("commands");
    if remember {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&history)
            .map_err(|e| e.to_string())?;
        crate::config::private_file(&history)?;
    }
    let mut settings = if remember {
        format!("HISTFILE={}\nHISTSIZE=1000\nSAVEHIST=1000\nsetopt HIST_IGNORE_SPACE HIST_SAVE_NO_DUPS SHARE_HISTORY HIST_FCNTL_LOCK\n",
            crate::integration::shell_quote(&history.to_string_lossy()))
    } else {
        "HISTFILE=''\nHISTSIZE=1000\nSAVEHIST=0\n".into()
    };
    settings.push_str("PROMPT='%F{green}➜%f  %B%1/%b '\nRPROMPT=''\nPROMPT_EOL_MARK=''\n");
    settings.push_str(&crate::node_tools::shell_init(layout, "zsh"));
    crate::config::atomic_write(&config.join(".zshrc"), settings.as_bytes())?;
    crate::config::private_file(&config.join(".zshrc"))?;
    Ok(config)
}

fn tools_path(
    layout: &Layout,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<std::ffi::OsString> {
    let bin = prepare_tools(layout)?;
    let mut paths = vec![bin, layout.data.join("composer/vendor/bin")];
    if let Some((_, path)) = environment
        .iter()
        .find(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case("PATH"))
    {
        paths.extend(std::env::split_paths(path));
    }
    #[cfg(unix)]
    paths.extend([
        layout.home.join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/opt/homebrew/sbin".into(),
        "/usr/local/bin".into(),
        "/usr/local/sbin".into(),
        "/usr/bin".into(),
        "/bin".into(),
        "/usr/sbin".into(),
        "/sbin".into(),
    ]);
    let mut seen = HashSet::new();
    paths.retain(|path| !path.as_os_str().is_empty() && seen.insert(path.clone()));
    std::env::join_paths(paths).map_err(|e| e.to_string())
}

/// Construct a native launch with no shell commands or environment overrides.
#[cfg(any(target_os = "macos", windows))]
fn external_command(directory: &std::path::Path) -> std::process::Command {
    #[cfg(target_os = "macos")]
    {
        let mut command = crate::process::command("/usr/bin/open");
        command.args(["-a", "Terminal"]).arg(directory);
        command
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let executable = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:\\Windows".into())
            // CMD also parses its executable name; forward slashes accepted
            // by CreateProcessW make CMD reject the launch before startup.
            .join("System32")
            .join("cmd.exe");
        let mut command = std::process::Command::new(executable);
        command.current_dir(directory).creation_flags(0x00000010);
        command
    }
}

/// Open the system terminal at a folder, using its normal shell and environment.
pub fn open_external(directory: &std::path::Path) -> Result<()> {
    #[cfg(windows)]
    if !local_windows_directory(&directory.to_string_lossy()) {
        return Err("Choose a local drive folder for the external terminal.".into());
    }
    if !directory.is_absolute() || !directory.is_dir() {
        return Err("The terminal's current folder is no longer available.".into());
    }
    let directory = shell_directory(std::fs::canonicalize(directory).map_err(|e| e.to_string())?)?;
    #[cfg(target_os = "macos")]
    {
        crate::process::output(external_command(&directory))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        external_command(&directory)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = directory;
        Err("Open your preferred terminal in this folder.".into())
    }
}

fn shell(layout: &Layout, request: &StartRequest) -> Result<CommandBuilder> {
    if !layout.php_exe("php")?.is_file() || !layout.runtime.join("composer.phar").is_file() {
        return Err(
            "Runtime files are missing. Reinstall Fairway XMP to restore PHP and Composer.".into(),
        );
    }
    #[cfg(any(target_os = "macos", windows))]
    let environment = crate::shell_environment::load(layout)?;
    #[cfg(not(any(target_os = "macos", windows)))]
    let environment: Vec<_> = std::env::vars_os().collect();
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = CommandBuilder::new("/bin/zsh");
        // User exports were imported above. The PTY keeps an app-owned
        // configuration so personal prompts/history/hooks cannot replace ours.
        c.args(["-d", "-i"]);
        c
    };
    #[cfg(windows)]
    let mut command = {
        let executable = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("System32")
            .join("cmd.exe");
        let mut c = CommandBuilder::new(executable);
        // Keep the fixed command as separate words: CommandBuilder quotes
        // arguments with spaces using CRT rules, which differ from cmd /K.
        c.args(["/D", "/Q", "/K", "chcp", "65001>nul"]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut c = CommandBuilder::new("/bin/sh");
        c.arg("-i");
        c
    };
    #[cfg(any(target_os = "macos", windows))]
    {
        command.env_clear();
        for (name, value) in &environment {
            if crate::shell_environment::is_tool_variable(name) {
                command.env(name, value);
            }
        }
    }
    #[cfg(target_os = "macos")]
    command.env(
        "ZDOTDIR",
        prepare_history(layout, request.remember_history)?,
    );
    #[cfg(windows)]
    {
        let node_env = crate::node_tools::terminal_environment(layout)?;
        let mut paths: Vec<std::path::PathBuf> = Vec::new();
        for (name, value) in node_env {
            if name == "FAIRWAY_NODE_BIN" {
                paths.push(value.into());
            } else {
                command.env(name, value);
            }
        }
        paths.extend(std::env::split_paths(&tools_path(layout, &environment)?));
        command.env(
            "PATH",
            std::env::join_paths(paths).map_err(|e| e.to_string())?,
        );
    }
    #[cfg(not(windows))]
    command.env("PATH", tools_path(layout, &environment)?);
    #[cfg(windows)]
    // CMD expands $P on every prompt. Its full current path is the native
    // equivalent of zsh's folder name; no startup script or cd hook is needed.
    command.env("PROMPT", "$E]9;9;$P$E\\$E[32m➜$E[0m  $P ");
    #[cfg(all(unix, not(target_os = "macos")))]
    command.env("PS1", "> ");
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "Fairway XMP");
    // The imported environment supplies the user's tools, while the PTY keeps
    // Fairway's runtime ordering and its own working directory/history.
    #[cfg(unix)]
    {
        command.env_remove("ENV");
        command.env("HOME", &layout.home);
    }
    command.cwd(directory(layout, request.folder.as_deref())?);
    Ok(command)
}

impl Terminals {
    pub fn start(&self, layout: &Layout, request: StartRequest) -> Result<TerminalInfo> {
        let valid_id = |id: &str| {
            !id.is_empty()
                && id.len() <= 80
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        if !valid_id(&request.id) || !valid_id(&request.workspace) || request.slot >= 2 {
            return Err("Invalid terminal session.".into());
        }
        let dimensions = size(request.cols, request.rows)?;
        let starting_directory = directory(layout, request.folder.as_deref())?;
        let command = shell(layout, &request)?;
        let mut workspace = self.0.lock().map_err(|_| "Terminal is unavailable.")?;
        // A renderer reload replaces its old workspace. Tabs share an owner;
        // stale per-session requests can never close a replacement tab.
        if workspace.id.as_deref() != Some(&request.workspace) {
            for previous in workspace.sessions.iter_mut().filter_map(Option::take) {
                previous.stop();
            }
            workspace.id = Some(request.workspace.clone());
        }
        if workspace
            .sessions
            .iter()
            .flatten()
            .any(|s| s.id == request.id)
        {
            return Err("This terminal session already exists.".into());
        }
        if let Some(previous) = workspace.sessions[request.slot].take() {
            previous.stop();
        }
        let pair = native_pty_system()
            .openpty(dimensions)
            .map_err(|e| e.to_string())?;
        let output = Arc::new(Output {
            state: Mutex::new(OutputState {
                directory: DirectoryTracker {
                    current: Some(starting_directory.clone()),
                    ..DirectoryTracker::default()
                },
                ..OutputState::default()
            }),
            drained: Condvar::new(),
            readable: Condvar::new(),
        });
        #[cfg(unix)]
        let reader: Box<dyn Read + Send> = {
            use std::os::fd::BorrowedFd;
            let fd = pair.master.as_raw_fd().ok_or("Cannot read the terminal.")?;
            let owned = unsafe { BorrowedFd::borrow_raw(fd) }
                .try_clone_to_owned()
                .map_err(|e| e.to_string())?;
            Box::new(StoppableReader {
                file: owned.into(),
                output: output.clone(),
            })
        };
        #[cfg(windows)]
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|e| format!("Could not start terminal: {e}"))?;
        drop(pair.slave);
        #[cfg(windows)]
        let job = match Job::new(child.as_raw_handle()) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        #[cfg(not(windows))]
        let _ = &mut child;
        let session = Arc::new(Session {
            id: request.id,
            master: Mutex::new(Some(pair.master)),
            writer: Mutex::new(writer),
            child: Mutex::new(Some(child)),
            output: output.clone(),
            #[cfg(windows)]
            job,
        });
        if let Err(error) = std::thread::Builder::new()
            .name("fairway-terminal-output".into())
            .spawn(move || read_output(reader, output))
        {
            session.stop();
            return Err(error.to_string());
        }
        workspace.sessions[request.slot] = Some(session);
        Ok(TerminalInfo {
            shell: if cfg!(windows) {
                "Command Prompt"
            } else if cfg!(target_os = "macos") {
                "zsh"
            } else {
                "sh"
            },
            directory: starting_directory.to_string_lossy().into(),
        })
    }

    fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.0
            .lock()
            .map_err(|_| "Terminal is unavailable.")?
            .sessions
            .iter()
            .flatten()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| "Terminal session has ended. Start a new session.".into())
    }

    pub fn current_directory(&self, id: &str) -> Result<std::path::PathBuf> {
        let session = self.session(id)?;
        #[cfg(unix)]
        let pid = session
            .child
            .lock()
            .map_err(|_| "Terminal process is unavailable.")?
            .as_ref()
            .and_then(|child| child.process_id())
            .ok_or("Terminal process has ended.")?;
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStringExt;
            let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
            let size = std::mem::size_of::<libc::proc_vnodepathinfo>();
            let result = unsafe {
                libc::proc_pidinfo(
                    pid as i32,
                    libc::PROC_PIDVNODEPATHINFO,
                    0,
                    info.as_mut_ptr().cast(),
                    size as i32,
                )
            };
            if result != size as i32 {
                return Err("Could not read this terminal's current folder.".into());
            }
            let info = unsafe { info.assume_init() };
            let bytes: Vec<u8> = info
                .pvi_cdir
                .vip_path
                .iter()
                .flatten()
                .map(|byte| *byte as u8)
                .take_while(|byte| *byte != 0)
                .collect();
            if bytes.is_empty() {
                return Err("The terminal's current folder is unavailable.".into());
            }
            Ok(std::ffi::OsString::from_vec(bytes).into())
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::fs::read_link(format!("/proc/{pid}/cwd")).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            let directory = session
                .output
                .state
                .lock()
                .map_err(|_| "Terminal output is unavailable.")?
                .directory
                .current
                .clone();
            directory.ok_or_else(|| "The terminal's current folder is unavailable.".into())
        }
    }

    // A single outstanding read sleeps off the UI thread. The timeout also
    // checks for a dead Windows process whose PTY has not reported EOF.
    pub fn wait_read(&self, id: &str) -> Result<TerminalOutput> {
        let session = self.session(id)?;
        let output = &session.output;
        let guard = output
            .state
            .lock()
            .map_err(|_| "Terminal output is unavailable.")?;
        let (guard, _) = output
            .readable
            .wait_timeout_while(guard, std::time::Duration::from_secs(3), |s| {
                s.bytes.is_empty() && !s.eof && !s.stopped && s.error.is_none()
            })
            .map_err(|_| "Terminal output is unavailable.")?;
        drop(guard);
        Self::drain_session(&session)
    }

    pub fn read(&self, id: &str) -> Result<TerminalOutput> {
        let session = self.session(id)?;
        Self::drain_session(&session)
    }

    fn drain_session(session: &Session) -> Result<TerminalOutput> {
        let status = session
            .child
            .lock()
            .map_err(|_| "Terminal process is unavailable.")?
            .as_mut()
            .ok_or("Terminal process has ended.")?
            .try_wait()
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        if status.is_some() {
            session.finish_console();
        }
        let mut output = session
            .output
            .state
            .lock()
            .map_err(|_| "Terminal output is unavailable.")?;
        let count = output.bytes.len().min(READ_LIMIT);
        let data = output.bytes.drain(..count).collect();
        session.output.drained.notify_all();
        Ok(TerminalOutput {
            data,
            exited: output.eof && output.bytes.is_empty() && status.is_some(),
            exit_code: status.map(|s| s.exit_code()),
            error: output.error.clone(),
        })
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        if data.len() > INPUT_LIMIT {
            return Err("Terminal input is too large.".into());
        }
        let session = self.session(id)?;
        let mut writer = session
            .writer
            .lock()
            .map_err(|_| "Terminal input is unavailable.")?;
        writer
            .write_all(data.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|e| e.to_string())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let dimensions = size(cols, rows)?;
        self.session(id)?
            .master
            .lock()
            .map_err(|_| "Terminal is unavailable.")?
            .as_ref()
            .ok_or("Terminal session has ended.")?
            .resize(dimensions)
            .map_err(|e| e.to_string())
    }

    pub fn close(&self, id: &str) {
        if let Ok(mut workspace) = self.0.lock() {
            for slot in &mut workspace.sessions {
                if slot.as_ref().is_some_and(|s| s.id == id) {
                    if let Some(session) = slot.take() {
                        session.stop();
                    }
                }
            }
        }
    }

    pub fn close_all(&self) {
        if let Ok(mut workspace) = self.0.lock() {
            for session in workspace.sessions.iter_mut().filter_map(Option::take) {
                session.stop();
            }
            workspace.id = None;
        }
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        self.close_all();
    }
}

impl Session {
    #[cfg(windows)]
    fn finish_console(&self) {
        if let Ok(mut master) = self.master.lock() {
            if let Some(master) = master.take() {
                self.job.terminate();
                // ConPTY keeps stdout open after cmd exits. Closing it flushes
                // final output and produces EOF. ClosePseudoConsole can block
                // while output drains, so keep it off the IPC/UI thread.
                std::thread::spawn(move || drop(master));
            }
        }
    }

    fn stop(&self) {
        if let Ok(mut output) = self.output.state.lock() {
            output.stopped = true;
        }
        self.output.drained.notify_all();
        self.output.readable.notify_all();
        // Signal only groups attached to this PTY. This also interrupts the
        // foreground command when the shell has put it in its own job group.
        #[cfg(unix)]
        {
            let shell_pid = self
                .child
                .lock()
                .ok()
                .and_then(|child| child.as_ref().and_then(|child| child.process_id()));
            if let Ok(master) = self.master.lock() {
                if let Some(master) = master.as_ref() {
                    if let Some(group) = master.process_group_leader() {
                        unsafe {
                            libc::kill(-group, libc::SIGHUP);
                        }
                        if Some(group as u32) != shell_pid {
                            // Keep the shell/session leader alive until its attached
                            // foreground job is gone. Once the leader exits, the OS
                            // can detach the PTY before we can identify that group.
                            std::thread::sleep(Duration::from_millis(50));
                            if let Some(group) = master.process_group_leader() {
                                if Some(group as u32) != shell_pid {
                                    unsafe {
                                        libc::kill(-group, libc::SIGKILL);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            // Older ConPTY versions can deadlock on teardown while waiting
            // for their initial cursor query. Ending a session must complete
            // that handshake even if its renderer never attached.
            if let Ok(mut writer) = self.writer.lock() {
                let _ = writer.write_all(b"\x1b[1;1R");
                let _ = writer.flush();
            }
            self.finish_console();
        }
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                    #[cfg(unix)]
                    {
                        for _ in 0..5 {
                            std::thread::sleep(Duration::from_millis(20));
                            if child.try_wait().ok().flatten().is_some() {
                                break;
                            }
                        }
                        // The unreaped child still owns this PID.
                        if child.try_wait().ok().flatten().is_none() {
                            if let Some(pid) = child.process_id() {
                                unsafe {
                                    libc::kill(pid as i32, libc::SIGKILL);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Reap on a separate thread; neither app shutdown nor a restart waits
        // indefinitely for an uncooperative shell. Dropping the master after
        // this method closes the controlling terminal and hangs up its jobs.
    }
}

// Poll an owned descriptor so ending the session also stops its reader even
// when a deliberately detached descendant retains a slave descriptor.
#[cfg(unix)]
struct StoppableReader {
    file: std::fs::File,
    output: Arc<Output>,
}
#[cfg(unix)]
impl Read for StoppableReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        loop {
            if self.output.state.lock().unwrap().stopped {
                return Ok(0);
            }
            let mut descriptor = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut descriptor, 1, 100) };
            if ready > 0 {
                return self.file.read(buffer);
            }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Normal shells are already dead after kill; wait in the background to
        // avoid zombies without retaining the PTY handles.
        if let Ok(child) = self.child.get_mut() {
            if let Some(mut child) = child.take() {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

/// Track CMD's OSC 9;9 working-directory reports across arbitrary read boundaries.
/// This metadata never changes the shell or treats terminal output as a command.
#[derive(Default)]
struct DirectoryTracker {
    current: Option<std::path::PathBuf>,
    sequence: Vec<u8>,
    in_osc: bool,
    escape: bool,
}

// Validate untrusted CMD metadata lexically, before any filesystem operation.
// Only ordinary drive-absolute paths are allowed; UNC, device and drive-relative
// paths must never reach is_dir/canonicalize (which can contact a remote host).
fn local_windows_directory(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
        && !path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '?' | '*'))
        && !path[2..].contains(':')
}

impl DirectoryTracker {
    fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if !self.in_osc {
                if self.escape && byte == b']' {
                    self.in_osc = true;
                    self.sequence.clear();
                    self.escape = false;
                } else {
                    self.escape = byte == 0x1b;
                }
                continue;
            }
            if byte == 7 || (self.escape && byte == b'\\') {
                if self.escape {
                    self.sequence.pop();
                }
                if let Some(path) = self
                    .sequence
                    .strip_prefix(b"9;9;")
                    .and_then(|path| std::str::from_utf8(path).ok())
                {
                    let path = path.trim_matches('"');
                    if local_windows_directory(path) {
                        self.current = Some(path.into());
                    }
                }
                self.in_osc = false;
                self.escape = false;
                self.sequence.clear();
            } else if self.sequence.len() >= 4096 {
                self.in_osc = false;
                self.escape = false;
                self.sequence.clear();
            } else {
                self.sequence.push(byte);
                self.escape = byte == 0x1b;
            }
        }
    }
}

fn read_output(mut reader: Box<dyn Read + Send>, output: Arc<Output>) {
    let mut bytes = [0u8; 8192];
    loop {
        match reader.read(&mut bytes) {
            Ok(0) => break,
            Ok(count) => {
                let state = output.state.lock().unwrap();
                let mut state = output
                    .drained
                    .wait_while(state, |s| {
                        !s.stopped && s.bytes.len() + count > BUFFER_LIMIT
                    })
                    .unwrap();
                if state.stopped {
                    // Keep draining Windows' pipe until ClosePseudoConsole
                    // completes; otherwise shutdown can deadlock on output.
                    #[cfg(windows)]
                    continue;
                    #[cfg(not(windows))]
                    break;
                }
                state.directory.feed(&bytes[..count]);
                state.bytes.extend(&bytes[..count]);
                output.readable.notify_one();
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            #[cfg(unix)]
            Err(e) if e.raw_os_error() == Some(libc::EIO) => break, // PTY slave closed.
            Err(e) => {
                output.state.lock().unwrap().error = Some(e.to_string());
                break;
            }
        }
    }
    output.state.lock().unwrap().eof = true;
    output.readable.notify_all();
}

#[cfg(windows)]
struct Job(isize);
#[cfg(windows)]
impl Job {
    fn new(process: Option<std::os::windows::io::RawHandle>) -> Result<Self> {
        use windows_sys::Win32::{Foundation::CloseHandle, System::JobObjects::*};
        unsafe {
            let process = process.ok_or("Cannot track the terminal process.")?;
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as _,
                std::mem::size_of_val(&info) as u32,
            ) == 0
                || AssignProcessToJobObject(handle, process as _) == 0
            {
                let error = std::io::Error::last_os_error().to_string();
                CloseHandle(handle);
                return Err(error);
            }
            Ok(Self(handle as isize))
        }
    }
    fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0 as _, 1);
        }
    }
}
#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    struct Fixture {
        root: std::path::PathBuf,
        layout: Layout,
        terminals: Terminals,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "fairway-terminal-{}-{} with ' spaces 日本",
                std::process::id(),
                rand::random::<u64>()
            ));
            let layout = Layout::at(root.join("home"), root.join("data"), root.join("runtime"));
            fs::create_dir_all(&layout.runtime).unwrap();
            fs::write(
                layout.runtime.join("manifest.json"),
                br#"{"php":"8.5.11","phpVersions":{"8.4":"8.4.26","8.5":"8.5.11"}}"#,
            )
            .unwrap();
            layout.initialize().unwrap();
            layout
                .write_configs(&crate::config::Ports::default())
                .unwrap();
            let php = layout.php_exe("php").unwrap();
            fs::create_dir_all(php.parent().unwrap()).unwrap();
            fs::write(php, b"").unwrap();
            fs::write(layout.runtime.join("composer.phar"), b"").unwrap();
            Self {
                root,
                layout,
                terminals: Terminals::default(),
            }
        }
        fn start(&self, id: &str) {
            self.terminals
                .start(&self.layout, Self::request(id))
                .unwrap();
        }
        fn request(id: &str) -> StartRequest {
            StartRequest {
                id: id.into(),
                workspace: "test-workspace".into(),
                slot: 0,
                cols: 80,
                rows: 24,
                folder: None,
                remember_history: true,
            }
        }
        fn until(&self, id: &str, expected: &str) -> String {
            let deadline = Instant::now() + std::time::Duration::from_secs(8);
            let mut bytes = Vec::new();
            #[cfg(windows)]
            let mut cursor_queries = 0;
            while Instant::now() < deadline {
                bytes.extend(self.terminals.read(id).unwrap().data);
                #[cfg(windows)]
                {
                    // ConPTY waits for the terminal emulator's initial cursor
                    // position. xterm replies in the app; this headless fixture
                    // must supply the same VT response before cmd can start.
                    let queries = bytes.windows(4).filter(|part| *part == b"\x1b[6n").count();
                    for _ in cursor_queries..queries {
                        self.terminals.write(id, "\x1b[1;1R").unwrap();
                    }
                    cursor_queries = queries;
                }
                let text = String::from_utf8_lossy(&bytes);
                if text.contains(expected) {
                    return text.into_owned();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!(
                "Missing {expected:?} in {}",
                String::from_utf8_lossy(&bytes)
            );
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.terminals.close_all();
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn directory_reports_handle_split_sequences_and_bounded_untrusted_output() {
        let mut tracker = DirectoryTracker::default();
        for byte in b"\x1b]9;9;\"C:\\Student project\"\x1b\\" {
            tracker.feed(&[*byte]);
        }
        assert_eq!(
            tracker.current,
            Some(std::path::PathBuf::from(r"C:\Student project"))
        );
        tracker.feed(b"\x1b]0;window title\x07");
        assert_eq!(
            tracker.current,
            Some(std::path::PathBuf::from(r"C:\Student project"))
        );
        tracker.feed(b"\x1b]9;9;");
        tracker.feed(&vec![b'x'; 10000]);
        assert!(tracker.sequence.len() <= 4096);
        tracker.feed(b"\x1b]9;9;C:\\new folder\x07");
        assert_eq!(
            tracker.current,
            Some(std::path::PathBuf::from(r"C:\new folder"))
        );
        for invalid in [
            r"\\server\share",
            "//server/share",
            r"\\?\C:\student",
            r"\\?\UNC\server\share",
            r"\\.\pipe\test",
            r"\??\C:\student",
            r"C:relative",
            r"\rooted",
            "file://server/share",
            "C:\\bad\0path",
            "C:\\bad\npath",
            "C:\\name:stream",
        ] {
            assert!(!local_windows_directory(invalid), "Accepted {invalid:?}");
            tracker.feed(format!("\x1b]9;9;{invalid}\x07").as_bytes());
            assert_eq!(
                tracker.current,
                Some(std::path::PathBuf::from(r"C:\new folder"))
            );
        }
        let unicode = "D:\\Student's project 日本 မြန်မာ";
        tracker.feed(format!("\x1b]9;9;\"{unicode}\"\x07").as_bytes());
        assert_eq!(tracker.current, Some(unicode.into()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn embedded_prompt_and_current_folder_follow_cd() {
        let fixture = Fixture::new();
        let folder = fixture.layout.www.join("Student's project 日本");
        fs::create_dir_all(&folder).unwrap();
        fixture.start("directory");
        let prompt = fixture.until("directory", "www");
        assert!(prompt.contains('➜'));
        fixture
            .terminals
            .write(
                "directory",
                &format!(
                    "cd -- {}; printf '\\103\\127\\104\\137\\122\\105\\101\\104\\131\\n'\r",
                    crate::integration::shell_quote(&folder.to_string_lossy())
                ),
            )
            .unwrap();
        fixture.until("directory", "CWD_READY");
        let current = fixture.terminals.current_directory("directory").unwrap();
        assert_eq!(current, fs::canonicalize(&folder).unwrap());
        // Prompt expansion follows cd without evaluating folder names as shell code.
        let embedded = std::process::Command::new("/bin/zsh")
            .args(["-d", "-i", "-c", "print -P -- \"$PROMPT\""])
            .env("HOME", &fixture.layout.home)
            .env("ZDOTDIR", prepare_history(&fixture.layout, false).unwrap())
            .current_dir(&current)
            .output()
            .unwrap();
        let prompt = String::from_utf8_lossy(&embedded.stdout);
        assert!(prompt.contains('➜') && prompt.contains("Student's project 日本"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn external_terminal_opens_the_folder_without_scripts_or_environment_overrides() {
        let folder = std::path::Path::new("/Users/Student's projects 日本/shop");
        let command = external_command(folder);
        assert_eq!(command.get_program(), "/usr/bin/open");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                std::ffi::OsStr::new("-a"),
                std::ffi::OsStr::new("Terminal"),
                folder.as_os_str()
            ]
        );
        assert_eq!(command.get_envs().count(), 0);
        assert!(open_external(std::path::Path::new("relative-folder")).is_err());
    }

    #[test]
    fn validates_session_and_dimensions_before_replacing_a_shell() {
        let fixture = Fixture::new();
        assert!(fixture
            .terminals
            .start(&fixture.layout, Fixture::request("bad/id"))
            .is_err());
        assert!(fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    cols: 0,
                    ..Fixture::request("valid")
                }
            )
            .is_err());
        fixture.start("first");
        assert!(fixture
            .terminals
            .write("first", &"x".repeat(INPUT_LIMIT + 1))
            .is_err());
        assert!(fixture.terminals.resize("first", 80, 0).is_err());
        fixture.start("second");
        fixture.terminals.close("first");
        assert!(fixture.terminals.read("first").is_err());
        assert!(fixture.terminals.write("first", "exit\r").is_err());
        assert!(fixture.terminals.read("second").is_ok());
        fixture.terminals.close_all();
        assert!(fixture.terminals.read("second").is_err());
        fs::remove_file(fixture.layout.runtime.join("composer.phar")).unwrap();
        assert!(fixture
            .terminals
            .start(&fixture.layout, Fixture::request("missing"))
            .unwrap_err()
            .contains("Runtime files are missing"));
    }

    #[test]
    fn two_tabs_are_isolated_and_a_renderer_reload_cleans_up_both() {
        let fixture = Fixture::new();
        fixture.start("server");
        fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    ..Fixture::request("commands")
                },
            )
            .unwrap();
        assert!(fixture.terminals.read("server").is_ok());
        assert!(fixture.terminals.read("commands").is_ok());
        assert!(fixture
            .terminals
            .session("server")
            .unwrap()
            .child
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .try_wait()
            .unwrap()
            .is_none());
        assert!(fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 2,
                    ..Fixture::request("third")
                }
            )
            .is_err());
        assert!(fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    ..Fixture::request("server")
                }
            )
            .is_err());
        fixture.terminals.close("commands");
        assert!(fixture.terminals.read("server").is_ok());
        fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    ..Fixture::request("replacement")
                },
            )
            .unwrap();
        fixture.terminals.close("commands");
        assert!(fixture.terminals.read("replacement").is_ok());
        fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    workspace: "reloaded-page".into(),
                    ..Fixture::request("fresh")
                },
            )
            .unwrap();
        assert!(fixture.terminals.read("server").is_err());
        assert!(fixture.terminals.read("replacement").is_err());
        fixture.terminals.close("server");
        fixture.terminals.close("replacement");
        assert!(fixture.terminals.read("fresh").is_ok());
    }

    #[test]
    fn folder_picker_rejects_missing_paths_and_escape_without_replacing_a_session() {
        let fixture = Fixture::new();
        let name = "Student's project 日本";
        fs::create_dir_all(fixture.layout.www.join(name)).unwrap();
        fs::write(fixture.layout.www.join("file.txt"), "").unwrap();
        let choices = context(&fixture.layout).unwrap();
        assert_eq!(
            choices.default_directory,
            directory(&fixture.layout, None).unwrap().to_string_lossy()
        );
        let folders = choices.folders;
        assert!(folders.contains(&name.to_string()));
        assert!(!folders.contains(&"file.txt".to_string()));
        fixture.start("existing");
        for folder in ["..", "../outside", "missing", "file.txt"] {
            assert!(fixture
                .terminals
                .start(
                    &fixture.layout,
                    StartRequest {
                        folder: Some(folder.into()),
                        ..Fixture::request("bad-folder")
                    }
                )
                .is_err());
            assert!(fixture.terminals.read("existing").is_ok());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&fixture.root, fixture.layout.www.join("outside-link"))
                .unwrap();
            assert!(!context(&fixture.layout)
                .unwrap()
                .folders
                .contains(&"outside-link".to_string()));
        }
        let info = fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    folder: Some(name.into()),
                    ..Fixture::request("project")
                },
            )
            .unwrap();
        assert!(info.directory.ends_with(name));
        #[cfg(unix)]
        {
            fixture.terminals.write("project", "pwd\r").unwrap();
            fixture.until("project", name);
        }
    }

    #[test]
    fn registered_site_folders_resolve_outside_coursework_and_reject_stale_tokens() {
        let fixture = Fixture::new();
        let app = fixture.root.join("code/Student's shop 日本");
        let web = app.join("public");
        fs::create_dir_all(&web).unwrap();
        fixture
            .layout
            .save_projects(&[crate::config::ProjectConfig {
                name: "Shop".into(),
                domain: "shop".into(),
                root: web.clone(),
                https: false,
                index_fallback: true,
            }])
            .unwrap();
        assert_eq!(
            directory(&fixture.layout, Some("site:shop")).unwrap(),
            shell_directory(fs::canonicalize(&web).unwrap()).unwrap()
        );
        assert_eq!(
            directory(&fixture.layout, Some("site-parent:shop")).unwrap(),
            shell_directory(fs::canonicalize(&app).unwrap()).unwrap()
        );
        assert_eq!(context(&fixture.layout).unwrap().sites.len(), 2);
        for token in ["site:missing", "site:../shop", "site-parent:missing"] {
            assert!(directory(&fixture.layout, Some(token)).is_err());
        }
        fixture.start("existing");
        let info = fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    folder: Some("site-parent:shop".into()),
                    ..Fixture::request("shop-app")
                },
            )
            .unwrap();
        assert_eq!(
            info.directory,
            shell_directory(fs::canonicalize(&app).unwrap())
                .unwrap()
                .to_string_lossy()
        );
        fs::remove_dir(&web).unwrap();
        assert!(fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    slot: 1,
                    folder: Some("site:shop".into()),
                    ..Fixture::request("stale")
                }
            )
            .is_err());
        assert!(fixture.terminals.read("existing").is_ok());
        assert!(fixture.terminals.read("shop-app").is_ok());
        assert!(context(&fixture.layout).unwrap().sites.is_empty());
        fixture.layout.save_projects(&[]).unwrap();
        assert!(directory(&fixture.layout, Some("site-parent:shop")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn installed_user_tools_are_available_and_bundled_php_stays_first() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        for (folder, name, marker) in [
            (
                fixture.layout.home.join(".local/bin"),
                "fairway-user-tool",
                "USER_TOOL_OK",
            ),
            (
                fixture.layout.data.join("composer/vendor/bin"),
                "fairway-global-tool",
                "COMPOSER_TOOL_OK",
            ),
        ] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(name), format!("#!/bin/sh\necho {marker}\n")).unwrap();
            fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fixture.start("paths");
        fixture
            .terminals
            .write(
                "paths",
                "fairway-user-tool; fairway-global-tool; command -v php\r",
            )
            .unwrap();
        let text = fixture.until("paths", "COMPOSER_TOOL_OK");
        assert!(text.contains("USER_TOOL_OK"));
        fixture
            .terminals
            .write("paths", "command -v php\r")
            .unwrap();
        fixture.until("paths", "terminal-bin/php");
        assert!(!fixture.layout.home.join(".zshrc").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn shell_configured_node_and_sdk_tools_are_available_without_replacing_fairway_tools() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let node_bin = fixture
            .layout
            .home
            .join(".node manager/versions/current/bin");
        let sdk_bin = fixture.layout.home.join("SDK 日本/bin");
        for (bin, name, script) in [
            (&node_bin, "node", "#!/bin/sh\necho SHELL_NODE_OK\n"),
            (
                &sdk_bin,
                "sdk-tool",
                "#!/bin/sh\nprintf 'SDK_TOOL_OK:%s\\n' \"$SDK_HOME\"\n",
            ),
            (&sdk_bin, "php", "#!/bin/sh\necho WRONG_PHP\n"),
            (&sdk_bin, "composer", "#!/bin/sh\necho WRONG_COMPOSER\n"),
        ] {
            fs::create_dir_all(bin).unwrap();
            fs::write(bin.join(name), script).unwrap();
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let quote = crate::integration::shell_quote;
        fs::write(
            fixture.layout.home.join(".zprofile"),
            format!(
                "export PATH={}:\"$PATH\"\nexport SDK_HOME={}\n",
                quote(&sdk_bin.to_string_lossy()),
                quote(&sdk_bin.parent().unwrap().to_string_lossy())
            ),
        )
        .unwrap();
        fs::write(fixture.layout.home.join(".zshrc"), format!("export PATH={}:\"$PATH\"\nexport PROMPT='PERSONAL_PROMPT'\nHISTFILE=\"$HOME/personal-history\"\nSAVEHIST=1000\nprint PROFILE_NOISE\ncd /\n", quote(&node_bin.to_string_lossy()))).unwrap();
        fixture.start("shell-tools");
        fixture.terminals.write("shell-tools", "node; sdk-tool; command -v php; command -v composer; printf '%s%s\\n' TOOLS_ DONE\r").unwrap();
        let text = fixture.until("shell-tools", "TOOLS_DONE");
        assert!(text.contains("SHELL_NODE_OK"));
        assert!(text.contains("SDK_TOOL_OK:") && text.contains("SDK 日本"));
        assert!(text.contains("terminal-bin/php") && text.contains("terminal-bin/composer"));
        assert!(!text.contains("PROFILE_NOISE") && !text.contains("PERSONAL_PROMPT"));
        assert!(!text.contains("WRONG_PHP") && !text.contains("WRONG_COMPOSER"));
        assert_eq!(
            fixture.terminals.current_directory("shell-tools").unwrap(),
            fs::canonicalize(&fixture.layout.www).unwrap()
        );
        assert!(!fixture.layout.home.join("personal-history").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn command_history_is_private_survives_restart_and_supports_opt_out() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        // Startup output is captured during environment discovery and must not
        // enter the PTY or its private command history.
        fs::write(
            fixture.layout.home.join(".zshrc"),
            "print USER_PROFILE_EXECUTED\n",
        )
        .unwrap();
        fixture.start("history");
        fixture.terminals.write("history", "echo history-kept\r echo history-omitted\rprintf '\\110\\111\\123\\124\\117\\122\\131\\137\\122\\105\\101\\104\\131\\n'\r").unwrap();
        let output = fixture.until("history", "HISTORY_READY");
        assert!(!output.contains("USER_PROFILE_EXECUTED"));
        let history = fixture.layout.data.join("terminal-shell/commands");
        let saved = fs::read_to_string(&history).unwrap();
        assert!(saved.contains("echo history-kept"), "{saved}");
        assert!(!saved.contains("history-omitted"), "{saved}");
        assert_eq!(
            fs::metadata(&history).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fixture.terminals.close("history");
        fixture.start("restarted");
        fixture.terminals.write("restarted", "fc -l 1\r").unwrap();
        fixture.until("restarted", "echo history-kept");
        fixture.terminals.close("restarted");
        fixture
            .terminals
            .start(
                &fixture.layout,
                StartRequest {
                    remember_history: false,
                    ..Fixture::request("private")
                },
            )
            .unwrap();
        fixture.terminals.write("private", "echo private-history-command\rprintf '\\120\\122\\111\\126\\101\\124\\105\\137\\122\\105\\101\\104\\131\\n'\r").unwrap();
        fixture.until("private", "PRIVATE_READY");
        fixture.terminals.close("private");
        assert!(!fs::read_to_string(&history)
            .unwrap()
            .contains("private-history-command"));
    }

    #[cfg(unix)]
    #[test]
    fn native_shell_has_a_tty_coursework_directory_resize_unicode_interrupt_and_exit() {
        let fixture = Fixture::new();
        fixture.start("native");
        fixture.terminals.write("native", "pwd\r").unwrap();
        fixture.until("native", &fixture.layout.www.to_string_lossy());
        fixture.terminals.resize("native", 100, 32).unwrap();
        fixture.terminals.write("native", "stty size\r").unwrap();
        fixture.until("native", "32 100");
        fixture
            .terminals
            .write(
                "native",
                "printf '\\116\\101\\124\\111\\126\\105\\137\\117\\113 日本\\n'\r",
            )
            .unwrap();
        fixture.until("native", "NATIVE_OK 日本");
        fixture.terminals.write("native", "sleep 30\r").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        fixture.terminals.write("native", "\x03").unwrap();
        fixture
            .terminals
            .write(
                "native",
                "printf '\\111\\116\\124\\105\\122\\122\\125\\120\\124\\105\\104\\n'\r",
            )
            .unwrap();
        fixture.until("native", "INTERRUPTED");
        fixture.terminals.write("native", "exit 7\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let output = fixture.terminals.read("native").unwrap();
            if output.exited {
                assert_eq!(output.exit_code, Some(7));
                break;
            }
            assert!(Instant::now() < deadline, "Shell did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn session_tools_follow_selected_php_without_installing_path_integration() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        for version in ["8.4", "8.5"] {
            let bin = fixture
                .layout
                .runtime
                .join(if version == "8.5" {
                    "php".into()
                } else {
                    format!("php-{version}")
                })
                .join("bin");
            fs::create_dir_all(&bin).unwrap();
            fs::write(
                bin.join("php"),
                format!("#!/bin/sh\nprintf 'FAIRWAY_PHP_{version}\\n'\n"),
            )
            .unwrap();
            fs::set_permissions(bin.join("php"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fixture.start("tools");
        assert!(!crate::integration::installed(&fixture.layout));
        fixture.terminals.write("tools", "php --version\r").unwrap();
        fixture.until("tools", "FAIRWAY_PHP_8.5");
        fs::write(fixture.layout.data.join("php-version"), "8.4").unwrap();
        fixture
            .layout
            .write_configs(&crate::config::Ports::default())
            .unwrap();
        fixture.terminals.write("tools", "php --version\r").unwrap();
        fixture.until("tools", "FAIRWAY_PHP_8.4");
        assert!(!fixture.layout.data.join("cli-installed").exists());
        assert!(!fixture.layout.home.join(".zshrc").exists());
    }

    #[cfg(unix)]
    #[test]
    fn closing_interrupts_hangup_resistant_commands_and_releases_the_reader() {
        let fixture = Fixture::new();
        fixture.start("cleanup");
        fixture
            .terminals
            .write(
                "cleanup",
                "trap '' HUP; printf '\\122\\105\\101\\104\\131\\n'; sleep 30\r",
            )
            .unwrap();
        fixture.until("cleanup", "READY");
        let session = fixture.terminals.session("cleanup").unwrap();
        let started = Instant::now();
        fixture.terminals.close("cleanup");
        assert!(started.elapsed() < Duration::from_secs(2));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let exited = session
                .child
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .try_wait()
                .unwrap()
                .is_some();
            if exited && session.output.state.lock().unwrap().eof {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Terminal processes/reader outlived close"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(windows)]
    #[test]
    fn external_windows_terminal_uses_only_the_current_directory() {
        let folder = std::path::Path::new(r"C:\Student's projects 日本\shop");
        let command = external_command(folder);
        assert!(std::path::Path::new(command.get_program()).ends_with("cmd.exe"));
        assert!(!command.get_program().to_string_lossy().contains('/'));
        assert_eq!(command.get_current_dir(), Some(folder));
        assert_eq!(command.get_args().count(), 0);
        assert_eq!(command.get_envs().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn native_windows_shell_accepts_input_resizes_and_exits() {
        let fixture = Fixture::new();
        fs::write(
            fixture.layout.www.join("fairway-cwd-check.txt"),
            b"isolated coursework",
        )
        .unwrap();
        fixture.start("windows");
        fixture.until("windows", "➜");
        fixture.terminals.resize("windows", 100, 32).unwrap();
        fixture
            .terminals
            .write("windows", "echo %TERM_PROGRAM%\r")
            .unwrap();
        fixture.until("windows", "Fairway XMP");
        // Check cwd by resolving a file unique to this isolated coursework
        // folder. ConPTY wraps long paths and Windows expands 8.3 aliases, so
        // comparing its raw VT output with the input path is not reliable.
        fixture
            .terminals
            .write(
                "windows",
                "if exist fairway-cwd-check.txt echo CWD_%TERM_PROGRAM%\r",
            )
            .unwrap();
        fixture.until("windows", "CWD_Fairway XMP");
        fixture
            .terminals
            .write("windows", "echo FINAL_%TERM_PROGRAM% & exit 7\r")
            .unwrap();
        let mut final_output = Vec::new();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let output = fixture.terminals.read("windows").unwrap();
            final_output.extend(output.data);
            if output.exited {
                assert_eq!(output.exit_code, Some(7));
                assert!(
                    output.error.is_none(),
                    "Normal exit reported an error: {:?}",
                    output.error
                );
                assert!(String::from_utf8_lossy(&final_output).contains("FINAL_Fairway XMP"));
                break;
            }
            assert!(Instant::now() < deadline, "Windows shell did not exit");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(windows)]
    #[test]
    fn closing_before_cursor_handshake_releases_the_reader() {
        let fixture = Fixture::new();
        fixture.start("unattached");
        let session = fixture.terminals.session("unattached").unwrap();
        let reader = Arc::downgrade(&session.output);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let mut bytes = Vec::new();
        while !bytes.windows(4).any(|part| part == b"\x1b[6n") {
            bytes.extend(fixture.terminals.read("unattached").unwrap().data);
            assert!(
                Instant::now() < deadline,
                "ConPTY did not send its cursor query"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        fixture.terminals.close("unattached");
        drop(session);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while reader.upgrade().is_some() {
            assert!(
                Instant::now() < deadline,
                "ConPTY reader survived closing before startup"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn output_backpressure_is_bounded_and_stopping_wakes_the_reader() {
        let output = Arc::new(Output::default());
        let reader_output = output.clone();
        let reader = std::thread::spawn(move || {
            read_output(
                Box::new(std::io::Cursor::new(vec![b'x'; BUFFER_LIMIT * 2])),
                reader_output,
            )
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let mut state = output.state.lock().unwrap();
            assert!(state.bytes.len() <= BUFFER_LIMIT);
            if state.bytes.len() == BUFFER_LIMIT {
                assert!(!state.eof);
                state.stopped = true;
                output.drained.notify_all();
                break;
            }
            assert!(Instant::now() < deadline, "Output never filled its buffer");
            drop(state);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        reader.join().unwrap();
        assert!(output.state.lock().unwrap().eof);
    }
}
