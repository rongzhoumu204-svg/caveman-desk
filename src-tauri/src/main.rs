#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const DEFAULT_PORT: u16 = 8787;
const DEFAULT_HOST: &str = "127.0.0.1";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const TRAY_ID: &str = "main-tray";

const MODULE_ALLOWED: [&str; 6] = ["output", "input", "waste-fixes", "routing", "scripts", "browse"];

const ENV_TOXIC: [&str; 22] = [
    "NODE_EXTRA_CA_CERTS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "CAVEMAN_MODE",
    "CAVEMAN_LISTEN",
    "CAVEMAN_PROXY_OWNER",
    "CAVEMAN_RECOVERY",
    "CAVEMAN_WRAP_ENTITLED",
    "CAVEMAN_WRAP_PROVIDER",
    "CAVEMAN_BEDROCK_ENDPOINT",
    "CAVEMAN_OBSERVE_ESTIMATE",
    "CAVEMAN_TELEMETRY_PAYLOAD",
    "CAVE_ENGINE_TOON",
    "CAVE_PIXEL_MODELS",
    "CAVE_PIXEL_DENSITY",
    "NODE_OPTIONS",
];

// ───────────────────────────── state ─────────────────────────────

struct AppState {
    // 用 Arc 包裹，便于把操作放到阻塞线程池中执行时不阻塞主线程/事件循环
    op_lock: Arc<Mutex<()>>,
    version: Mutex<Option<CliVersion>>,
    // 最近一次完整快照的缓存（避免短时间内重复拉起 CLI 子进程）
    snap_cache: Mutex<Option<(Instant, Snapshot)>>,
    app_started: AtomicBool,
    allow_exit: AtomicBool,
}

impl AppState {
    fn new() -> Self {
        Self {
            op_lock: Arc::new(Mutex::new(())),
            version: Mutex::new(None),
            snap_cache: Mutex::new(None),
            app_started: AtomicBool::new(false),
            allow_exit: AtomicBool::new(false),
        }
    }
}

/// 自动轮询/窗口聚焦触发的状态刷新，在这个时间窗内直接复用缓存快照。
const SNAPSHOT_CACHE_TTL: Duration = Duration::from_secs(8);

fn cached_snapshot(app: &AppHandle, force: bool) -> Snapshot {
    let st = app.state::<AppState>();
    if !force {
        if let Ok(g) = st.snap_cache.lock() {
            if let Some((at, s)) = g.as_ref() {
                if at.elapsed() < SNAPSHOT_CACHE_TTL {
                    return s.clone();
                }
            }
        }
    }
    collect_snapshot(app)
}

// ───────────────────────────── snapshot types ─────────────────────────────

#[derive(Serialize, Clone, Default)]
struct CliVersion {
    version: Option<String>,
    binary_release: Option<String>,
    raw: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct CliInfo {
    installed: bool,
    version: Option<String>,
    binary_release: Option<String>,
    node: Option<String>,
    script: Option<String>,
    error: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct HealthInfo {
    ok: bool,
    service: String,
    schema: String,
    billing: String,
    raw: String,
}

#[derive(Serialize, Clone, Default)]
struct ServiceInfo {
    state: String, // stopped | running | error | not_installed
    host: String,
    port: u16,
    pid: Option<u32>,
    process_name: Option<String>,
    listen: Option<String>,
    mode: Option<String>,
    owner: Option<String>,
    started_at: Option<String>,
    runtime_version: Option<String>,
    health_ok: bool,
    health: Option<HealthInfo>,
    port_listening: bool,
    port_owner_pid: Option<u32>,
    port_owner_name: Option<String>,
    port_conflict: bool,
    stale_run_file: bool,
    managed_by_app: bool,
    error: Option<String>,
    detail: Option<String>,
    last_check: String,
}

#[derive(Serialize, Clone, Default)]
struct CodexIntegration {
    installed: bool,
    state: Option<String>,
    wired: bool,
    routing: bool,
    lifecycle_hooks: bool,
    core: bool,
    mcp_recovery: bool,
    tool_rewrite: bool,
    shared_runtime: bool,
    version: Option<String>,
    tested_version: Option<String>,
    version_status: Option<String>,
    pack_version: Option<String>,
    drifted: Option<bool>,
    warnings: Vec<String>,
    trust: Option<String>,
    repair: Option<String>,
    runtime_reachable: Option<bool>,
    config_path: Option<String>,
    request_count: u64,
    successful_count: u64,
    failed_count: u64,
    last_request_at: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct ModuleInfo {
    id: String,
    label: String,
    desc: String,
    on: bool,
    active: bool,
    reason: Option<String>,
    codex: Option<String>,
    unavailable_reason: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct TelemetryInfo {
    enabled: bool,
    state: String,
    source: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct AgentUsage {
    agent: String,
    requests: u64,
    successful: u64,
    failed: u64,
}

#[derive(Serialize, Clone, Default)]
struct ProviderUsage {
    provider: String,
    requests: u64,
    failed: u64,
}

#[derive(Serialize, Clone, Default)]
struct UsageInfo {
    loaded: bool,
    window_days: Option<u64>,
    lifetime: bool,
    window_from: Option<String>,
    window_to: Option<String>,
    generated_at: Option<String>,
    requests: u64,
    successful: u64,
    failed: u64,
    complete_usage: u64,
    partial_usage: u64,
    measured: u64,
    unmeasured: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    before_tokens: u64,
    after_tokens: u64,
    saved_tokens: u64,
    observe_would_save_tokens: u64,
    priced_requests: u64,
    unpriced_requests: u64,
    api_spend_usd: Option<f64>,
    api_savings_usd: Option<f64>,
    api_equivalent_spend_usd: Option<f64>,
    api_equivalent_savings_usd: Option<f64>,
    basis: Option<String>,
    token_basis: Option<String>,
    agents: Vec<AgentUsage>,
    providers: Vec<ProviderUsage>,
    last_request_at: Option<String>,
    caveats_count: u64,
}

#[derive(Serialize, Clone, Default)]
struct TodayInfo {
    spans: u64,
    tokens_in: u64,
    would_save_tokens: u64,
}

#[derive(Serialize, Clone, Default)]
struct ReportFile {
    exists: bool,
    path: String,
    size: u64,
    mtime: String,
    mtime_ts: u64,
}

#[derive(Serialize, Clone, Default)]
struct ReportsInfo {
    stats: ReportFile,
    learn: ReportFile,
}

#[derive(Serialize, Clone, Default)]
struct Snapshot {
    checked_at: String,
    checked_ts: u64,
    installed: bool,
    app_started: bool,
    cli: CliInfo,
    service: ServiceInfo,
    codex: CodexIntegration,
    modules: Vec<ModuleInfo>,
    modules_error: Option<String>,
    telemetry: TelemetryInfo,
    telemetry_error: Option<String>,
    usage: UsageInfo,
    usage_error: Option<String>,
    reports: ReportsInfo,
    signed_in: bool,
    notes: Vec<String>,
    today: TodayInfo,
    start_log_path: Option<String>,
    backup_dir: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct ReportPayload {
    kind: String,
    file: ReportFile,
    html: Option<String>,
}

// ───────────────────────────── paths & locators ─────────────────────────────

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn caveman_home() -> PathBuf {
    match std::env::var_os("CAVEMAN_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".caveman"),
    }
}

fn reports_dir() -> PathBuf {
    caveman_home().join("reports")
}

fn run_state_path(port: u16) -> PathBuf {
    caveman_home().join("run").join(format!("{}.json", port))
}

fn codex_home() -> PathBuf {
    match std::env::var_os("CODEX_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".codex"),
    }
}

fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
    base.join("CavemanDesk")
}

fn start_log_path() -> PathBuf {
    app_data_dir().join("logs").join("start.log")
}

fn find_node() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join("nodejs").join("node.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\nodejs\node.exe"));
    if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
        candidates.push(PathBuf::from(pf86).join("nodejs").join("node.exe"));
    }
    if let Some(lad) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(lad).join("Programs").join("nodejs").join("node.exe"));
    }
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("node.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn find_cli_script() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata).join("npm").join("node_modules"));
    }
    if let Some(prefix) = std::env::var_os("NPM_CONFIG_PREFIX") {
        roots.push(PathBuf::from(prefix).join("node_modules"));
    }
    roots.push(home_dir().join("AppData").join("Roaming").join("npm").join("node_modules"));
    for root in &roots {
        let s = root
            .join("@caveman-ai")
            .join("cli")
            .join("dist")
            .join("index.js");
        if s.is_file() {
            return Some(s);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let cmd = dir.join("caveman.cmd");
            if cmd.is_file() {
                let s = dir
                    .join("node_modules")
                    .join("@caveman-ai")
                    .join("cli")
                    .join("dist")
                    .join("index.js");
                if s.is_file() {
                    return Some(s);
                }
            }
        }
    }
    None
}

// ───────────────────────────── command helpers ─────────────────────────────

fn build_cli(node: &Path, script: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(node);
    cmd.arg(script);
    cmd.args(args);
    cmd.current_dir(home_dir());
    for key in ENV_TOXIC {
        cmd.env_remove(key);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

// 读取 Windows「系统代理」设置（Internet 选项：ProxyEnable / ProxyServer）。
// 用于让 Caveman 代理（Go，直连出网）借道系统 VPN/代理访问上游 chatgpt.com；
// 系统代理未开启时返回 None，调用方不设置任何代理变量。
// 直接调用 advapi32 接口读注册表（不依赖 reg.exe 等外部命令，避免被终端/安全策略拦截）。
#[cfg(windows)]
fn system_proxy_url() -> Option<String> {
    const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(hkey: usize, subkey: *const u16, options: u32, sam: u32, result: *mut usize) -> i32;
        fn RegQueryValueExW(hkey: usize, value_name: *const u16, reserved: *mut u32, ty: *mut u32, data: *mut u8, data_len: *mut u32) -> i32;
        fn RegCloseKey(hkey: usize) -> i32;
    }
    const HKEY_CURRENT_USER: usize = 0x8000_0001;
    const KEY_READ: u32 = 0x20019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    // 返回 (注册表值类型, 原始字节)
    fn read_value(name: &str) -> Option<(u32, Vec<u8>)> {
        let subkey = wide(SUBKEY);
        let mut hkey: usize = 0;
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
            return None;
        }
        let vname = wide(name);
        let mut ty: u32 = 0;
        let mut size: u32 = 0;
        let mut rc = unsafe {
            RegQueryValueExW(hkey, vname.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut size)
        };
        if rc != 0 {
            unsafe { RegCloseKey(hkey); }
            return None;
        }
        let mut buf = vec![0u8; size.max(1) as usize];
        rc = unsafe {
            RegQueryValueExW(hkey, vname.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr(), &mut size)
        };
        unsafe { RegCloseKey(hkey); }
        if rc != 0 {
            return None;
        }
        buf.truncate(size as usize);
        Some((ty, buf))
    }

    let (enable_ty, enable_data) = read_value("ProxyEnable")?;
    let enabled = enable_ty == REG_DWORD
        && enable_data.len() >= 4
        && u32::from_le_bytes([enable_data[0], enable_data[1], enable_data[2], enable_data[3]]) != 0;
    if !enabled {
        return None;
    }

    let (server_ty, server_data) = read_value("ProxyServer")?;
    if server_ty != REG_SZ && server_ty != REG_EXPAND_SZ {
        return None;
    }
    let mut units: Vec<u16> = Vec::new();
    let mut i = 0;
    while i + 1 < server_data.len() {
        let u = u16::from_le_bytes([server_data[i], server_data[i + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    let raw = String::from_utf16_lossy(&units);
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // 支持 "host:port" 或 "http=host:port;https=host:port" 形式
    let picked = if raw.contains('=') {
        let mut chosen: Option<String> = None;
        for part in raw.split(';') {
            let mut kv = part.splitn(2, '=');
            let scheme = kv.next().unwrap_or("").trim().to_ascii_lowercase();
            let addr = kv.next().unwrap_or("").trim();
            if addr.is_empty() {
                continue;
            }
            if scheme == "https" {
                chosen = Some(addr.to_string());
                break;
            }
            if scheme == "http" && chosen.is_none() {
                chosen = Some(addr.to_string());
            }
        }
        chosen?
    } else {
        raw.to_string()
    };
    if picked.starts_with("http://") || picked.starts_with("https://") {
        Some(picked)
    } else {
        Some(format!("http://{}", picked))
    }
}

#[cfg(not(windows))]
fn system_proxy_url() -> Option<String> {
    None
}

// 给子进程注入系统代理环境变量（仅在系统代理开启时生效）；localhost 始终直连，避免健康探测/本地调用被代理。
fn apply_system_proxy_env(cmd: &mut Command) {
    if let Some(url) = system_proxy_url() {
        for k in ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] {
            cmd.env(k, &url);
        }
        for k in ["NO_PROXY", "no_proxy"] {
            cmd.env(k, "localhost,127.0.0.1,::1");
        }
    }
}

struct CliRun {
    ok: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
    spawn_error: Option<String>,
}

fn run_cli(args: &[&str]) -> CliRun {
    run_cli_ex(args, false)
}

// with_system_proxy=true 时把系统代理传给 CLI（用于 setup 等可能顺带拉起代理的命令）
fn run_cli_ex(args: &[&str], with_system_proxy: bool) -> CliRun {
    let (Some(node), Some(script)) = (find_node(), find_cli_script()) else {
        return CliRun {
            ok: false,
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            spawn_error: Some("未找到 Node.js 或 Caveman CLI".to_string()),
        };
    };
    let mut cmd = build_cli(&node, &script, args, &[]);
    if with_system_proxy {
        apply_system_proxy_env(&mut cmd);
    }
    let result = match cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(out) => CliRun {
            ok: out.status.success(),
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            spawn_error: None,
        },
        Err(e) => CliRun {
            ok: false,
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            spawn_error: Some(e.to_string()),
        },
    };
    if !result.ok {
        let log_dir = app_data_dir().join("logs");
        let _ = fs::create_dir_all(&log_dir);
        let line = format!(
            "[{}] args={:?} node={:?} script={:?} cwd_ok={} code={:?} spawn_err={:?}\n  stderr={:?}\n  stdout_head={:?}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            args,
            node,
            script,
            node.is_file(),
            result.code,
            result.spawn_error,
            result.stderr.chars().take(500).collect::<String>(),
            result.stdout.chars().take(200).collect::<String>(),
        );
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(log_dir.join("cli-debug.log")) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
    }
    result
}

fn parse_json_loose(s: &str) -> Option<Value> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    if end > start {
        serde_json::from_str::<Value>(&t[start..=end]).ok()
    } else {
        None
    }
}

fn clean_snippet(s: &str, max: usize) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let low = l.to_ascii_lowercase();
        if low.contains("categoryinfo")
            || low.contains("fullyqualifiederrorid")
            || low.contains("+ ~")
            || low.contains("at line:")
            || low.contains("所在位置")
            || low.starts_with("this will ")
            || l.starts_with("DOWNLOAD ")
            || l.starts_with("UPDATE ")
            || l.starts_with("RUN ")
            || l.starts_with("○")
        {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" / ");
        }
        out.push_str(l);
        if out.chars().count() > max {
            break;
        }
        if out.len() > max * 2 {
            break;
        }
    }
    let trimmed: String = out.chars().take(max).collect();
    trimmed
}

fn error_text(run: &CliRun) -> String {
    if let Some(e) = &run.spawn_error {
        return e.clone();
    }
    let primary = clean_snippet(&run.stderr, 240);
    if !primary.is_empty() {
        return primary;
    }
    let secondary = clean_snippet(&run.stdout, 200);
    if !secondary.is_empty() {
        return secondary;
    }
    format!("exit {:?}", run.code)
}

fn sanitize_path(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    let home = home_dir().to_string_lossy().to_string();
    if !home.is_empty() && s.starts_with(&home) {
        let mut res = String::from("%USERPROFILE%");
        res.push_str(&s[home.len()..]);
        return res;
    }
    s
}

fn now_local() -> (String, u64) {
    let now = chrono::Local::now();
    (now.format("%Y-%m-%d %H:%M:%S").to_string(), now.timestamp() as u64)
}

fn to_local_display(ts: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(ts) {
        return dt
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
    }
    ts.to_string()
}

// ───────────────────────────── OS probes ─────────────────────────────

fn probe_health(host: &str, port: u16, timeout_ms: u64) -> Option<HealthInfo> {
    let addr: SocketAddr = format!("{}:{}", host, port).parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let req = format!(
        "GET /health/live HTTP/1.1\r\nHost: {}:{}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        host, port
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_millis(1800);
    while Instant::now() < deadline && buf.len() < 16_384 {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !(head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")) {
        return None;
    }
    let v = parse_json_loose(body)?;
    Some(HealthInfo {
        ok: v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false),
        service: v
            .get("service")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        schema: v
            .get("schema")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        billing: v
            .get("billing")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        raw: body.trim().chars().take(300).collect(),
    })
}

fn health_is_caveman(h: &HealthInfo) -> bool {
    h.ok && (h.service.contains("caveman") || h.schema.contains("caveman"))
}

fn listening_pid(port: u16) -> Option<u32> {
    let out = Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let needle = format!(":{}", port);
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5
            && parts[0].eq_ignore_ascii_case("TCP")
            && (parts[1].ends_with(&needle))
            && (parts[3].eq_ignore_ascii_case("LISTENING")
                || parts[3].to_ascii_uppercase().contains("LISTEN")
                || parts[3].contains("侦听")
                || parts[3].contains("监听"))
        {
            if let Ok(pid) = parts[4].parse::<u32>() {
                return Some(pid);
            }
        }
    }
    None
}

fn process_name(pid: u32) -> Option<String> {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {}", pid), "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    if !first.starts_with('"') {
        return None;
    }
    let name = first.split('"').nth(1)?;
    if name.is_empty() || name.contains("INFO") || name.contains("信息") {
        return None;
    }
    Some(name.to_string())
}

fn process_is_caveman(pid: u32) -> bool {
    match process_name(pid) {
        Some(n) => {
            let low = n.to_ascii_lowercase();
            low.contains("caveman")
        }
        None => false,
    }
}

fn read_run_state(port: u16) -> Option<Value> {
    fs::read_to_string(run_state_path(port))
        .ok()
        .and_then(|s| parse_json_loose(&s))
}

fn report_meta(path: &Path) -> ReportFile {
    match fs::metadata(path) {
        Ok(md) => {
            let (mtime, mtime_ts) = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| {
                    let dt: chrono::DateTime<chrono::Local> = chrono::DateTime::from(std::time::UNIX_EPOCH + d);
                    (dt.format("%Y-%m-%d %H:%M:%S").to_string(), d.as_secs())
                })
                .unwrap_or_else(|| ("".to_string(), 0));
            ReportFile {
                exists: true,
                path: path.to_string_lossy().to_string(),
                size: md.len(),
                mtime,
                mtime_ts,
            }
        }
        Err(_) => ReportFile {
            exists: false,
            path: path.to_string_lossy().to_string(),
            size: 0,
            mtime: String::new(),
            mtime_ts: 0,
        },
    }
}

fn report_path(kind: &str) -> Option<PathBuf> {
    match kind {
        "stats" => Some(reports_dir().join("caveman-stats.html")),
        "learn" => Some(reports_dir().join("caveman-learn.html")),
        _ => None,
    }
}

// ───────────────────────────── snapshot collection (read-only) ─────────────────────────────

fn module_label(id: &str) -> &'static str {
    match id {
        "output" => "精简输出",
        "input" => "输入压缩",
        "waste-fixes" => "减少重复消耗",
        "routing" => "模型路由",
        "scripts" => "脚本输出优化",
        "browse" => "浏览内容压缩",
        _ => "未知模块",
    }
}

fn module_desc(id: &str) -> &'static str {
    match id {
        "output" => "精简工具输出与提示词中的冗余内容，减少不必要的 token 消耗。",
        "input" => "压缩输入上下文，降低重复发送导致的开销。",
        "waste-fixes" => "修正常见的浪费 token 的使用模式。",
        "routing" => "按任务类型选择模型；需要登录 Caveman 账号后才能生效。",
        "scripts" => "优化脚本与命令输出，减少冗长回显。",
        "browse" => "压缩网页浏览内容，降低页面上下文占用。",
        _ => "",
    }
}

fn collect_snapshot(app: &AppHandle) -> Snapshot {
    let snap = collect_snapshot_raw(app);
    if let Ok(mut g) = app.state::<AppState>().snap_cache.lock() {
        *g = Some((Instant::now(), snap.clone()));
    }
    snap
}

fn cli_run_failed(msg: &str) -> CliRun {
    CliRun {
        ok: false,
        code: None,
        stdout: String::new(),
        stderr: String::new(),
        spawn_error: Some(msg.to_string()),
    }
}

fn collect_snapshot_raw(app: &AppHandle) -> Snapshot {
    let (checked_at, checked_ts) = now_local();
    let st = app.state::<AppState>();
    let mut snap = Snapshot {
        checked_at: checked_at.clone(),
        checked_ts,
        ..Default::default()
    };
    snap.start_log_path = Some(start_log_path().to_string_lossy().to_string());

    let node = find_node();
    let script = find_cli_script();
    snap.cli.node = node.as_ref().map(|p| p.to_string_lossy().to_string());
    snap.cli.script = script.as_ref().map(|p| sanitize_path(p));

    let mut svc = ServiceInfo {
        state: "stopped".to_string(),
        host: DEFAULT_HOST.to_string(),
        port: DEFAULT_PORT,
        last_check: checked_at.clone(),
        ..Default::default()
    };

    // reports meta is always available
    snap.reports = ReportsInfo {
        stats: report_meta(&report_path("stats").unwrap_or_else(|| reports_dir().join("caveman-stats.html"))),
        learn: report_meta(&report_path("learn").unwrap_or_else(|| reports_dir().join("caveman-learn.html"))),
    };

    // installed?
    if node.is_none() || script.is_none() {
        let mut msg = String::new();
        if node.is_none() {
            msg.push_str("未找到 Node.js（需要 >= 22.13）");
        }
        if script.is_none() {
            if !msg.is_empty() {
                msg.push_str("；");
            }
            msg.push_str("未找到 @caveman-ai/cli（%APPDATA%\\npm\\node_modules\\@caveman-ai\\cli）");
        }
        snap.cli.installed = false;
        snap.cli.error = Some(msg.clone());
        snap.installed = false;
        svc.state = "not_installed".to_string();
        svc.detail = Some("未安装 Caveman CLI 运行时；请查看安装说明后手动安装。".to_string());
        snap.service = svc;
        snap.modules_error = Some("Caveman CLI 未安装".to_string());
        snap.usage_error = Some("Caveman CLI 未安装".to_string());
        snap.telemetry_error = Some("Caveman CLI 未安装".to_string());
        snap.telemetry = TelemetryInfo { enabled: false, state: "unknown".into(), source: None };
        return snap;
    }

    snap.installed = true;
    snap.cli.installed = true;

    // version (cached)
    let mut ver_opt = st.version.lock().ok().and_then(|g| g.clone());
    if ver_opt.is_none() {
        let r = run_cli(&["--version"]);
        let v = if r.ok {
            if let Some(j) = parse_json_loose(&r.stdout) {
                CliVersion {
                    version: j.get("version").and_then(|x| x.as_str()).map(String::from),
                    binary_release: j.get("binary_release").and_then(|x| x.as_str()).map(String::from),
                    raw: None,
                }
            } else {
                CliVersion { version: None, binary_release: None, raw: Some(r.stdout.trim().chars().take(120).collect()) }
            }
        } else {
            CliVersion { version: None, binary_release: None, raw: Some(error_text(&r)) }
        };
        if let Ok(mut g) = st.version.lock() {
            *g = Some(v.clone());
        }
        ver_opt = Some(v);
    }
    if let Some(v) = &ver_opt {
        snap.cli.version = v.version.clone();
        snap.cli.binary_release = v.binary_release.clone();
        if snap.cli.version.is_none() {
            snap.cli.error = v.raw.clone();
        }
    }

    // 并行发起 4 个只读 CLI 调用：缩短一次快照的总耗时（status 通常最慢，约 1–2 秒），
    // 且整个快照都在阻塞线程池中执行，不影响窗口事件循环。
    let (status_run, doctor_run, tele_run, usage_run) = std::thread::scope(|sc| {
        let h_status = sc.spawn(|| run_cli(&["status", "--json"]));
        let h_doctor = sc.spawn(|| run_cli(&["doctor", "codex"]));
        let h_tele = sc.spawn(|| run_cli(&["telemetry", "status"]));
        let h_usage = sc.spawn(|| run_cli(&["stats", "--days", "30", "--json"]));
        (
            h_status.join().unwrap_or_else(|_| cli_run_failed("status 调用线程异常")),
            h_doctor.join().unwrap_or_else(|_| cli_run_failed("doctor 调用线程异常")),
            h_tele.join().unwrap_or_else(|_| cli_run_failed("telemetry 调用线程异常")),
            h_usage.join().unwrap_or_else(|_| cli_run_failed("stats 调用线程异常")),
        )
    });

    // 1) caveman status --json  (modules / integration / telemetry / today)
    let status_v = if status_run.ok { parse_json_loose(&status_run.stdout) } else { None };
    if status_v.is_none() {
        snap.modules_error = Some(format!("读取 caveman status --json 失败：{}", error_text(&status_run)));
    }
    let mut status_runtime: Option<String> = None;
    if let Some(v) = &status_v {
        snap.signed_in = v
            .pointer("/seat/signed_in")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        status_runtime = v
            .pointer("/agent_traffic/runtime")
            .and_then(|x| x.as_str())
            .map(String::from);
        if let Some(today) = v.get("today") {
            snap.today = TodayInfo {
                spans: today.get("spans").and_then(|x| x.as_u64()).unwrap_or(0),
                tokens_in: today.get("tokens_in").and_then(|x| x.as_u64()).unwrap_or(0),
                would_save_tokens: today.get("would_save_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
            };
        }
        if let Some(tele) = v.get("telemetry") {
            let state = tele.get("state").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
            snap.telemetry = TelemetryInfo { enabled: state == "on", state, source: None };
        }
        // modules
        let mut mods: Vec<ModuleInfo> = Vec::new();
        if let Some(arr) = v.get("modules").and_then(|x| x.as_array()) {
            for m in arr {
                let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let on = m.get("on").and_then(|x| x.as_bool()).unwrap_or(false);
                let active = m.get("active").and_then(|x| x.as_bool()).unwrap_or(false);
                let reason = m.get("reason").and_then(|x| x.as_str()).map(String::from);
                let codex = m
                    .pointer("/perAgent/codex")
                    .and_then(|x| x.as_str())
                    .map(String::from);
                let mut unavailable_reason: Option<String> = None;
                if id == "routing" && !active {
                    if let Some(r) = &reason {
                        if r.contains("sign in") {
                            unavailable_reason = Some("需先登录 Caveman 账号（在终端执行 caveman login）后才会生效。".to_string());
                        }
                    }
                }
                mods.push(ModuleInfo {
                    label: module_label(&id).to_string(),
                    desc: module_desc(&id).to_string(),
                    id,
                    on,
                    active,
                    reason,
                    codex,
                    unavailable_reason,
                });
            }
        }
        snap.modules = mods;

        // integration fallback from native_integrations
        if let Some(arr) = v.get("native_integrations").and_then(|x| x.as_array()) {
            if let Some(cx) = arr.iter().find(|x| x.get("agent").and_then(|a| a.as_str()) == Some("codex")) {
                snap.codex.installed = cx.get("installed").and_then(|x| x.as_bool()).unwrap_or(false);
                snap.codex.state = cx.get("state").and_then(|x| x.as_str()).map(String::from);
                snap.codex.version = cx.get("version").and_then(|x| x.as_str()).map(String::from);
                snap.codex.tested_version = cx.get("tested_version").and_then(|x| x.as_str()).map(String::from);
                snap.codex.version_status = cx.get("version_status").and_then(|x| x.as_str()).map(String::from);
                snap.codex.pack_version = cx.get("pack_version").and_then(|x| x.as_str()).map(String::from);
                snap.codex.drifted = cx.get("drifted").and_then(|x| x.as_bool());
                snap.codex.runtime_reachable = cx.get("runtime_reachable").and_then(|x| x.as_bool());
                if let Some(comps) = cx.get("components") {
                    snap.codex.routing = comps.get("routing").and_then(|x| x.as_bool()).unwrap_or(false);
                    snap.codex.lifecycle_hooks = comps.get("lifecycle_hooks").and_then(|x| x.as_bool()).unwrap_or(false);
                    snap.codex.core = comps.get("core").and_then(|x| x.as_bool()).unwrap_or(false);
                    snap.codex.mcp_recovery = comps.get("mcp_recovery").and_then(|x| x.as_bool()).unwrap_or(false);
                    snap.codex.tool_rewrite = comps.get("tool_rewrite").and_then(|x| x.as_bool()).unwrap_or(false);
                    snap.codex.shared_runtime = comps.get("shared_runtime").and_then(|x| x.as_bool()).unwrap_or(false);
                }
                if let Some(ws) = cx.get("warnings").and_then(|x| x.as_array()) {
                    snap.codex.warnings = ws
                        .iter()
                        .filter_map(|w| w.as_str().map(String::from))
                        .collect();
                }
            }
        }
    }

    // 2) caveman doctor codex (richer integration report)
    if let Some(v) = if doctor_run.ok { parse_json_loose(&doctor_run.stdout) } else { None } {
        snap.codex.installed = v.get("installed").and_then(|x| x.as_bool()).unwrap_or(snap.codex.installed);
        if let Some(s) = v.get("state").and_then(|x| x.as_str()) {
            snap.codex.state = Some(s.to_string());
        }
        if let Some(s) = v.get("version").and_then(|x| x.as_str()) {
            snap.codex.version = Some(s.to_string());
        }
        if let Some(s) = v.get("tested_version").and_then(|x| x.as_str()) {
            snap.codex.tested_version = Some(s.to_string());
        }
        if let Some(s) = v.get("version_status").and_then(|x| x.as_str()) {
            snap.codex.version_status = Some(s.to_string());
        }
        if let Some(s) = v.get("pack_version").and_then(|x| x.as_str()) {
            snap.codex.pack_version = Some(s.to_string());
        }
        snap.codex.drifted = v.get("drifted").and_then(|x| x.as_bool()).or(snap.codex.drifted);
        snap.codex.runtime_reachable = v
            .get("runtime_reachable")
            .and_then(|x| x.as_bool())
            .or(snap.codex.runtime_reachable);
        if let Some(comps) = v.get("components") {
            snap.codex.routing = comps.get("routing").and_then(|x| x.as_bool()).unwrap_or(snap.codex.routing);
            snap.codex.lifecycle_hooks = comps.get("lifecycle_hooks").and_then(|x| x.as_bool()).unwrap_or(snap.codex.lifecycle_hooks);
            snap.codex.core = comps.get("core").and_then(|x| x.as_bool()).unwrap_or(snap.codex.core);
            snap.codex.mcp_recovery = comps.get("mcp_recovery").and_then(|x| x.as_bool()).unwrap_or(snap.codex.mcp_recovery);
            snap.codex.tool_rewrite = comps.get("tool_rewrite").and_then(|x| x.as_bool()).unwrap_or(snap.codex.tool_rewrite);
            snap.codex.shared_runtime = comps.get("shared_runtime").and_then(|x| x.as_bool()).unwrap_or(snap.codex.shared_runtime);
        }
        if let Some(ws) = v.get("warnings").and_then(|x| x.as_array()) {
            snap.codex.warnings = ws.iter().filter_map(|w| w.as_str().map(String::from)).collect();
        }
        snap.codex.trust = v.get("trust").and_then(|x| x.as_str()).map(String::from);
        snap.codex.repair = v.get("repair").and_then(|x| x.as_str()).map(String::from);
    }
    if snap.codex.installed || snap.codex.state.is_some() {
        snap.codex.wired = snap.modules.iter().any(|m| m.codex.as_deref() == Some("wired"));
    }
    snap.codex.config_path = Some(codex_home().join("config.toml").to_string_lossy().to_string());

    // 3) telemetry status
    if tele_run.ok {
        if let Some(v) = parse_json_loose(&tele_run.stdout) {
            let state = v.get("state").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
            snap.telemetry = TelemetryInfo {
                enabled: v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(state == "on"),
                state,
                source: v.get("source").and_then(|x| x.as_str()).map(String::from),
            };
        } else {
            snap.telemetry_error = Some(format!("读取遥测状态失败：{}", error_text(&tele_run)));
        }
    } else {
        snap.telemetry_error = Some(format!("读取遥测状态失败：{}", error_text(&tele_run)));
    }

    // 4) usage: caveman stats --days 30 --json
    if usage_run.ok {
        if let Some(v) = parse_json_loose(&usage_run.stdout) {
            let g = |p: &str| v.pointer(p).and_then(|x| x.as_u64()).unwrap_or(0);
            let gf = |p: &str| v.pointer(p).and_then(|x| x.as_f64());
            let gs = |p: &str| v.pointer(p).and_then(|x| x.as_str()).map(String::from);
            let mut agents: Vec<AgentUsage> = Vec::new();
            if let Some(arr) = v.get("agents").and_then(|x| x.as_array()) {
                for a in arr {
                    agents.push(AgentUsage {
                        agent: a.get("agent").and_then(|x| x.as_str()).unwrap_or("unknown").to_string(),
                        requests: a.get("requests").and_then(|x| x.as_u64()).unwrap_or(0),
                        successful: a.get("successful_requests").and_then(|x| x.as_u64()).unwrap_or(0),
                        failed: a.get("failed_requests").and_then(|x| x.as_u64()).unwrap_or(0),
                    });
                }
            }
            let mut providers: Vec<ProviderUsage> = Vec::new();
            if let Some(arr) = v.get("providers").and_then(|x| x.as_array()) {
                for p in arr {
                    providers.push(ProviderUsage {
                        provider: p.get("provider").and_then(|x| x.as_str()).unwrap_or("unknown").to_string(),
                        requests: p.get("requests").and_then(|x| x.as_u64()).unwrap_or(0),
                        failed: p.get("failed_requests").and_then(|x| x.as_u64()).unwrap_or(0),
                    });
                }
            }
            let mut last_at: Option<String> = None;
            let mut codex_requests = 0u64;
            let codex_agent = agents.iter().find(|a| a.agent == "codex").cloned();
            if let Some(cx) = &codex_agent {
                snap.codex.request_count = cx.requests;
                snap.codex.successful_count = cx.successful;
                snap.codex.failed_count = cx.failed;
                codex_requests = cx.requests;
            }
            // last request time among codex receipts (search whole JSON for timestamp strings)
            let codex_req_timestamps = find_codex_receipt_times(&v);
            if let Some(t) = codex_req_timestamps.last() {
                last_at = Some(t.clone());
            }
            if last_at.is_none() {
                if let Some(t) = find_any_receipt_time(&v) {
                    last_at = Some(t);
                }
            }
            snap.codex.last_request_at = last_at.clone();
            snap.usage = UsageInfo {
                loaded: true,
                window_days: v.pointer("/window/days").and_then(|x| x.as_u64()),
                lifetime: v.pointer("/window/lifetime").and_then(|x| x.as_bool()).unwrap_or(false),
                window_from: gs("/window/from"),
                window_to: gs("/window/to"),
                generated_at: gs("/generated_at"),
                requests: g("/totals/requests"),
                successful: g("/totals/successful_requests"),
                failed: g("/totals/failed_requests"),
                complete_usage: g("/totals/complete_usage_requests"),
                partial_usage: g("/totals/partial_usage_requests"),
                measured: g("/totals/measured_requests"),
                unmeasured: g("/totals/unmeasured_requests"),
                input_tokens: g("/totals/input_tokens"),
                output_tokens: g("/totals/output_tokens"),
                cache_read_tokens: g("/totals/cache_read_tokens"),
                cache_write_tokens: g("/totals/cache_write_tokens"),
                before_tokens: g("/totals/before_tokens"),
                after_tokens: g("/totals/after_tokens"),
                saved_tokens: g("/totals/saved_tokens"),
                observe_would_save_tokens: g("/totals/observe_would_save_tokens"),
                priced_requests: g("/totals/priced_requests"),
                unpriced_requests: g("/totals/unpriced_requests"),
                api_spend_usd: gf("/totals/api_spend_usd"),
                api_savings_usd: gf("/totals/api_savings_usd"),
                api_equivalent_spend_usd: gf("/totals/api_equivalent_spend_usd"),
                api_equivalent_savings_usd: gf("/totals/api_equivalent_savings_usd"),
                basis: gs("/evidence/basis"),
                token_basis: gs("/evidence/token_basis"),
                agents,
                providers,
                last_request_at: last_at,
                caveats_count: v
                    .pointer("/evidence/caveats")
                    .and_then(|x| x.as_array())
                    .map(|a| a.len() as u64)
                    .unwrap_or(0),
            };
            if codex_requests == 0 {
                // keep codex counts as zero, but retain receipts-based last_request_at
            }
        } else {
            snap.usage_error = Some("无法解析 caveman stats --json 的输出".to_string());
        }
    } else {
        snap.usage_error = Some(format!("读取用量统计失败：{}", error_text(&usage_run)));
    }

    // 5) local service probes
    let listening = listening_pid(DEFAULT_PORT);
    let health = probe_health(DEFAULT_HOST, DEFAULT_PORT, 500);
    let health_ok = health.as_ref().map(health_is_caveman).unwrap_or(false);
    let run_state = read_run_state(DEFAULT_PORT);

    svc.port_listening = listening.is_some();
    svc.port_owner_pid = listening;
    if let Some(pid) = listening {
        svc.port_owner_name = process_name(pid);
    }
    svc.health_ok = health_ok;
    svc.health = health.clone();

    let run_pid = run_state
        .as_ref()
        .and_then(|v| v.get("pid").and_then(|x| x.as_u64()))
        .map(|x| x as u32);
    let run_pid_alive = match run_pid {
        Some(pid) => process_name(pid).is_some(),
        None => false,
    };
    if let Some(rs) = &run_state {
        svc.listen = rs.get("listen").and_then(|x| x.as_str()).map(String::from);
        svc.mode = rs.get("mode").and_then(|x| x.as_str()).map(String::from);
        svc.owner = rs.get("owner").and_then(|x| x.as_str()).map(String::from);
        svc.runtime_version = rs.get("version").and_then(|x| x.as_str()).map(String::from);
        svc.started_at = rs
            .get("started_at")
            .and_then(|x| x.as_str())
            .map(to_local_display);
    }

    if health_ok {
        let pid = listening.or(run_pid);
        svc.state = "running".to_string();
        svc.pid = pid;
        if svc.process_name.is_none() {
            svc.process_name = pid.and_then(process_name);
        }
        if svc.listen.is_none() {
            svc.listen = Some(format!("{}:{}", DEFAULT_HOST, DEFAULT_PORT));
        }
        svc.managed_by_app = st.app_started.load(Ordering::SeqCst);
        svc.detail = if svc.mode.as_deref() == Some("record") {
            Some("代理运行在 record（只记录、不修改请求）模式；当前启动流程会请求 compress 模式。".to_string())
        } else {
            None
        };
    } else if let Some(pid) = listening {
        let name = svc.port_owner_name.clone().unwrap_or_default();
        if process_is_caveman(pid) {
            svc.state = "error".to_string();
            svc.pid = Some(pid);
            svc.process_name = Some(name);
            svc.error = Some("Caveman 代理进程正在监听端口，但健康检查未通过（可能仍在启动或已异常）。".to_string());
            svc.detail = Some("可尝试「重新检测」，或停止后重新启动。".to_string());
        } else {
            svc.state = "error".to_string();
            svc.port_conflict = true;
            svc.error = Some(format!(
                "端口 {} 被其他程序占用：{}（PID {}）。为避免误操作，未对该进程做任何处理。",
                DEFAULT_PORT,
                if name.is_empty() { "未知进程" } else { name.as_str() },
                pid
            ));
            svc.detail = Some("请先关闭占用该端口的程序，再重新检测或启动服务。".to_string());
        }
    } else {
        // nothing listening
        if run_state.is_some() && run_pid_alive {
            svc.state = "error".to_string();
            svc.pid = run_pid;
            svc.process_name = run_pid.and_then(process_name);
            svc.error = Some("检测到运行记录对应的进程仍在，但端口未监听；请尝试重新启动或停止服务。".to_string());
        } else {
            if run_state.is_some() && !run_pid_alive {
                svc.stale_run_file = true;
                svc.detail = Some("发现上次运行留下的失效记录（进程已不存在），已忽略。".to_string());
            }
            svc.state = "stopped".to_string();
            if let Some(rt) = &status_runtime {
                if rt == "running" {
                    svc.detail = Some("CLI 上报 runtime=running，但本地 127.0.0.1:8787 无监听且健康检查失败；以实际探测为准。".to_string());
                }
            }
        }
    }

    // runtime setup completeness (explains a stopped-but-broken install)
    if svc.state == "stopped" && !svc.port_conflict {
        let setup_run = run_cli(&["setup", "--json"]);
        if let Some(v) = if setup_run.ok { parse_json_loose(&setup_run.stdout) } else { None } {
            let ready = v.get("ready").and_then(|x| x.as_bool()).unwrap_or(true);
            let missing: Vec<String> = v
                .get("binaries")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|b| b.get("required").and_then(|r| r.as_bool()).unwrap_or(false))
                        .filter(|b| {
                            b.get("without")
                                .and_then(|w| w.as_str())
                                .map(|w| !w.is_empty())
                                .unwrap_or(false)
                        })
                        .filter_map(|b| b.get("name").and_then(|n| n.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if !ready || !missing.is_empty() {
                svc.state = "error".to_string();
                svc.error = Some(format!(
                    "Caveman 运行时组件不完整{}",
                    if missing.is_empty() {
                        String::new()
                    } else {
                        format!("，缺少：{}", missing.join("、"))
                    }
                ));
                svc.detail = Some(
                    "可在终端执行 caveman setup --install 修复后重新检测（本应用不会自动安装）。"
                        .to_string(),
                );
            }
        }
    }

    snap.service = svc;

    // notes
    let mut notes: Vec<String> = Vec::new();
    if snap.codex.version_status.as_deref() == Some("older") {
        notes.push(format!(
            "本机 {} 低于 Caveman 测试版本 {}，接入后部分能力可能不兼容。",
            snap.codex.version.clone().unwrap_or_else(|| "Codex CLI".into()),
            snap.codex.tested_version.clone().unwrap_or_else(|| "未知".into())
        ));
    }
    if snap.codex.installed && !snap.codex.lifecycle_hooks {
        notes.push("Caveman 的 Codex 生命周期 hooks 尚未在 Codex 内被信任；如浏览器/插件层面提示 /hooks 授权，由你自行决定是否信任（本应用不会代为信任）。".to_string());
    }
    if snap.service.stale_run_file {
        notes.push("检测到失效的运行记录文件（run/8787.json），其记录的进程已不存在；应用会在下次启动服务时由官方命令覆盖。".to_string());
    }
    snap.notes = notes;
    snap.app_started = st.app_started.load(Ordering::SeqCst);

    snap
}

fn find_any_receipt_time(v: &Value) -> Option<String> {
    let arr = v.get("receipts")?.as_array()?;
    let mut max: Option<String> = None;
    for r in arr {
        if let Some(ts) = r.get("timestamp").and_then(|x| x.as_str()) {
            if max.as_ref().map(|m| ts > m.as_str()).unwrap_or(true) {
                max = Some(ts.to_string());
            }
        }
    }
    max
}

fn find_codex_receipt_times(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(arr) = v.get("receipts").and_then(|x| x.as_array()) {
        for r in arr {
            let agent = r.get("agent").and_then(|x| x.as_str()).unwrap_or("");
            if agent == "codex" {
                if let Some(ts) = r.get("timestamp").and_then(|x| x.as_str()) {
                    out.push(ts.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

// ───────────────────────────── service operations ─────────────────────────────

fn probe_until(ok_timeout: Duration) -> bool {
    let deadline = Instant::now() + ok_timeout;
    loop {
        if let Some(h) = probe_health(DEFAULT_HOST, DEFAULT_PORT, 400) {
            if health_is_caveman(&h) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn spawn_supervisor() -> Result<u32, String> {
    let node = find_node().ok_or_else(|| "未找到 Node.js".to_string())?;
    let script = find_cli_script().ok_or_else(|| "未找到 Caveman CLI".to_string())?;
    let log_path = start_log_path();
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建日志目录失败：{}", e))?;
    }
    let out = fs::File::create(&log_path).map_err(|e| format!("创建启动日志失败：{}", e))?;
    let err = out.try_clone().map_err(|e| format!("创建启动日志失败：{}", e))?;
    let mut cmd = build_cli(&node, &script, &["start"], &[("CAVEMAN_MODE", "compress")]);
    // 让代理由此继承系统代理（VPN）信息，否则直连 chatgpt.com 会超时（cave_upstream_unreachable）
    apply_system_proxy_env(&mut cmd);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::from(out));
    cmd.stderr(Stdio::from(err));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    let child = cmd.spawn().map_err(|e| format!("拉起代理进程失败：{}", e))?;
    let pid = child.id();
    drop(child);
    Ok(pid)
}

fn tail_start_log() -> String {
    let p = start_log_path();
    match fs::read(&p) {
        Ok(buf) => {
            let text = String::from_utf8_lossy(&buf).to_string();
            let t = text.trim();
            if t.is_empty() {
                String::new()
            } else {
                let chars: Vec<char> = t.chars().collect();
                let start = chars.len().saturating_sub(300);
                let tail: String = chars[start..].iter().collect();
                format!("启动日志末尾：{}", tail.replace('\n', " / "))
            }
        }
        Err(_) => String::new(),
    }
}

fn codex_backup_dir() -> PathBuf {
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    app_data_dir().join("backups").join(format!("codex-{}", ts))
}

fn backup_codex_files() -> Result<PathBuf, String> {
    let dir = codex_backup_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{}", e))?;
    let mut manifest: Vec<String> = Vec::new();
    for name in ["config.toml", "hooks.json"] {
        let src = codex_home().join(name);
        if src.is_file() {
            fs::copy(&src, dir.join(name)).map_err(|e| format!("备份 {} 失败：{}", name, e))?;
            manifest.push(format!("{}", name));
        }
    }
    let _ = fs::write(dir.join("manifest.txt"), manifest.join("\n"));
    Ok(dir)
}

fn restore_codex_files(dir: &Path) {
    let manifest = fs::read_to_string(dir.join("manifest.txt")).unwrap_or_default();
    let present: Vec<&str> = manifest.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    for name in ["config.toml", "hooks.json"] {
        let dst = codex_home().join(name);
        if present.contains(&name) && dir.join(name).is_file() {
            let _ = fs::copy(dir.join(name), &dst);
        } else if !present.contains(&name) && dst.is_file() {
            // 该文件在操作前不存在：回滚时移除新产生的文件
            let _ = fs::remove_file(&dst);
        }
    }
    let _ = fs::write(
        dir.join("restore.log"),
        format!("restored at {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S")),
    );
}

fn wait_port_closed(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if listening_pid(DEFAULT_PORT).is_none() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn do_start(app: &AppHandle) -> Result<Snapshot, String> {
    let st = app.state::<AppState>();
    let before = collect_snapshot(app);
    if !before.installed {
        return Err("未检测到 Caveman CLI 或 Node.js，请先按安装说明完成安装。".to_string());
    }
    if before.service.state == "running" {
        if before.codex.wired {
            return Ok(before);
        }
        // 代理已在运行（例如外部启动）但 Codex 尚未接入：只补做官方接入，不新建第二个代理。
        let backup = backup_codex_files().ok();
        let r = run_cli_ex(&["setup", "--agent-native", "codex"], true);
        if !r.ok {
            if let Some(dir) = &backup {
                restore_codex_files(dir);
            }
            return Err(format!(
                "代理已在运行，但重新接入 Codex 失败，已回滚配置：{}",
                error_text(&r)
            ));
        }
        let snap = collect_snapshot(app);
        apply_tray(app, &snap);
        return Ok(snap);
    }
    if before.service.port_conflict {
        return Err(format!(
            "端口 {} 被其他程序占用（{}）。为避免误操作，未启动服务。",
            DEFAULT_PORT,
            before.service.error.clone().unwrap_or_default()
        ));
    }

    let backup = backup_codex_files().ok();
    let attempted_rewire = !before.codex.wired;

    if attempted_rewire {
        // 官方“重新接入”入口：会写入 Codex 配置/hooks/MCP，并可能顺带拉起代理
        let r = run_cli_ex(&["setup", "--agent-native", "codex"], true);
        if !r.ok {
            if let Some(dir) = &backup {
                restore_codex_files(dir);
            }
            return Err(format!(
                "重新接入 Codex 失败，已回滚配置：{}",
                error_text(&r)
            ));
        }
    }

    // official setup may have started the runtime already
    let mut up = probe_until(Duration::from_millis(5000));
    if !up {
        if let Err(e) = spawn_supervisor() {
            if attempted_rewire {
                if let Some(dir) = &backup {
                    restore_codex_files(dir);
                }
            }
            return Err(e);
        }
        up = probe_until(Duration::from_millis(15000));
    }
    if !up {
        let _ = run_cli(&["stop"]);
        let _ = wait_port_closed(Duration::from_millis(3000));
        if attempted_rewire {
            if let Some(dir) = &backup {
                restore_codex_files(dir);
            }
        }
        let tail = tail_start_log();
        let mut msg = format!(
            "代理未能在超时内通过健康检查（127.0.0.1:{}）。",
            DEFAULT_PORT
        );
        if !tail.is_empty() {
            msg.push(' ');
            msg.push_str(&tail);
        }
        return Err(msg);
    }

    st.app_started.store(true, Ordering::SeqCst);
    let snap = collect_snapshot(app);
    apply_tray(app, &snap);
    Ok(snap)
}

fn do_stop(app: &AppHandle) -> Result<Snapshot, String> {
    let st = app.state::<AppState>();
    let before = collect_snapshot(app);
    if before.service.port_conflict {
        return Err(format!(
            "端口 {} 被其他程序占用（{}），未对该进程做任何处理。",
            DEFAULT_PORT,
            before.service.error.clone().unwrap_or_default()
        ));
    }

    if before.codex.wired {
        let backup = backup_codex_files().ok();
        let r = run_cli(&["disable", "codex"]);
        if !r.ok {
            if let Some(dir) = &backup {
                restore_codex_files(dir);
            }
            return Err(format!(
                "解除 Codex 接入失败，服务保持运行以免中断 Codex：{}",
                error_text(&r)
            ));
        }
    }

    let listener = listening_pid(DEFAULT_PORT);
    let need_stop = before.service.state == "running"
        || listener.map(process_is_caveman).unwrap_or(false);
    if need_stop {
        let r = run_cli(&["stop"]);
        if !r.ok {
            return Err(format!("caveman stop 失败：{}", error_text(&r)));
        }
        if !wait_port_closed(Duration::from_millis(9000)) {
            return Err(format!(
                "已请求停止，但端口 {} 仍在监听；请点击重新检测确认状态。",
                DEFAULT_PORT
            ));
        }
    }

    st.app_started.store(false, Ordering::SeqCst);
    let snap = collect_snapshot(app);
    apply_tray(app, &snap);
    Ok(snap)
}

// ───────────────────────────── tray ─────────────────────────────

fn build_tray_menu(app: &AppHandle, running: bool, installed: bool, state: &str) -> tauri::Result<Menu<tauri::Wry>> {
    let status_text = match state {
        "running" => format!("● 运行中 · {}:{}", DEFAULT_HOST, DEFAULT_PORT),
        "error" => "⚠ 服务异常".to_string(),
        "not_installed" => "○ 未安装 Caveman CLI".to_string(),
        _ => "○ 已停止".to_string(),
    };
    let status_i = MenuItem::with_id(app, "status", status_text.as_str(), false, None::<&str>)?;
    let open_i = MenuItem::with_id(app, "open", "打开主窗口", true, None::<&str>)?;
    let can_start = installed && !running && state != "not_installed";
    let start_i = MenuItem::with_id(app, "start", "启动服务", can_start, None::<&str>)?;
    let stop_i = MenuItem::with_id(app, "stop", "停止服务", running, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_i = MenuItem::with_id(app, "quit", "退出…", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[&status_i, &sep1, &open_i, &start_i, &stop_i, &sep2, &quit_i],
    )
}

fn apply_tray(app: &AppHandle, snap: &Snapshot) {
    let running = snap.service.state == "running";
    let state = snap.service.state.as_str();
    if let Ok(menu) = build_tray_menu(app, running, snap.installed, state) {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let _ = tray.set_menu(Some(menu));
            let tip = match state {
                "running" => format!("Caveman 用量助手 · 运行中 · {}:{}", DEFAULT_HOST, DEFAULT_PORT),
                "error" => "Caveman 用量助手 · 服务异常".to_string(),
                "not_installed" => "Caveman 用量助手 · 未安装 CLI".to_string(),
                _ => "Caveman 用量助手 · 已停止".to_string(),
            };
            let _ = tray.set_tooltip(Some(tip.as_str()));
        }
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn handle_tray_menu(app: &AppHandle, id: &str) {
    match id {
        "open" => show_main_window(app),
        "start" => {
            show_main_window(app);
            let _ = app.emit("tray-action", "start");
        }
        "stop" => {
            show_main_window(app);
            let _ = app.emit("tray-action", "stop");
        }
        "quit" => {
            show_main_window(app);
            let _ = app.emit("tray-action", "quit");
        }
        _ => {}
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_tray_menu(app, false, true, "stopped")?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("Caveman 用量助手")
        .on_menu_event(|app, event| {
            handle_tray_menu(app, event.id().as_ref());
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                show_main_window(tray.app_handle());
            }
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                show_main_window(tray.app_handle());
            }
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

// ───────────────────────────── commands ─────────────────────────────

#[tauri::command]
async fn get_state(app: AppHandle, force: Option<bool>) -> Result<Snapshot, String> {
    let app2 = app.clone();
    let force = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let snap = cached_snapshot(&app2, force);
        apply_tray(&app2, &snap);
        snap
    })
    .await
    .map_err(|e| format!("状态检测异常：{}", e))
}

#[tauri::command]
async fn start_service(app: AppHandle) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        do_start(&app)
    })
    .await
    .map_err(|e| format!("启动操作异常：{}", e))?
}

#[tauri::command]
async fn stop_service(app: AppHandle) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        do_stop(&app)
    })
    .await
    .map_err(|e| format!("停止操作异常：{}", e))?
}

#[tauri::command]
async fn set_module(app: AppHandle, id: String, on: bool) -> Result<Snapshot, String> {
    if !MODULE_ALLOWED.contains(&id.as_str()) {
        return Err("未知模块".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        let verb = if on { "on" } else { "off" };
        let r = run_cli(&[verb, &id, "--yes"]);
        let snap = collect_snapshot(&app);
        apply_tray(&app, &snap);
        if !r.ok {
            return Err(format!(
                "切换「{}」失败，已重新读取真实状态：{}",
                module_label(&id),
                error_text(&r)
            ));
        }
        Ok(snap)
    })
    .await
    .map_err(|e| format!("模块切换异常：{}", e))?
}

#[tauri::command]
async fn set_telemetry(app: AppHandle, on: bool) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        let verb = if on { "on" } else { "off" };
        let r = run_cli(&["telemetry", verb]);
        let snap = collect_snapshot(&app);
        apply_tray(&app, &snap);
        if !r.ok {
            return Err(format!(
                "切换遥测失败，已重新读取真实状态：{}",
                error_text(&r)
            ));
        }
        Ok(snap)
    })
    .await
    .map_err(|e| format!("遥测切换异常：{}", e))?
}

#[tauri::command]
async fn get_report(kind: String) -> Result<ReportPayload, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = report_path(&kind).ok_or_else(|| "未知的报告类型".to_string())?;
        let file = report_meta(&p);
        let html = if file.exists {
            fs::read_to_string(&p).ok()
        } else {
            None
        };
        Ok(ReportPayload { kind, file, html })
    })
    .await
    .map_err(|e| format!("读取报告异常：{}", e))?
}

#[tauri::command]
async fn refresh_report(
    app: AppHandle,
    kind: String,
    days: Option<u32>,
    all_time: Option<bool>,
) -> Result<ReportPayload, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        let p = report_path(&kind).ok_or_else(|| "未知的报告类型".to_string())?;
        if kind == "stats" {
            let path_str = p.to_string_lossy().to_string();
            let mut args: Vec<String> = vec!["stats".to_string()];
            if all_time.unwrap_or(false) {
                args.push("--all-time".to_string());
            } else {
                let d = days.unwrap_or(30).clamp(1, 660);
                args.push("--days".to_string());
                args.push(d.to_string());
            }
            args.push("--out".to_string());
            args.push(path_str);
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let r = run_cli(&argrefs);
            if !r.ok {
                return Err(format!(
                    "重新生成用量统计报告失败：{}",
                    error_text(&r)
                ));
            }
        } else if kind == "learn" {
            let r = run_cli(&["learn", "--json"]);
            if !r.ok {
                return Err(format!("运行消耗分析失败：{}", error_text(&r)));
            }
        } else {
            return Err("未知的报告类型".to_string());
        }
        let file = report_meta(&p);
        let html = if file.exists {
            fs::read_to_string(&p).ok()
        } else {
            None
        };
        if html.is_none() && kind == "stats" {
            return Err("命令已执行，但未找到生成的报告文件。".to_string());
        }
        let snap = collect_snapshot(&app);
        apply_tray(&app, &snap);
        Ok(ReportPayload { kind, file, html })
    })
    .await
    .map_err(|e| format!("刷新报告异常：{}", e))?
}

#[tauri::command]
async fn open_report(kind: String) -> Result<(), String> {
    let p = report_path(&kind).ok_or_else(|| "未知的报告类型".to_string())?;
    if !p.is_file() {
        return Err("报告文件尚不存在，请先刷新生成。".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        Command::new("explorer.exe")
            .arg(&p)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法调用系统浏览器打开报告：{}", e))
    })
    .await
    .map_err(|e| format!("打开报告异常：{}", e))?
}

type WinHandle = *mut core::ffi::c_void;

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd: WinHandle) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: WinHandle) -> WinHandle;
    fn CloseClipboard() -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> WinHandle;
    fn GlobalLock(mem: WinHandle) -> *mut core::ffi::c_void;
    fn GlobalUnlock(mem: WinHandle) -> i32;
    fn GlobalFree(mem: WinHandle) -> WinHandle;
}

fn set_clipboard_text(text: &str) -> Result<(), String> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("打开剪贴板失败（可能被其他程序临时占用），请重试".to_string());
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return Err("清空剪贴板失败".to_string());
        }
        let h = GlobalAlloc(0x0002, wide.len() * 2);
        if h.is_null() {
            CloseClipboard();
            return Err("分配剪贴板内存失败".to_string());
        }
        let p = GlobalLock(h) as *mut u16;
        if p.is_null() {
            GlobalFree(h);
            CloseClipboard();
            return Err("锁定剪贴板内存失败".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        GlobalUnlock(h);
        if SetClipboardData(13, h).is_null() {
            GlobalFree(h);
            CloseClipboard();
            return Err("写入剪贴板失败".to_string());
        }
        CloseClipboard();
    }
    Ok(())
}

#[tauri::command]
fn copy_to_clipboard(text: String) -> Result<(), String> {
    set_clipboard_text(&text)
}

#[tauri::command]
async fn build_diagnostics(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let snap = collect_snapshot(&app);
        apply_tray(&app, &snap);
        build_diagnostics_text(&snap)
    })
    .await
    .map_err(|e| format!("生成诊断信息异常：{}", e))
}

fn build_diagnostics_text(snap: &Snapshot) -> String {
    let mut s = String::new();
    s.push_str("Caveman for Windows 诊断信息（已脱敏）\n");
    s.push_str("========================================\n");
    s.push_str(&format!("生成时间: {}\n", snap.checked_at));
    s.push_str(&format!(
        "CLI: installed={} version={} release={} node={} script={}\n",
        snap.cli.installed,
        snap.cli.version.clone().unwrap_or_else(|| "-".into()),
        snap.cli.binary_release.clone().unwrap_or_else(|| "-".into()),
        snap.cli.node.clone().unwrap_or_else(|| "-".into()),
        snap.cli.script.clone().unwrap_or_else(|| "-".into()),
    ));
    if let Some(e) = &snap.cli.error {
        s.push_str(&format!("CLI 错误: {}\n", e));
    }
    s.push_str("\n[服务]\n");
    s.push_str(&format!(
        "state={} listen={}:{} pid={} process={} mode={} owner={} health_ok={} port_conflict={} stale_run_file={} managed_by_app={}\n",
        snap.service.state,
        snap.service.host,
        snap.service.port,
        snap.service.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
        snap.service.process_name.clone().unwrap_or_else(|| "-".into()),
        snap.service.mode.clone().unwrap_or_else(|| "-".into()),
        snap.service.owner.clone().unwrap_or_else(|| "-".into()),
        snap.service.health_ok,
        snap.service.port_conflict,
        snap.service.stale_run_file,
        snap.service.managed_by_app,
    ));
    if let Some(e) = &snap.service.error {
        s.push_str(&format!("错误: {}\n", e));
    }
    if let Some(d) = &snap.service.detail {
        s.push_str(&format!("说明: {}\n", d));
    }
    s.push_str("\n[Codex 接入]\n");
    s.push_str(&format!(
        "wired={} installed={} state={} version={} tested_version={} version_status={} pack={} drifted={}\n",
        snap.codex.wired,
        snap.codex.installed,
        snap.codex.state.clone().unwrap_or_else(|| "-".into()),
        snap.codex.version.clone().unwrap_or_else(|| "-".into()),
        snap.codex.tested_version.clone().unwrap_or_else(|| "-".into()),
        snap.codex.version_status.clone().unwrap_or_else(|| "-".into()),
        snap.codex.pack_version.clone().unwrap_or_else(|| "-".into()),
        snap.codex.drifted.map(|b| b.to_string()).unwrap_or_else(|| "-".into()),
    ));
    s.push_str(&format!(
        "components: routing={} lifecycle_hooks={} core={} mcp_recovery={} tool_rewrite={} shared_runtime={}\n",
        snap.codex.routing,
        snap.codex.lifecycle_hooks,
        snap.codex.core,
        snap.codex.mcp_recovery,
        snap.codex.tool_rewrite,
        snap.codex.shared_runtime,
    ));
    if let Some(t) = &snap.codex.trust {
        s.push_str(&format!("trust: {}\n", t));
    }
    for w in &snap.codex.warnings {
        s.push_str(&format!("warning: {}\n", w));
    }
    s.push_str(&format!(
        "记录到的 Codex 请求: total={} ok={} failed={} last={}\n",
        snap.codex.request_count,
        snap.codex.successful_count,
        snap.codex.failed_count,
        snap.codex.last_request_at.clone().unwrap_or_else(|| "-".into()),
    ));

    s.push_str("\n[压缩模块]\n");
    if snap.modules.is_empty() {
        s.push_str(&format!("（不可用）{}\n", snap.modules_error.clone().unwrap_or_default()));
    }
    for m in &snap.modules {
        s.push_str(&format!(
            "- {} ({}): on={} active={} codex={} reason={}\n",
            m.id,
            m.label,
            m.on,
            m.active,
            m.codex.clone().unwrap_or_else(|| "-".into()),
            m.reason.clone().unwrap_or_else(|| "-".into())
        ));
    }

    s.push_str("\n[遥测]\n");
    s.push_str(&format!(
        "state={} enabled={} source={} err={}\n",
        snap.telemetry.state,
        snap.telemetry.enabled,
        snap.telemetry.source.clone().unwrap_or_else(|| "-".into()),
        snap.telemetry_error.clone().unwrap_or_else(|| "-".into()),
    ));

    s.push_str("\n[用量（近 30 天统计，UTC 窗口）]\n");
    if snap.usage.loaded {
        s.push_str(&format!(
            "requests={} successful={} failed={} measured={} unmeasured={} complete={} partial={}\n",
            snap.usage.requests,
            snap.usage.successful,
            snap.usage.failed,
            snap.usage.measured,
            snap.usage.unmeasured,
            snap.usage.complete_usage,
            snap.usage.partial_usage,
        ));
        s.push_str(&format!(
            "tokens in={} out={} cache_read={} cache_write={} saved={} basis={}\n",
            snap.usage.input_tokens,
            snap.usage.output_tokens,
            snap.usage.cache_read_tokens,
            snap.usage.cache_write_tokens,
            snap.usage.saved_tokens,
            snap.usage.basis.clone().unwrap_or_else(|| "-".into()),
        ));
    } else {
        s.push_str(&format!("不可用: {}\n", snap.usage_error.clone().unwrap_or_default()));
    }

    s.push_str("\n[报告]\n");
    s.push_str(&format!(
        "stats: exists={} size={} mtime={}\nlearn: exists={} size={} mtime={}\n",
        snap.reports.stats.exists,
        snap.reports.stats.size,
        snap.reports.stats.mtime,
        snap.reports.learn.exists,
        snap.reports.learn.size,
        snap.reports.learn.mtime,
    ));

    if !snap.notes.is_empty() {
        s.push_str("\n[提示]\n");
        for n in &snap.notes {
            s.push_str(&format!("- {}\n", n));
        }
    }
    s.push_str("\n注：本文本不包含运行时令牌（shutdown_token / instance_token）、账号凭据或会话内容。\n");
    s
}

#[tauri::command]
async fn quit_app(app: AppHandle, stop_service: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let lock = st.op_lock.clone();
        let _guard = lock.lock().map_err(|_| "操作锁异常，请重试".to_string())?;
        if stop_service {
            do_stop(&app)?;
        }
        st.allow_exit.store(true, Ordering::SeqCst);
        app.exit(0);
        Ok(())
    })
    .await
    .map_err(|e| format!("退出操作异常：{}", e))?
}

// ───────────────────────────── main ─────────────────────────────

fn main() {
    tauri::Builder::default()
        .manage(AppState::new())
        .setup(|app| {
            let handle = app.handle().clone();
            if let Err(e) = create_tray(&handle) {
                eprintln!("tray init failed: {e}");
            }
            // 启动时只做只读状态检测；不启动任何服务
            std::thread::spawn(move || {
                let snap = collect_snapshot(&handle);
                apply_tray(&handle, &snap);
                let _ = handle.emit("state-refreshed", &snap);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let st = app.state::<AppState>();
                if !st.allow_exit.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            start_service,
            stop_service,
            set_module,
            set_telemetry,
            get_report,
            refresh_report,
            open_report,
            copy_to_clipboard,
            build_diagnostics,
            quit_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running Caveman Desk");
}
