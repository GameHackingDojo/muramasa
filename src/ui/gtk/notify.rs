//! One door for every user-facing message.
//!
//! The notification style (message box or toast) and the toast dwell time are
//! settings, so a call site must not decide them. Everything that reports
//! something to the user — worker errors, scan results, write confirmations,
//! plugin failures — goes through [`notify`], which is the only place that may
//! reach kutility's box or toast. Questions are not messages: anything that
//! needs an answer keeps its own dialog.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gtk4::{self as gtk, prelude::*};
use parking_lot::{Mutex, RwLock};

use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::wins::set::NotificationMode;
use crate::AppState;

/// How a message will be presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
  /// A modal box the user has to dismiss.
  Box,
  /// A short-lived card over the window.
  Toast,
}

impl Route {
  pub(crate) fn label(self) -> &'static str {
    match self {
      Self::Box => "Box",
      Self::Toast => "Toast",
    }
  }
}

/// One message that was reported this session, as the log window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
  /// Time since the session started, the same clock the session log file uses.
  pub(crate) at: Duration,
  pub(crate) route: Route,
  pub(crate) title: String,
  pub(crate) body: String,
}

impl Entry {
  /// The log window and Copy All share this format: a stamped headline and the
  /// body indented under it, so a multi-line error stays attributable.
  pub(crate) fn text(&self) -> String {
    let secs = self.at.as_secs();
    let mut out = format!("[+{:02}:{:02}.{:03}] {:<5}  {}\n", secs / 60, secs % 60, self.at.subsec_millis(), self.route.label(), self.title);
    if !self.body.is_empty() {
      for line in self.body.lines() {
        out.push_str("    ");
        out.push_str(line);
        out.push('\n');
      }
    }
    out
  }
}

/// How many messages the log keeps.  A session can produce thousands of scan
/// and copy confirmations; the newest ones are the ones worth keeping, and a
/// bound is what stops the window from becoming the application's memory use.
const HISTORY_CAP: usize = 1000;

/// Every message shown this session, oldest first.
static HISTORY: LazyLock<Mutex<VecDeque<Entry>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));

/// Bumped whenever the history changes, including a clear.  The log window
/// watches this rather than the length: once the cap is reached the length
/// stops changing, and a clear followed by one new message can restore the old
/// length, so only a revision can say "there is something new to draw".
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Which presentation a message gets.
///
/// A message carrying buttons is a question, not a notification: a toast has no
/// controls, so honouring the Toast preference would silently drop the buttons
/// and the producer waiting on an answer would time out. Everything else
/// follows the configured style.
pub(crate) fn route(mode: NotificationMode, has_buttons: bool) -> Route {
  if has_buttons || mode == NotificationMode::MsgBox {
    Route::Box
  } else {
    Route::Toast
  }
}

/// Collapse whitespace so one message stays one console line.
fn flat(text: &str) -> String {
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Remember a message and mirror it into the session log file.
///
/// Called from the single owner before dispatch, so the record says what the
/// user was actually shown: box and toast alike, copy confirmations included.
fn record(route: Route, message: &kutility::UIMessage) {
  let entry = Entry { at: crate::diag::elapsed(), route, title: message.title(), body: message.msg() };
  crate::log!("[notify] {} | {}: {}", route.label().to_lowercase(), flat(&entry.title), flat(&entry.body));
  let mut history = HISTORY.lock();
  if history.len() == HISTORY_CAP {
    history.pop_front();
  }
  history.push_back(entry);
  REVISION.fetch_add(1, Ordering::Relaxed);
}

/// The session's messages, oldest first.
pub(crate) fn history() -> Vec<Entry> {
  HISTORY.lock().iter().cloned().collect()
}

/// How many times the history has changed.
pub(crate) fn revision() -> u64 {
  REVISION.load(Ordering::Relaxed)
}

/// Forget every recorded message.  The console lines already written to the
/// session log file stay there.
pub(crate) fn clear() {
  HISTORY.lock().clear();
  REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Report `message` to the user, in whichever style the settings select.
///
/// `parent` is the window the message belongs to, so the box or toast appears
/// over the window the user is actually looking at rather than always over the
/// main one.
pub(crate) fn notify(parent: &impl IsA<gtk::Window>, aps: &Arc<RwLock<AppState>>, message: kutility::UIMessage) {
  notify_then(parent, aps, message, || {});
}

/// Report `message`, then run `after` once it has been shown.
///
/// A message box waits for the user, so `after` runs when it is dismissed; a
/// toast has nothing to wait for, so `after` runs immediately and the card stays
/// up on its own. Callers that used to close a window on dismissal therefore use
/// this and keep working in both styles.
pub(crate) fn notify_then(parent: &impl IsA<gtk::Window>, aps: &Arc<RwLock<AppState>>, message: kutility::UIMessage, after: impl FnOnce() + 'static) {
  let (mode, secs) = {
    let state = aps.read();
    (state.set.notification_mode, state.set.notification_duration)
  };
  let route = route(mode, message.btns().is_some());
  record(route, &message);
  match route {
    Route::Box => kutility::GTKutility::msg_box_then(parent, message, after),
    Route::Toast => {
      kutility::GTKutility::toast_message(parent, message, secs);
      after();
    }
  }
}

/// The line a copy confirmation shows: the first copied line, shortened, so the
/// user can see *what* landed on the clipboard without a wall of bytes.
pub(crate) fn copy_preview(text: &str) -> String {
  const LIMIT: usize = 60;
  let first = text.lines().next().unwrap_or("").trim();
  if first.is_empty() {
    return Strings::MsgBodyCopied.get();
  }
  let mut preview: String = first.chars().take(LIMIT).collect();
  if first.chars().count() > LIMIT || text.lines().nth(1).is_some() {
    preview.push('…');
  }
  preview
}

/// Announce a copy.
///
/// Installed as kutility's copy notifier at startup, so `copy_text` itself
/// reports every copy and no call site has to repeat the message.
pub(crate) fn copied(parent: &impl IsA<gtk::Window>, aps: &Arc<RwLock<AppState>>, text: &str) {
  notify(parent, aps, kutility::UIMessage::new(Strings::MsgTitleCopied.get(), copy_preview(text)));
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The history is process-global, so anything that empties or fills it has to
  /// run alone: two tests recording at once would see each other's entries.
  static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

  #[test]
  fn the_style_setting_decides_a_plain_message() {
    assert_eq!(route(NotificationMode::Toast, false), Route::Toast);
    assert_eq!(route(NotificationMode::MsgBox, false), Route::Box);
  }

  #[test]
  fn a_message_with_buttons_is_always_a_box() {
    assert_eq!(route(NotificationMode::Toast, true), Route::Box);
    assert_eq!(route(NotificationMode::MsgBox, true), Route::Box);
  }

  #[test]
  fn a_copy_preview_names_what_landed() {
    assert_eq!(copy_preview("0x401000"), "0x401000");
    assert_eq!(copy_preview("first line\nsecond line"), "first line…");
    assert_eq!(copy_preview("long line\n"), "long line");
    let long = "a".repeat(100);
    assert_eq!(copy_preview(&long).chars().count(), 61);
    assert_eq!(copy_preview("   "), Strings::MsgBodyCopied.get());
  }

  #[test]
  fn the_history_keeps_the_newest_messages() {
    let _guard = LOCK.lock();
    clear();
    for i in 0..(HISTORY_CAP + 5) {
      record(Route::Toast, &kutility::UIMessage::new("t", i.to_string()));
    }
    let recorded = history();
    assert_eq!(recorded.len(), HISTORY_CAP);
    assert_eq!(recorded.first().unwrap().body, "5");
    assert_eq!(recorded.last().unwrap().body, (HISTORY_CAP + 4).to_string());
    clear();
    assert!(history().is_empty());
  }

  #[test]
  fn every_change_moves_the_revision_even_when_the_cap_hides_it() {
    let _guard = LOCK.lock();
    clear();
    let before = revision();
    record(Route::Box, &kutility::UIMessage::new("t", "one"));
    assert!(revision() > before);
    let full = revision();
    for _ in 0..HISTORY_CAP {
      record(Route::Box, &kutility::UIMessage::new("t", "x"));
    }
    assert!(revision() > full);
    clear();
    assert!(revision() > full);
  }

  #[test]
  fn an_entry_puts_its_body_under_the_stamped_headline() {
    let entry = Entry { at: Duration::from_millis(65_432), route: Route::Toast, title: "Copied".into(), body: "first\nsecond".into() };
    assert_eq!(entry.text(), "[+01:05.432] Toast  Copied\n    first\n    second\n");
  }
}
