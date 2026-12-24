//! Bridge to the local Python GPU worker (StableMaterials + BiRefNet-V2).
//!
//! The worker is a long-lived child process speaking newline-delimited JSON.
//! StableMaterials has no ONNX/Rust export, so model inference stays in
//! Python; the Rust server owns HTTP, jobs, storage, palette reduction, the
//! Background Remover store and the Blender add-on package.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{broadcast, oneshot, Mutex as AsyncMutex};

use crate::config::{bg_model_present, model_dir_files_present, Paths, VERSION};

const WORKER_BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/worker_bundle.zip"));
pub const ADDON_BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/addon_bundle.zip"));

const REQUIREMENTS_TXT: &str = include_str!("../../../requirements.txt");
const BG_V2_REQUIREMENTS_TXT: &str = include_str!("../../../requirements-bg-v2.txt");

fn hash_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Stable fingerprints of the bundled Python dependency manifests.
fn requirements_stamp() -> String {
    hash_text(REQUIREMENTS_TXT)
}

fn bg_requirements_stamp() -> String {
    hash_text(BG_V2_REQUIREMENTS_TXT)
}

fn venv_root(python: &Path) -> Option<PathBuf> {
    let root = python.parent()?.parent()?.to_path_buf();
    if root.join("pyvenv.cfg").is_file() {
        Some(root)
    } else {
        None
    }
}

fn bg_deps_dir(venv: &Path) -> PathBuf {
    venv.join("bg-v2-deps")
}

fn uv_program(paths: &Paths) -> Option<PathBuf> {
    if let Some(custom) = non_empty_env("CRUMMY_UV") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = if cfg!(windows) { "uv.exe" } else { "uv" };
    let path = paths.app_data.join("bin").join(name);
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct WorkerLocation {
    pub python: PathBuf,
    pub script: PathBuf,
    pub cwd: Option<PathBuf>,
    pub embedded: bool,
}

fn venv_python(root: &Path) -> PathBuf {
    if cfg!(windows) {
        root.join("Scripts").join("python.exe")
    } else {
        root.join("bin").join("python")
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Extract the embedded worker bundle under `<app_data>/worker/<version>/`.
pub fn extract_embedded_worker(app_data: &Path) -> Result<PathBuf, String> {
    let target = app_data.join("worker").join(VERSION);
    let script = target.join("crummy_worker.py");
    if script.is_file() && target.join("app").join("engine.py").is_file() {
        return Ok(target);
    }
    let staging =
        app_data
            .join("worker")
            .join(format!(".extract-{}-{}", VERSION, std::process::id()));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging).map_err(|e| format!("create worker dir: {e}"))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(WORKER_BUNDLE))
        .map_err(|e| format!("open embedded worker bundle: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("read embedded worker bundle: {e}"))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| "unsafe path in embedded worker bundle".to_string())?
            .to_path_buf();
        let dest = staging.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create worker dir: {e}"))?;
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("read embedded worker file: {e}"))?;
        fs::write(&dest, data).map_err(|e| format!("write embedded worker file: {e}"))?;
    }
    if target.exists() {
        let _ = fs::remove_dir_all(&target);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create worker dir: {e}"))?;
    }
    match fs::rename(&staging, &target) {
        Ok(()) => Ok(target),
        Err(_) => {
            // Another process may have completed extraction first.
            if script.is_file() {
                let _ = fs::remove_dir_all(&staging);
                Ok(target)
            } else {
                Err(format!(
                    "could not move worker bundle into {}",
                    target.display()
                ))
            }
        }
    }
}

pub fn locate_worker(paths: &Paths) -> Result<WorkerLocation, String> {
    let python_candidates: Vec<PathBuf> = [
        non_empty_env("CRUMMY_PYTHON").map(PathBuf::from),
        Some(venv_python(&paths.app_data.join("worker-venv"))),
        paths
            .project_root
            .as_ref()
            .map(|root| venv_python(&root.join(".venv"))),
        Some(venv_python(&paths.app_data.join(".venv"))),
        Some(venv_python(
            paths.project_root.as_deref().unwrap_or(Path::new(".")),
        )),
    ]
    .into_iter()
    .flatten()
    .collect();
    let python = python_candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Python worker environment is not installed. Run install.ps1 (or set CRUMMY_PYTHON to a Python 3.10 environment with requirements.txt).".to_string()
        })?;

    // Development: use the checkout's worker script directly.
    let force_embedded = env::var("CRUMMY_FORCE_EMBEDDED_WORKER")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if let Some(custom) = non_empty_env("CRUMMY_WORKER_SCRIPT") {
        let script = PathBuf::from(custom);
        if script.is_file() {
            return Ok(WorkerLocation {
                python,
                cwd: script.parent().map(|p| p.to_path_buf()),
                script,
                embedded: false,
            });
        }
    }
    if !force_embedded {
        if let Some(root) = &paths.project_root {
            let script = root.join("worker").join("crummy_worker.py");
            if script.is_file() {
                return Ok(WorkerLocation {
                    python,
                    script,
                    cwd: Some(root.clone()),
                    embedded: false,
                });
            }
        }
    }

    let dir = extract_embedded_worker(&paths.app_data)?;
    let script = dir.join("crummy_worker.py");
    if !script.is_file() {
        return Err("Embedded worker bundle did not contain crummy_worker.py.".to_string());
    }
    Ok(WorkerLocation {
        python,
        script,
        cwd: Some(dir),
        embedded: true,
    })
}

fn provision_log(paths: &Paths, message: &str) {
    use std::io::Write as _;
    eprintln!("[provision] {message}");
    let logs = paths.app_data.join("logs");
    if std::fs::create_dir_all(&logs).is_ok() {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs.join("worker-setup.log"))
        {
            let _ = writeln!(file, "[{}] {message}", crate::config::utc_now());
        }
    }
}

fn tail_chars(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(max);
    chars[start..].iter().collect::<String>()
}

async fn run_provision_tool(
    label: &str,
    program: &str,
    args: &[String],
    paths: &Paths,
) -> Result<(), String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .await
        .map_err(|e| format!("{label} could not start ({program}): {e}"))?;
    if !output.status.success() {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let detail = tail_chars(combined.trim(), 1200);
        provision_log(paths, &format!("{label} failed: {detail}"));
        return Err(format!(
            "{label} failed: {}",
            tail_chars(combined.trim(), 500)
        ));
    }
    Ok(())
}

async fn run_provision(paths: &Paths) -> Result<(), String> {
    // 1. Materialize the embedded worker bundle (script, app modules, requirements).
    let worker_dir = extract_embedded_worker(&paths.app_data)?;
    let requirements = worker_dir.join("requirements.txt");
    if !requirements.is_file() {
        return Err("Embedded worker bundle is missing requirements.txt.".to_string());
    }

    // 2. Find or download uv (a single self-contained binary that can also
    //    provision a standalone Python 3.10 when no system Python exists).
    let bin_dir = paths.app_data.join("bin");
    fs::create_dir_all(&bin_dir).map_err(|e| format!("create bin dir: {e}"))?;
    #[cfg(windows)]
    let (uv_name, archive_name, default_url, curl_program) = (
        "uv.exe",
        "uv.zip",
        "https://github.com/astral-sh/uv/releases/latest/download/uv-x86_64-pc-windows-msvc.zip",
        "curl.exe",
    );
    #[cfg(not(windows))]
    let (uv_name, archive_name, default_url, curl_program) = (
        "uv",
        "uv.tar.gz",
        "https://github.com/astral-sh/uv/releases/latest/download/uv-x86_64-unknown-linux-gnu.tar.gz",
        "curl",
    );
    let uv = non_empty_env("CRUMMY_UV")
        .map(PathBuf::from)
        .unwrap_or_else(|| bin_dir.join(uv_name));
    if !uv.is_file() {
        provision_log(paths, "Downloading uv (Python environment manager)...");
        let archive_path = bin_dir.join(archive_name);
        let archive_str = archive_path.to_string_lossy().to_string();
        let url = non_empty_env("CRUMMY_UV_URL").unwrap_or_else(|| default_url.to_string());
        let dl = run_provision_tool(
            "uv download",
            curl_program,
            &[
                "-L".into(),
                "--fail".into(),
                "--silent".into(),
                "--show-error".into(),
                "-o".into(),
                archive_str.clone(),
                url.clone(),
            ],
            paths,
        )
        .await;
        if dl.is_err() && !cfg!(windows) {
            run_provision_tool(
                "uv download",
                "wget",
                &["-q".into(), "-O".into(), archive_str, url],
                paths,
            )
            .await?;
        } else {
            dl?;
        }

        #[cfg(windows)]
        {
            // Windows 10+ ships bsdtar, which extracts zip archives.
            let tar_ok = run_provision_tool(
                "uv extract",
                "tar.exe",
                &[
                    "-xf".into(),
                    archive_path.to_string_lossy().to_string(),
                    "-C".into(),
                    bin_dir.to_string_lossy().to_string(),
                ],
                paths,
            )
            .await;
            if tar_ok.is_err() {
                let ps = format!(
                    "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                    archive_path.to_string_lossy().replace('\'', "''"),
                    bin_dir.to_string_lossy().replace('\'', "''")
                );
                run_provision_tool(
                    "uv extract",
                    "powershell.exe",
                    &[
                        "-NoProfile".into(),
                        "-NonInteractive".into(),
                        "-Command".into(),
                        ps,
                    ],
                    paths,
                )
                .await?;
            }
        }
        #[cfg(not(windows))]
        {
            run_provision_tool(
                "uv extract",
                "tar",
                &[
                    "-xzf".into(),
                    archive_path.to_string_lossy().to_string(),
                    "-C".into(),
                    bin_dir.to_string_lossy().to_string(),
                    "--strip-components=1".into(),
                ],
                paths,
            )
            .await?;
        }
        let _ = fs::remove_file(&archive_path);
        if !uv.is_file() {
            return Err(format!("uv download finished but {uv_name} was not found."));
        }
    }

    // 3. Create the worker virtual environment (Python 3.10) and install deps.
    let venv_dir = paths.app_data.join("worker-venv");
    let venv_py = venv_python(&venv_dir);
    let uv_str = uv.to_string_lossy().to_string();
    if !venv_py.is_file() {
        provision_log(paths, "Creating Python 3.10 worker environment...");
        run_provision_tool(
            "uv venv",
            &uv_str,
            &[
                "venv".into(),
                "--python".into(),
                "3.10".into(),
                venv_dir.to_string_lossy().to_string(),
            ],
            paths,
        )
        .await?;
    }
    if !venv_py.is_file() {
        return Err("uv finished but the worker Python environment is missing.".to_string());
    }
    let py_str = venv_py.to_string_lossy().to_string();
    provision_log(
        paths,
        "Installing PyTorch 2.5.1 (CUDA 12.4) - large first-run download...",
    );
    run_provision_tool(
        "PyTorch install",
        &uv_str,
        &[
            "pip".into(),
            "install".into(),
            "--python".into(),
            py_str.clone(),
            "torch==2.5.1".into(),
            "torchvision==0.20.1".into(),
            "--index-url".into(),
            "https://download.pytorch.org/whl/cu124".into(),
        ],
        paths,
    )
    .await?;
    provision_log(paths, "Installing CrummyMaterials Python requirements...");
    run_provision_tool(
        "requirements install",
        &uv_str,
        &[
            "pip".into(),
            "install".into(),
            "--python".into(),
            py_str.clone(),
            "-r".into(),
            requirements.to_string_lossy().to_string(),
        ],
        paths,
    )
    .await?;
    let bg_requirements = worker_dir.join("requirements-bg-v2.txt");
    if !bg_requirements.is_file() {
        return Err("Embedded worker bundle is missing requirements-bg-v2.txt.".to_string());
    }
    install_bg_v2_deps(
        paths,
        &uv_str,
        &py_str,
        &bg_deps_dir(&venv_dir),
        &bg_requirements,
    )
    .await?;
    fs::write(
        venv_dir.join(".crummy-requirements"),
        format!("{}\n", requirements_stamp()),
    )
    .map_err(|e| format!("write dependency stamp: {e}"))?;
    fs::write(
        venv_dir.join(".crummy-bg-requirements"),
        format!("{}\n", bg_requirements_stamp()),
    )
    .map_err(|e| format!("write BiRefNet-V2 dependency stamp: {e}"))?;
    provision_log(paths, "Worker environment ready; starting the GPU worker.");
    Ok(())
}

async fn install_bg_v2_deps(
    paths: &Paths,
    uv: &str,
    python: &str,
    target: &Path,
    requirements: &Path,
) -> Result<(), String> {
    if target.exists() {
        let _ = fs::remove_dir_all(target);
    }
    fs::create_dir_all(target).map_err(|e| format!("create BiRefNet-V2 deps dir: {e}"))?;
    provision_log(
        paths,
        "Installing BiRefNet-V2 background remover dependencies...",
    );
    run_provision_tool(
        "BiRefNet-V2 requirements install",
        uv,
        &[
            "pip".into(),
            "install".into(),
            "--python".into(),
            python.to_string(),
            "--target".into(),
            target.to_string_lossy().to_string(),
            "--no-deps".into(),
            "-r".into(),
            requirements.to_string_lossy().to_string(),
        ],
        paths,
    )
    .await
}

/// Update an existing worker virtualenv when the bundled requirements changed.
async fn sync_worker_requirements(
    paths: &Paths,
    location: &WorkerLocation,
) -> Result<bool, String> {
    if non_empty_env("CRUMMY_SKIP_DEPS_SYNC")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return Ok(false);
    }
    let Some(venv) = venv_root(&location.python) else {
        return Ok(false);
    };
    let stamp_path = venv.join(".crummy-requirements");
    let want = requirements_stamp();
    let main_ok = fs::read_to_string(&stamp_path)
        .map(|text| text.trim() == want)
        .unwrap_or(false);
    let bg_stamp_path = venv.join(".crummy-bg-requirements");
    let bg_want = bg_requirements_stamp();
    let bg_stamp_ok = fs::read_to_string(&bg_stamp_path)
        .map(|text| text.trim() == bg_want)
        .unwrap_or(false);
    let bg_deps = bg_deps_dir(&venv);
    let bg_ok = bg_stamp_ok && bg_deps.join("transformers").is_dir();
    if main_ok && bg_ok {
        return Ok(false);
    }
    let Some(uv) = uv_program(paths) else {
        provision_log(
            paths,
            "uv is not available; skipping worker dependency sync.",
        );
        return Ok(false);
    };
    let uv_str = uv.to_string_lossy().to_string();
    let worker_dir = extract_embedded_worker(&paths.app_data)?;
    let requirements = worker_dir.join("requirements.txt");
    let bg_requirements = worker_dir.join("requirements-bg-v2.txt");
    if !requirements.is_file() || !bg_requirements.is_file() {
        return Err("Embedded worker bundle is missing its requirements files.".to_string());
    }
    let python = location.python.to_string_lossy().to_string();
    if !main_ok {
        provision_log(paths, "Updating Python worker dependencies...");
        run_provision_tool(
            "requirements update",
            &uv_str,
            &[
                "pip".into(),
                "install".into(),
                "--python".into(),
                python.clone(),
                "-r".into(),
                requirements.to_string_lossy().to_string(),
            ],
            paths,
        )
        .await?;
        fs::write(&stamp_path, format!("{want}\n"))
            .map_err(|e| format!("write dependency stamp: {e}"))?;
    }
    if !bg_ok {
        install_bg_v2_deps(paths, &uv_str, &python, &bg_deps, &bg_requirements).await?;
        fs::write(&bg_stamp_path, format!("{bg_want}\n"))
            .map_err(|e| format!("write BiRefNet-V2 dependency stamp: {e}"))?;
    }
    provision_log(paths, "Worker dependencies updated.");
    Ok(true)
}

type PendingSender = oneshot::Sender<Result<Value, String>>;

struct WorkerInner {
    stdin: AsyncMutex<Option<ChildStdin>>,
    pending: StdMutex<HashMap<String, PendingSender>>,
    events: broadcast::Sender<Value>,
    next_id: AtomicU64,
    alive: AtomicBool,
    ready: AtomicBool,
    provisioning: AtomicBool,
    startup_error: StdMutex<Option<String>>,
    pub location: OnceLock<WorkerLocation>,
    pub paths: Paths,
}

#[derive(Clone)]
pub struct Worker {
    inner: Arc<WorkerInner>,
}

impl Worker {
    /// Spawn the Python worker. Failures are recorded and reported through
    /// `startup_error()` / synthetic status rather than crashing the server.
    pub async fn spawn(paths: Paths) -> Self {
        let (events, _) = broadcast::channel(256);
        let inner = Arc::new(WorkerInner {
            stdin: AsyncMutex::new(None),
            pending: StdMutex::new(HashMap::new()),
            events,
            next_id: AtomicU64::new(1),
            alive: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            provisioning: AtomicBool::new(false),
            startup_error: StdMutex::new(None),
            location: OnceLock::new(),
            paths: paths.clone(),
        });
        let worker = Self { inner };

        match locate_worker(&paths) {
            Ok(location) => {
                worker.inner.provisioning.store(true, Ordering::SeqCst);
                let sync_worker = worker.clone();
                let sync_paths = paths.clone();
                tokio::spawn(async move {
                    if let Err(err) = sync_worker_requirements(&sync_paths, &location).await {
                        eprintln!("[worker] dependency sync failed: {err}");
                        provision_log(&sync_paths, &format!("Dependency sync failed: {err}"));
                    }
                    sync_worker.inner.provisioning.store(false, Ordering::SeqCst);
                    sync_worker.spawn_child(location);
                });
            }
            Err(err) => {
                let auto = env::var("CRUMMY_NO_AUTO_PROVISION")
                    .map(|v| !(v == "1" || v.eq_ignore_ascii_case("true")))
                    .unwrap_or(true);
                if auto && err.starts_with("Python worker environment is not installed") {
                    // First run on a clean machine: download uv, create the
                    // worker venv, install PyTorch + requirements in the
                    // background, then start the worker. Health reports
                    // "loading" until this finishes.
                    worker.inner.provisioning.store(true, Ordering::SeqCst);
                    let provision_worker = worker.clone();
                    let provision_paths = paths.clone();
                    tokio::spawn(async move {
                        let result = run_provision(&provision_paths).await;
                        provision_worker
                            .inner
                            .provisioning
                            .store(false, Ordering::SeqCst);
                        match result {
                            Ok(()) => match locate_worker(&provision_paths) {
                                Ok(location) => provision_worker.spawn_child(location),
                                Err(err) => provision_worker.fail_startup(err),
                            },
                            Err(err) => provision_worker.fail_startup(err),
                        }
                    });
                } else {
                    worker.fail_startup(err);
                }
            }
        }
        worker
    }

    fn fail_startup(&self, message: String) {
        eprintln!("[worker] {message}");
        *self.inner.startup_error.lock().unwrap() = Some(message);
        self.inner.alive.store(false, Ordering::SeqCst);
        self.inner.ready.store(false, Ordering::SeqCst);
    }

    fn spawn_child(&self, location: WorkerLocation) {
        let paths = self.inner.paths.clone();
        let mut cmd = Command::new(&location.python);
        cmd.arg(&location.script);
        if let Some(cwd) = &location.cwd {
            cmd.current_dir(cwd);
        }
        cmd.env("PYTHONUNBUFFERED", "1");
        cmd.env("PYTHONIOENCODING", "utf-8");
        cmd.env("HF_HUB_DISABLE_TELEMETRY", "1");
        cmd.env("CRUMMY_MODEL_DIR", &paths.model_dir);
        cmd.env("CRUMMY_BG_MODEL_DIR", &paths.bg_model_dir);
        if let Some(root) = &paths.project_root {
            cmd.env("CRUMMY_PROJECT_ROOT", root);
        }
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            if !cfg!(debug_assertions) {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
        }

        match cmd.spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                *self.inner.stdin.try_lock().expect("worker stdin mutex") = stdin;
                self.inner.alive.store(true, Ordering::SeqCst);
                let _ = self.inner.location.set(location);

                if let Some(stdout) = stdout {
                    let reader_inner = self.inner.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(stdout).lines();
                        loop {
                            match reader.next_line().await {
                                Ok(Some(line)) => {
                                    let line = line.trim();
                                    if line.is_empty() {
                                        continue;
                                    }
                                    match serde_json::from_str::<Value>(line) {
                                        Ok(value) => {
                                            if let Some(event) =
                                                value.get("event").and_then(|v| v.as_str())
                                            {
                                                if event == "ready" {
                                                    reader_inner
                                                        .ready
                                                        .store(true, Ordering::SeqCst);
                                                }
                                                let _ = reader_inner.events.send(value);
                                            } else if let Some(id) =
                                                value.get("id").and_then(|v| v.as_str())
                                            {
                                                let tx =
                                                    reader_inner.pending.lock().unwrap().remove(id);
                                                if let Some(tx) = tx {
                                                    let _ = tx.send(Ok(value));
                                                }
                                            }
                                        }
                                        Err(_) => {
                                            eprintln!("[worker] non-JSON line on protocol channel ignored");
                                        }
                                    }
                                }
                                Ok(None) => break,
                                Err(err) => {
                                    eprintln!("[worker] stdout read error: {err}");
                                    break;
                                }
                            }
                        }
                        reader_inner.alive.store(false, Ordering::SeqCst);
                        reader_inner.ready.store(false, Ordering::SeqCst);
                        let pending = std::mem::take(&mut *reader_inner.pending.lock().unwrap());
                        for (_, tx) in pending {
                            let _ = tx.send(Err("The GPU worker stopped unexpectedly. Check the server console for details.".to_string()));
                        }
                    });
                }
            }
            Err(err) => {
                self.fail_startup(format!("Could not start the Python GPU worker ({err})."));
            }
        }
    }

    pub fn startup_error(&self) -> Option<String> {
        self.inner.startup_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn alive(&self) -> bool {
        self.inner.alive.load(Ordering::SeqCst)
    }

    pub fn ready(&self) -> bool {
        self.inner.ready.load(Ordering::SeqCst)
    }

    pub fn is_healthy(&self) -> bool {
        self.startup_error().is_none() && self.alive()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.inner.events.subscribe()
    }

    /// Send a request and return (id, response receiver, event receiver).
    pub async fn start_request(
        &self,
        mut payload: Value,
    ) -> Result<
        (
            String,
            oneshot::Receiver<Result<Value, String>>,
            broadcast::Receiver<Value>,
        ),
        String,
    > {
        if let Some(err) = self.startup_error() {
            return Err(err);
        }
        if !self.alive() {
            return Err("The GPU worker is not running. Check the server console.".to_string());
        }
        let id = format!("r{}", self.inner.next_id.fetch_add(1, Ordering::SeqCst));
        payload["id"] = json!(id);
        let events = self.subscribe();
        let (tx, rx) = oneshot::channel();
        self.inner.pending.lock().unwrap().insert(id.clone(), tx);
        let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        line.push('\n');
        let write_result = {
            let mut guard = self.inner.stdin.lock().await;
            match guard.as_mut() {
                Some(stdin) => match stdin.write_all(line.as_bytes()).await {
                    Ok(()) => stdin.flush().await,
                    Err(e) => Err(e),
                },
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "worker stdin is closed",
                )),
            }
        };
        if let Err(err) = write_result {
            self.inner.pending.lock().unwrap().remove(&id);
            return Err(format!("Could not send request to the GPU worker: {err}"));
        }
        Ok((id, rx, events))
    }

    pub fn parse_response(value: Value) -> Result<Value, String> {
        if value.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(value.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(value
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("GPU worker request failed.")
                .to_string())
        }
    }

    /// Simple request/response with a timeout.
    pub async fn request(&self, payload: Value, timeout_ms: u64) -> Result<Value, String> {
        let (_id, rx, _events) = self.start_request(payload).await?;
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(Ok(value))) => Self::parse_response(value),
            Ok(Ok(Err(err))) => Err(err),
            Ok(Err(_)) => Err("The GPU worker dropped the request.".to_string()),
            Err(_) => Err("The GPU worker did not respond in time.".to_string()),
        }
    }

    pub async fn status(&self, warm: bool) -> Result<Value, String> {
        self.request(json!({"op": "status", "warm": warm}), 2000)
            .await
    }

    /// Synthetic status used while the worker is starting or unavailable.
    pub fn fallback_health(&self) -> Value {
        let paths = &self.inner.paths;
        let model_present = model_dir_files_present(&paths.model_dir);
        let bg_present = bg_model_present(&paths.bg_model_dir);
        let provisioning = self.inner.provisioning.load(Ordering::SeqCst);
        let startup_error = self.startup_error();
        let (state, error) = if let Some(err) = startup_error.clone() {
            ("error", Some(err))
        } else if provisioning {
            ("loading", None)
        } else if !self.alive() {
            (
                "error",
                Some(
                    "The GPU worker process is not running. Check the server console.".to_string(),
                ),
            )
        } else {
            ("loading", None)
        };
        let model = json!({
            "state": state,
            "mode": "lcm",
            "error": error,
            "model_dir": paths.model_dir,
            "model_files_present": model_present,
            "loaded_at": null,
            "device": "cuda",
            "dtype": "float16",
            "torch": null,
            "cuda": null,
            "gpu_name": null,
            "vram_total_gb": null,
            "vram_free_gb": null,
        });
        let bg_state = if startup_error.is_some() || (!provisioning && !self.alive()) {
            "error"
        } else if provisioning || bg_present {
            "loading"
        } else {
            "missing"
        };
        let bg = json!({
            "tool": "background-removal",
            "model": crate::config::BG_MODEL_NAME,
            "model_dir": paths.bg_model_dir,
            "model_present": bg_present,
            "loaded": false,
            "state": bg_state,
            "error": error,
            "download": {"state": "idle", "error": null, "source": null},
            "license": crate::config::BG_LICENSE_NAME,
            "license_url": crate::config::BG_LICENSE_URL,
            "repo_id": crate::config::BG_MODEL_REPO_ID,
            "revision": crate::config::BG_MODEL_REVISION,
            "device": "cuda",
            "dtype": "bfloat16",
        });
        json!({"model": model, "bg": bg})
    }
}

pub fn addon_zip_bytes() -> &'static [u8] {
    ADDON_BUNDLE
}
