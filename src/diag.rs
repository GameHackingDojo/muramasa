use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::atomic::AtomicUsize;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[path = "logcat.rs"]
mod logcat;
#[allow(unused_imports)]
pub use logcat::{Group, GroupState, Module, GROUPS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
  Host,
  Fd,
  Probe,
  Watchpoint,
}

impl Source {
  pub fn as_str(self) -> &'static str {
    match self {
      Source::Host => "host",
      Source::Fd => "fd",
      Source::Probe => "probe",
      Source::Watchpoint => "watchpoint",
    }
  }
}

#[derive(Clone, Debug)]
pub struct Record {
  pub seq: u64,
  pub at: Duration,
  pub source: Source,
  pub module: Option<&'static str>,
  pub text: String,
}

static START: OnceLock<Instant> = OnceLock::new();
static SEQ: AtomicU64 = AtomicU64::new(1);
static LOG_FILE_ENABLED: AtomicBool = AtomicBool::new(true);
static LOG_FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
static CARRY: Mutex<Vec<u8>> = Mutex::new(Vec::new());

const MAX_CARRY: usize = 64 * 1024;
const MAX_BUFFERED: usize = 8192;
pub const MAX_WATCHPOINT_SIZE: u64 = 4 * 1024 * 1024;

#[cfg(unix)]
static CONSOLE_FD: AtomicI32 = AtomicI32::new(-1);

fn window_state() -> &'static Mutex<(u64, Vec<String>)> {
  static BUF: Mutex<(u64, Vec<String>)> = Mutex::new((0, Vec::new()));
  &BUF
}

pub fn init(log_to_file: bool, overrides: &BTreeMap<String, bool>) {
  let _ = START.set(Instant::now());
  LOG_FILE_ENABLED.store(log_to_file, Ordering::Relaxed);
  logcat::init(overrides);
  tee_stderr();
}

pub fn elapsed() -> Duration {
  START.get().map(|t0| t0.elapsed()).unwrap_or_default()
}

pub fn set_file_enabled(enabled: bool) {
  LOG_FILE_ENABLED.store(enabled, Ordering::Relaxed);
  if !enabled {
    if let Ok(mut slot) = LOG_FILE.lock() {
      *slot = None;
    }
  }
  publish("[log] session log file ".to_string() + if enabled { "enabled" } else { "disabled" });
}

pub fn file_enabled() -> bool {
  LOG_FILE_ENABLED.load(Ordering::Relaxed)
}

pub fn enabled(key: &str) -> bool { logcat::enabled(key) }
pub fn set_enabled(key: &str, on: bool) { logcat::set_enabled(key, on) }
pub fn group_state(group: &str) -> GroupState { logcat::group_state(group) }
pub fn set_group(group: &str, on: bool) { logcat::set_group(group, on) }
pub fn reset_to_defaults() { logcat::reset_to_defaults() }
pub fn overrides() -> BTreeMap<String, bool> { logcat::overrides() }
pub fn modules_in(group: &str) -> impl Iterator<Item = &'static Module> { logcat::modules_in(group) }

pub fn len() -> u64 {
  window_state().lock().map(|s| s.0 + s.1.len() as u64).unwrap_or(0)
}

pub fn read_since(count: u64) -> Vec<String> {
  window_state().lock().map(|s| {
    if count <= s.0 {
      return s.1.clone();
    }
    let skip = (count - s.0) as usize;
    if skip >= s.1.len() { Vec::new() } else { s.1[skip..].to_vec() }
  }).unwrap_or_default()
}

pub fn clear() {
  if let Ok(mut s) = window_state().lock() {
    s.0 = 0;
    s.1.clear();
  }
}

pub fn publish(text: String) {
  emit(record(Source::Host, text));
}

pub fn publish_from(source: Source, text: String) {
  emit(record(source, text));
}

pub fn publish_line(text: String) {
  emit(record(Source::Fd, text));
}

pub fn ingest_bytes(bytes: &[u8]) {
  if bytes.is_empty() {
    return;
  }
  let mut lines = Vec::new();
  {
    let Ok(mut carry) = CARRY.lock() else { return };
    carry.extend_from_slice(bytes);
    let mut start = 0usize;
    let mut i = 0usize;
    while i < carry.len() {
      if carry[i] == b'\n' {
        lines.push(trim_line(&carry[start..i]));
        start = i + 1;
      }
      i += 1;
    }
    if start > 0 {
      carry.drain(..start);
    }
    if carry.len() > MAX_CARRY {
      lines.push(trim_line(&carry));
      carry.clear();
    }
  }
  for line in lines {
    emit(record(Source::Fd, line));
  }
}

fn trim_line(line: &[u8]) -> String {
  String::from_utf8_lossy(line).trim_end_matches('\r').to_string()
}

fn record(source: Source, text: String) -> Record {
  let module = logcat::owner_of(&text).map(|i| logcat::MODULES[i].key);
  Record {
    seq: SEQ.fetch_add(1, Ordering::Relaxed),
    at: elapsed(),
    source,
    module,
    text,
  }
}

fn emit(rec: Record) {
  write_file(&rec);
  let visible = logcat::passes(&rec.text);
  if visible {
    let mut out = rec.text.as_bytes().to_vec();
    out.push(b'\n');
    write_console(&out);
    push_window(format_record(&rec, false));
  }
}

fn format_record(rec: &Record, with_module: bool) -> String {
  let mut out = format!("[+{:>9.3}ms] [#{:06}] [{}]", rec.at.as_secs_f64() * 1000.0, rec.seq, rec.source.as_str());
  if with_module {
    if let Some(module) = rec.module {
      out.push('[');
      out.push_str(module);
      out.push(']');
    }
    out.push(' ');
  }
  out.push_str(&rec.text);
  out
}

fn push_window(line: String) {
  if let Ok(mut s) = window_state().lock() {
    s.1.push(line);
    if s.1.len() > MAX_BUFFERED {
      let excess = s.1.len() - MAX_BUFFERED;
      s.1.drain(..excess);
      s.0 += excess as u64;
    }
  }
}

fn write_file(rec: &Record) {
  if rec.text.is_empty() || !file_enabled() {
    return;
  }
  let mut line = format_record(rec, true);
  line.push('\n');
  if let Ok(mut slot) = LOG_FILE.lock() {
    if slot.is_none() {
      *slot = open();
    }
    if let Some(file) = slot.as_mut() {
      let _ = file.write_all(line.as_bytes());
      let _ = file.flush();
    }
  }
}

fn open() -> Option<std::fs::File> {
  let path = session_log_path()?;
  std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
}

fn session_log_path() -> Option<PathBuf> {
  let conf_dir = crate::CONSTS.conf_dir.clone();
  std::fs::create_dir_all(&conf_dir).ok()?;
  let n = time::OffsetDateTime::now_utc();
  let name = format!("muramasa-{:04}{:02}{:02}-{:02}{:02}{:02}.log", n.year(), n.month() as u8, n.day(), n.hour(), n.minute(), n.second());
  let path = conf_dir.join(name);
  rotate(&conf_dir);
  Some(path)
}

fn rotate(conf_dir: &Path) {
  if let Ok(rd) = std::fs::read_dir(conf_dir) {
    let mut logs: Vec<PathBuf> = rd
      .filter_map(|e| e.ok())
      .map(|e| e.path())
      .filter(|p| {
        p.file_name()
          .map(|n| {
            let s = n.to_string_lossy();
            s.starts_with("muramasa-") && s.ends_with(".log")
          })
          .unwrap_or(false)
      })
      .collect();
    logs.sort();
    logs.reverse();
    for old in logs.iter().skip(10) {
      let _ = std::fs::remove_file(old);
    }
  }
}

pub fn watchpoint_size(path: &Path) -> u64 {
  std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

pub fn write_watchpoint(path: &Path, size: &mut u64, text: &str) {
  if *size + text.len() as u64 > MAX_WATCHPOINT_SIZE {
    let rotated = path.with_extension("log.1");
    let _ = std::fs::copy(path, &rotated);
    let _ = std::fs::File::create(path);
    *size = 0;
  }
  if let Some(parent) = path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
    if file.write_all(text.as_bytes()).is_ok() {
      *size += text.len() as u64;
    }
    let _ = file.flush();
  }
}

#[cfg(unix)]
fn write_console(bytes: &[u8]) {
  let fd = CONSOLE_FD.load(Ordering::Acquire);
  if fd >= 0 {
    let mut off = 0usize;
    while off < bytes.len() {
      let w = unsafe { libc::write(fd, bytes.as_ptr().add(off) as *const libc::c_void, bytes.len() - off) };
      if w <= 0 {
        break;
      }
      off += w as usize;
    }
    return;
  }
  let mut err = std::io::stderr().lock();
  let _ = err.write_all(bytes);
  let _ = err.flush();
}

#[cfg(windows)]
fn write_console(bytes: &[u8]) {
  use windows::Win32::Foundation::HANDLE;
  use windows::Win32::Storage::FileSystem::WriteFile;

  let raw = CONSOLE_HANDLE.load(Ordering::Acquire);
  if raw == 0 {
    return;
  }
  let handle = HANDLE(raw as *mut _);
  let mut off = 0usize;
  while off < bytes.len() {
    let mut written = 0u32;
    if unsafe { WriteFile(handle, Some(&bytes[off..]), Some(&mut written), None) }.is_err() || written == 0 {
      break;
    }
    off += written as usize;
  }
}

#[cfg(not(any(unix, windows)))]
fn write_console(bytes: &[u8]) {
  let mut err = std::io::stderr().lock();
  let _ = err.write_all(bytes);
  let _ = err.flush();
}

#[cfg(unix)]
fn tee_stderr() {
  let saved = unsafe { libc::dup(2) };
  if saved < 0 {
    return;
  }
  let mut fds = [0i32; 2];
  if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
    unsafe { libc::close(saved) };
    return;
  }
  unsafe {
    libc::dup2(fds[1], 2);
    libc::dup2(fds[1], 1);
    libc::close(fds[1]);
  }
  CONSOLE_FD.store(saved, Ordering::Release);
  let rfd = fds[0];
  std::thread::spawn(move || {
    let mut buf = [0u8; 4096];
    loop {
      let n = unsafe { libc::read(rfd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
      if n == 0 {
        break;
      }
      if n < 0 {
        continue;
      }
      ingest_bytes(&buf[..n as usize]);
    }
    unsafe { libc::close(rfd) };
    unsafe { libc::close(saved) };
  });
}

#[cfg(windows)]
static CONSOLE_HANDLE: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
fn tee_stderr() {
  use windows::Win32::Foundation::{CloseHandle, HANDLE};
  use windows::Win32::Storage::FileSystem::ReadFile;
  use windows::Win32::System::Console::{GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
  use windows::Win32::System::Pipes::CreatePipe;

  unsafe {
    let saved = GetStdHandle(STD_ERROR_HANDLE).unwrap_or_default();
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    if CreatePipe(&mut read, &mut write, None, 0x10000).is_err() {
      return;
    }
    if SetStdHandle(STD_ERROR_HANDLE, write).is_err() {
      let _ = CloseHandle(read);
      let _ = CloseHandle(write);
      return;
    }
    let _ = SetStdHandle(STD_OUTPUT_HANDLE, write);
    if saved.0 as usize != 0 {
      CONSOLE_HANDLE.store(saved.0 as usize, Ordering::Release);
    }
    let read_raw = read.0 as usize;
    std::thread::spawn(move || {
      let read = HANDLE(read_raw as *mut _);
      let mut buf = [0u8; 4096];
      loop {
        let mut n = 0u32;
        if unsafe { ReadFile(read, Some(&mut buf[..]), Some(&mut n), None) }.is_err() || n == 0 {
          break;
        }
        ingest_bytes(&buf[..n as usize]);
      }
      let _ = unsafe { CloseHandle(read) };
    });
  }
}

#[cfg(not(any(unix, windows)))]
fn tee_stderr() {}

#[macro_export]
macro_rules! log {
  ($($arg:tt)*) => {{
    $crate::diag::publish(format!($($arg)*));
  }};
}
