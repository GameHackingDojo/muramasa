// #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod ai;
mod cache;
mod changelog;
mod crash;
mod diag;
mod fonts;
mod plugins;
mod ui;
mod watchpoint_log;
use crate::ui::gtk::wins::process::auto_attach;
use parking_lot::RwLock;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::{fs, sync::Arc};
use ui::gtk::{gtk::gtk_ui, wins::set::AppSettings};

/// Process status stored as u8 for use in an Atomic.
pub const PS_DEAD: u8 = 0;
pub const PS_RUNNING: u8 = 1;
pub const PS_PAUSED: u8 = 2;


/// `InjectionManager` takes a `u32` pid on Windows but an `i32` on Linux/macOS,
/// while every pid in this app is an `i32`. Normalise here so the two `Inject`
/// call sites below read the same on every platform.
#[cfg(target_os = "windows")]
fn inject_pid(pid: i32) -> u32 {
  pid as u32
}

#[cfg(not(target_os = "windows"))]
fn inject_pid(pid: i32) -> i32 {
  pid
}

/// Map the overlay into the attached target, picking the render backend from
/// what the target actually has loaded.
///
/// Shared by the on-demand `InjectOverlay` task and the deferred auto-inject
/// poll so both go through one path: the same Shm address lookup, the same
/// "one owner, one handle" bookkeeping, and the same logging.  Returns the
/// backend that stuck so the caller can report it.
fn inject_overlay_now(aps_c: &Arc<RwLock<AppState>>) -> Result<black_box::overlay_host::Backend, String> {
  let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
  if pid <= 0 {
    return Err("no process attached".into());
  }

  // The overlay reads and writes the shared-memory region the probe already
  // mapped, so it needs the *target's* address for it -- not the host's.  The
  // two are the same memfd at different virtual addresses, and handing over the
  // host's would point the overlay at whatever the target happens to have
  // mapped there.
  let shm_base = match aps_c.read().dbg_handle.as_ref() {
    Some(h) => h.target_shm_addr().map_err(|e| format!("no target SHM address ({e}) -- attach with the internal backend"))?,
    None => return Err("no debugger handle".into()),
  };

  // Refuse to map a second overlay.  The region is the authority, not
  // `overlay_injected`: the flag is this session's and can lag (a restart arms
  // the inject for the *next* target while the old one is still winding down),
  // whereas a record with the right magic is the overlay actually being there.
  // Without this, a double inject gives the target two overlays drawing into the
  // same frame.
  if let Ok(Some(_)) = black_box::overlay::read_injection_record() {
    return Err("an overlay is already injected into this target".into());
  }

  // Detection lives in `overlay_host`: it picks the image that fits the
  // target's render backend and tries candidates until one redirects a present
  // call.  The images are embedded, not read from disk.
  //
  // "Redirected a present call" is not the same claim as "the target reaches
  // that call", and only the second one means the user will see the overlay.  A
  // Wine target that presents through the host GL stack can have its host
  // `libvulkan` slot rewritten and report success while the frame loop never
  // goes near it -- injected, mapped, and drawing nothing.  So each candidate is
  // observed before it is kept: a redirect the target actually enters is proven
  // by `entered`/`frames` moving, and one the target enters but the overlay
  // cannot service (`entered` moving while `frames` stays put) is rejected and
  // the next candidate is tried.
  //
  // The overlay only bumps `frames` while it is shown, so the observation has
  // to run against the state the overlay will be used in.  A freshly attached
  // probe's region is zeroed, which would leave `shown` false and make the
  // verifier reject a redirect that is working perfectly.  Showing before the
  // walk is not a workaround: a fresh injection starts shown anyway.  If every
  // candidate is rejected the old flag is put back, so a failed inject does not
  // quietly leave the target claiming an overlay the user never asked for.
  let was_shown = black_box::overlay::is_shown();
  let _ = black_box::overlay::show();
  let injection = match black_box::overlay_host::inject_verified(pid, shm_base, observe_overlay_redirect) {
    Ok(injection) => injection,
    Err(e) => {
      if !was_shown {
        let _ = black_box::overlay::hide();
      }
      return Err(e);
    }
  };
  let backend = injection.backend;
  let slots = injection.present_slots();
  // Persist what the injection changed *before* the handle is filed away: the
  // record is what a relaunched Muramasa reads to learn this overlay is here.
  record_overlay_injection(&injection);
  {
    let mut aps = aps_c.write();
    *aps.overlay_injection.lock().unwrap_or_else(|e| e.into_inner()) = Some(injection);
  }
  aps_c.read().overlay_injected.store(true, Ordering::Relaxed);
  // A fresh injection starts shown.  `shown` is cleared by the overlay's own
  // Hide button or Escape and is not restored by the overlay, so a re-inject has
  // to set it again -- and being shown is what makes the overlay usable, because
  // the same flag is what it takes the pointer and keyboard with.
  crate::ui::gtk::overlay::push_appearance(aps_c);
  let _ = black_box::overlay::show();
  std::thread::sleep(std::time::Duration::from_millis(50));
  crate::ui::gtk::overlay::push_appearance(aps_c);
  let _ = black_box::overlay::show();
  std::thread::sleep(std::time::Duration::from_millis(50));
  crate::ui::gtk::overlay::push_appearance(aps_c);
  let _ = black_box::overlay::show();
  // The region only exists now, so the push that accompanied the bind change at
  // startup found nothing to write into.  Publish the overlay's own hotkeys here
  // -- from the values the GTK thread resolved and cached -- so the overlay's
  // own keys match the host's from its first frame.
  if let Some((dismiss, cursor)) = crate::ui::gtk::hotkeys::overlay_hotkeys_cached() {
    if let Err(e) = black_box::overlay::set_dismiss_hotkey(dismiss.0, dismiss.1) {
      crate::log!("[worker] InjectOverlay: could not publish the overlay dismiss key ({e})");
    }
    if let Err(e) = black_box::overlay::set_cursor_hotkey(cursor.0, cursor.1) {
      crate::log!("[worker] InjectOverlay: could not publish the overlay cursor key ({e})");
    }
  }
  // The app-level rows travel with the two overlay keys: the overlay is the
  // only hotkey source that can see a key the target's display never gets, and a
  // table published only on a bind change would miss a fresh injection.
  crate::ui::gtk::overlay::push_hotkeys(&crate::ui::gtk::hotkeys::overlay_table_cached());
  crate::log!("[worker] InjectOverlay: {} present redirected through {slots} slot(s)", backend.label());
  Ok(backend)
}

/// Watch a just-mapped overlay candidate and say whether to keep it.
///
/// Called by [`black_box::overlay_host::inject_verified`] with the candidate
/// still in place and the target running.  The two counters it reads are the
/// only host-visible evidence about the redirect, and they answer different
/// questions:
///
/// * `frames` moved -- the overlay drew through this redirect.  Proven correct,
///   so this returns immediately rather than waiting out the window.  The
///   overlay bumps this only while it is shown, so the caller must have shown it
///   before starting the observation; a hidden overlay draws nothing no matter
///   how live the redirect is.
/// * `entered` moved but `frames` did not -- the target is calling the hooked
///   present and the overlay cannot service it.  The redirect is on a function
///   this target does not present through, so the candidate is rejected and the
///   next one is tried.  This is the case that used to be reported as success.
/// * neither moved -- the target did not present during the window.  That says
///   nothing about the redirect (a paused target, a menu at no frames, an
///   occluded window all look like this), so the candidate is kept: rejecting
///   on absence of evidence would break a working setup whenever the target
///   happened not to draw.
///
/// The window is short because it only has to outlast a few frames of a
/// presenting target, and the common case leaves it as soon as one frame lands.
fn observe_overlay_redirect(_injection: &black_box::overlay_host::Injection) -> black_box::overlay_host::Observation {
  use std::time::{Duration, Instant};

  /// How long to watch before deciding.  Long enough for a presenting target to
  /// put several frames through the hook, short enough that a wrong first
  /// candidate costs a fraction of a second rather than the seconds the old
  /// "try and keep whatever redirected something" path spent.
  const WINDOW: Duration = Duration::from_millis(700);
  /// How long an `entered`-without-`frames` run has to persist before it is
  /// treated as conclusive.  A single entry means a frame is in flight and its
  /// draw has not landed yet; several entries over this long with no frame at
  /// all means the hook is being called and producing nothing.
  const CONFIRM: Duration = Duration::from_millis(300);

  let frames0 = black_box::overlay::frames();
  let entered0 = black_box::overlay::entered();
  let start = Instant::now();
  let mut entered_seen_at: Option<Instant> = None;

  loop {
    let frames = black_box::overlay::frames();
    let entered = black_box::overlay::entered();

    // Proven: the overlay is drawing through this redirect.
    if frames != frames0 {
      return black_box::overlay_host::Observation::Accept;
    }
    if entered != entered0 {
      // The hook is firing.  Give the draw a moment to land before deciding it
      // never will -- the overlay's own frame runs after the hook is entered.
      match entered_seen_at {
        Some(t) if t.elapsed() >= CONFIRM => {
          return black_box::overlay_host::Observation::Reject(format!("the target calls this redirect ({entered} entries) but the overlay never drew a frame through it"));
        }
        Some(_) => {}
        None => entered_seen_at = Some(Instant::now()),
      }
    }
    if start.elapsed() >= WINDOW {
      // Nothing conclusive.  Keep the candidate: the target simply did not
      // present, which is not evidence that the redirect is wrong.
      return black_box::overlay_host::Observation::Accept;
    }
    std::thread::sleep(Duration::from_millis(20));
  }
}

/// Persist what an injection changed into the target's shared region, so a
/// Muramasa that did not perform the injection -- a relaunched one -- can see it
/// and undo it.
///
/// Best-effort on purpose: failing here costs the *next* session its knowledge
/// of this injection, never this one, so it is reported and dropped rather than
/// failing the inject the user just asked for.  The record is written before the
/// handle is moved into the state, while `injection` is still borrowable.
fn record_overlay_injection(injection: &black_box::overlay_host::Injection) {
  let Some(record) = black_box::overlay_host::injection_to_record(injection) else {
    return;
  };
  if let Err(e) = black_box::overlay::write_injection_record(&record) {
    crate::log!("[worker] InjectOverlay: could not persist the injection record ({e}); a relaunched Muramasa will not see this overlay");
  }
}

/// Adopt an overlay a previous Muramasa injected into this target.
///
/// The injection handle is normally this process's alone, but the record it
/// needs also lives in the target's region, which outlives the host.  Reading it
/// back is how a relaunched Muramasa learns the overlay is already there --
/// without it, Inject would map a second copy that fights the first for the
/// frame loop.
///
/// Returns true when an injected overlay was found, whether or not a usable
/// handle came back with it: the caller must then leave Inject alone.  A record
/// whose handle cannot be rebuilt (a truncated record) still counts, because
/// mapping a second copy is worse than being unable to Deinject this one.
fn adopt_existing_overlay(aps_c: &Arc<RwLock<AppState>>) -> bool {
  // A non-internal attach has no region to read, which is the ordinary case for
  // an external backend rather than a fault, so it is not reported.
  let record = match black_box::overlay::read_injection_record() {
    Ok(Some(record)) => record,
    Ok(None) => return false,
    Err(_) => return false,
  };
  let label = black_box::overlay_host::backend_from_id(record.backend).map(|b| b.label()).unwrap_or("unknown backend");
  match black_box::overlay_host::injection_from_record(&record) {
    Some(injection) => {
      let slots = injection.present_slots();
      *aps_c.read().overlay_injection.lock().unwrap_or_else(|e| e.into_inner()) = Some(injection);
      crate::log!("[worker] attach: adopted the overlay already injected by an earlier session ({label}, {slots} present slot(s))");
    }
    None => {
      crate::log!("[worker] attach: an overlay is already injected ({label}) but its recovery record is incomplete; this session can report it but not take it out");
    }
  }
  let aps = aps_c.read();
  aps.overlay_injected.store(true, Ordering::Relaxed);
  // The overlay is already up, so neither the deferred auto-inject nor a
  // restart's re-arm has anything left to do -- and both would map a second
  // copy if left standing.
  aps.overlay_pending.store(false, Ordering::Relaxed);
  aps.overlay_rearm.store(false, Ordering::Relaxed);
  true
}

/// End the attached target through the debugger backend, then wait for the
/// process to actually go away.
///
/// The mechanism is the backend's: Std delivers a host `SIGKILL`, Internal asks
/// the injected probe to `exit_group` in-target (the stealth rule forbids a
/// host signal after attach).  The wait that follows is a process-liveness poll
/// through the process manager -- not a target access -- so a restart that
/// immediately relaunches does not race the old pid, and a terminate does not
/// report a session that has already outlived its target.
/// End the attached target and wait until it has actually disappeared.
///
/// `Ok` means the process is gone.  Every failure leaves the session attached
/// and says why, so a caller can report it instead of assuming the target
/// ended: a restart that relaunched over a still-running instance would start a
/// second copy of the same program, which for a single-instance application
/// means the relaunched copy exits on its own and the user is left with neither.
/// Wait for a pid to disappear, then clear it from `last_pid` so the Terminate
/// action stops offering it.  Shared by the handle and handle-less terminate
/// paths so the reap-and-clear behaviour has exactly one owner.
fn wait_pid_gone(aps_c: &Arc<RwLock<AppState>>, pid: i32, tag: &str) -> Result<(), String> {
  let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
  while std::time::Instant::now() < deadline {
    if !black_box::is_running(black_box::Process::Unix(pid)) {
      crate::log!("{tag} pid={pid} ended");
      let is_last = aps_c.read().last_pid == Some(pid);
      if is_last {
        aps_c.write().last_pid = None;
      }
      return Ok(());
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
  }
  crate::log!("{tag} pid={pid} still present 5s after an acknowledged terminate");
  Err(format!("the target (pid {pid}) acknowledged the terminate but is still running"))
}

/// End a stale pid with no debugger handle, through black_box's PID-only owner.
/// Used by post-mortem cleanup (both the explicit Terminate action and crash
/// cleanup) where there is no selected operation mode to route through.
fn terminate_pid_owner(aps_c: &Arc<RwLock<AppState>>, pid: i32, tag: &str) -> Result<(), String> {
  if pid <= 0 {
    return Err("no target pid".into());
  }
  match black_box::terminate(black_box::Process::Unix(pid)) {
    Ok(()) => crate::log!("{tag} post-mortem terminate(pid={pid}) acknowledged"),
    Err(e) => {
      crate::log!("{tag} post-mortem terminate(pid={pid}) failed: {e}");
      return Err(e.to_string());
    }
  }
  wait_pid_gone(aps_c, pid, tag)
}

fn end_target(aps_c: &Arc<RwLock<AppState>>, tag: &str) -> Result<(), String> {
  let (pid, has_handle) = {
    let aps = aps_c.read();
    let pid = aps.proc_info.as_ref().map(|p| p.id).or(aps.last_pid).unwrap_or(0);
    (pid, aps.dbg_handle.is_some())
  };
  if pid <= 0 {
    return Err("no target is attached".into());
  }
  // An intentional end is not a crash.  Mark it handled so the death event it
  // produces cannot raise a "process crashed, terminate?" question of its own.
  aps_c.write().crash_cleanup_handled.insert(pid);
  disable_breakpoints_on_target_exit(aps_c);
  if has_handle {
    let aps = aps_c.read();
    let h = aps.dbg_handle.as_ref().ok_or("debugger handle disappeared")?;
    match h.terminate() {
      Ok(()) => crate::log!("{tag} terminate(pid={pid}) acknowledged"),
      Err(e) => {
        crate::log!("{tag} terminate(pid={pid}) failed: {e}");
        return Err(e.to_string());
      }
    }
    wait_pid_gone(aps_c, pid, tag)
  } else {
    terminate_pid_owner(aps_c, pid, tag)
  }
}

/// The single app-side owner for breakpoint state at target death.
///
/// The shared UI `Accessor` is a different object from the debugger thread's
/// one, so black_box's detach-time disable cannot reach it.  Lower every flag
/// here as soon as death is detected: a watchpoint must never remain enabled
/// while the user can attach to another process.  Clone the Arc before taking
/// its write lock — UI paths acquire `d` before `aps`, so holding an `aps`
/// guard here would invert that order.
fn disable_breakpoints_on_target_exit(aps_c: &Arc<RwLock<AppState>>) {
  let (d, h) = {
    let aps = aps_c.read();
    (aps.d.clone(), aps.dbg_handle.clone())
  };
  if let Some(d) = d {
    let n = d.read().breakpoints().iter().filter(|b| b.enabled).count();
    d.write().disable_all_breakpoints();
    crate::log!("[bp] target exit: disabled {n} enabled breakpoint(s) in the UI Accessor");
  }
  // The debugger thread's list is the source `populate_model` re-fetches.  Lower
  // it now instead of waiting for detach, which the crash-cleanup dialog can
  // hold back for tens of seconds.
  if let Some(h) = h {
    match h.disable_all_breakpoints() {
      Ok(()) => crate::log!("[bp] target exit: debugger breakpoints disabled"),
      Err(e) => crate::log!("[bp] target exit: debugger breakpoint disable failed: {e}"),
    }
  }
}

/// The single owner for refreshing the UI-side breakpoint cache from the
/// debugger thread.  Every breakpoint mutation and every UI entry point that
/// needs authoritative enabled state goes through here; callers never fetch
/// `h.breakpoints()` into `aps.d` on their own.
pub(crate) fn sync_breakpoint_cache(aps_c: &Arc<RwLock<AppState>>) {
  let (d, h) = {
    let aps = aps_c.read();
    (aps.d.clone(), aps.dbg_handle.clone())
  };
  let Some(d) = d else { return };
  if d.read().is_tracing() {
    return;
  }
  let Some(h) = h else { return };
  match h.breakpoints() {
    Ok(bps) => d.write().set_breakpoints(bps),
    Err(e) => crate::log!("[bp] cache sync failed: {e}"),
  }
}

fn reset_orphan_watchpoint_windows(aps_c: &Arc<RwLock<AppState>>) {
  let tx = aps_c.read().orphan_wp.ch.0.clone();
  let _ = tx.send(0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CachedBpState {
  Enabled,
  Disabled,
  Absent,
  Unreadable,
}

pub(crate) fn cached_bp_state(aps_c: &Arc<RwLock<AppState>>, bp_id: u64) -> CachedBpState {
  let d = {
    let Some(aps) = aps_c.try_read() else { return CachedBpState::Unreadable };
    match aps.d.clone() {
      Some(d) => d,
      None => return CachedBpState::Absent,
    }
  };
  let Some(d) = d.try_read() else { return CachedBpState::Unreadable };
  match d.breakpoints().iter().find(|b| b.id == bp_id) {
    Some(bp) if bp.enabled => CachedBpState::Enabled,
    Some(_) => CachedBpState::Disabled,
    None => CachedBpState::Absent,
  }
}

/// The single owner for reacting to a detected target death.
///
/// Called from every site that notices the target is gone; a per-pid runtime
/// set makes repeated calls for the same death no-ops.  Behaviour comes
/// entirely from the configured [`CrashCleanupMode`] and the per-pid
/// suppression list — no target-specific or mode-specific special cases.
fn handle_crash_cleanup(aps_c: &Arc<RwLock<AppState>>, pid: i32, name: &str) {
  use crate::ui::gtk::wins::set::CrashCleanupMode;

  if pid <= 0 {
    return;
  }
  {
    let mut aps = aps_c.write();
    if !aps.crash_cleanup_handled.insert(pid) {
      return;
    }
  }
  let (mode, suppressed) = {
    let aps = aps_c.read();
    (aps.set.crash_cleanup, aps.crash_cleanup_suppressed_pids.contains(&pid))
  };
  if suppressed {
    crate::log!("[crash-cleanup] pid={pid} ({name}) is suppressed; no action");
    return;
  }
  match mode {
    CrashCleanupMode::Disabled => {
      crate::log!("[crash-cleanup] pid={pid} ({name}) disabled; detach only");
    }
    CrashCleanupMode::AutoTerminate => {
      crate::log!("[crash-cleanup] pid={pid} ({name}) auto-terminate");
      if let Err(e) = terminate_pid_owner(aps_c, pid, "[crash-cleanup]") {
        crate::log!("[crash-cleanup] pid={pid} auto-terminate failed: {e}");
      }
    }
    CrashCleanupMode::Ask => {
      let terminate_lbl = obfstr::obfstring!("Terminate");
      let suppress_lbl = obfstr::obfstring!("Don't ask for this PID again");
      let cancel_lbl = obfstr::obfstring!("Cancel");
      let title = obfstr::obfstring!("Process crashed");
      let body = format!(
        "{name} (pid {pid}) is no longer running.\n\n\
         Terminate ends any leftover instance so a fresh launch can start cleanly. \
         \"Don't ask for this PID again\" suppresses this prompt for the PID for this \
         session if the crash was detected by mistake."
      );

      let (tx, rx) = crossbeam::channel::unbounded::<String>();
      let mut m = kutility::UIMessage::new(title, body);
      m.set_btns(Some((
        vec![
          kutility::MsgBtn::new(&terminate_lbl),
          kutility::MsgBtn::new(&suppress_lbl),
          kutility::MsgBtn::new(&cancel_lbl),
        ],
        tx,
      )));
      m.set_default_button(0);
      m.set_cancel_button(2);
      crate::log!("[crash-cleanup] pid={pid} ({name}) asking the user");
      if aps_c.read().msg.ch.0.send(m).is_err() {
        crate::log!("[crash-cleanup] pid={pid} could not queue the question (UI gone)");
        return;
      }
      match rx.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(lbl) if lbl == terminate_lbl => {
          if let Err(e) = terminate_pid_owner(aps_c, pid, "[crash-cleanup]") {
            crate::log!("[crash-cleanup] pid={pid} terminate failed: {e}");
          }
        }
        Ok(lbl) if lbl == suppress_lbl => {
          aps_c.write().crash_cleanup_suppressed_pids.insert(pid);
          crate::log!("[crash-cleanup] pid={pid} suppressed by user for this session");
        }
        _ => {
          crate::log!("[crash-cleanup] pid={pid} left running (cancel/dismiss/timeout)");
        }
      }
    }
  }
}

/// Human-readable age of a resident probe, from its derived injection time.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn probe_age(p: &black_box::internal::ResidentProbeInfo) -> String {
  let Some(d) = p.injected_at.and_then(|t| t.elapsed().ok()) else { return "at an unknown time".into() };
  let s = d.as_secs();
  if s < 60 {
    format!("{s}s ago")
  } else if s < 3_600 {
    format!("{} min ago", s / 60)
  } else if s < 86_400 {
    format!("{} h {} min ago", s / 3_600, (s % 3_600) / 60)
  } else {
    format!("{} d ago", s / 86_400)
  }
}

/// Why a resident probe is not reconnectable, in the user's terms.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn probe_fault(p: &black_box::internal::ResidentProbeInfo, host: u32) -> &'static str {
  if p.version != host {
    "built for a different probe ABI"
  } else if p.service_tid == 0 {
    "its service thread never started"
  } else {
    "it is not fully installed or its service thread has exited"
  }
}

#[derive(Clone)]
enum AttachRequest {
  Auto(black_box::ProcInfo, Option<black_box::Launched>),
  Manual(black_box::ProcInfo, Option<crossbeam::channel::Sender<bool>>, Option<black_box::OperationMode>),
}

impl AttachRequest {
  fn into_task(self, choice: black_box::internal::ResidentChoice) -> WorkerTask {
    match self {
      Self::Auto(p, l) => WorkerTask::AutoAttach(p, l, Some(choice)),
      Self::Manual(p, d, m) => WorkerTask::Attach(p, d, m, Some(choice)),
    }
  }
}

struct PendingResidentPrompt {
  pid: i32,
  rx: crossbeam::channel::Receiver<String>,
  reconnect_lbl: String,
  replace_lbl: String,
  replace_rec_lbl: String,
  addr: u64,
  attach: AttachRequest,
  sent: std::time::Instant,
}

enum ResidentPrompt {
  NoQuestion,
  Pending(PendingResidentPrompt),
  Cancelled,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
enum ResidentPoll {
  Waiting,
  Chosen(black_box::internal::ResidentChoice),
  Declined,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn poll_resident_prompt(p: &PendingResidentPrompt) -> ResidentPoll {
  match p.rx.try_recv() {
    Ok(lbl) if lbl == p.reconnect_lbl => ResidentPoll::Chosen(black_box::internal::ResidentChoice::Reconnect(p.addr)),
    Ok(lbl) if lbl == p.replace_lbl || lbl == p.replace_rec_lbl => ResidentPoll::Chosen(black_box::internal::ResidentChoice::ReplaceAll),
    Ok(_) => ResidentPoll::Declined,
    Err(crossbeam::channel::TryRecvError::Empty) => ResidentPoll::Waiting,
    Err(crossbeam::channel::TryRecvError::Disconnected) => ResidentPoll::Declined,
  }
}

fn post_resident_probe_question(aps_c: &Arc<RwLock<AppState>>, pid: i32, name: &str, attach: &AttachRequest) -> ResidentPrompt {
  #[cfg(any(target_os = "linux", target_os = "windows"))]
  {
    let internal = aps_c.read().set.operation_mode == black_box::OperationMode::Internal;
    if !internal {
      return ResidentPrompt::NoQuestion;
    }
    let probes = match black_box::internal::resident_probes(pid) {
      Ok(p) => p,
      Err(e) => {
        crate::log!("[attach] resident probe scan failed for {pid}: {e}; attaching without a choice");
        return ResidentPrompt::NoQuestion;
      }
    };
    let Some(best) = probes.first().copied() else { return ResidentPrompt::NoQuestion };

    let host = black_box::internal::internal_probe_version();
    let reconnect_lbl = obfstr::obfstring!("Reconnect (Recommended)");
    let replace_lbl = obfstr::obfstring!("Replace with fresh");
    let replace_rec_lbl = obfstr::obfstring!("Replace (Recommended)");
    let cancel_lbl = obfstr::obfstring!("Cancel");

    let (title, body, btns): (String, String, Vec<kutility::MsgBtn>) = if best.healthy {
      let others = probes.len().saturating_sub(1);
      crate::log!(
        "[attach] resident probe in {name}: addr {:#x}, ABI {:#010x} (this build {:#010x}), injected {}, {} other probe(s) will be retired on replace",
        best.addr,
        best.version,
        host,
        probe_age(&best),
        others
      );
      (
        obfstr::obfstring!("Probe already resident"),
        format!(
          "{name} already carries a Muramasa probe that can be reconnected to.\n\n\
           Reconnect reuses it as-is; Replace retires it and injects a fresh copy."
        ),
        vec![kutility::MsgBtn::new(&reconnect_lbl), kutility::MsgBtn::new(&replace_lbl), kutility::MsgBtn::new(&cancel_lbl)],
      )
    } else {
      let fault = probe_fault(&best, host);
      crate::log!(
        "[attach] unusable resident probe in {name}: addr {:#x} ({fault}, ABI {:#010x}, this build {:#010x}), injected {}",
        best.addr,
        best.version,
        host,
        probe_age(&best)
      );
      (
        obfstr::obfstring!("Unusable probe resident"),
        format!(
          "{name} already carries a Muramasa probe that cannot be reconnected to.\n\n\
           Muramasa retires it and injects a fresh copy."
        ),
        vec![kutility::MsgBtn::new(&replace_rec_lbl), kutility::MsgBtn::new(&cancel_lbl)],
      )
    };

    let (tx, rx) = crossbeam::channel::unbounded::<String>();
    let mut m = kutility::UIMessage::new(title, body);
    m.set_btns(Some((btns, tx)));
    if aps_c.read().msg.ch.0.send(m).is_err() {
      return ResidentPrompt::Cancelled;
    }
    ResidentPrompt::Pending(PendingResidentPrompt {
      pid,
      rx,
      reconnect_lbl: reconnect_lbl.clone(),
      replace_lbl: replace_lbl.clone(),
      replace_rec_lbl: replace_rec_lbl.clone(),
      addr: best.addr,
      attach: attach.clone(),
      sent: std::time::Instant::now(),
    })
  }
  #[cfg(not(any(target_os = "linux", target_os = "windows")))]
  {
    let _ = (aps_c, pid, name, attach);
    ResidentPrompt::NoQuestion
  }
}

/// Run the three attach phases without ever holding `AppState` across the
/// blocking connect.
///
/// This is the single path both worker attach tasks take, so the freeze-free
/// ordering cannot drift between auto-attach and a manual attach.  `attach_begin`
/// and `attach_commit` take the lock in short, non-blocking sections; the
/// microseconds-to-seconds of target negotiation in `connect` run with it
/// released, which is what keeps the GTK thread painting throughout.
fn run_attach(
  aps_c: &Arc<RwLock<AppState>>,
  proc_info: black_box::ProcInfo,
  mode_override: Option<black_box::OperationMode>,
  choice: black_box::internal::ResidentChoice,
) -> Result<(), Box<dyn std::error::Error>> {
  let mut pending = aps_c.write().attach_begin(proc_info, mode_override, choice)?;
  let outcome = pending.connect();
  aps_c.write().attach_commit(pending, outcome)
}

// static EVENT_MANAGER: OnceLock<Result<EventManager, String>> = OnceLock::new();
// static FILE_MAPPING: OnceLock<Result<FileMapping, u32>> = OnceLock::new();

// pub fn get_event_manager() -> &'static Result<EventManager, String> { EVENT_MANAGER.get_or_init(|| EventManager::new(true)) }
// pub fn get_file_mapping() -> &'static Result<FileMapping, u32> { FILE_MAPPING.get_or_init(|| FileMapping::new(true)) }

// relative to current module (file)
// #[cfg(target_os = "windows")]
// const DLL_BYTES: &[u8] = include_bytes!("../../target/release/black_box.dll");
// const ESECRET_KEY: &[u8] = include_bytes!("../../keys/secret_key.ebin");
// const EPUBLIC_KEY: &[u8] = include_bytes!("../../keys/public_key.ebin");
// const SECRET_KEY: &[u8] = include_bytes!("../../secret_key.bin");
// const PUBLIC_KEY: &[u8] = include_bytes!("../../public_key.bin");

// icons
// const ICON_BYTES: &[u8] = if cfg!(target_os = "windows") { include_bytes!("../res/icon.ico") } else { include_bytes!("../res/icon") };
// const ICON_BYTES: &[u8] = include_bytes!("../res/icon.ico");
// const LOGO_175X175_BYTES: &[u8] = include_bytes!("../res/logo_175x175.png");
// const LOGO_90X90_BYTES: &[u8] = include_bytes!("../res/logo_90x90.png");
// const LOGO_45X45_BYTES: &[u8] = include_bytes!("../res/logo_45x45.png");
// const LOGO_30X30_BYTES: &[u8] = include_bytes!("../res/logo_30x30.png");

const ICON_BYTES: &[u8] = include_bytes!("../res/icons/logo.svg");
const GHD_ICON_BYTES: &[u8] = include_bytes!("../res/icons/ghd.svg");

#[derive(Debug, Clone)]
pub struct ModuleXrefResult {
  pub refs: Vec<black_box::xref::CodeReference>,
  pub rows: Vec<(Option<u64>, String)>,
  pub skipped: Vec<String>,
  pub module: Option<String>,
}

#[derive(Debug)]
pub enum AnalysisResult {
  Modules(Result<Vec<XrefModule>, String>),
  ModuleProgress { done: u64, total: u64, modules: usize },
  Module(Result<ModuleXrefResult, String>),
  Instruction(Result<black_box::inspect::InstructionInfo, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefPreset {
  All,
  Native,
  External,
  Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrefModule {
  pub key: String,
  pub label: String,
  pub native: bool,
  pub start: u64,
  pub end: u64,
  pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrefSelection {
  pub preset: XrefPreset,
  pub modules: Vec<String>,
}

fn module_label(path: &str) -> &str {
  let split = path.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
  &path[split..]
}

fn xref_module_key(module: &black_box::ModuleInfo) -> String {
  module.path.clone().unwrap_or_else(|| format!("{}@{:#x}", module.name, module.address))
}

fn xref_modules(proc: black_box::Process, maps: &[black_box::MemoryMap]) -> Result<Vec<XrefModule>, String> {
  let groups = black_box::module_groups(proc).map_err(|error| error.to_string())?;
  Ok(xref_modules_from_groups(&groups, maps))
}

fn xref_modules_from_groups(groups: &black_box::ModuleGroups, maps: &[black_box::MemoryMap]) -> Vec<XrefModule> {
  let modules: Vec<_> = groups
    .native
    .iter()
    .map(|module| (module, true))
    .chain(groups.external.iter().map(|module| (module, false)))
    .collect();
  let mut found: std::collections::BTreeMap<String, XrefModule> = std::collections::BTreeMap::new();
  for (module, native) in &modules {
    if module.size == 0 {
      continue;
    }
    let start = module.address as u64;
    let end = start.saturating_add(module.size as u64);
    let has_executable = maps.iter().any(|map| {
      if !map.perms.contains('x') || map.size() == 0 {
        return false;
      }
      let address = map.address.0 as u64;
      (start <= address && address < end)
        || module.path.as_deref().zip(map.pathname.as_deref()).is_some_and(|(a, b)| a == b)
    });
    if !has_executable {
      continue;
    }
    let key = xref_module_key(module);
    found.entry(key.clone()).or_insert_with(|| XrefModule {
      key,
      label: module.name.clone(),
      native: *native,
      start,
      end,
      path: module.path.clone(),
    });
  }
  for map in maps {
    if !map.perms.contains('x') || map.size() == 0 {
      continue;
    }
    let address = map.address.0 as u64;
    let covered = found.values().any(|entry| {
      (entry.start <= address && address < entry.end)
        || entry.path.as_deref().zip(map.pathname.as_deref()).is_some_and(|(a, b)| a == b)
    });
    if covered {
      continue;
    }
    let key = map.pathname.clone().unwrap_or_else(|| format!("{:#x}-{:#x}", map.address.0, map.address.1));
    found.entry(key.clone()).or_insert_with(|| XrefModule {
      key,
      label: map.pathname.as_deref().map(module_label).unwrap_or("<anonymous>").to_string(),
      native: false,
      start: address,
      end: map.address.1 as u64,
      path: map.pathname.clone(),
    });
  }
  let mut result: Vec<_> = found.into_values().collect();
  result.sort_by(|a, b| (!a.native, a.label.as_str()).cmp(&(!b.native, b.label.as_str())));
  result
}

fn selected_xref_modules(selection: &XrefSelection, modules: &[XrefModule]) -> Vec<XrefModule> {
  match selection.preset {
    XrefPreset::All => modules.to_vec(),
    XrefPreset::Native => modules.iter().filter(|m| m.native).cloned().collect(),
    XrefPreset::External => modules.iter().filter(|m| !m.native).cloned().collect(),
    XrefPreset::Custom => modules.iter().filter(|m| selection.modules.contains(&m.key)).cloned().collect(),
  }
}

#[derive(Clone, Debug, Default)]
pub enum WorkerTask {
  AutoAttach(black_box::ProcInfo, Option<black_box::Launched>, Option<black_box::internal::ResidentChoice>),
  Attach(black_box::ProcInfo, Option<crossbeam::channel::Sender<bool>>, Option<black_box::OperationMode>, Option<black_box::internal::ResidentChoice>),
  Inject(i32, String, crate::ui::gtk::wins::process::InjectMethod, Option<crossbeam::channel::Sender<bool>>),
  PlaceBp(usize, Option<crossbeam::channel::Sender<()>>),
  PlaceHwBp(usize, u8, black_box::HwCondition, Option<crossbeam::channel::Sender<()>>),
  PlaceHwWp(usize, u8, black_box::HwCondition, Option<crossbeam::channel::Sender<u64>>),
  RemoveBp(u64, Option<crossbeam::channel::Sender<()>>),
  EnableBp(u64, Option<crossbeam::channel::Sender<()>>),
  DisableBp(u64, Option<crossbeam::channel::Sender<()>>),
  Resume,
  Pause,
  /// End the debugee, then clean up the session as a detach would.
  Terminate,
  /// End the debugee, relaunch it from the spec captured at attach, re-attach
  /// and re-inject the overlay.
  Restart,
  StepIn(Option<crossbeam::channel::Sender<()>>),
  StepOver(Option<crossbeam::channel::Sender<()>>),
  StepOut(Option<crossbeam::channel::Sender<()>>),
  /// Reconnect the current target through the operation mode that is now in
  /// force.  The live `Accessor` belongs to the mode it was built with, so a
  /// mid-session mode change is a teardown followed by a fresh attach — both
  /// queued here rather than re-implemented.
  Reattach(Option<crossbeam::channel::Sender<bool>>),
  Detach(Option<crossbeam::channel::Sender<bool>>),
  InjectOverlay(Option<crossbeam::channel::Sender<bool>>),
  DeinjectOverlay(Option<crossbeam::channel::Sender<bool>>),
  /// Run a script on the worker thread (where ptrace lives).
  /// (script_text, language_0_BBS_1_CE_2_Rhai, sender_for_output, entry_id, is_enable)
  RunScript(String, u32, crossbeam::channel::Sender<String>, u64, bool),
  /// Fetch disassembly from the debugger thread (blocking reply).
  FetchDisassemble(u64, usize, crossbeam::channel::Sender<Result<Vec<black_box::DisassembledInstr>, String>>),
  FetchXrefModules(crossbeam::channel::Sender<AnalysisResult>),
  AnalyseModuleXref(XrefSelection, crossbeam::channel::Sender<AnalysisResult>),
  AnalyseInstructionXref(u64, crossbeam::channel::Sender<AnalysisResult>),
  /// Fetch hex dump from the debugger thread (blocking reply).
  FetchHexDump(u64, usize, black_box::HexFormat, black_box::HexViewType, crossbeam::channel::Sender<Result<Vec<black_box::HexLine>, String>>),
  /// Fetch memory from the debugger thread (blocking reply).
  FetchReadMemory(usize, usize, crossbeam::channel::Sender<Result<Vec<u8>, String>>),
  /// Fetch registers from the debugger thread (blocking reply).
  FetchRegisters(crossbeam::channel::Sender<Result<black_box::Registers, String>>),
  /// Run an instruction trace (blocking on the worker thread).
  /// (config, done_tx, progress_tx) — progress_tx sends batches of entries as they're traced.
  RunTrace(black_box::trace::TraceConfig, Option<crossbeam::channel::Sender<Result<Vec<black_box::trace::TraceEntry>, String>>>, Option<crossbeam::channel::Sender<Vec<black_box::trace::TraceEntry>>>, Option<crossbeam::channel::Sender<String>>),
  /// Read byte ranges from multiple addresses (structure compare).
  /// (address_byte_count_pairs, done_tx) — each pair is (address, byte_count), returns Vec of raw byte vectors.
  FetchStructCompare(Vec<(u64, usize)>, crossbeam::channel::Sender<Result<Vec<Result<Vec<u8>, String>>, String>>),
  /// Validate pointer candidates for type detection (structure compare).
  /// (bytes, byte_offsets, bitness, done_tx) — checks each offset, returns Vec<bool> where true = valid pointer.
  ValidatePointers(Vec<u8>, Vec<usize>, u32, crossbeam::channel::Sender<Vec<bool>>),
  /// Scan all readable memory of native modules for strings.
  /// (pid, min_len, module_filter, done_tx) — module_filter: None = all native, Some(name) = specific module.
  ScanStrings(i32, usize, Option<String>, Option<crossbeam::channel::Sender<Result<Vec<(String, Vec<black_box::StringEntry>)>, String>>>),
  #[default]
  None,
  Stop,
}

impl Clone for AppState {
  fn clone(&self) -> Self {
    Self {
      proc_info: self.proc_info.clone(),
      last_pid: self.last_pid,
      crash_cleanup_handled: self.crash_cleanup_handled.clone(),
      crash_cleanup_suppressed_pids: self.crash_cleanup_suppressed_pids.clone(),
      d: self.d.clone(),
      dbg_handle: self.dbg_handle.clone(),
      event_rx: self.event_rx.clone(),
      dbg_thread: None,
      set: self.set.clone(),
      wt: self.wt.clone(),
      tsk: self.tsk.clone(),
      msg: self.msg.clone(),
      refresh: self.refresh.clone(),
      orphan_wp: self.orphan_wp.clone(),
      cannota: self.cannota.clone(),
      bitness: self.bitness,
      endianness: self.endianness,
      attach_entry_point: AtomicUsize::new(self.attach_entry_point.load(Ordering::Relaxed)),
      attach_main_module: AtomicUsize::new(self.attach_main_module.load(Ordering::Relaxed)),
      last_bp_hit_addr: AtomicU64::new(self.last_bp_hit_addr.load(Ordering::Relaxed)),
      last_exception_addr: AtomicU64::new(self.last_exception_addr.load(Ordering::Relaxed)),
      process_status: AtomicU8::new(self.process_status.load(Ordering::Relaxed)),
      proc_busy: AtomicBool::new(self.proc_busy.load(Ordering::Relaxed)),
      ui_presented: AtomicBool::new(self.ui_presented.load(Ordering::Relaxed)),
      auto_attach_pending: AtomicBool::new(self.auto_attach_pending.load(Ordering::Relaxed)),
      attaching: AtomicBool::new(self.attaching.load(Ordering::Relaxed)),
      reg_cache: self.reg_cache.clone(),
      fpu_cache: self.fpu_cache.clone(),
      script_host: self.script_host.clone(),
      script_engines: self.script_engines.clone(),
      lua_engine: self.lua_engine.clone(),
      overlay_injected: AtomicBool::new(self.overlay_injected.load(std::sync::atomic::Ordering::Relaxed)),
      overlay_pending: AtomicBool::new(self.overlay_pending.load(std::sync::atomic::Ordering::Relaxed)),
      overlay_rearm: AtomicBool::new(self.overlay_rearm.load(std::sync::atomic::Ordering::Relaxed)),
      // Shared, not cloned: an `OverlayInjection` is what makes deinject
      // possible, and a copy in a stale `AppState` clone would be a second
      // handle onto the same GOT slots.  One owner, one handle.
      overlay_injection: self.overlay_injection.clone(),
      detached: self.detached.clone(),
      module_xref_result: self.module_xref_result.clone(),
      module_xref_selection: self.module_xref_selection.clone(),
    }
  }
}

impl Default for AppState {
  fn default() -> Self {
    Self {
      proc_info: None,
      last_pid: None,
      crash_cleanup_handled: HashSet::new(),
      crash_cleanup_suppressed_pids: HashSet::new(),
      d: Some(Arc::new(RwLock::new(black_box::Accessor::default()))),
      dbg_handle: None,
      event_rx: None,
      dbg_thread: None,
      set: AppSettings::default(),
      wt: Arc::new(kutility::WorkerThread::default()),
      tsk: kutility::UniCh::default(),
      msg: kutility::UniCh::default(),
      refresh: kutility::UniCh::default(),
      orphan_wp: kutility::UniCh::default(),
      cannota: Vec::new(),
      bitness: 64,
      endianness: black_box::Endian::machine(),
      attach_entry_point: AtomicUsize::new(usize::MAX),
      attach_main_module: AtomicUsize::new(usize::MAX),
      last_bp_hit_addr: AtomicU64::new(u64::MAX),
      last_exception_addr: AtomicU64::new(u64::MAX),
      process_status: AtomicU8::new(PS_DEAD),
      proc_busy: AtomicBool::new(false),
      ui_presented: AtomicBool::new(false),
      auto_attach_pending: AtomicBool::new(false),
      attaching: AtomicBool::new(false),
      reg_cache: Arc::new(RwLock::new(None)),
      fpu_cache: Arc::new(RwLock::new(None)),
      script_host: Arc::new(RwLock::new(None)),
      script_engines: Arc::new(RwLock::new(std::collections::HashMap::new())),
      lua_engine: None,
      overlay_injected: AtomicBool::new(false),
      overlay_pending: AtomicBool::new(false),
      overlay_rearm: AtomicBool::new(false),
      overlay_injection: std::sync::Arc::new(std::sync::Mutex::new(None)),
      detached: Vec::new(),
      module_xref_result: None,
      module_xref_selection: None,
    }
  }
}

/// An attach that has finished its `AppState` half and is waiting for the
/// debugger thread to negotiate with the target.
///
/// The pieces are owned here, not in `AppState`, for exactly as long as the
/// blocking connect runs: the worker drops the `AppState` lock, calls
/// [`Self::connect`], then hands the pending attach back to
/// [`AppState::attach_commit`].  A failed connect has already closed the debugger
/// thread and joined it, so committing a failure only has to restore the
/// previous operation mode.
pub struct PendingAttach {
  pid: i32,
  proc_info: black_box::ProcInfo,
  /// The operation mode `mode_override` replaced, restored when the connect
  /// fails (a failed attach must not silently change the configured backend).
  prev_operation_mode: Option<black_box::OperationMode>,
  handle: Option<black_box::DbgHandle>,
  event_rx: Option<crossbeam::channel::Receiver<black_box::DebugEvent>>,
  thread: Option<std::thread::JoinHandle<()>>,
}

impl PendingAttach {
  /// Send the attach command to the debugger thread so *it* becomes the tracer
  /// (only the thread that called `PTRACE_ATTACH` may issue further ptrace
  /// calls) and wait for the answer.  This is the slow part — probe scanning,
  /// injection, handshake and self-test — so it must run with no `AppState`
  /// lock held.  On failure the handle is dropped so the thread exits, and the
  /// thread is joined here; nothing is left running.
  pub fn connect(&mut self) -> Result<(), Box<dyn std::error::Error>> {
    let Some(handle) = self.handle.as_ref() else { return Err("attach already connected".into()) };
    match handle.attach(self.pid) {
      Ok(()) => Ok(()),
      Err(e) => {
        crate::log!("[worker] attach failed: {e} (pid={})", self.pid);
        self.handle = None;
        if let Some(thread) = self.thread.take() {
          let _ = thread.join();
        }
        Err(e)
      }
    }
  }
}

pub struct AppState {
  pub proc_info: Option<black_box::ProcInfo>,
  /// Last attached pid, retained after a crash/detach so the user can still
  /// finish off a stale instance whose next launch would otherwise exit
  /// immediately.  Cleared only when that process is actually gone (or a new
  /// attach replaces it).
  pub last_pid: Option<i32>,
  /// PIDs whose death has already been handled by crash cleanup this session.
  /// Several sites can notice the same death; this makes the owner idempotent
  /// so only one prompt (or one auto-terminate) is raised per target.
  pub crash_cleanup_handled: HashSet<i32>,
  /// PIDs the user asked never to be prompted about again.  Session-only on
  /// purpose: PIDs are recycled, so a persisted raw pid could silently silence
  /// a later, unrelated target.  A new app start starts with an empty set.
  pub crash_cleanup_suppressed_pids: HashSet<i32>,
  /// Shared Accessor for non-ptrace reads (breakpoints, nav, hooks, etc.).
  /// Synced from the debugger thread.  `None` only before first attach.
  pub d: Option<Arc<RwLock<black_box::Accessor>>>,
  /// Handle to send commands to the dedicated debugger thread.
  /// Set after attach, cleared on detach.
  pub dbg_handle: Option<black_box::DbgHandle>,
  /// Receiver for debug events produced by the debugger thread.
  pub event_rx: Option<crossbeam::channel::Receiver<black_box::DebugEvent>>,
  /// Join handle for the debugger thread.
  pub dbg_thread: Option<std::thread::JoinHandle<()>>,
  pub set: AppSettings,
  pub wt: Arc<kutility::WorkerThread<crossbeam::channel::Sender<Box<dyn FnOnce() + Send + Sync>>>>,
  pub tsk: kutility::UniCh<WorkerTask>,
  pub msg: kutility::UniCh<kutility::UIMessage>,
  pub refresh: kutility::UniCh<()>,
  pub orphan_wp: kutility::UniCh<u64>,
  pub cannota: Vec<black_box::ProcInfo>,
  pub bitness: u32,
  /// Byte order of the attached process, detected at attach (Linux ELF,
  /// Windows PE, macOS Mach-O). Defaults to machine native.
  pub endianness: black_box::Endian,
  /// Set once after attach; consumed by refresh_cb to position disasm at
  /// the process entry point.  `usize::MAX` = unset.
  pub attach_entry_point: AtomicUsize,
  /// Same for hex view: main module base address.  `usize::MAX` = unset.
  pub attach_main_module: AtomicUsize,
  /// Address of the last breakpoint hit (`u64::MAX` = none).  Set by the worker
  /// thread on BP hit, consumed by `refresh_cb` which jumps the disasm view.
  pub last_bp_hit_addr: AtomicU64,
  /// One-shot exception address for `refresh_cb` to jump views.
  /// Set by the worker thread (from the event payload), consumed by
  /// `refresh_cb` in `dbg/mod.rs`.  `u64::MAX` = none.
  pub last_exception_addr: AtomicU64,
  /// Cached process status updated by the worker thread (no channel round‑trip).
  pub process_status: AtomicU8,
  /// Set while the worker is executing a long Pause/Resume transition so the
  /// UI can drop/disable repeat clicks; cleared when the transition completes.
  pub proc_busy: AtomicBool,
  /// Set once the window has been presented.  The worker gates its first
  /// auto-attach on it: attaching is the slowest thing in startup and must not
  /// contend with the UI for `AppState` before there is a window to show.
  pub ui_presented: AtomicBool,
  /// Set while an auto-attach task is queued or running.  The 1 Hz poll checks
  /// it so a second favourite cannot stack an attach on top of an attach already
  /// in flight.
  pub auto_attach_pending: AtomicBool,
  /// Set for the whole of an attach (begin → connect → commit).  [`Self::attach_begin`]
  /// refuses to start a second one while it is set, so a queued attach cannot
  /// detach the session the previous task just established.  The three-phase
  /// split means the flag is the *only* shared state that spans the blocking
  /// connect, so it never blocks the UI.
  pub attaching: AtomicBool,
  /// Cached registers written by the worker thread (the only thread that can
  /// ptrace) and read by the main thread for UI rendering.
  pub reg_cache: Arc<RwLock<Option<black_box::Registers>>>,
  /// Cached FPU/SSE/AVX state written by the worker thread.
  pub fpu_cache: Arc<RwLock<Option<black_box::FpuState>>>,
  /// Persistent script host shared across ENABLE/DISABLE runs so symbols
  /// (allocations, aobscan results, label addresses) survive between them.
  pub script_host: Arc<RwLock<Option<Arc<black_box::Host>>>>,
  /// Persisted CE engines keyed by entry_id so DISABLE can see the
  /// allocations created by ENABLE for that same entry.
  pub script_engines: Arc<RwLock<std::collections::HashMap<u64, black_box::CeEngine>>>,
  /// Shared CE Lua interpreter handle.  Spawned once from
  /// `gtk_ui` (after `scroll_ui` has installed the scroll statics); `None`
  /// until then.  All Lua executes on the engine's own thread.
  pub lua_engine: Option<black_box::CeEngineHandle>,
  pub overlay_injected: AtomicBool,
  /// Set when `overlay_on_attach` armed an automatic inject and cleared once it
  /// has been attempted.  The worker polls this against the target's loaded
  /// modules, so the inject happens only after the graphics stack is up and on
  /// the same thread as every other target-mutating task.
  pub overlay_pending: AtomicBool,
  /// Set only by a restart: arm the deferred overlay inject for the
  /// *relaunched* target regardless of `overlay_on_attach`.  A restart is asked
  /// for from the overlay itself, so the overlay was up and is wanted back.  It
  /// cannot ride on `overlay_pending`: a restart queues a `Detach`, and detach
  /// clears `overlay_pending` on the way out.  This latch survives that and is
  /// consumed by the same deferred-inject block.
  pub overlay_rearm: AtomicBool,
  /// What the last successful overlay injection changed in the target.
  ///
  /// `None` whenever nothing is injected.  This is the only record of where the
  /// target's present calls were pointed, so Deinject is not possible without it
  /// -- and the pairing with `overlay_injected` is deliberate: the flag is what
  /// the UI asks, this is what makes the answer true.
  pub overlay_injection: std::sync::Arc<std::sync::Mutex<Option<black_box::overlay_host::Injection>>>,
  /// Processes the user detached from by hand this session.
  ///
  /// Auto-attach leaves them alone: a favourite on the auto-attach list would
  /// otherwise be picked straight back up the moment a manual detach finished,
  /// which is the opposite of what the user asked for.  Session-only and never
  /// persisted, so a relaunch of Muramasa starts with a clean list.  A manual
  /// attach still works, because only [`Self::auto_attach_allows`] consults it.
  ///
  /// Each entry carries the process name as well as the pid: pids are reused,
  /// and a new process inheriting the pid of one the user detached from is a
  /// different process, which auto-attach must still be allowed to pick up.
  pub detached: Vec<black_box::ProcInfo>,
  /// Last completed Module Xref scan. Kept until another scan replaces it so
  /// reopening the window does not throw away the References rows.
  pub module_xref_result: Option<ModuleXrefResult>,
  /// The module selection that produced `module_xref_result`.
  pub module_xref_selection: Option<XrefSelection>,
}

impl AppState {
  /// Whether auto-attach may consider `p`.
  ///
  /// Two session lists say no: [`Self::cannota`], whose pids already refused an
  /// attach, and [`Self::detached_by_hand`], the processes the user walked away
  /// from.  A refusal is remembered by pid alone because it is about that
  /// process, while a hand detach is matched by pid and name: the pid is reused,
  /// and a new process inheriting it is a process the user never detached from.
  pub fn auto_attach_allows(&self, p: &black_box::ProcInfo) -> bool {
    !self.cannota.iter().any(|c| c.id == p.id) && !self.detached_by_hand(p)
  }

  /// Whether `p` is a process the user detached from by hand this session.
  ///
  /// The one definition of that identity, shared by the auto-attach filter and
  /// the recorder in [`crate::ui::gtk::wins::process::detach_by_hand`]: pids are
  /// reused, so the name must match too or a stranger would be skipped.
  pub fn detached_by_hand(&self, p: &black_box::ProcInfo) -> bool {
    self.detached.iter().any(|d| d.id == p.id && d.name == p.name)
  }

  /// First half of an attach: everything that must happen under `AppState`
  /// before the debugger thread starts negotiating with the target.
  ///
  /// Attach is split into three phases so the worker never holds the `AppState`
  /// write lock across the blocking connect.  Injecting a probe can take
  /// seconds; while that ran under the lock, every GTK read of `AppState` — every
  /// frame, every label refresh — stalled behind it and the window froze.  Here
  /// the state is prepared and the debugger thread started; [`PendingAttach::connect`]
  /// then waits with the lock released; [`Self::attach_commit`] stores the result
  /// in one short critical section.
  ///
  /// `choice` says what to do about probes already resident in the target; it is
  /// consumed by the attach, so a stale decision can never steer a later one.
  pub fn attach_begin(
    &mut self,
    proc_info: black_box::ProcInfo,
    mode_override: Option<black_box::OperationMode>,
    choice: black_box::internal::ResidentChoice,
  ) -> Result<PendingAttach, Box<dyn std::error::Error>> {
    let pid = proc_info.id;
    if pid <= 0 {
      return Err(format!("invalid pid {pid}").into());
    }
    // Guard against a second attach stacking on top of one that is still
    // connecting (the UI can queue tasks faster than an attach completes).
    if self.attaching.swap(true, Ordering::Relaxed) {
      return Err("an attach is already in progress".into());
    }
    let prev_operation_mode = mode_override.map(|m| std::mem::replace(&mut self.set.operation_mode, m));

    let res = self.attach_begin_inner(proc_info, choice);
    if res.is_err() {
      self.attaching.store(false, Ordering::Relaxed);
      if let Some(m) = prev_operation_mode {
        self.set.operation_mode = m;
      }
    }
    res.map(|(handle, event_rx, thread, proc_info)| PendingAttach { pid, proc_info, prev_operation_mode, handle: Some(handle), event_rx: Some(event_rx), thread: Some(thread) })
  }

  /// The fallible setup shared by [`Self::attach_begin`] and the thin
  /// [`Self::attach`] composition: rebuild the mode's accessor, spawn the
  /// debugger thread, and hand back the pieces the pending attach owns until the
  /// connect has succeeded.
  fn attach_begin_inner(
    &mut self,
    proc_info: black_box::ProcInfo,
    choice: black_box::internal::ResidentChoice,
  ) -> Result<(black_box::DbgHandle, crossbeam::channel::Receiver<black_box::DebugEvent>, std::thread::JoinHandle<()>, black_box::ProcInfo), Box<dyn std::error::Error>> {
    // Stop any previous debugger thread first.  From here on nothing is
    // attached, and the UI must be told that: the connect below can take
    // seconds and now runs with the state unlocked, so a live UI that still saw
    // the old `proc_info` would render panels against an accessor that has no
    // target and report reads as errors.  "Not attached" is the truthful state
    // for the whole duration, and remains true if the attach fails.
    self.stop_debugger_thread();
    // Release the process handle mm caches for the session that just ended, the
    // same cleanup `detach` performs.  Clearing `proc_info` below means a later
    // detach can no longer find that pid, so this is the only point that can
    // hand the handle back.
    if let Some(pi) = self.proc_info.take() {
      black_box::release_cached_handle(pi.id);
    }
    self.process_status.store(PS_DEAD, Ordering::Relaxed);
    self.attach_entry_point.store(usize::MAX, Ordering::Relaxed);
    self.attach_main_module.store(usize::MAX, Ordering::Relaxed);

    // Ensure black_box's centric read/write dispatch matches the selected mode.
    black_box::set_operation_mode(Some(self.set.operation_mode));

    // Refresh the shared UI Accessor for this session. It must match the
    // selected operation mode (not the one-off Std default from AppState::new)
    // and must not carry over a previous session's target, otherwise stale
    // hex/stack/disasm views deref a freed/foreign backend and crash.
    let mut d = black_box::Accessor::from(self.set.operation_mode);
    // Mutate the existing self.d in place instead of swapping the Arc: the
    // debugger panel captured that Arc once at build time (dbg_ui), so
    // replacing it would orphan the views' read accessor and leave the
    // hex/stack/disasm panels returning Err(Not attached).
    if let Some(ref dref) = self.d {
      *dref.write() = black_box::Accessor::from(self.set.operation_mode);
    } else {
      self.d = Some(Arc::new(RwLock::new(black_box::Accessor::from(self.set.operation_mode))));
    }
    // The resident-probe decision belongs to the backend that consumes it: the
    // one moved into the debugger thread is the one whose attach runs.
    d.set_resident_choice(choice);

    let (cmd_tx, cmd_rx) = crossbeam::channel::unbounded();
    let (event_tx, event_rx) = crossbeam::channel::unbounded();
    let handle = black_box::DbgHandle::new(cmd_tx);

    let thread = std::thread::Builder::new().name("dbg-worker".into()).spawn(move || black_box::run_debugger_thread(d, cmd_rx, event_tx))?;
    Ok((handle, event_rx, thread, proc_info))
  }

  /// Final half of an attach: adopt the connected debugger, or restore the
  /// previous mode and report the failure.  Runs under `AppState` but performs
  /// no target I/O, so it is safe to hold the lock here.
  pub fn attach_commit(&mut self, mut pending: PendingAttach, outcome: Result<(), Box<dyn std::error::Error>>) -> Result<(), Box<dyn std::error::Error>> {
    self.attaching.store(false, Ordering::Relaxed);
    if let Err(e) = outcome {
      if let Some(m) = pending.prev_operation_mode {
        self.set.operation_mode = m;
      }
      return Err(e);
    }
    let pid = pending.pid;
    let handle = pending.handle.take().ok_or("attach completed without a debugger handle")?;
    let event_rx = pending.event_rx.take().ok_or("attach completed without an event receiver")?;
    let thread = pending.thread.take().ok_or("attach completed without a debugger thread")?;
    let proc_info = pending.proc_info;

    // Update the shared Accessor's pid so UI closures see it immediately.
    // Re-apply the configured disasm syntax: Accessor::from() rebuilt the
    // backend in attach_begin, which resets default_syntax to Gas.
    if let Some(ref d) = self.d {
      d.write().set_syntax(self.set.syntax);
      d.write().sync_pid(Some(pid));
      d.write().sync_endianness(self.endianness);
    }
    self.dbg_handle = Some(handle);
    self.event_rx = Some(event_rx);
    self.dbg_thread = Some(thread);
    self.proc_info = Some(proc_info);
    self.last_pid = Some(pid);
    // A fresh attach gets a fresh chance to raise a crash prompt.
    self.crash_cleanup_handled.clear();
    self.process_status.store(PS_PAUSED, Ordering::Relaxed);

    // Determine process bitness for pointer-sized reads
    let proc = black_box::Process::Unix(pid);
    self.bitness = black_box::process_bitness(&proc).unwrap_or(64);

    // Determine process byte order (little/big endian) from the binary.
    self.endianness = black_box::process_endianness(&proc).unwrap_or(black_box::Endian::machine());

    // Store entry point and main module base for the GUI to position
    // views after attach (consumed once by refresh_cb).
    let mut ep = black_box::entry_point(proc).ok();
    if ep.is_none() || ep == Some(0) {
      if let Some(ref h) = self.dbg_handle {
        if let Ok(regs) = h.registers() {
          if regs.rip != 0 {
            ep = Some(regs.rip as usize);
          }
        }
      }
    }
    self.attach_entry_point.store(ep.unwrap_or(usize::MAX), Ordering::Relaxed);
    let mm = black_box::ModuleInfo::main_module(proc);
    match &mm {
      Ok(m) => crate::log!(
        "[attach] anchors: main module {} @{:#x}, entry {}",
        m.path.as_deref().unwrap_or(&m.name),
        m.address,
        ep.map_or_else(|| "unresolved".to_string(), |e| format!("{e:#X}"))
      ),
      Err(e) => crate::log!("[attach] anchors: no main module for pid={pid}: {e}; views fall back to the current RIP"),
    }
    self.attach_main_module.store(mm.ok().map(|m| m.address).unwrap_or(usize::MAX), Ordering::Relaxed);

    Ok(())
  }

  /// Attach in one call.  Kept as the composition of the three phases for
  /// callers that do not need to interleave UI work with the connect; the
  /// worker uses the phases directly so the `AppState` lock is never held while
  /// the target is being negotiated.
  pub fn attach(&mut self, proc_info: black_box::ProcInfo) -> Result<(), Box<dyn std::error::Error>> {
    let mut pending = self.attach_begin(proc_info, None, black_box::internal::ResidentChoice::Auto)?;
    let outcome = pending.connect();
    self.attach_commit(pending, outcome)
  }

  pub fn detach(&mut self) -> Result<(), Box<dyn std::error::Error>> {
    crate::log!("[detach] start");
    // Hand back the process handle mm keeps cached for this pid before the pid
    // is dropped, so detaching releases it now rather than whenever the next
    // attach happens to replace it.
    if let Some(pi) = self.proc_info.clone() {
      black_box::release_cached_handle(pi.id);
    }
    self.proc_info = None;
    self.process_status.store(PS_DEAD, Ordering::Relaxed);
    if let Some(ref d) = self.d {
      crate::log!("[detach] sync_pid");
      d.write().sync_pid(None);
    }

    // Reset the centric read/write routing and the shared UI Accessor so no
    // view keeps driving reads against a dead/foreign target. mode is set back
    // to Internal/External/Kernel on the next attach.
    black_box::set_operation_mode(None);
    // Mutate the existing Arc in place (keep identity) so the debugger panel's
    // captured Arc drops its pid and blanks the views, and stays coherent for
    // the next attach.
    if let Some(ref dref) = self.d {
      *dref.write() = black_box::Accessor::default();
    } else {
      self.d = Some(Arc::new(RwLock::new(black_box::Accessor::default())));
    }

    // Drop the persistent script host so it releases its DbgHandle clone.
    // Without this, the debugger thread's cmd_tx never drops and the thread
    // loops forever on sleep(10ms) → Empty → sleep.
    crate::log!("[detach] clear script_host");
    *self.script_host.write() = None;
    crate::log!("[detach] clear script_engines");
    self.script_engines.write().clear();

    crate::log!("[detach] stop_debugger_thread_and_take_dbg");
    let _d = self.stop_debugger_thread_and_take_dbg();
    crate::log!("[detach] stop_debugger_thread_and_take_dbg done");

    crate::log!("[detach] clear caches");
    *self.reg_cache.write() = None;
    *self.fpu_cache.write() = None;

    crate::log!("[detach] done");
    Ok(())
  }

  fn stop_debugger_thread(&mut self) {
    crate::log!("[stop_dbg] start");
    *self.script_host.write() = None;
    self.script_engines.write().clear();
    // Drop the handle first so the debugger thread sees a disconnected
    // command channel and exits its loop.
    self.dbg_handle.take();
    self.event_rx.take();
    if let Some(thread) = self.dbg_thread.take() {
      crate::log!("[stop_dbg] joining thread");
      let _ = thread.join();
      crate::log!("[stop_dbg] thread joined");
    } else {
      crate::log!("[stop_dbg] no thread to join (already clean)");
    }
  }

  fn stop_debugger_thread_and_take_dbg(&mut self) -> Option<black_box::Accessor> {
    crate::log!("[take_dbg] calling h.take_dbg()");
    crate::log!("[take_dbg] calling h.take_dbg()");
    let dbg = self.dbg_handle.as_ref().and_then(|h| h.take_dbg());
    crate::log!("[take_dbg] h.take_dbg() returned, dbg present={}", dbg.is_some());
    crate::log!("[take_dbg] h.take_dbg() returned, handle present={}", dbg.is_some());
    self.dbg_handle.take();
    crate::log!("[take_dbg] handle taken");
    self.event_rx.take();
    if let Some(thread) = self.dbg_thread.take() {
      crate::log!("[take_dbg] joining thread");
      crate::log!("[take_dbg] joining thread");
      let _ = thread.join();
      crate::log!("[take_dbg] thread joined");
      crate::log!("[take_dbg] thread joined");
    }
    dbg
  }

  /// Detach cleanly on application shutdown.  The GTK main loop stops right
  /// after this returns and the process exits: without a detach, Windows kills
  /// the debuggee when the debugger goes away, and any INT3 bytes we wrote
  /// would be left behind in its memory.  This mirrors `WorkerTask::Detach`:
  /// take the `Accessor` out of the debugger thread (which runs the backend's
  /// `detach`), ask the thread to stop, then join it.  The debugger thread never
  /// touches `aps`, so holding the write guard across the blocking round-trip is
  /// safe.
  pub fn shutdown_detach(&mut self) {
    crate::log!("[shutdown] detaching before exit");
    let (handle_opt, thread_opt) = {
      self.proc_info = None;
      self.process_status.store(PS_DEAD, Ordering::Relaxed);
      let h = self.dbg_handle.take();
      self.event_rx.take();
      let t = self.dbg_thread.take();
      (h, t)
    };
    if handle_opt.is_none() && thread_opt.is_none() {
      return;
    }
    // Do the blocking `take_dbg()` + `join()` on a throwaway thread and bound
    // the wait: a debugger thread wedged in a long command (e.g. a trace) must
    // never stop Muramasa from closing.  If it times out, the process exits with
    // the debugger still attached — the `DebugSetProcessKillOnExit(FALSE)` set
    // at attach keeps the target alive; only breakpoint restoration is skipped.
    let (done_tx, done_rx) = crossbeam::channel::bounded(1);
    std::thread::spawn(move || {
      if let Some(ref h) = handle_opt {
        let took = h.take_dbg().is_some();
        // Ask the loop to break unconditionally: a lingering DbgHandle clone
        // (Host/engine) must not be able to hold `join()` open.
        let _ = h.stop();
        crate::log!("[shutdown] take_dbg={took}, stop sent");
      }
      drop(handle_opt);
      if let Some(t) = thread_opt {
        let _ = t.join();
        crate::log!("[shutdown] debugger thread joined");
      }
      let _ = done_tx.send(());
    });
    if done_rx.recv_timeout(std::time::Duration::from_secs(5)).is_err() {
      crate::log!("[shutdown] detach timed out; target kept alive by kill-on-exit flag");
    }
  }
}

#[derive(Clone, Debug, Default)]
pub struct AppConsts {
  pub app_name: String,
  pub file_name: String,
  pub version: String,
  pub authors: std::sync::Arc<[String]>,
  pub author_ghd: String,
  pub author_ghd_ns: String,
  pub author_ken: String,
  pub author_ken_ns: String,
  pub cur_path: std::path::PathBuf,
  pub website: String,
  pub git: String,
  pub repo: String,
  pub download_url: String,
  pub patreon_url: String,
  pub sys_conf_dir: std::path::PathBuf,
  pub conf_dir: std::path::PathBuf,
  pub temp_dir: std::path::PathBuf,
  pub conf_file: std::path::PathBuf,
  /// Where plugin components are read from. Not inside `temp_dir`: a plugin is
  /// something the user puts there and expects to still be there next launch,
  /// and a directory we clear on exit is the wrong place to keep that.
  pub plugins_dir: std::path::PathBuf,
  pub themes_dir: std::path::PathBuf,
  // pub bench_file: std::path::PathBuf,
  pub ico_sz: i32,
  pub ipad: i32,
  pub upad: u32,
  pub margin: i32,
  pub elevated: bool,
}

// impl std::fmt::Display for AppConsts {
//   fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{}", self) }
// }

pub static CONSTS: std::sync::LazyLock<AppConsts> = std::sync::LazyLock::new(|| {
  let cur_path = std::env::current_exe().expect("Failed to get exe path");

  let app_name = String::from(env!("CARGO_PKG_NAME"));
  let file_name = cur_path.file_name().unwrap().display().to_string();
  let version = String::from(env!("CARGO_PKG_VERSION"));
  let authors: std::sync::Arc<[String]> = env!("CARGO_PKG_AUTHORS").split(':').map(str::to_string).collect();
  let author_ghd = String::from(authors[0].trim());
  let author_ken = String::from(authors[1].trim());
  let author_ghd_ns = author_ghd.replace(" ", "");
  let author_ken_ns = author_ken.replace(" ", "");
  let https = "https://";
  // let website = format!("{https}{author_ghd_ns}.com");
  let website = String::from(env!("CARGO_PKG_HOMEPAGE"));
  let git = format!("{https}github.com/{author_ghd_ns}");
  let repo = String::from(env!("CARGO_PKG_REPOSITORY"));
  let download_url = format!("{https}api.github.com/repos/{author_ghd_ns}/{app_name}/releases/latest");
  let patreon_url = format!("{https}www.patreon.com/c/{author_ghd_ns}");
  let elevated = kutility::Misc::is_elevated().unwrap_or(false);
  let sys_conf_dir = kutility::FileDir::config_dir().unwrap_or(std::path::PathBuf::from("."));
  let conf_app_name = if cfg!(target_os = "windows") { app_name.clone() } else { app_name.to_lowercase() };
  let conf_dir = sys_conf_dir.join(&conf_app_name);
  let temp_dir = conf_dir.join(if cfg!(target_os = "windows") { "Temp" } else { "temp" });
  let mut conf_file = conf_dir.join(&conf_app_name);
  conf_file.add_extension("conf");
  let plugins_dir = conf_dir.join("plugins");
  let themes_dir = conf_dir.join("themes");
  // let bench_file = conf_dir.join("bench");

  let pad = 10;
  let ico_sz = 25;

  let s = AppConsts {
    app_name,
    ipad: pad as i32,
    upad: pad as u32,
    ico_sz,
    margin: 20,
    file_name,
    version,
    authors,
    author_ghd,
    author_ghd_ns,
    author_ken,
    author_ken_ns,
    cur_path,
    website,
    git,
    repo,
    download_url,
    patreon_url,
    elevated,
    sys_conf_dir,
    conf_dir,
    temp_dir,
    conf_file,
    plugins_dir,
    themes_dir,
    // bench_file,
  };

  // println!("{s:?}");

  s
});

/// Read the settings that have to be in effect before GTK starts: the stderr
/// tee needs its per-module filters applied from the very first line, and the
/// session log file needs to know whether it is wanted at all.  A missing or
/// unreadable config falls back to the defaults, which is exactly what a first
/// run looks like.
fn initial_settings() -> AppSettings {
  AppSettings::import().unwrap_or_default()
}

/// Enable/disable the per-session log file while the app runs.  The setting is
/// persisted by the caller; the file sink itself lives in `diag`.
pub fn set_log_file_enabled(enabled: bool) {
  crate::diag::set_file_enabled(enabled);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let startup = initial_settings();
  diag::init(startup.log_to_file, &startup.log_modules);
  if let Err(e) = black_box::become_child_subreaper() {
    crate::log!("[pm] could not become a child subreaper: {e}");
  }
  fonts::init_fonts();

  let aps = Arc::new(RwLock::new(AppState::default()));

  crash::install_panic_hook(aps.clone());
  // crash::install_signal_watchdog(aps.clone()); // disabled for testing

  let consts = crate::CONSTS.clone();
  let temp_dir = consts.temp_dir;
  // let dll_path = consts.dll_path;

  // let ctx_menu = ContextMenu::new(aps.clone());
  // aps.write().ctx_menu = ctx_menu;

  // let settings_manager = SettingsManager::new();
  // settings_manager.load(aps.clone()).unwrap();

  fs::create_dir_all(&temp_dir).unwrap(); // creating temp directory

  // setup_probe();
  // get_event_manager();
  // get_file_mapping();

  let aps_c = aps.clone();
  let msg = aps.read().msg.clone();
  let tsk_rx = aps.read().tsk.ch.1.clone();
  let tsk_tx = aps.read().tsk.ch.0.clone();
  let refresh_tx = aps.read().refresh.ch.0.clone();
  let wt = aps_c.read().wt.clone();

  wt.send(move || {
    // Watchpoint hit logging: one block per captured hit (deduped by
    // (bp_id, rip)), appended to /tmp/muramasa/watchpoints.log.
    let mut wp_log = crate::watchpoint_log::WatchLog::new();
    let mut wp_logged: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let mut resident_prompts: Vec<PendingResidentPrompt> = Vec::new();
    let last_auto_attach_scan = std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(2)));
    let mut wp_log_last = std::time::Instant::now() - std::time::Duration::from_millis(200);
    let mut probe_diag_last = std::time::Instant::now();
    // Deadline for the deferred overlay auto-inject: `None` when no inject is
    // armed, otherwise the moment to give up waiting for a graphics stack.
    let mut overlay_auto_deadline: Option<std::time::Instant> = None;
    // Overlay health check armed by a successful inject: `(deadline, frames0)`.
    // The next loop pass past `deadline` reports the overlay region's frame
    // count and row count, so a run says which of "hook never fired" / "not
    // publishing rows" / "drawing" the target was actually in.
    let mut overlay_health_check: Option<(std::time::Instant, u32)> = None;
    let finish_step = |h: &black_box::DbgHandle, ev: black_box::DebugEvent| {
      if let Ok(regs) = h.registers() {
        let rip = regs.rip;
        *aps_c.read().reg_cache.write() = Some(regs);
        if matches!(ev, black_box::DebugEvent::BreakpointHit { .. } | black_box::DebugEvent::HwBreakpointHit { .. }) {
          aps_c.read().last_bp_hit_addr.store(rip, Ordering::Relaxed);
        }
      }
      if let Ok(fpu) = h.fpu_state() {
        *aps_c.read().fpu_cache.write() = Some(fpu);
      }
      if let black_box::DebugEvent::ProcessStopped { addr } = ev {
        aps_c.read().last_exception_addr.store(addr, Ordering::Relaxed);
      }
      let _ = refresh_tx.send(());
    };
    loop {
      #[cfg(any(target_os = "linux", target_os = "windows"))]
      {
        let mut i = 0;
        while i < resident_prompts.len() {
          match poll_resident_prompt(&resident_prompts[i]) {
            ResidentPoll::Waiting => i += 1,
            ResidentPoll::Chosen(choice) => {
              let p = resident_prompts.remove(i);
              crate::log!("[resident-prompt] answered after {:.1}s: {:?}", p.sent.elapsed().as_secs_f64(), choice);
              let _ = tsk_tx.send(p.attach.into_task(choice));
            }
            ResidentPoll::Declined => {
              let p = resident_prompts.remove(i);
              crate::log!("[resident-prompt] declined after {:.1}s", p.sent.elapsed().as_secs_f64());
              if let AttachRequest::Auto(ref proc, _) = p.attach {
                aps_c.write().cannota.push(proc.clone());
                aps_c.read().auto_attach_pending.store(false, Ordering::Relaxed);
              }
            }
          }
        }
      }
      if probe_diag_last.elapsed() >= std::time::Duration::from_millis(25) {
        probe_diag_last = std::time::Instant::now();
        let handle = aps_c.read().dbg_handle.clone();
        if let Some(handle) = handle {
          for rec in handle.take_probe_diagnostics() {
            let body = rec.text.strip_prefix("[mrm] ").unwrap_or(&rec.text);
            let body = body.trim_end_matches('\n').trim_end_matches('\r');
            if body.is_empty() {
              continue;
            }
            crate::diag::publish_from(crate::diag::Source::Probe, format!("[mrm] #{} tid={} {}", rec.seq, rec.tid, body));
          }
        }
      }
      // Poll for debug events from the debugger thread (non‑blocking).
      // Drain ALL pending events to prevent backlog accumulation.
      // IMPORTANT: never hold an aps_c read guard across the blocking DbgCmd
      // round-trips (h.registers()/h.fpu_state()/h.status()/h.breakpoints()).
      // parking_lot is writer-preferring, so a queued writer (e.g. a GTK
      // settings/process callback) plus a reading worker that blocks = frozen
      // app (the rescan deadlock).  Clone what we need, drop the guard, then
      // talk to the debugger thread.
      let event_rx = aps_c.read().event_rx.clone();
      if let Some(ref rx) = event_rx {
        // Throttle the per-watchpoint-hit breakpoints() sync: a hot watchpoint
        // can emit many hits in a burst, and each sync is a blocking DbgCmd
        // round-trip to the debugger thread.  Syncing at most every ~50ms keeps
        // the worker responsive (so a queued Detach/Disable is never starved).
        let mut wp_sync_last = std::time::Instant::now() - std::time::Duration::from_millis(200);
        let mut prev_watchpoint = false;
        while let Ok(ev) = rx.try_recv() {
          // The Windows backend filters loader/thread bookkeeping internally; a
          // `StepComplete` that reaches the worker is a benign single-step or
          // unknown trap.  It carries no new state, so skip the register/Fpu/
          // status round-trips and the session-log spam.
          if matches!(ev, black_box::DebugEvent::StepComplete) {
            prev_watchpoint = false;
            continue;
          }
          let is_watchpoint = matches!(ev, black_box::DebugEvent::WatchpointHit { .. });
          // Watchpoints now emit one event per trap (per-trap capture), so the
          // generic event log would flood.  Log only the first hit of a burst;
          // a hit following a non-watchpoint event opens a new burst.  Every
          // captured hit still lands in the WP log file.
          if !(is_watchpoint && prev_watchpoint) {
            crate::log!("[worker] event: {ev:?}");
          }
          prev_watchpoint = is_watchpoint;
          let (proc, handle, d) = {
            let aps = aps_c.read();
            (aps.proc_info.clone(), aps.dbg_handle.clone(), aps.d.clone())
          };
          if let Some(proc) = proc {
            let is_bp = matches!(ev, black_box::DebugEvent::BreakpointHit { .. } | black_box::DebugEvent::HwBreakpointHit { .. });
            if !is_watchpoint {
              if let Some(ref h) = handle {
                if let Ok(regs) = h.registers() {
                  let rip = regs.rip;
                  *aps_c.read().reg_cache.write() = Some(regs);
                  if is_bp {
                    aps_c.read().last_bp_hit_addr.store(rip, Ordering::Relaxed);
                  }
                }
                if let Ok(fpu) = h.fpu_state() {
                  *aps_c.read().fpu_cache.write() = Some(fpu);
                }
              }
            }
            if let black_box::DebugEvent::ProcessStopped { addr } = &ev {
              aps_c.read().last_exception_addr.store(*addr, Ordering::Relaxed);
            }
            if matches!(ev, black_box::DebugEvent::ProcessExited { .. }) {
              crate::log!("[worker] ProcessExited → queueing Detach");
              disable_breakpoints_on_target_exit(&aps_c);
              aps_c.read().process_status.store(PS_DEAD, Ordering::Relaxed);
              let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Process"), format!("Process exited: {}", proc.name)));
              let tsk_tx = aps_c.read().tsk.ch.0.clone();
              let _ = tsk_tx.send(crate::WorkerTask::Detach(None));
              handle_crash_cleanup(&aps_c, proc.id, &proc.name);
            } else if matches!(ev, black_box::DebugEvent::ProcessSignaled { .. }) {
              crate::log!("[worker] ProcessSignaled → queueing Detach");
              disable_breakpoints_on_target_exit(&aps_c);
              aps_c.read().process_status.store(PS_DEAD, Ordering::Relaxed);
              let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Process"), format!("Process killed by signal in {}", proc.name)));
              let tsk_tx = aps_c.read().tsk.ch.0.clone();
              let _ = tsk_tx.send(crate::WorkerTask::Detach(None));
              handle_crash_cleanup(&aps_c, proc.id, &proc.name);
            } else if let black_box::DebugEvent::HardwareWatchpointAdopted { bp_id, address } = ev {
              crate::log!("[worker] recovered orphan hardware watchpoint bp_id={bp_id} address={address:#x}");
              sync_breakpoint_cache(&aps_c);
              let _ = refresh_tx.send(());
              let orphan_tx = aps_c.read().orphan_wp.ch.0.clone();
              let _ = orphan_tx.send(bp_id);
            } else if is_watchpoint {
              // watchpoint hits auto-resume via ptrace::cont in handle_sigtrap.
              // Sync breakpoint data (including the new hit) to the shared Accessor
              // so the watchpoint window can read it without blocking the GTK
              // thread on h.breakpoints() IPC.  Throttled so a burst of hits
              // can't monopolize the worker thread.  While the process is
              // paused the backend suspends auto-resume (storm is stopped), so
              // there is nothing new to sync — skip to avoid churn.
              if aps_c.read().process_status.load(Ordering::Relaxed) == crate::PS_PAUSED {
                continue;
              }
              if wp_sync_last.elapsed() >= std::time::Duration::from_millis(50) {
                wp_sync_last = std::time::Instant::now();
                if let Some(ref h) = handle {
                  if let Ok(bps) = h.breakpoints() {
                    if let Some(ref d) = d {
                      d.write().set_breakpoints(bps);
                    }
                  }
                }
              }
              // Watchpoint hit LOGGING.  Fetch fresh breakpoint data (the
              // owner of bp.hits), log each captured hit exactly once, and
              // append the window-snapshot / real-asm / compare block.
              // Own throttle so it never starves the other DbgCmd round-trips.
              if wp_log_last.elapsed() >= std::time::Duration::from_millis(50) {
                wp_log_last = std::time::Instant::now();
                if let Some(ref h) = handle {
                  if let Some(ref d) = d {
                    if let Ok(bps) = h.breakpoints() {
                      for bp in bps.iter().filter(|b| !b.hits.is_empty()) {
                        for hit in &bp.hits {
                          if wp_logged.insert((bp.id, hit.rip)) {
                            crate::watchpoint_log::record_hit(d, bp, hit, &mut wp_log);
                          }
                        }
                      }
                    }
                  }
                }
              }
            } else {
              let is_bp_evt = matches!(ev, black_box::DebugEvent::BreakpointHit { .. } | black_box::DebugEvent::HwBreakpointHit { .. });
              if is_bp_evt {
                aps_c.read().process_status.store(PS_PAUSED, Ordering::Relaxed);
                let _ = refresh_tx.send(());
              } else {
                // A ProcessStopped can be a scan/pause SIGSTOP marker whose event is
                // drained after the scanner already resumed (h.resume() bypasses the
                // worker, so it sets no status). Only mark paused if the debugger really
                // considers the process paused; otherwise we'd wrongly regress a resumed
                // process to PS_PAUSED and mislead the UI (and trigger detach paths).
                let paused_now = match handle {
                  Some(ref h) => h.status().map(|s| s == black_box::ProcessStatus::Paused).unwrap_or(true),
                  None => true,
                };
                if paused_now {
                  aps_c.read().process_status.store(PS_PAUSED, Ordering::Relaxed);
                  let _ = refresh_tx.send(());
                }
              }
            }
          }
        }
      }

      let create_host_at_attach = |aps_c: &Arc<RwLock<AppState>>| {
        let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
        if pid > 0 {
          let proc = black_box::Process::Unix(pid);
          let hndl = aps_c.read().dbg_handle.clone();
          let host = if let Some(ref h) = hndl { Arc::new(black_box::Host::with_handle(proc, h.clone())) } else { Arc::new(black_box::Host::new(proc)) };
          let aps = aps_c.write();
          let mut sh = aps.script_host.write();
          if sh.is_none() {
            *sh = Some(host);
          }
        }
      };

      // Process all pending tasks (non-blocking)
      while let Ok(task) = tsk_rx.try_recv() {
        match task {
          WorkerTask::AutoAttach(proc_info, launched, preset) => {
            let choice = match preset {
              Some(c) => c,
              None => {
                let attach = AttachRequest::Auto(proc_info.clone(), launched.clone());
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                if resident_prompts.iter().any(|p| p.pid == proc_info.id) {
                  crate::log!("[worker] auto attach skipped: resident prompt already pending for {}", proc_info.name);
                  aps_c.write().cannota.push(proc_info);
                  aps_c.read().auto_attach_pending.store(false, Ordering::Relaxed);
                  continue;
                }
                match post_resident_probe_question(&aps_c, proc_info.id, &proc_info.name, &attach) {
                  ResidentPrompt::NoQuestion => black_box::internal::ResidentChoice::Auto,
                  ResidentPrompt::Pending(p) => {
                    #[cfg(any(target_os = "linux", target_os = "windows"))]
                    resident_prompts.push(p);
                    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                    drop(p);
                    continue;
                  }
                  ResidentPrompt::Cancelled => {
                    crate::log!("[worker] auto attach cancelled for {} (resident probe)", proc_info.name);
                    aps_c.write().cannota.push(proc_info);
                    aps_c.read().auto_attach_pending.store(false, Ordering::Relaxed);
                    continue;
                  }
                }
              }
            };
            // A relaunched Wine target is the loader for its first moment:
            // nothing ends in `.exe` yet, so attaching then anchors the panes
            // on the loader's ELF image and enumerates a half-built module list.
            // Wait for the program itself, but attach anyway if it takes too
            // long -- the views then fall back to the current RIP.
            if launched.is_some() && proc_info.wine {
              let started = std::time::Instant::now();
              match black_box::ModuleInfo::wait_main_module(proc_info.proc, Some(&proc_info.name), std::time::Duration::from_secs(10)) {
                Ok(m) => crate::log!(
                  "[worker] auto attach: main module {} ready after {:.0} ms @{:#x}",
                  m.name,
                  started.elapsed().as_secs_f64() * 1000.0,
                  m.address
                ),
                Err(e) => crate::log!("[worker] auto attach: {} has no main module after {:.0} ms: {e}", proc_info.name, started.elapsed().as_secs_f64() * 1000.0),
              }
            }
            let res = run_attach(&aps_c, proc_info.clone(), None, choice);
            aps_c.read().auto_attach_pending.store(false, Ordering::Relaxed);
            match res {
              Ok(()) => {
                wp_logged.clear();
                reset_orphan_watchpoint_windows(&aps_c);
                wp_log.session(&proc_info.name, proc_info.id as i32);
                create_host_at_attach(&aps_c);
                if aps_c.read().set.resolve_symbols_on_attach {
                  if let Some(h) = aps_c.read().script_host.read().clone() {
                    std::thread::spawn(move || {
                      if let Err(e) = black_box::load_native_symbols(h.as_ref()) {
                        crate::log!("[load_native_symbols] {e}");
                      }
                    });
                  }
                }
                let h = aps_c.read().dbg_handle.clone();
                if let Some(ref h) = h {
                  if let Ok(regs) = h.registers() {
                    *aps_c.read().reg_cache.write() = Some(regs);
                  }
                  if let Ok(fpu) = h.fpu_state() {
                    *aps_c.read().fpu_cache.write() = Some(fpu);
                  }
                }
                let _ = refresh_tx.send(());
                let pause_on_attach = aps_c.read().set.pause_on_attach;
                if !pause_on_attach {
                  if let Some(ref h) = h {
                    if h.resume().is_ok() {
                      aps_c.read().process_status.store(PS_RUNNING, Ordering::Relaxed);
                    }
                  }
                }
                // Arm the deferred overlay inject.  It does not fire here: the
                // target has not loaded its renderer yet, so the worker waits
                // for `graphics_ready` before mapping (see the loop tail).  An
                // overlay a *previous* Muramasa left injected is adopted here
                // instead, which both reports it and arms nothing.
                if !adopt_existing_overlay(&aps_c) && aps_c.read().set.overlay_on_attach {
                  aps_c.read().overlay_pending.store(true, Ordering::Relaxed);
                }
              }
              Err(e) => {
                let ended = launched.as_ref().and_then(|l| l.wait(std::time::Duration::from_millis(250)));
                let detail = match ended {
                  Some(report) => format!(" — the relaunched process ended right away ({report})"),
                  None => String::new(),
                };
                crate::log!("[worker] auto attach failed: {e} — {}{detail}", proc_info.name);
                aps_c.write().cannota.push(proc_info.clone());
                let _ = msg.ch.0.send(kutility::UIMessage::new(
                  obfstr::obfstr!("Error"),
                  format!("Auto attach: {e}, {}{detail}", proc_info.name),
                ));
              }
            }
          }
          WorkerTask::Attach(proc_info, done, mode_override, preset) => {
            let name = proc_info.name.clone();
            let pid = proc_info.id;
            crate::log!("[worker] Attach task received: name={name} pid={pid}");
            let choice = match preset {
              Some(c) => c,
              None => {
                let attach = AttachRequest::Manual(proc_info.clone(), done.clone(), mode_override);
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                if resident_prompts.iter().any(|p| p.pid == pid) {
                  crate::log!("[worker] Attach skipped: resident prompt already pending for {name} (pid={pid})");
                  continue;
                }
                match post_resident_probe_question(&aps_c, pid, &name, &attach) {
                  ResidentPrompt::NoQuestion => black_box::internal::ResidentChoice::Auto,
                  ResidentPrompt::Pending(p) => {
                    #[cfg(any(target_os = "linux", target_os = "windows"))]
                    resident_prompts.push(p);
                    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                    drop(p);
                    continue;
                  }
                  ResidentPrompt::Cancelled => {
                    crate::log!("[worker] Attach CANCELLED: resident probe choice (name={name}, pid={pid})");
                    continue;
                  }
                }
              }
            };
            let res = run_attach(&aps_c, proc_info, mode_override, choice);
            let ok = res.is_ok();
            if let Err(e) = res {
              crate::log!("[worker] Attach FAILED: {e} (name={name}, pid={pid})");
              let target = if name.is_empty() { format!("pid {pid}") } else { format!("{name} (pid {pid})") };
              let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), format!("Attach to {target} failed: {e}")));
            } else {
              crate::log!("[worker] Attach OK: name={name} pid={pid}");
            }
            if ok {
              wp_logged.clear();
              reset_orphan_watchpoint_windows(&aps_c);
              wp_log.session(&name, pid as i32);
              create_host_at_attach(&aps_c);
              if aps_c.read().set.resolve_symbols_on_attach {
                if let Some(h) = aps_c.read().script_host.read().clone() {
                  std::thread::spawn(move || {
                    if let Err(e) = black_box::load_native_symbols(h.as_ref()) {
                      crate::log!("[load_native_symbols] {e}");
                    }
                  });
                }
              }
              let h = aps_c.read().dbg_handle.clone();
              if let Some(ref h) = h {
                if let Ok(regs) = h.registers() {
                  *aps_c.read().reg_cache.write() = Some(regs);
                }
                if let Ok(fpu) = h.fpu_state() {
                  *aps_c.read().fpu_cache.write() = Some(fpu);
                }
              }
              let _ = refresh_tx.send(());
              let pause_on_attach = aps_c.read().set.pause_on_attach;
              if !pause_on_attach {
                if let Some(ref h) = h {
                  if h.resume().is_ok() {
                    aps_c.read().process_status.store(PS_RUNNING, Ordering::Relaxed);
                  }
                }
              }
              // See the AutoAttach arm: the inject is deferred until the target
              // has a graphics stack, not attempted against a fresh process.
              // An overlay an earlier session left injected is adopted instead.
              if !adopt_existing_overlay(&aps_c) && aps_c.read().set.overlay_on_attach {
                aps_c.read().overlay_pending.store(true, Ordering::Relaxed);
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(ok);
            }
          }
          WorkerTask::Inject(pid, path, method, done) => {
            let blocked = {
              let rs = aps_c.read();
              rs.proc_info.as_ref().is_some_and(|p| p.id == pid) && rs.set.operation_mode == black_box::OperationMode::External
            };
            if blocked {
              crate::log!("[worker] Inject REFUSED: pid={pid} is the attached External-mode target");
              let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), format!("Injection into the currently attached process is not supported in External mode ({pid}, {})", path)));
              if let Some(tx) = done {
                let _ = tx.send(false);
              }
            } else {
              let res = match method {
                crate::ui::gtk::wins::process::InjectMethod::OsApi => black_box::InjectionManager::inject(inject_pid(pid), &path),
                crate::ui::gtk::wins::process::InjectMethod::ManualMap => match std::fs::read(&path) {
                  Ok(bytes) => black_box::InjectionManager::manual_map(inject_pid(pid), &bytes),
                  Err(e) => Err(Box::new(e) as Box<dyn std::error::Error>),
                },
              };
              let ok = match res {
                Ok(()) => {
                  crate::log!("[worker] Inject OK: {} into pid={pid}", path);
                  true
                }
                Err(e) => {
                  crate::log!("[worker] Inject FAILED: {e} (pid={pid}, path={path})");
                  let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), format!("{e}")));
                  false
                }
              };
              if let Some(tx) = done {
                let _ = tx.send(ok);
              }
            }
          }
          WorkerTask::PlaceBp(addr, done) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              let result = h.place_bp(addr).map(|_| ());
              if let Err(e) = result {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::PlaceHwBp(addr, size, cond, done) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              let result = h.place_hw_bp(addr, size, cond).map(|_| ());
              if let Err(e) = result {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::PlaceHwWp(addr, size, cond, done) => {
            let h = { aps_c.read().dbg_handle.clone() };
            let mut placed = None;
            if let Some(h) = h {
              match h.place_hw_wp(addr, size, cond) {
                Ok(id) => placed = Some(id),
                Err(e) => {
                  let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
                }
              }
            }
            crate::sync_breakpoint_cache(&aps_c);
            if let (Some(tx), Some(id)) = (done, placed) {
              let _ = tx.send(id);
            }
          }
          WorkerTask::RemoveBp(id, done) => {
            let h = { aps_c.read().dbg_handle.clone() };
            if let Some(h) = h {
              if let Err(e) = h.remove_bp(id) {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              }
            }
            crate::sync_breakpoint_cache(&aps_c);
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::EnableBp(id, done) => {
            let h = { aps_c.read().dbg_handle.clone() };
            if let Some(h) = h {
              if let Err(e) = h.enable_bp(id) {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              }
            }
            crate::sync_breakpoint_cache(&aps_c);
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::DisableBp(id, done) => {
            let h = { aps_c.read().dbg_handle.clone() };
            if let Some(h) = h {
              if let Err(e) = h.disable_bp(id) {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              }
            }
            crate::sync_breakpoint_cache(&aps_c);
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::Resume => {
            if aps_c.read().process_status.load(Ordering::Relaxed) != PS_PAUSED {
              continue;
            }
            if aps_c.read().proc_busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
              continue;
            }
            if let Some(ref h) = aps_c.read().dbg_handle {
              if let Err(e) = h.resume() {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              } else {
                aps_c.read().process_status.store(PS_RUNNING, Ordering::Relaxed);
              }
            }
            aps_c.read().proc_busy.store(false, Ordering::Release);
          }
          WorkerTask::Pause => {
            crate::log!("[worker] Pause received");
            if aps_c.read().process_status.load(Ordering::Relaxed) != PS_RUNNING {
              continue;
            }
            if aps_c.read().proc_busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
              continue;
            }
            if let Some(ref h) = aps_c.read().dbg_handle {
              if let Err(e) = h.pause() {
                crate::log!("[worker] Pause -> Err({e})");
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
              } else {
                aps_c.read().process_status.store(PS_PAUSED, Ordering::Relaxed);
                crate::log!("[worker] Pause -> Ok, status set to PS_PAUSED");
              }
            } else {
              crate::log!("[worker] Pause: dbg_handle is None");
            }
            aps_c.read().proc_busy.store(false, Ordering::Release);
          }
          WorkerTask::Terminate => {
            if aps_c.read().proc_info.is_none() {
              crate::log!("[terminate] ignored: no process attached");
              let _ = refresh_tx.send(());
              continue;
            }
            // End the target, then unwind the session through the ordinary
            // detach path rather than a private teardown: the debugger thread,
            // the overlay, scripts and the caches all have exactly one owner,
            // and it is the detach arm.  Queuing it (instead of doing the work
            // here) keeps that ownership intact and reuses the path already
            // exercised by every manual detach.  A target that could not be
            // ended keeps its session: detaching from a live process we failed
            // to control is worse than reporting the failure.
            match end_target(&aps_c, "[terminate]") {
              Ok(()) => {
                if aps_c.read().tsk.ch.0.send(WorkerTask::Detach(None)).is_err() {
                  crate::log!("[worker] Terminate: could not queue Detach (worker gone)");
                }
              }
              Err(e) => {
                let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Terminate"), format!("could not end the target: {e}")));
              }
            }
            let _ = refresh_tx.send(());
          }
          WorkerTask::Restart => {
            // Capture and validate the launch spec *before* anything is torn
            // down: it is the only record of how to bring the process back, and
            // it cannot be recovered once the target is gone.  A restart asked
            // for from the overlay runs while the target is still alive, which
            // is exactly when `/proc/<pid>` is readable.  Validation is a
            // preflight, not a formality: if the reconstructed command cannot
            // run, the target must be left alone rather than ended into nothing.
            let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
            if pid <= 0 {
              let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Restart"), obfstr::obfstr!("no target to restart")));
              continue;
            }
            let spec = match black_box::LaunchSpec::capture(pid) {
              Ok(spec) => spec,
              Err(e) => {
                crate::log!("[worker] Restart: capture of pid={pid} failed: {e}");
                let _ = msg.ch.0.send(kutility::UIMessage::new(
                  obfstr::obfstr!("Restart"),
                  format!("cannot restart: {e}; the target was left running"),
                ));
                continue;
              }
            };
            if let Err(e) = spec.validate() {
              crate::log!("[worker] Restart: pid={pid} cannot be relaunched: {e}");
              let _ = msg.ch.0.send(kutility::UIMessage::new(
                obfstr::obfstr!("Restart"),
                format!("cannot restart: {e}; the target was left running"),
              ));
              continue;
            }
            crate::log!("[worker] Restart: ending pid={pid}, then relaunching {} {:?} (cwd={:?})", spec.program_name(), spec.args, spec.cwd);

            // End the old session first, then relaunch.  The detach is queued
            // for the same reason Terminate queues one: one owner for teardown.
            // A target that did not actually end stops the restart here: the
            // relaunched copy would be a second instance of a program that is
            // still running.
            if let Err(e) = end_target(&aps_c, "[restart]") {
              crate::log!("[worker] Restart: pid={pid} was not ended, nothing relaunched: {e}");
              let _ = msg.ch.0.send(kutility::UIMessage::new(
                obfstr::obfstr!("Restart"),
                format!("cannot restart: {e}; nothing was relaunched"),
              ));
              continue;
            }
            let _ = aps_c.read().tsk.ch.0.send(WorkerTask::Detach(None));

            match spec.spawn() {
              Ok(launched) => {
                let launched = match spec.follow_handoff(&launched, std::time::Duration::from_secs(10)) {
                  Ok(Some(target)) => target,
                  Ok(None) => launched,
                  Err(e) => {
                    crate::log!("[worker] Restart: could not follow a Wine handoff: {e}; attaching the launched pid");
                    launched
                  }
                };
                let new_pid = launched.pid();
                crate::log!("[worker] Restart: relaunched as pid={new_pid}");
                let _ = msg.ch.0.send(kutility::UIMessage::new(
                  obfstr::obfstr!("Restart"),
                  format!("started {} as pid {new_pid}; attaching", spec.program_name()),
                ));
                match black_box::ProcInfo::from(black_box::Process::Unix(new_pid)) {
                  Ok(pi) => {
                    // Want the overlay back on the new process even if the
                    // session setting says not to auto-inject: it was the
                    // overlay the user pressed Restart in.
                    aps_c.read().overlay_rearm.store(true, Ordering::Relaxed);
                    // The auto-attach path is the tested "bring a target up"
                    // sequence (attach, host, caches, resume, deferred inject);
                    // run the new process through it rather than duplicating it.
                    // The launch handle travels with it so a failure can say
                    // whether the fresh process has already died, and why.
                    if aps_c.read().tsk.ch.0.send(WorkerTask::AutoAttach(pi, Some(launched), None)).is_err() {
                      crate::log!("[worker] Restart: could not queue AutoAttach (worker gone)");
                    }
                  }
                  Err(e) => {
                    let ended = launched.wait(std::time::Duration::from_millis(250));
                    let detail = match ended {
                      Some(report) => format!(" — it ended right away ({report})"),
                      None => String::new(),
                    };
                    crate::log!("[worker] Restart: ProcInfo for pid={new_pid} failed: {e}{detail}");
                    let _ = msg.ch.0.send(kutility::UIMessage::new(
                      obfstr::obfstr!("Restart"),
                      format!("could not inspect the relaunched {} (pid {new_pid}): {e}{detail}", spec.program_name()),
                    ));
                  }
                }
              }
              Err(e) => {
                crate::log!("[worker] Restart: relaunch of {} failed: {e}", spec.exe);
                let _ = msg.ch.0.send(kutility::UIMessage::new(
                  obfstr::obfstr!("Restart"),
                  format!("the target was ended, but relaunching {} failed: {e}", spec.exe),
                ));
              }
            }
            let _ = refresh_tx.send(());
          }
          WorkerTask::StepIn(done) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              match h.step_in() {
                Ok(ev) => finish_step(h, ev),
                Err(e) => {
                  let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
                }
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::StepOver(done) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              match h.step_over() {
                Ok(ev) => finish_step(h, ev),
                Err(e) => {
                  let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
                }
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::StepOut(done) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              match h.step_out() {
                Ok(ev) => finish_step(h, ev),
                Err(e) => {
                  let _ = msg.ch.0.send(kutility::UIMessage::new(obfstr::obfstr!("Error"), e.to_string()));
                }
              }
            }
            if let Some(tx) = done {
              let _ = tx.send(());
            }
          }
          WorkerTask::Reattach(done) => {
            // Nothing to reconnect while no target is attached: the caller has
            // already applied the mode, so the reply is simply "done".
            let Some(proc_info) = aps_c.read().proc_info.clone() else {
              if let Some(tx) = done {
                let _ = tx.send(true);
              }
              continue;
            };
            // Teardown and bring-up stay with their single owners: queue the
            // ordinary Detach, then an ordinary Attach in the mode now stored.
            // The worker drains its queue in order, so the detach always
            // completes before the attach starts.
            let tsk_tx = aps_c.read().tsk.ch.0.clone();
            let reply_fail = done.clone();
            let queued = tsk_tx.send(WorkerTask::Detach(None)).is_ok() && tsk_tx.send(WorkerTask::Attach(proc_info, done, None, None)).is_ok();
            if !queued {
              if let Some(tx) = reply_fail {
                let _ = tx.send(false);
              }
            }
          }
          WorkerTask::Detach(done) => {
            // Take the overlay out before the target reference is torn down: the
            // injection record is the only thing that knows which slots to
            // restore, and it is dropped with the rest of the state below.
            {
              let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
              let injection = {
                let mut aps = aps_c.write();
                aps.overlay_pending.store(false, Ordering::Relaxed);
                aps.overlay_injection.lock().unwrap_or_else(|e| e.into_inner()).take()
              };
              if let (Some(injection), true) = (injection, pid > 0) {
                match black_box::overlay_host::deinject(pid, &injection) {
                  Ok(()) => {
                    crate::log!("[detach] overlay removed from pid={pid}");
                    // The record goes with the overlay it describes.  On a
                    // failed deinject it is left standing, because the present
                    // slots are still redirected and the record is the only
                    // thing that can undo them -- a later session reads it and
                    // reports the overlay as still injected, which is the truth.
                    if let Err(e) = black_box::overlay::clear_injection_record() {
                      crate::log!("[detach] could not clear the injection record: {e}");
                    }
                  }
                  Err(e) => crate::log!("[detach] overlay deinject failed: {e}"),
                }
              }
              aps_c.read().overlay_injected.store(false, Ordering::Relaxed);
            }
            wp_logged.clear();
            reset_orphan_watchpoint_windows(&aps_c);
            // Any detach (manual or auto) means no scripts/freezes are active
            // anymore — the scroll UI must mark all entries disabled.
            crate::ui::gtk::scroll::request_disable_all();
            // Phase 1: fast state cleanup.  Lock order matters: UI paths acquire
            // d.read() then aps_c (see dbg/mod.rs lock-order note), so the
            // shared Accessor must be synced WITHOUT holding aps_c, or this
            // aps_c→d inversion deadlocks against a UI d.read()+aps_c.read().
            crate::log!("[detach] Phase 1: syncing shared Accessor (no aps lock held)");
            let shared_d = {
              let aps = aps_c.read();
              aps.d.clone()
            };
            if let Some(d) = shared_d {
              // Best-effort, bounded: some UI d.read() op can outlive the
              // target death, so never block detach on it indefinitely.
              let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
              loop {
                if let Some(mut guard) = d.try_write() {
                  guard.sync_pid(None);
                  crate::log!("[detach] Phase 1: d.write() acquired+released");
                  break;
                }
                if std::time::Instant::now() > deadline {
                  crate::log!("[detach] Phase 1: d lock busy past 5s deadline, continuing without sync_pid");
                  break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
              }
            }
            crate::log!("[detach] Phase 1: acquiring aps_c.write()");
            {
              let mut aps = aps_c.write();
              aps.proc_info = None;
              aps.process_status.store(PS_DEAD, Ordering::Relaxed);
              *aps.script_host.write() = None;
              aps.script_engines.write().clear();
              crate::log!("[detach] Phase 1: complete");
            }
            // Phase 2: extract handle + thread, drop the write lock, then
            // do the blocking take_dbg() + thread.join() WITHOUT holding aps_c.
            crate::log!("[detach] Phase 2: extracting handle");
            let (handle_opt, thread_opt) = {
              let mut aps = aps_c.write();
              let h = aps.dbg_handle.take();
              aps.event_rx.take();
              let t = aps.dbg_thread.take();
              (h, t)
            };
            crate::log!("[detach] Phase 2: sending TakeDbg");
            let ok = if let Some(ref h) = handle_opt { h.take_dbg().is_some() } else { false };
            crate::log!("[detach] TakeDbg returned ok={ok}");
            // Ask the debugger thread to break its loop unconditionally — its
            // command channel may still have live sender clones (Host/engine
            // objects), so it must not depend on Disconnected to exit before
            // thread.join() below.
            if let Some(ref h) = handle_opt {
              let _ = h.stop();
            }
            // Drop the last DbgHandle clone BEFORE joining so the debugger
            // thread's command channel disconnects and its loop can exit.
            // Otherwise the thread never sees Disconnected and join() hangs,
            // blocking the worker from ever processing a subsequent Attach.
            drop(handle_opt);
            if let Some(t) = thread_opt {
              let _ = t.join();
            }
            // Phase 3: final cache cleanup.
            crate::log!("[detach] Phase 3: cache cleanup");
            {
              let mut aps = aps_c.write();
              *aps.reg_cache.write() = None;
              *aps.fpu_cache.write() = None;
            }
            crate::log!("[detach] complete");
            if let Some(tx) = done {
              let _ = tx.send(ok);
            }
          }
          WorkerTask::InjectOverlay(done) => {
            let ok = match inject_overlay_now(&aps_c) {
              Ok(_) => {
                // Watch the injected overlay for one beat: the only host-visible
                // proof that the redirect is riding the frame loop is the
                // overlay's frame counter, and the poll near the end of the loop
                // reports it once the deadline passes.
                overlay_health_check = Some((std::time::Instant::now() + std::time::Duration::from_secs(1), black_box::overlay::frames()));
                true
              }
              Err(e) => {
                crate::log!("[worker] InjectOverlay FAILED: {e}");
                false
              }
            };
            if let Some(tx) = done {
              let _ = tx.send(ok);
            }
          }
          WorkerTask::DeinjectOverlay(done) => {
            let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
            let injection = {
              let mut aps = aps_c.write();
              aps.overlay_injection.lock().unwrap_or_else(|e| e.into_inner()).take()
            };

            let mut ok = true;
            match injection {
              Some(injection) if pid > 0 => {
                match black_box::overlay_host::deinject(pid, &injection) {
                  Ok(()) => {
                    crate::log!("[worker] DeinjectOverlay: present restored");
                    overlay_health_check = None;
                    // The overlay is out, so the record must go with it: a stale
                    // one would make a later session believe an overlay is still
                    // injected and refuse to inject the one the user asks for.
                    // Only on success -- a failed deinject leaves the present
                    // slots redirected, and the record is what can still undo
                    // them.
                    if let Err(e) = black_box::overlay::clear_injection_record() {
                      crate::log!("[worker] DeinjectOverlay: could not clear the injection record ({e})");
                    }
                    aps_c.write().overlay_injected.store(false, std::sync::atomic::Ordering::Relaxed);
                  }
                  Err(e) => {
                    crate::log!("[worker] DeinjectOverlay FAILED: {e}");
                    ok = false;
                    // Hand the record back rather than dropping it.
                    //
                    // A deinject can fail at two very different points, and which
                    // one it was decides what the host should believe.  Before the
                    // redirect comes off, the target is still drawing the overlay
                    // and the saved slots are the only record of what to put back;
                    // after it, the overlay is gone and only the in-target cleanup
                    // failed.  Discarding the handle either way leaves the host
                    // certain the overlay is out while the target may still be
                    // showing it -- and, in the first case, with nothing left to
                    // retry with.  `unhook_overlay` is safe to call twice: it
                    // writes the same original values back and `stop` is
                    // idempotent.
                    let mut aps = aps_c.write();
                    *aps.overlay_injection.lock().unwrap_or_else(|e| e.into_inner()) = Some(injection);
                  }
                }
              }
              Some(_) => {
                // No process attached, so there is no target to act on and no way
                // to get one: the record is stale either way.  Reported as a
                // failure because the user asked for something that did not happen.
                crate::log!("[worker] DeinjectOverlay: no process attached, dropping the overlay record");
                aps_c.write().overlay_injected.store(false, std::sync::atomic::Ordering::Relaxed);
                ok = false;
              }
              None => {
                // `overlay_injected` is the tell for the one case where there is
                // genuinely nothing to act on *because* the handle never came
                // back: an overlay adopted from an earlier session whose record
                // was too large to rebuild.  Saying "nothing was injected" there
                // would be false, and would invite the user to try to Inject
                // (which the recovery record then refuses, correctly).
                if aps_c.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed) {
                  crate::log!("[worker] DeinjectOverlay: the overlay was injected by an earlier session and its recovery record is incomplete; it cannot be removed from this session");
                } else {
                  crate::log!("[worker] DeinjectOverlay: nothing was injected");
                }
                ok = false;
              }
            }

            if let Some(tx) = done {
              let _ = tx.send(ok);
            }
          }
          WorkerTask::RunScript(code, lang, tx, entry_id, is_enable) => {
            let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
            if pid <= 0 {
              let _ = tx.send("No process attached".into());
            } else {
              // Was the target already stopped before the script ran?
              //
              // This used to read /proc/<pid>/stat and look for the ptrace-stop
              // state 't'.  Windows has no /proc, so the read always failed and
              // this came back false no matter what the target was actually
              // doing.  The debugger already tracks the state on every platform,
              // so ask it instead of parsing procfs.
              let was_pre_paused = aps_c
                .read()
                .dbg_handle
                .as_ref()
                .and_then(|h| h.status().ok())
                .map(|s| s == black_box::ProcessStatus::Paused)
                .unwrap_or(false);

              // Clone the handle so the script closure can use it without
              // borrowing aps_c.  The DbgHandle is just a channel Sender,
              // cheap to clone.
              let script_handle = aps_c.read().dbg_handle.clone();
              let proc = black_box::Process::Unix(pid);

              let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(String, Arc<black_box::Host>), Box<dyn std::error::Error>> {
                // Reuse the persistent script host so symbols allocated by ENABLE
                // are visible to DISABLE (and vice versa).
                let host = {
                  let aps = aps_c.write();
                  let mut sh = aps.script_host.write();
                  if let Some(h) = sh.as_ref() {
                    crate::log!("[Host] reusing existing Host from script_host");
                    h.clone()
                  } else {
                    crate::log!("[Host] creating new Host (script_host was empty)");
                    let h = if let Some(ref hndl) = script_handle { Arc::new(black_box::Host::with_handle(proc, hndl.clone())) } else { Arc::new(black_box::Host::new(proc)) };
                    *sh = Some(h.clone());
                    h
                  }
                };
                crate::log!("[Host] host ready");

                match lang {
                  0 => {
                    // BBS
                    black_box::run_bbs_script(host.clone(), &code)?;
                    Ok(("Script finished.".into(), host))
                  }
                  1 => {
                    // CE
                    let parsed = black_box::parse_ce_script(&code)?;
                    if is_enable {
                      let mut engine = black_box::CeEngine::new(host.clone());
                      engine.execute(&parsed)?;
                      aps_c.write().script_engines.write().insert(entry_id, engine);
                      Ok(("Script finished.".into(), host))
                    } else {
                      let mut engine = aps_c.write().script_engines.write().remove(&entry_id).ok_or_else(|| format!("DISABLE script {entry_id} has no prior ENABLE engine"))?;
                      engine.execute(&parsed)?;
                      Ok(("Script finished.".into(), host))
                    }
                  }
                  3 => {
                    // Lua — hand the script to the shared CE engine thread.
                    let engine = aps_c.read().lua_engine.clone();
                    let engine = engine.ok_or_else(|| "Lua engine not initialised (started only when the main window is built)".to_string())?;
                    let (reply_tx, reply_rx) = crossbeam::channel::bounded::<black_box::RunReply>(1);
                    let tag = if entry_id > 0 { black_box::JobTag::Entry { id: entry_id } } else { black_box::JobTag::Editor };
                    engine.run(black_box::RunRequest { code: code.clone(), host: Some(host.clone()), tag, reply: reply_tx });
                    // Bounded wait for the engine's reply and forward it verbatim.
                    let reply = reply_rx.recv_timeout(std::time::Duration::from_secs(30)).map_err(|e| format!("Lua engine did not reply: {e:?}"))?;
                    Ok((reply.text, host))
                  }
                  _ => {
                    // Rhai
                    let mut ctx = black_box::ScriptContext::new_with_host(host.clone());
                    let print_out = Arc::new(std::sync::Mutex::new(String::new()));
                    let print_guard = print_out.clone();
                    ctx.engine.on_print(move |s: &str| {
                      print_guard.lock().unwrap_or_else(|e| e.into_inner()).push_str(s);
                      print_guard.lock().unwrap_or_else(|e| e.into_inner()).push_str("\n");
                    });
                    let result = ctx.run(&code)?;
                    let printed = print_out.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let display = if printed.is_empty() { format!("{result}") } else { format!("{printed}{result}") };
                    Ok((display, host))
                  }
                }
              }));
              // Script result
              match result {
                Ok(Ok((out, _host))) => {
                  crate::log!("[RunScript] script OK, sending reply: {out:?}");
                  let _ = tx.send(out);
                  crate::log!("[RunScript] reply sent");
                }
                Ok(Err(e)) => {
                  crate::log!("[RunScript] script error: {e}");
                  let _ = tx.send(format!("Error: {e}"));
                }
                Err(panic_payload) => {
                  let msg = if let Some(s) = panic_payload.downcast_ref::<&str>() {
                    format!("Script panicked: {s}")
                  } else if let Some(s) = panic_payload.downcast_ref::<String>() {
                    format!("Script panicked: {s}")
                  } else {
                    "Script panicked (unknown cause)".into()
                  };
                  crate::log!("[RunScript] script panic: {msg}");
                  let _ = tx.send(msg);
                }
              }

              // If the script paused the target (e.g. via allocate/deallocate)
              // and it was NOT paused beforehand, resume it so the target keeps
              // running once the script finishes.
              //
              // The state used to come out of /proc for the same reason as
              // above, so off Linux `state` was always None and the entire body
              // was dead code -- anything a script stopped stayed stopped.
              let paused_now = aps_c
                .read()
                .dbg_handle
                .as_ref()
                .and_then(|h| h.status().ok())
                .map(|s| s == black_box::ProcessStatus::Paused)
                .unwrap_or(false);
              crate::log!("[RunScript] resume check: was_pre_paused={was_pre_paused} paused_now={paused_now} pid={pid}");
              if paused_now {
                let h = aps_c.read().dbg_handle.clone();
                if let Some(ref h) = h {
                  crate::log!("[RunScript] calling h.resume()");
                  if let Err(e) = h.resume() {
                    crate::log!("[RunScript] resume failed after script: {e}");
                  } else {
                    crate::log!("[RunScript] resume OK, checking event");
                    let event_rx = aps_c.read().event_rx.clone();
                    if let Some(ref rx) = event_rx {
                      if let Ok(ev) = rx.try_recv() {
                        crate::log!("[RunScript] event after resume: {ev:?}");
                        let is_exit = matches!(ev, black_box::DebugEvent::ProcessExited { .. } | black_box::DebugEvent::ProcessSignaled { .. });
                        if is_exit {
                          crate::log!("[RunScript] process exited after resume, detaching");
                          crate::ui::gtk::scroll::request_disable_all();
                          let _ = aps_c.write().detach();
                        }
                      } else {
                        crate::log!("[RunScript] try_recv after resume: no event");
                      }
                    }
                  }
                } else {
                  crate::log!("[RunScript] no dbg_handle available");
                }
              } else {
                crate::log!("[RunScript] target not paused after script, nothing to resume");
              }
              crate::log!("[RunScript] handler done");
            }
          }
          WorkerTask::FetchDisassemble(addr, count, tx) => {
            // Use the shared Accessor directly — disassemble uses mm::read
            // (process_vm_readv) which works from any thread.
            if let Some(ref d) = aps_c.read().d {
              let _ = tx.send(d.read().disassemble(addr, count).map_err(|e| e.to_string()));
            } else {
              let _ = tx.send(Err("not attached".into()));
            }
          }
          WorkerTask::FetchXrefModules(tx) => {
            crate::log!("[analyse] fetching executable modules");
            let result = (|| -> Result<Vec<XrefModule>, String> {
              let proc = aps_c.read().proc_info.as_ref().map(|pi| pi.proc).ok_or("not attached")?;
              let d = aps_c.read().d.clone().ok_or("not attached")?;
              let maps = d.write().maps(black_box::MapsGroup::Used).map_err(|e| e.to_string())?;
              xref_modules(proc, &maps.into_iter().collect::<Vec<_>>())
            })();
            match &result {
              Ok(modules) => crate::log!("[analyse] module list ready: {} module(s), {} native", modules.len(), modules.iter().filter(|m| m.native).count()),
              Err(error) => crate::log!("[analyse] module list failed: {error}"),
            }
            let _ = tx.send(AnalysisResult::Modules(result));
          }
          WorkerTask::AnalyseModuleXref(selection, tx) => {
            crate::log!("[analyse] module scan started: preset={:?}, {} selected module(s)", selection.preset, selection.modules.len());
            let result = (|| -> Result<ModuleXrefResult, String> {
              let proc = aps_c.read().proc_info.as_ref().map(|pi| pi.proc).ok_or("not attached")?;
              let d = aps_c.read().d.clone().ok_or("not attached")?;
              let (maps, fallback_bitness) = {
                let mut guard = d.write();
                let maps = guard.maps(black_box::MapsGroup::Used).map_err(|e| e.to_string())?;
                (maps.into_iter().collect::<Vec<_>>(), guard.bitness().unwrap_or(64))
              };
              let modules = xref_modules(proc, &maps)?;
              let selected = selected_xref_modules(&selection, &modules);
              if selected.is_empty() {
                return Err("no modules selected".into());
              }
              for module in &selected {
                crate::log!("[analyse] selected module: {} [{:#x}-{:#x}] {}", module.label, module.start, module.end, module.path.as_deref().unwrap_or("<anonymous>"));
              }
              let spans: Vec<black_box::xref::ModuleSpan> = selected.iter().map(|module| black_box::xref::ModuleSpan {
                path: module.path.clone(),
                start: module.start,
                end: module.end,
              }).collect();
              let read = |address: usize, len: usize| d.read().read_memory(address, len).map_err(|e| e.to_string());
              let mut read64 = |address: u64, len: usize| read(address as usize, len);
              let ranges = black_box::xref::executable_ranges_for_modules(&maps, &spans, fallback_bitness, &mut read64);
              if ranges.is_empty() {
                return Err("selected modules have no executable ranges".into());
              }
              let selected_count = selected.len();
              let total: u64 = ranges.iter().map(|range| range.end.saturating_sub(range.start)).sum();
              crate::log!("[analyse] scanning {} module(s), {} executable range(s), {} bytes", selected_count, ranges.len(), total);
              for range in &ranges {
                crate::log!("[analyse] executable range: {:#x}-{:#x}, {} bit, {}", range.start, range.end, range.bitness, range.path.as_deref().unwrap_or("<anonymous>"));
              }
              let _ = tx.try_send(AnalysisResult::ModuleProgress { done: 0, total, modules: selected_count });
              let progress_tx = tx.clone();
              let next_progress_log = std::cell::Cell::new(10u64);
              let scan = black_box::xref::all_code_refs_with_progress(&ranges, &mut read64, |done, total| {
                let percent = if total == 0 { 100 } else { done.saturating_mul(100).checked_div(total).unwrap_or(100).min(100) };
                let next = next_progress_log.get();
                if percent >= next {
                  crate::log!("[analyse] module scan progress {percent}% ({done}/{total} bytes)");
                  let mut next = next;
                  while percent >= next && next < 100 {
                    next = next.saturating_add(10);
                  }
                  next_progress_log.set(next);
                }
                let _ = progress_tx.try_send(AnalysisResult::ModuleProgress { done, total, modules: selected_count });
              });
              let markup = crate::ui::gtk::dbg::XrefMarkupContext::from_aps(&aps_c);
              let markup_started = std::time::Instant::now();
              let rows = scan.refs.iter().map(|reference| {
                (Some(reference.from), markup.markup(reference))
              }).collect::<Vec<_>>();
              crate::log!("[analyse] prepared {} highlighted reference row(s) in {:?}", rows.len(), markup_started.elapsed());
              Ok(ModuleXrefResult {
                refs: scan.refs,
                rows,
                skipped: scan.skipped,
                module: Some(format!("{selected_count} module(s)")),
              })
            })();
            match &result {
              Ok(scan) => {
                crate::log!("[analyse] module scan complete: {} reference(s), {} unreadable range(s)", scan.refs.len(), scan.skipped.len());
                for skipped in &scan.skipped {
                  crate::log!("[analyse] unreadable range: {skipped}");
                }
              }
              Err(error) => crate::log!("[analyse] module scan failed: {error}"),
            }
            let _ = tx.send(AnalysisResult::Module(result));
          }
          WorkerTask::AnalyseInstructionXref(target, tx) => {
            crate::log!("[analyse] instruction inspection started at {target:#x}");
            let result = (|| -> Result<black_box::inspect::InstructionInfo, String> {
              let d = aps_c.read().d.clone().ok_or("not attached")?;
              let (maps, fallback_bitness) = {
                let mut guard = d.write();
                let maps = guard.maps(black_box::MapsGroup::Used).map_err(|e| e.to_string())?;
                (maps.into_iter().collect::<Vec<_>>(), guard.bitness().unwrap_or(64))
              };
              let read = |address: usize, len: usize| d.read().read_memory(address, len).map_err(|e| e.to_string());
              let mut read64 = |address: u64, len: usize| read(address as usize, len);
              let bitness = black_box::xref::module_ranges(target, &maps, fallback_bitness, &mut read64)
                .map(|module| module.bitness)
                .unwrap_or(fallback_bitness);
              let bytes = read(target as usize, 64)?;
              black_box::inspect::instruction_at(&bytes, target, bitness)
            })();
            match &result {
              Ok(info) => crate::log!("[analyse] instruction inspection complete at {target:#x}: {}", info.flow.label()),
              Err(error) => crate::log!("[analyse] instruction inspection failed at {target:#x}: {error}"),
            }
            let _ = tx.send(AnalysisResult::Instruction(result));
          }
          WorkerTask::FetchHexDump(addr, len, fmt, view, tx) => {
            if let Some(ref d) = aps_c.read().d {
              let _ = tx.send(d.read().hex_dump(addr, len, fmt, view).map_err(|e| e.to_string()));
            } else {
              let _ = tx.send(Err("not attached".into()));
            }
          }
          WorkerTask::FetchReadMemory(addr, len, tx) => {
            if let Some(ref d) = aps_c.read().d {
              let _ = tx.send(d.read().read_memory(addr, len).map_err(|e| e.to_string()));
            } else {
              let _ = tx.send(Err("not attached".into()));
            }
          }
          WorkerTask::FetchStructCompare(pairs, tx) => {
            if let Some(ref d) = aps_c.read().d {
              let dbg = d.read();
              let mut results = Vec::with_capacity(pairs.len());
              for &(addr, byte_count) in &pairs {
                match dbg.read_memory(addr as usize, byte_count) {
                  Ok(bytes) => results.push(Ok(bytes)),
                  Err(e) => results.push(Err(format!("{:#x}: {e}", addr))),
                }
              }
              let _ = tx.send(Ok(results));
            } else {
              let _ = tx.send(Err("not attached".into()));
            }
          }
          WorkerTask::FetchRegisters(tx) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              let _ = tx.send(h.registers().map_err(|e| e.to_string()));
            } else {
              let _ = tx.send(Err("not attached".into()));
            }
          }
          WorkerTask::ValidatePointers(bytes, offsets, bitness, tx) => {
            if let Some(ref h) = aps_c.read().dbg_handle {
              let ptr_size = if bitness == 64 { 8 } else { 4 };
              let mut results = vec![false; offsets.len()];
              for (i, &off) in offsets.iter().enumerate() {
                if off + ptr_size > bytes.len() {
                  continue;
                }
                let val = if bitness == 64 { u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()) } else { u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as u64 };
                if val == 0 {
                  continue;
                }
                if h.read_memory(val as usize, 1).is_ok() {
                  results[i] = true;
                }
              }
              let _ = tx.send(results);
            } else {
              let _ = tx.send(vec![false; offsets.len()]);
            }
          }
          WorkerTask::RunTrace(config, done, progress_tx, status_tx) => {
            let result = if let Some(ref h) = aps_c.read().dbg_handle { h.run_trace(config, progress_tx, status_tx).map_err(|e| e.to_string()) } else { Err("not attached".into()) };
            if let Some(tx) = done {
              let _ = tx.send(result);
            }
          }
          WorkerTask::ScanStrings(pid, min_len, module_filter, done) => {
            let result = (|| -> Result<Vec<(String, Vec<black_box::StringEntry>)>, String> {
              let proc = black_box::Process::Unix(pid);
              let modules = black_box::ModuleInfo::modules(proc).map_err(|e| e.to_string())?;
              let main_dir = black_box::ModuleInfo::main_module(proc).ok().and_then(|m| m.path).and_then(|p| std::path::Path::new(&p).parent().map(|p| p.to_path_buf()));
              let mut results = Vec::new();
              for m in &modules {
                if let Some(ref filter) = module_filter {
                  if &m.name != filter {
                    continue;
                  }
                } else {
                  let is_native = match (&m.path, &main_dir) {
                    (Some(mp), Some(md)) => {
                      let mod_parent = std::path::Path::new(mp).parent();
                      mod_parent.map_or(false, |p| p == md || p.starts_with(md))
                    }
                    _ => false,
                  };
                  if !is_native {
                    continue;
                  }
                }
                let entries = black_box::strings_in_range(&proc, m.address as u64, (m.address + m.size) as u64, min_len).map_err(|e| e.to_string())?;
                if !entries.is_empty() {
                  results.push((m.name.clone(), entries));
                }
              }
              Ok(results)
            })();
            if let Some(tx) = done {
              let _ = tx.send(result);
            }
          }
          WorkerTask::None => {}
          WorkerTask::Stop => return,
        }
      }

      // Periodically cache registers so the main thread's highlight sync
      // always has fresh data (even without a debug event).  Don't hold the
      // aps_c read guard across the blocking h.registers() round-trip.
      if aps_c.read().reg_cache.read().is_none() {
        let h = aps_c.read().dbg_handle.clone();
        if let Some(ref h) = h {
          if let Ok(regs) = h.registers() {
            *aps_c.read().reg_cache.write() = Some(regs);
          }
        }
      }

      // Monitor: check if process died via /proc; auto-attach if none.  The
      // auto-attach half waits for `ui_presented`: attaching is the slowest
      // work in startup, and it must not hold the state lock before the window
      // has had its chance to read it.
      // Snapshot in its own scope: an `if let` scrutinee holds its temporary
      // read guard for the whole body, and `handle_crash_cleanup` needs a write
      // lock — taking it while that guard lives self-deadlocks the worker and
      // then blocks the GTK thread's reads on the queued writer.
      let proc_snapshot = aps_c.read().proc_info.clone();
      if let Some(ref proc) = proc_snapshot {
        if !proc.is_running() {
          crate::log!("[worker] process {} not running, queueing detach", proc.id);
          disable_breakpoints_on_target_exit(&aps_c);
          let _ = tsk_tx.send(crate::WorkerTask::Detach(None));
          handle_crash_cleanup(&aps_c, proc.id, &proc.name);
        }
      } else if aps_c.read().ui_presented.load(Ordering::Relaxed) {
        let now = std::time::Instant::now();
        let mut last_scan = last_auto_attach_scan.lock().unwrap();
        if now.duration_since(*last_scan) >= std::time::Duration::from_secs(1) {
          *last_scan = now;
          drop(last_scan);
          auto_attach(aps_c.clone());
        }
      }

      // Ground-truth status reconciliation: the process_status atomic only
      // records the outcome of the last pause()/resume() call, so it can go
      // stale — the target dying mid-pause, a drain completing, or parked
      // threads self-releasing on the probe's 60 s deadline.  Every
      // tick, derive the real state from the live SHM memfd + /proc and
      // correct the flag.  Never hold the aps_c read guard across the
      // round-trip; clone the handle first.
      let h = aps_c.read().dbg_handle.clone();
      if let Some(ref h) = h {
        if let Ok(truth) = h.ground_truth() {
          let cur = aps_c.read().process_status.load(Ordering::Relaxed);
          let next = match truth {
            black_box::GroundTruth::Dead => Some(crate::PS_DEAD),
            black_box::GroundTruth::Running => Some(crate::PS_RUNNING),
            black_box::GroundTruth::Paused | black_box::GroundTruth::Pausing { .. } | black_box::GroundTruth::Frozen { .. } | black_box::GroundTruth::SignalStopped => Some(crate::PS_PAUSED),
            black_box::GroundTruth::Unknown => None,
          };
          if let Some(n) = next {
            if n != cur {
              aps_c.read().process_status.store(n, Ordering::Relaxed);
              match truth {
                black_box::GroundTruth::Dead => crate::log!("[status] reconciled → dead (target gone or zombie)"),
                black_box::GroundTruth::Running => crate::log!("[status] reconciled → running"),
                black_box::GroundTruth::Paused => crate::log!("[status] reconciled → paused"),
                black_box::GroundTruth::SignalStopped => crate::log!("[status] reconciled → paused (signal-stopped: the whole group is in a kernel stop, so the probe cannot service I/O)"),
                black_box::GroundTruth::Frozen { parked, expected, held } => crate::log!("[status] reconciled → paused (frozen: {parked} sigio-parked + {held} ptrace-held of {expected})"),
                black_box::GroundTruth::Pausing { parked, expected } => crate::log!("[status] reconciled → paused (freeze in progress: {parked}/{expected})"),
                black_box::GroundTruth::Unknown => {}
              }
            }
          }
        }
      }

      // Deferred overlay auto-inject: once `overlay_on_attach` armed it, poll
      // until the target's graphics stack is loaded, then map the fitting image.
      // Doing it here keeps injection on the worker thread -- the same place the
      // on-demand inject runs -- instead of a side thread that would race it.
      if aps_c.read().overlay_pending.load(Ordering::Relaxed) || aps_c.read().overlay_rearm.load(Ordering::Relaxed) {
        let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
        // Bound the wait: a target that never loads a renderer (a headless target,
        // a menu that never draws) must not leave the worker probing forever.
        let deadline = *overlay_auto_deadline.get_or_insert_with(|| std::time::Instant::now() + std::time::Duration::from_secs(60));
        if pid <= 0 {
          aps_c.read().overlay_pending.store(false, Ordering::Relaxed);
          aps_c.read().overlay_rearm.store(false, Ordering::Relaxed);
          overlay_auto_deadline = None;
        } else if black_box::overlay_host::graphics_ready(pid) {
          aps_c.read().overlay_pending.store(false, Ordering::Relaxed);
          aps_c.read().overlay_rearm.store(false, Ordering::Relaxed);
          overlay_auto_deadline = None;
          match inject_overlay_now(&aps_c) {
            Ok(backend) => {
              crate::log!("[worker] auto-inject: {} overlay mapped on attach", backend.label());
              overlay_health_check = Some((std::time::Instant::now() + std::time::Duration::from_secs(1), black_box::overlay::frames()));
            }
            Err(e) => crate::log!("[worker] auto-inject skipped: {e}"),
          }
        } else if std::time::Instant::now() >= deadline {
          aps_c.read().overlay_pending.store(false, Ordering::Relaxed);
          aps_c.read().overlay_rearm.store(false, Ordering::Relaxed);
          overlay_auto_deadline = None;
          crate::log!("[worker] auto-inject: no graphics stack after 60s, skipping (Overlay menu injects on demand)");
        }
      } else {
        overlay_auto_deadline = None;
      }

      // Overlay health check: ~1 s after an inject, ask the host half whether the
      // overlay is actually on the target's frame loop.  `frames` counts the
      // frames the overlay drew; `entered` counts the presents it was handed,
      // drawn or not, so the pair splits "overlay injected but drew nothing"
      // into its causes without a second log line: `entered` climbing with
      // `frames` flat means the redirect is live and the overlay cannot service
      // it; both flat means the target is not presenting through the hooked
      // call at all.  `rows` says the host is publishing the scroll list;
      // `visible` says the overlay started a render context.
      if let Some((deadline, frames0)) = overlay_health_check {
        if std::time::Instant::now() >= deadline {
          overlay_health_check = None;
          let frames = black_box::overlay::frames();
          let entered = black_box::overlay::entered();
          let rows = black_box::overlay::rows();
          let visible = black_box::overlay::is_visible();
          crate::log!(
            "[worker] overlay health: frames={frames} (+{} in 1 s), entered={entered}, rows={rows}, visible={visible}",
            frames.saturating_sub(frames0)
          );
        }
      }

      std::thread::sleep(std::time::Duration::from_millis(200));
    }
  });

  gtk_ui(aps);

  return Ok(());
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The auto-attach poll asks one question, and two session lists answer it: a
  /// refused attach is remembered by pid alone, a hand detach by pid and name.
  /// Pids are reused, so a detach must not refuse a stranger that inherits one --
  /// only the process the user actually walked away from.
  #[test]
  fn auto_attach_respects_refusals_and_hand_detaches() {
    let mut aps = AppState::default();
    aps.cannota.push(proc_info("refused", 40));
    aps.detached.push(proc_info("detached", 41));

    assert!(aps.auto_attach_allows(&proc_info("stranger", 42)), "a process on neither list is eligible");
    assert!(!aps.auto_attach_allows(&proc_info("refused", 40)), "a pid that already refused an attach is not retried");
    assert!(!aps.auto_attach_allows(&proc_info("detached", 41)), "the process the user detached from is left alone");
    assert!(aps.auto_attach_allows(&proc_info("detached", 42)), "the same name on another pid is another process");
    assert!(aps.auto_attach_allows(&proc_info("renamed", 41)), "the same pid under another name is another process");
  }

  #[cfg(any(target_os = "linux", target_os = "windows"))]
  #[test]
  fn resident_prompt_keeps_reading_its_answer_channel() {
    let (tx, rx) = crossbeam::channel::unbounded::<String>();
    let p = PendingResidentPrompt {
      pid: 7,
      rx,
      reconnect_lbl: "Reconnect (Recommended)".into(),
      replace_lbl: "Replace with fresh".into(),
      replace_rec_lbl: "Replace (Recommended)".into(),
      addr: 0x1234,
      attach: AttachRequest::Auto(proc_info("game", 7), None),
      sent: std::time::Instant::now(),
    };
    assert!(matches!(poll_resident_prompt(&p), ResidentPoll::Waiting));
    tx.send("Replace with fresh".into()).unwrap();
    assert!(matches!(poll_resident_prompt(&p), ResidentPoll::Chosen(black_box::internal::ResidentChoice::ReplaceAll)));
    drop(tx);
    assert!(matches!(poll_resident_prompt(&p), ResidentPoll::Declined));
  }

  #[test]
  fn xref_modules_take_native_from_module_groups_not_the_first_map() {
    let groups = black_box::ModuleGroups {
      native: vec![black_box::ModuleInfo {
        name: "game.exe".to_string(),
        path: Some("/opt/game/game.exe".to_string()),
        address: 0x1000,
        size: 0x1000,
      }],
      external: vec![black_box::ModuleInfo {
        name: "wine64".to_string(),
        path: Some("/usr/lib/wine/wine64".to_string()),
        address: 0x8000,
        size: 0x1000,
      }],
    };
    let map = |start: usize, end: usize, path: &str| {
      black_box::MemoryMap::new((start, end), "r-x", 0, "", 0, Some(path.to_string()), 0, true)
    };
    let maps = vec![
      map(0x8000, 0x9000, "/usr/lib/wine/wine64"),
      map(0x1000, 0x2000, "/opt/game/game.exe"),
    ];
    let modules = xref_modules_from_groups(&groups, &maps);
    let game = modules.iter().find(|module| module.key == "/opt/game/game.exe").unwrap();
    let wine = modules.iter().find(|module| module.key == "/usr/lib/wine/wine64").unwrap();
    assert!(game.native);
    assert_eq!(game.label, "game.exe");
    assert_eq!((game.start, game.end), (0x1000, 0x2000));
    assert_eq!(game.path.as_deref(), Some("/opt/game/game.exe"));
    assert!(!wine.native);
    assert_eq!(wine.label, "wine64");
  }

  fn proc_info(name: &str, id: i32) -> black_box::ProcInfo {
    black_box::ProcInfo { name: name.to_string(), id, ..Default::default() }
  }
}
