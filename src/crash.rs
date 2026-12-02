// Best-effort script deactivation when Muramasa exits, panics, or crashes.
// Only does anything when the "Deactivate active scripts on exit" setting is on.

use crate::AppState;
use parking_lot::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[cfg(unix)]
use std::sync::atomic::{AtomicI32, Ordering};

/// Install a panic hook: on any Rust panic (any thread), deactivate active
/// scripts if the setting is on, then let the previous hook run.
pub fn install_panic_hook(aps: Arc<RwLock<AppState>>) {
  let prev = std::panic::take_hook();
  std::panic::set_hook(Box::new(move |info| {
    if aps.try_read().map(|s| s.set.deactivate_scripts_on_exit).unwrap_or(false) {
      crate::ui::gtk::scroll::deactivate_all_scripts(&aps);
    }
    prev(info);
  }));
}

#[cfg(unix)]
static CRASH_FLAG: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
static CRASH_SIGNAL: AtomicI32 = AtomicI32::new(0);
#[cfg(unix)]
static CRASH_PIPE_W: AtomicI32 = AtomicI32::new(-1);

/// Async-signal-safe handler: record the signal and poke the watchdog through
/// a self-pipe. All the real work (channel sends, ptrace) happens on the
/// watchdog thread, never in signal context.
#[cfg(unix)]
extern "C" fn crash_handler(sig: libc::c_int) {
  CRASH_SIGNAL.store(sig, Ordering::SeqCst);
  CRASH_FLAG.store(true, Ordering::SeqCst);
  let fd = CRASH_PIPE_W.load(Ordering::SeqCst);
  if fd >= 0 {
    let buf = [1u8];
    unsafe {
      libc::write(fd, buf.as_ptr().cast(), 1);
    }
  }
}

/// Spawn a watchdog thread that wakes on a crash/termination signal, best-effort
/// deactivates active scripts, then re-raises the signal with its default
/// disposition so crash semantics (exit code / core dump) are preserved.
#[cfg(unix)]
pub fn install_signal_watchdog(aps: Arc<RwLock<AppState>>) {
  unsafe {
    let mut fds = [0i32; 2];
    if libc::pipe(fds.as_mut_ptr()) != 0 {
      return;
    }
    CRASH_PIPE_W.store(fds[1], Ordering::SeqCst);
    let read_fd = fds[0];

    for &sig in &[
      libc::SIGSEGV, libc::SIGABRT, libc::SIGBUS, libc::SIGFPE, libc::SIGILL,
      libc::SIGTERM, libc::SIGINT,
    ] {
      libc::signal(sig, crash_handler as *const () as libc::sighandler_t);
    }

    std::thread::Builder::new()
      .name("crash-watchdog".into())
      .spawn(move || {
        let mut buf = [0u8; 1];
        loop {
          let n = libc::read(read_fd, buf.as_mut_ptr().cast(), 1);
          if n > 0 && CRASH_FLAG.swap(false, Ordering::SeqCst) {
            let sig = CRASH_SIGNAL.load(Ordering::SeqCst);
            if aps.try_read().map(|s| s.set.deactivate_scripts_on_exit).unwrap_or(false) {
              crate::ui::gtk::scroll::deactivate_all_scripts(&aps);
            }
            // Re-raise with the default handler so the OS still reports it.
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
          }
        }
      })
      .ok();
  }
}
