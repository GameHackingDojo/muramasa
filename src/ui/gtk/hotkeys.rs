// ── App-level and per-entry hotkeys ──────────────────────────────────────────
//
// Two independent families share one bind set and one backend:
//
//   * Per-entry hotkeys live on `ScrollEntry.hotkeys` and are edited in the
//     entry dialog.  A fired combo resolves to `(entry id, action)` and is
//     dispatched over `ACTION_CHANNEL`, the same path the context-menu
//     buttons use.
//   * App-level hotkeys (`GlobalFn`) are edited in Settings → Hotkeys.  A fired
//     combo resolves to a `GlobalFn` and is dispatched over the bridge
//     channel below, straight to the GTK thread.
//
// Backends (user-selectable, because the right one is compositor-dependent):
//
//   * `InApp`    — an `EventControllerKey` on the main window.  Needs no
//                  privileges and cannot steal input from anything, but only
//                  fires while the main window has focus.
//   * `X11Grab`  — passive `grab_key` on the root window.  Fires immediately
//                  but installs a real X grab, which can swallow clicks that
//                  GTK wanted (a `DropDown` popover then cannot be dismissed).
//   * `X11Poll`  — polls the X server keymap.  Global like a grab, but no grab
//                  is installed, so it cannot interfere with popovers or
//                  dialogs.  Costs up to one poll interval of latency.
//
// The in-target overlay is a second source, not a fourth backend: while it is
// injected it sits inside the target's input path, so the app-level rows are
// published to it through shared memory and it files one command per press.  It
// is the only source that still sees a key while it holds the keyboard or the
// target's Xwayland is a private display, and it is active alongside whichever
// backend above is running.
//
// Combo semantics: a combo is a "+"-joined token list whose trailing token is
// the key ("Control+Shift+F1").  Comparison is semantic — modifier aliases
// (Ctrl/Control, Meta/Win/Super) and token order are normalised, and the key
// is compared case-insensitively.  Keysyms and mod-masks are resolved on the
// GTK thread (GDK is not thread-safe) and handed to the workers as
// `HotkeyBind` snapshots through the resync channel.
use gtk4::{self as gtk, prelude::*};

use kutility::gtk::{ChMsg, bridge_channel};
use crate::ui::gtk::scroll::{ACTION_CHANNEL, SCROLL_ENTRIES};
use kutility::MarginAll;
use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
  },
  time::{Duration, Instant},
};

/// Resolved, `Send`-able binding handed to the backend workers.  `keysym` is
/// an X11 keysym (== GDK keyval) and `mod_mask` are X11 ModMask bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HotkeyBind {
  pub combo: String,
  pub keysym: u32,
  pub mod_mask: u16,
}

/// The app-level functions a global hotkey can trigger that are *not* a scan:
/// the scanner's stop button, plus window and debugger control.  The scanner's
/// other actions are deliberately absent — they are scan verbs shared with the
/// per-entry editor and reach the tab through `GlobalRow`.  The list is closed,
/// so `id`/`from_id` are a lossless round-trip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GlobalFn {
  StopScan,
  ToggleWindow,
  DbgRun,
  DbgPause,
  /// Show the overlay, or put it away.
  ///
  /// An app-level function rather than a per-entry hotkey because it acts on the
  /// overlay as a whole.  Off when the overlay is not injected: there is nothing
  /// on the other end of the request.  Shown is the overlay's claim on the
  /// pointer and keyboard, so this one key both brings the mini-GUI up and gives
  /// the target's input back.
  OverlayCapture,
  /// Turn the overlay's own pointer drawing on or off.
  ///
  /// Separate from [`GlobalFn::OverlayCapture`] because the two answer different
  /// questions: capture decides whether the overlay is up at all, this decides
  /// only whether it paints the pointer.  A target that hides its own cursor wants
  /// this on; one that draws a cursor and fights the overlay's is the case this
  /// key exists to fix without leaving the overlay.
  CursorToggle,
  /// Show/hide the studio's drawn shapes in the target.
  ///
  /// Separate from [`GlobalFn::CursorToggle`] and [`GlobalFn::OverlayCapture`]
  /// because the studio's document is its own output: it can be drawn while the
  /// panel is away, and putting the panel away must not hide it.  The gate lives
  /// in the config so the studio's switch, this key and the next launch all
  /// agree on it.
  StudioShapesToggle,
}

impl GlobalFn {
  pub const ALL: [GlobalFn; 7] = [GlobalFn::StopScan, GlobalFn::ToggleWindow, GlobalFn::DbgRun, GlobalFn::DbgPause, GlobalFn::OverlayCapture, GlobalFn::CursorToggle, GlobalFn::StudioShapesToggle];

  /// Stable identifier persisted in settings.
  pub fn id(self) -> &'static str {
    match self {
      GlobalFn::StopScan => "stop_scan",
      GlobalFn::ToggleWindow => "toggle_window",
      GlobalFn::DbgRun => "dbg_run",
      GlobalFn::DbgPause => "dbg_pause",
      GlobalFn::OverlayCapture => "overlay_capture",
      GlobalFn::CursorToggle => "cursor_toggle",
      GlobalFn::StudioShapesToggle => "studio_shapes_toggle",
    }
  }

  pub fn from_id(s: &str) -> Option<GlobalFn> {
    GlobalFn::ALL.into_iter().find(|f| f.id() == s)
  }

  /// Human-readable label for the Settings list.
  pub fn label(self) -> &'static str {
    match self {
      GlobalFn::StopScan => "Stop scan",
      GlobalFn::ToggleWindow => "Show/hide Muramasa",
      GlobalFn::DbgRun => "Debug: run",
      GlobalFn::DbgPause => "Debug: pause",
      GlobalFn::OverlayCapture => "Overlay: show / hide",
      GlobalFn::CursorToggle => "Overlay: draw cursor",
      GlobalFn::StudioShapesToggle => "Studio: show in target",
    }
  }

  /// The combo this function is bound to when the config has no entry for it.
  ///
  /// Empty for everything but the two overlay keys, and empty is a real answer:
  /// a function the user has never bound *is* unbound, and inventing a key for
  /// one would take that key away from every other application for as long as
  /// Muramasa runs, because the grab and system-hotkey backends take app-level
  /// combos system-wide.
  ///
  /// The overlay's show/hide key is the exception because it is the only way into
  /// the overlay's own controls.  Without a key on it a first-time user can see
  /// the overlay and touch nothing, and the pointer and keyboard stay with the
  /// target.  `Home`, the key an on-screen-display overlay is expected to answer
  /// to.  It is also what the overlay itself watches for while it holds the
  /// keyboard, so the same press summons and dismisses.  The overlay learns this
  /// key from the host through shared memory, so a rebind here follows
  /// immediately without re-injecting anything; `Home` is only the fallback the
  /// overlay uses when the host has published no key at all.
  ///
  /// The cursor key defaults to `End`, the pair to the overlay's `Home`, for the
  /// same reason and only because of it: the pointer the key controls is only on
  /// screen while the overlay is up, and an overlay that is up holds the keyboard
  /// -- the exact state in which the host's passive grab never sees the press.
  /// The overlay therefore watches this key itself too, from the same published
  /// value, so the default is usable the first time the overlay is shown.
  ///
  /// A bare key is safe here because of which backends are usually reached:
  /// polling the keymap (the Wayland default) observes the key without taking
  /// it, and so does the overlay while it passes a row through.  The grab and
  /// `RegisterHotKey` backends do consume it, system-wide, so a user on one of
  /// those who needs `Home` or `End` elsewhere should rebind these rows.  That
  /// difference is also why the capture rule is relaxed for exactly the keys
  /// these belong to ([`combo_capture_valid`]): a default the dialog refused to
  /// type back in would be a row the user could not change.
  pub fn default_combo(self) -> &'static str {
    match self {
      GlobalFn::OverlayCapture => "Home",
      GlobalFn::CursorToggle => "End",
      GlobalFn::StopScan | GlobalFn::ToggleWindow | GlobalFn::DbgRun | GlobalFn::DbgPause | GlobalFn::StudioShapesToggle => "",
    }
  }
}

/// One row of the Settings → Hotkeys tab: an app-level function, or one of the
/// scanner's scan verbs.
///
/// The scan rows are not enum variants on purpose.  The tab must offer exactly
/// the list the per-entry editor offers — one row per scan type, for a fresh
/// scan and for a rescan — and the only way to guarantee that is to derive the
/// rows from the same table rather than restate them, so the two lists cannot
/// drift apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GlobalRow {
  Fn(GlobalFn),
  Scan(&'static str),
}

impl GlobalRow {
  /// Every row the tab lists, in display order: the scan rows first, then the
  /// app-level functions that are not about scanning.
  pub fn all() -> Vec<GlobalRow> {
    let mut rows: Vec<GlobalRow> = ENTRY_ACTIONS.iter().filter(|(v, _)| scan_verb(v).is_some()).map(|(v, _)| GlobalRow::Scan(v)).collect();
    rows.extend(GlobalFn::ALL.into_iter().map(GlobalRow::Fn));
    rows
  }

  /// Stable identifier persisted in settings.  A scan row's id is its verb, so
  /// the `"new_scan"` and `"rescan"` ids a settings file already holds still
  /// resolve — to the scan rows that replaced those two `GlobalFn` variants, so
  /// nothing a user bound before this change stops working.
  pub fn id(self) -> &'static str {
    match self {
      GlobalRow::Fn(f) => f.id(),
      GlobalRow::Scan(v) => v,
    }
  }

  pub fn from_id(s: &str) -> Option<GlobalRow> {
    if let Some((v, _)) = ENTRY_ACTIONS.iter().find(|(v, _)| *v == s)
      && scan_verb(v).is_some()
    {
      return Some(GlobalRow::Scan(v));
    }
    GlobalFn::from_id(s).map(GlobalRow::Fn)
  }

  /// Human-readable label for the Settings list.
  pub fn label(self) -> String {
    match self {
      GlobalRow::Fn(f) => f.label().to_string(),
      GlobalRow::Scan(v) => action_label(v),
    }
  }

  /// The combo this row is bound to when the config has no entry for it; see
  /// [`GlobalFn::default_combo`].  Scan rows have none: a scan verb is shared
  /// with every entry's own hotkey editor, and pre-binding one would run a scan
  /// the moment the user pressed a key they never chose.
  pub fn default_combo(self) -> &'static str {
    match self {
      GlobalRow::Fn(f) => f.default_combo(),
      GlobalRow::Scan(_) => "",
    }
  }

  /// The scan this row runs.  A global hotkey drives the most recent scanner
  /// panel, exactly as a per-entry one does.
  pub fn scan(self) -> Option<(crate::ui::gtk::scanner::ScanKind, Option<black_box::ScanType>)> {
    match self {
      GlobalRow::Scan(v) => scan_verb(v),
      GlobalRow::Fn(_) => None,
    }
  }
}

/// Backend selection.  `Auto` is not a member: `init` resolves it once at
/// startup and everything downstream works with a concrete backend.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)] // backends are platform-specific; a variant may not exist everywhere
pub enum BackendKind {
  /// No global grab active; hotkeys only fire while the main window is focused.
  InApp,
  /// Grabbing the X11 root window (best-effort over XWayland).
  ///
  /// On X11 this is the snappiest and the grab consumes the key.  It cannot see
  /// a key while another client holds the keyboard actively, so it is the wrong
  /// choice under Wayland, where the overlay does exactly that.
  X11Grab,
  /// Polling the X11 keymap, so no grab is ever installed.
  ///
  /// Because it never installs one, it keeps reading a key that another X
  /// client has grabbed — the overlay's case — so it is the backend a Wayland
  /// session defaults to, where it sees the keys XWayland is being handed.
  /// The trade-offs are up to one poll interval of latency and that the key is
  /// not consumed, so the target sees it too.
  X11Poll,
  /// System-wide `RegisterHotKey` registrations (Windows).
  #[cfg(target_os = "windows")]
  WinGlobal,
}

impl BackendKind {
  /// Every selectable backend, in the order the Settings dropdown lists them.
  #[cfg(target_os = "linux")]
  pub const ALL: [BackendKind; 3] = [BackendKind::InApp, BackendKind::X11Grab, BackendKind::X11Poll];
  #[cfg(target_os = "windows")]
  pub const ALL: [BackendKind; 2] = [BackendKind::InApp, BackendKind::WinGlobal];
  #[cfg(not(any(target_os = "linux", target_os = "windows")))]
  pub const ALL: [BackendKind; 1] = [BackendKind::InApp];

  /// The backend a fresh config (or an unresolvable stored id) falls back to.
  ///
  /// Windows registers OS-level hotkeys.  A Linux session picks by display
  /// server.  On Wayland that cannot be a root grab: it reads the X server
  /// directly, and XWayland is handed a key only while one of its own clients
  /// holds the focus *and* the keyboard — so the grab sees nothing at all while
  /// the overlay, a menu, or a fullscreen target has it, and the overlay would
  /// have no way back.  Polling the keymap has neither of those requirements:
  /// it installs no grab, so it also sees a key that another X client has
  /// grabbed, which is precisely the overlay's case.
  pub fn platform_default() -> BackendKind {
    #[cfg(target_os = "windows")]
    {
      BackendKind::WinGlobal
    }
    #[cfg(target_os = "linux")]
    {
      if on_wayland() { BackendKind::X11Poll } else { BackendKind::X11Grab }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
      BackendKind::InApp
    }
  }

  pub fn id(self) -> &'static str {
    match self {
      BackendKind::InApp => "in_app",
      BackendKind::X11Grab => "x11_grab",
      BackendKind::X11Poll => "x11_poll",
      #[cfg(target_os = "windows")]
      BackendKind::WinGlobal => "win_global",
    }
  }

  pub fn from_id(s: &str) -> Option<BackendKind> {
    BackendKind::ALL.into_iter().find(|b| b.id() == s)
  }

  pub fn label(self) -> &'static str {
    match self {
      BackendKind::InApp => "In-app (window must stay focused)",
      BackendKind::X11Grab => "X11 root grabs (instant, may block popovers)",
      BackendKind::X11Poll => "X11 keymap polling (no grab, global on X11)",
      #[cfg(target_os = "windows")]
      BackendKind::WinGlobal => "Windows global hotkeys (system-wide)",
    }
  }
}

/// Whether this is a Wayland session.
///
/// `WAYLAND_DISPLAY` is what a Wayland client is handed, so it is the direct
/// signal; `XDG_SESSION_TYPE` covers a session where only the compositor's
/// environment reached us.  `DISPLAY` is deliberately not consulted: XWayland
/// sets it on a Wayland session, and telling those two apart is the whole point.
#[cfg(target_os = "linux")]
fn on_wayland() -> bool {
  std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

/// The backend to actually run for a stored id.
///
/// A stored id is honoured, with one exception: `x11_grab` is the Linux default
/// an older build wrote, and on Wayland it cannot work — the grab never sees a
/// key while any X11 client holds the keyboard, which the overlay does by
/// design, so the overlay would have no way back.  Upgrading it is the
/// difference between the toggle working and the overlay having to be dismissed
/// with Escape and never summoned again.
pub(crate) fn resolve_backend(stored: &str) -> BackendKind {
  // The XDG GlobalShortcuts backend is gone.  A config written by an older
  // build still names it, and silently reading that as "no preference" would
  // leave the user looking at a dropdown with nothing selected; say what
  // happened and use the platform's own answer.
  if stored == "portal" {
    crate::log!("[hotkeys] the XDG GlobalShortcuts portal backend has been removed; using {}", BackendKind::platform_default().id());
  }
  let chosen = BackendKind::from_id(stored).unwrap_or_else(BackendKind::platform_default);
  #[cfg(target_os = "linux")]
  if chosen == BackendKind::X11Grab && on_wayland() {
    let fallback = BackendKind::platform_default();
    crate::log!("[hotkeys] X11 root grabs cannot see keys under Wayland; using {} instead", fallback.id());
    return fallback;
  }
  chosen
}

// ── Per-entry action table ─────────────────────────────────────────────────

/// The per-entry verbs, in the order the entry dialog lists them.  These mirror
/// CE's `TMemrecHotkeyAction` set; see `black_box::EntryHotkey` for what each one
/// does.
///
/// Three groups, in this order:
///
/// * the eight that act on the entry itself — five state flips, plus the three
///   value verbs that need a scalar type because they compute a value from an
///   operand;
/// * the seventeen scan verbs, six `new_scan*` and eleven `rescan*`, which do not
///   touch the entry at all.  They run the scanner, optionally forcing the
///   comparison, which is what CE puts on a scan result row's hotkey.
///
/// A fresh scan comes first because that is the order a scan happens in: the
/// first scan of a value type is the fresh one, and every scan after it is a
/// rescan.  The two groups are therefore not the same size — six against eleven —
/// because `Unknown` is the one type that only ever makes sense initially, while
/// the four ordering comparisons need a previous value to compare against and so
/// are rescan-only.
///
/// The scan group is last and unconditional: an entry of any type may carry one,
/// because the action targets the scanner rather than the entry.  A refused scan
/// is logged, not silently dropped.
pub(crate) const ENTRY_ACTIONS: [(&str, crate::ui::gtk::strings::Strings); 25] = [
  ("toggle", crate::ui::gtk::strings::Strings::SetHkActToggle),
  ("toggle_allow_increase", crate::ui::gtk::strings::Strings::SetHkActToggleInc),
  ("toggle_allow_decrease", crate::ui::gtk::strings::Strings::SetHkActToggleDec),
  ("freeze", crate::ui::gtk::strings::Strings::SetHkActFreeze),
  ("unfreeze", crate::ui::gtk::strings::Strings::SetHkActUnfreeze),
  ("set_value", crate::ui::gtk::strings::Strings::SetHkActSetValue),
  ("increase_value", crate::ui::gtk::strings::Strings::SetHkActIncValue),
  ("decrease_value", crate::ui::gtk::strings::Strings::SetHkActDecValue),
  // Fresh scans, one row per comparison the initial model can offer.  The bare
  // `new_scan` is the one row that names no type: it keeps the panel's own.  Only
  // unknown-initial-value lives here and not in the rescan group, because it is
  // the one type that means "no results yet".
  ("new_scan", crate::ui::gtk::strings::Strings::SetHkActNewScan),
  ("new_scan_unknown", crate::ui::gtk::strings::Strings::SetHkActNewScanUnknown),
  ("new_scan_equal", crate::ui::gtk::strings::Strings::SetHkActNewScanExact),
  ("new_scan_less", crate::ui::gtk::strings::Strings::SetHkActNewScanLess),
  ("new_scan_greater", crate::ui::gtk::strings::Strings::SetHkActNewScanGreater),
  ("new_scan_between", crate::ui::gtk::strings::Strings::SetHkActNewScanBetween),
  // Rescans, one row per comparison the rescan model can offer, and four more
  // than the fresh group: every ordering comparison needs a previous value to
  // compare against, so it can only ever be a rescan.
  ("rescan", crate::ui::gtk::strings::Strings::SetHkActRescan),
  ("rescan_equal", crate::ui::gtk::strings::Strings::SetHkActRescanExact),
  ("rescan_less", crate::ui::gtk::strings::Strings::SetHkActRescanLess),
  ("rescan_greater", crate::ui::gtk::strings::Strings::SetHkActRescanGreater),
  ("rescan_between", crate::ui::gtk::strings::Strings::SetHkActRescanBetween),
  ("rescan_increased", crate::ui::gtk::strings::Strings::SetHkActRescanInc),
  ("rescan_increased_by", crate::ui::gtk::strings::Strings::SetHkActRescanIncBy),
  ("rescan_decreased", crate::ui::gtk::strings::Strings::SetHkActRescanDec),
  ("rescan_decreased_by", crate::ui::gtk::strings::Strings::SetHkActRescanDecBy),
  ("rescan_unchanged", crate::ui::gtk::strings::Strings::SetHkActRescanUnch),
  ("rescan_changed", crate::ui::gtk::strings::Strings::SetHkActRescanChg),
];

/// The scan a `*_scan*` verb runs, and the comparison it forces on it.
///
/// The `None` comparison belongs to the two bare verbs, which deliberately name
/// no type: they keep whatever the panel is already set to, so they work on any
/// panel without the user having to restate its comparison here.
///
/// Every scan type the scanner knows appears in this table, and each one exactly
/// once, which is what makes "every scan type has a hotkey" checkable — the test
/// walks `ScanType::VARIANTS` and asks this function.
pub(crate) fn scan_verb(action: &str) -> Option<(crate::ui::gtk::scanner::ScanKind, Option<black_box::ScanType>)> {
  use crate::ui::gtk::scanner::ScanKind as K;
  use black_box::ScanType as T;
  let (kind, st) = match action {
    "rescan" => (K::Rescan, None),
    "rescan_equal" => (K::Rescan, Some(T::Equal)),
    "rescan_less" => (K::Rescan, Some(T::Less)),
    "rescan_greater" => (K::Rescan, Some(T::Greater)),
    "rescan_between" => (K::Rescan, Some(T::Between)),
    "rescan_increased" => (K::Rescan, Some(T::Increased)),
    "rescan_increased_by" => (K::Rescan, Some(T::IncreasedBy)),
    "rescan_decreased" => (K::Rescan, Some(T::Decreased)),
    "rescan_decreased_by" => (K::Rescan, Some(T::DecreasedBy)),
    "rescan_unchanged" => (K::Rescan, Some(T::Unchanged)),
    "rescan_changed" => (K::Rescan, Some(T::Changed)),
    "new_scan" => (K::New, None),
    "new_scan_unknown" => (K::New, Some(T::Unknown)),
    "new_scan_equal" => (K::New, Some(T::Equal)),
    "new_scan_less" => (K::New, Some(T::Less)),
    "new_scan_greater" => (K::New, Some(T::Greater)),
    "new_scan_between" => (K::New, Some(T::Between)),
    _ => return None,
  };
  Some((kind, st))
}

/// Whether a verb takes a first operand in `EntryHotkey::value`.
///
/// For the scan verbs this is not a hand-written list: the comparison decides,
/// through the scanner's own `needs_value`, so a verb can never claim an operand
/// the scan type does not read or miss one it does.
pub(crate) fn action_needs_value(action: &str) -> bool {
  if matches!(action, "set_value" | "increase_value" | "decrease_value") {
    return true;
  }
  scan_verb(action).is_some_and(|(_, st)| st.is_some_and(|s| s.needs_value()))
}

/// Whether a verb takes a second operand in `EntryHotkey::value2` — only the
/// "between" verbs, since only "between" has an upper bound.
pub(crate) fn action_needs_value2(action: &str) -> bool { scan_verb(action).is_some_and(|(_, st)| st.is_some_and(|s| s.needs_value2())) }

/// Display label for a stored verb, falling back to the raw string so a hotkey
/// written by a newer build is still shown rather than hidden.
pub(crate) fn action_label(action: &str) -> String {
  match ENTRY_ACTIONS.iter().find(|(v, _)| *v == action) {
    Some((_, s)) => s.get(),
    None => action.to_string(),
  }
}

/// Index into `ENTRY_ACTIONS` for a stored verb; `0` when unknown.
pub(crate) fn action_index(action: &str) -> u32 { ENTRY_ACTIONS.iter().position(|(v, _)| *v == action).unwrap_or(0) as u32 }

/// GTK thread → backend worker.
enum WorkerMsg {
  /// Replace the backend's bind set with this snapshot.
  Binds(Vec<HotkeyBind>),
  /// Temporarily release every grab / unbind every shortcut.  Set while a
  /// capture dialog is open so the combo being recorded is not swallowed by
  /// the grab it is currently bound to.
  Pause(bool),
}

static ACTIVE_BACKEND: Mutex<BackendKind> = Mutex::new(BackendKind::InApp);
/// GTK thread → backend worker: bind snapshots and pause requests.
static RESYNC_TX: Mutex<Option<crossbeam::channel::Sender<WorkerMsg>>> = Mutex::new(None);
/// While paused, no combo fires at all — used by the capture dialog.
static BACKEND_PAUSED: AtomicBool = AtomicBool::new(false);
/// One app-level binding: the row and the combo that fires it.
///
/// There are no operands here on purpose.  An app-level scan hotkey names a
/// comparison and the panel's current value is the value; the user keeps that
/// value up to date in the panel.  A per-entry hotkey is the opposite case — it
/// carries its own value — which is why the two paths differ in exactly this one
/// place, at the call into the scanner.
#[derive(Clone, Debug)]
pub(crate) struct GlobalBind {
  pub row: GlobalRow,
  pub combo: String,
}

/// The user's app-level bindings, kept in sync from the Settings tab.
static GLOBAL_BINDS: Mutex<Vec<GlobalBind>> = Mutex::new(Vec::new());

/// The overlay's dismiss keysym, resolved on the GTK thread and cached here so
/// the injection worker can publish it without touching GDK.
///
/// `u32::MAX` means "not resolved yet"; a real value is always a keysym, and `0`
/// is a real value meaning the row is unbound.
static OVERLAY_DISMISS_KEYSYM: AtomicU32 = AtomicU32::new(u32::MAX);

/// The overlay's cursor-toggle keysym, cached beside the dismiss key for the
/// same reason: the injected half watches for it itself while it holds the
/// keyboard, so a rebind has to reach it without a re-injection.
static OVERLAY_CURSOR_KEYSYM: AtomicU32 = AtomicU32::new(u32::MAX);

/// The X11 modifier mask the dismiss keysym is bound with, cached beside it.
///
/// `u32::MAX` means "not resolved yet", matching the keysym's sentinel.  The
/// mask travels with the keysym because the overlay withholds a key only on an
/// exact match: a `Control+Home` binding must leave plain `Home` to the target.
static OVERLAY_DISMISS_MODS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The X11 modifier mask the cursor-toggle keysym is bound with, cached beside
/// it for the same reason as [`OVERLAY_DISMISS_MODS`].
static OVERLAY_CURSOR_MODS: AtomicU32 = AtomicU32::new(u32::MAX);

/// Whether a press of an overlay-published hotkey is withheld from the target.
///
/// The default is to withhold it: a hotkey the user pressed to drive Muramasa
/// should not also reach whatever the target has on that key.  It is a setting
/// because the opposite is wanted when a row is bound to a key the target uses
/// -- an overlay row is the only place where both halves can be seen at once.
static OVERLAY_CONSUME: AtomicBool = AtomicBool::new(true);

/// The app-level rows last resolved for the overlay, cached so the injection
/// worker can publish them without resolving a key name itself.
static OVERLAY_TABLE: Mutex<Vec<black_box::overlay::OverlayHotkeyBind>> = Mutex::new(Vec::new());

// Where a fired app-level function goes.  The handler captures GTK widgets (the
// main window, the scanner's buttons), so it cannot be `Send` and lives in a
// thread-local instead of a `static`.  `fire` only ever runs on the GTK thread,
// so the lookup is always valid.
thread_local! {
  static GLOBAL_HANDLER: RefCell<Option<Box<dyn Fn(GlobalRow)>>> = const { RefCell::new(None) };
}

/// Register the app-level dispatcher.  Call once on the GTK thread, after the
/// main window and scanner exist.
pub(crate) fn set_global_handler(h: impl Fn(GlobalRow) + 'static) {
  GLOBAL_HANDLER.with(|slot| *slot.borrow_mut() = Some(Box::new(h)));
}

pub(crate) fn clear_thread_state() {
  let handler = GLOBAL_HANDLER.try_with(|slot| slot.borrow_mut().take()).ok().flatten();
  let _ = POLL_SHADOW.try_with(|s| s.set(0));
  drop(handler);
}

/// Run the one owner of an app-level function.
///
/// Every source of an app-level press comes through here -- the host's backends
/// by way of [`fire`], and the injected overlay by way of its command ring --
/// so the row means the same thing no matter which half saw the key.  A press
/// with no handler registered yet is dropped: the handler needs the main window
/// and the app state, so there is nowhere to send it before those exist.
///
/// One physical press can reach two sources: on an X11 session the poller sees
/// the key at the server even while the overlay's active grab keeps it from the
/// target, and the overlay files its own command for the same press.  Both
/// reports arrive within a few milliseconds of each other, so a row that has
/// already fired inside [`CROSS_SOURCE_GAP`] is the same press and is dropped.
/// The gap is far below a double tap and far below the platform's first
/// auto-repeat delay, so neither is mistaken for a second source.
pub(crate) fn dispatch_row(row: GlobalRow) {
  let now = Instant::now();
  {
    let mut last = LAST_DISPATCH.lock().unwrap();
    if last.is_some_and(|(r, t)| r == row && now.duration_since(t) < CROSS_SOURCE_GAP) {
      return;
    }
    *last = Some((row, now));
  }
  let _ = GLOBAL_HANDLER.try_with(|slot| {
    if let Some(h) = slot.borrow().as_ref() {
      h(row);
    }
  });
}

/// How close two reports of the same row must be to count as one press.
const CROSS_SOURCE_GAP: Duration = Duration::from_millis(120);

/// The row dispatched last, and when, so the second report of one press can be
/// recognised.  Kept here because this function is the one place both sources
/// meet.
static LAST_DISPATCH: Mutex<Option<(GlobalRow, Instant)>> = Mutex::new(None);

const MOD_ORDER: [&str; 4] = ["Control", "Alt", "Shift", "Super"];

/// Normalise a modifier token to its canonical name; `None` when not a mod.
fn canon_mod(tok: &str) -> Option<&'static str> {
  match tok.trim().to_ascii_lowercase().as_str() {
    "ctrl" | "control" => Some("Control"),
    "alt" | "option" | "opt" => Some("Alt"),
    "shift" => Some("Shift"),
    "super" | "meta" | "win" | "windows" | "cmd" | "command" | "logo" => Some("Super"),
    _ => None,
  }
}

/// Split a combo string into canonical modifiers (sorted by `MOD_ORDER`) and
/// the key token.  Tolerates unrecognised tokens: once a non-modifier token
/// is seen everything after it folds into the key.
pub(crate) fn parse_combo(combo: &str) -> Option<(Vec<String>, String)> {
  let parts: Vec<String> = combo.split('+').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
  if parts.is_empty() {
    return None;
  }
  let mut mods: Vec<String> = Vec::new();
  let mut key_toks: Vec<String> = Vec::new();
  let mut seen_key = false;
  for tok in parts {
    if !seen_key {
      if let Some(m) = canon_mod(&tok) {
        if !mods.iter().any(|x| x == m) {
          mods.push(m.to_string());
        }
        continue;
      }
      seen_key = true;
    }
    key_toks.push(tok);
  }
  if key_toks.is_empty() {
    return None;
  }
  mods.sort_by_key(|m| MOD_ORDER.iter().position(|x| x == m).unwrap_or(99));
  Some((mods, key_toks.join("+")))
}

/// Canonical form of a combo, e.g. `"Control+Shift+F1"`.
pub(crate) fn canon_combo(combo: &str) -> String {
  match parse_combo(combo) {
    Some((mods, key)) => {
      let mut s = mods.join("+");
      if !mods.is_empty() {
        s.push('+');
      }
      s.push_str(&key);
      s
    }
    None => combo.trim().to_string(),
  }
}

/// Semantic equality: normalised mods (aliases + order) and case-insensitive
/// key comparison.
fn combos_eq(a: &str, b: &str) -> bool {
  match (parse_combo(a), parse_combo(b)) {
    (Some((ma, ka)), Some((mb, kb))) => ma == mb && ka.eq_ignore_ascii_case(&kb),
    _ => a.eq_ignore_ascii_case(b),
  }
}

/// F1..F35 style key names.
fn is_fkey(key: &str) -> bool {
  let b = key.as_bytes();
  b.len() >= 2 && b[0] == b'F' && b[1..].iter().all(|c| c.is_ascii_digit())
}

/// GDK keyval names for modifier-only keys — never a hotkey key on their own.
fn is_modifier_key(name: &str) -> bool {
  const NAMES: &[&str] = &["Control_L", "Control_R", "Shift_L", "Shift_R", "Alt_L", "Alt_R", "Meta_L", "Meta_R", "Super_L", "Super_R", "Hyper_L", "Hyper_R", "ISO_Level3_Shift", "ISO_Level5_Shift", "Mode_switch", "Caps_Lock", "Num_Lock", "Scroll_Lock"];
  NAMES.contains(&name)
}

/// Canonical key token from a GDK keyval name: single letters uppercased,
/// everything else left as GDK reports it ("F1", "space", "Return", …).
fn key_name_canon(name: &str) -> String {
  if name.len() == 1 {
    let ch = name.chars().next().unwrap();
    if ch.is_ascii_alphabetic() {
      return ch.to_ascii_uppercase().to_string();
    }
  }
  name.to_string()
}

/// Build a canonical combo from a GDK key event.  Returns `None` for pure
/// modifier presses (Control_L etc.) so holding Ctrl alone doesn't fire.
fn combo_from_gdk(keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> Option<String> {
  let name = keyval.name()?;
  let name = name.as_str();
  if is_modifier_key(name) {
    return None;
  }
  let key = key_name_canon(name);
  let mut mods: Vec<String> = Vec::new();
  if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
    mods.push("Shift".into());
  }
  if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
    mods.push("Control".into());
  }
  if state.contains(gtk::gdk::ModifierType::ALT_MASK) {
    mods.push("Alt".into());
  }
  if state.contains(gtk::gdk::ModifierType::SUPER_MASK) || state.contains(gtk::gdk::ModifierType::META_MASK) {
    mods.push("Super".into());
  }
  mods.sort_by_key(|m| MOD_ORDER.iter().position(|x| x == m).unwrap_or(99));
  let mut s = mods.join("+");
  if !mods.is_empty() {
    s.push('+');
  }
  s.push_str(&key);
  Some(s)
}

/// Keys that are capturable without a modifier.
///
/// F1..F35 are the historical case: nothing types them, so a bare one is
/// unambiguous.  The navigation block is the on-screen-display convention —
/// `Home` is the overlay's own default — and those keys spell no text either, so
/// the most a stray press can do is toggle the overlay while the target is up.
/// Typing keys (letters, digits, `Return`, `Tab`, `BackSpace`, `Space`) stay
/// out: binding one of those bare would eat it in every application.
fn is_bare_hotkey(key: &str) -> bool {
  if is_fkey(key) {
    return true;
  }
  const NAV: &[&str] = &["Insert", "Delete", "Home", "End", "Page_Up", "Page_Down"];
  NAV.iter().any(|n| n.eq_ignore_ascii_case(key))
}

/// A capture-valid combo needs a modifier, or a key that cannot be typed.
fn combo_capture_valid(combo: &str) -> bool {
  match parse_combo(combo) {
    Some((mods, key)) => !mods.is_empty() || is_bare_hotkey(&key),
    None => false,
  }
}

// ── X11 resolution (GTK thread only) ──────────────────────────────────────

/// GDK keyval name → X11 keysym (`gdk_keyval_from_name` / `gdk::Key::from_name`).
fn keysym_for_key(key: &str) -> Option<u32> {
  use gtk::glib::translate::IntoGlib;
  gtk::gdk::Key::from_name(key).map(|k| k.into_glib())
}

/// Canonical combo → (keysym, X11 ModMask bits).
fn bind_for_combo(combo: &str) -> Option<(u32, u16)> {
  let (mods, key) = parse_combo(combo)?;
  let keysym = keysym_for_key(&key)?;
  let mut mask = 0u16;
  for m in &mods {
    match m.as_str() {
      "Control" => mask |= 1 << 2,
      "Alt" => mask |= 1 << 3,
      "Shift" => mask |= 1 << 0,
      "Super" => mask |= 1 << 6,
      _ => {}
    }
  }
  Some((keysym, mask))
}
// ── Bind set ───────────────────────────────────────────────────────────────

/// Canonical combos across every per-entry hotkey *and* every app-level
/// binding, resolved to `Send`-able bind snapshots.  Duplicates (the same
/// combo bound to several entries, or to an entry and a function) collapse to
/// one grab: every owner is resolved again on the GTK thread when it fires.
///
/// Deduplication uses the same equivalence `combos_eq` applies, lowercased.
/// That matters: two bindings differing only in key case are the *same* key to
/// a user, and grabbing one keycode/mask pair twice is an X11 protocol error.
fn current_binds() -> Vec<HotkeyBind> {
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  let mut binds: Vec<HotkeyBind> = Vec::new();
  let push = |combo: &str, seen: &mut std::collections::HashSet<String>, binds: &mut Vec<HotkeyBind>| {
    let canon = canon_combo(combo);
    if seen.insert(canon.to_ascii_lowercase())
      && let Some((keysym, mod_mask)) = bind_for_combo(&canon)
    {
      binds.push(HotkeyBind { combo: canon, keysym, mod_mask });
    }
  };
  {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    if let Some(entries) = guard.as_ref() {
      let r = entries.read();
      for e in r.iter() {
        for hk in &e.hotkeys {
          if hk.active {
            push(&hk.combo, &mut seen, &mut binds);
          }
        }
      }
    }
  }
  for b in GLOBAL_BINDS.lock().unwrap().iter() {
    if !b.combo.is_empty() {
      push(&b.combo, &mut seen, &mut binds);
    }
  }
  binds
}

// ── Public API ─────────────────────────────────────────────────────────────

/// (Re)send the current bind set to the backend worker.  Called from the GTK
/// thread (persist path / settings edits); GDK keyval lookups are safe here.
pub(crate) fn resync() {
  let binds = current_binds();
  if let Some(tx) = RESYNC_TX.lock().unwrap().as_ref() {
    let _ = tx.send(WorkerMsg::Binds(binds));
  }
}

/// Release or re-install every grab.  Used around the capture dialog so a
/// combo that is already bound does not eat the keystroke being recorded.
pub(crate) fn set_paused(paused: bool) {
  if BACKEND_PAUSED.swap(paused, Ordering::SeqCst) == paused {
    return;
  }
  let guard = RESYNC_TX.lock().unwrap();
  let Some(tx) = guard.as_ref() else { return };
  let _ = tx.send(WorkerMsg::Pause(paused));
  if !paused {
    // A paused worker has released its grabs, and it does not remember what it
    // released, so the snapshot has to follow the un-pause.
    let _ = tx.send(WorkerMsg::Binds(current_binds()));
  }
}

/// Replace the app-level binding table and re-grab.  An empty combo clears
/// that row.
pub(crate) fn set_global_binds(binds: Vec<GlobalBind>) {
  *GLOBAL_BINDS.lock().unwrap() = binds;
  resync();
  // The overlay watches two of these rows itself, so publish them whenever the
  // table changes.  They reach an overlay that is already up on its next frame,
  // which is what makes a rebind take without re-injecting anything.
  sync_overlay_keys();
}

/// The hotkeys the injected overlay watches for itself: the overlay's dismiss
/// key and its cursor-toggle key, each as `(keysym, modifier mask)` and `(0, 0)`
/// when its row is unbound.
///
/// GTK-thread only, because resolving a key name goes through GDK.  The pairs are
/// cached in [`OVERLAY_DISMISS_KEYSYM`], [`OVERLAY_CURSOR_KEYSYM`] and their
/// masks so the injection worker, which cannot resolve a key name itself, can
/// publish the same values.
fn refresh_overlay_hotkeys() -> ((u32, u32), (u32, u32)) {
  let (dismiss, cursor) = {
    let guard = GLOBAL_BINDS.lock().unwrap();
    let resolve = |row: GlobalFn| match guard.iter().find(|b| b.row == GlobalRow::Fn(row)) {
      Some(bind) => bind_for_combo(&bind.combo).map_or((0, 0), |(keysym, mods)| (keysym, u32::from(mods))),
      None => (0, 0),
    };
    (resolve(GlobalFn::OverlayCapture), resolve(GlobalFn::CursorToggle))
  };
  OVERLAY_DISMISS_KEYSYM.store(dismiss.0, Ordering::Relaxed);
  OVERLAY_DISMISS_MODS.store(dismiss.1, Ordering::Relaxed);
  OVERLAY_CURSOR_KEYSYM.store(cursor.0, Ordering::Relaxed);
  OVERLAY_CURSOR_MODS.store(cursor.1, Ordering::Relaxed);
  (dismiss, cursor)
}

/// The two hotkeys last resolved on the GTK thread, or `None` before the bind
/// table has ever been applied.
///
/// Read by the injection worker to publish the keys right after it brings the
/// overlay up: the region only appears with the injection, so the push that
/// accompanies a bind change may have found nothing to write into.
pub(crate) fn overlay_hotkeys_cached() -> Option<((u32, u32), (u32, u32))> {
  let dismiss = OVERLAY_DISMISS_KEYSYM.load(Ordering::Relaxed);
  let cursor = OVERLAY_CURSOR_KEYSYM.load(Ordering::Relaxed);
  let dismiss_mods = OVERLAY_DISMISS_MODS.load(Ordering::Relaxed);
  let cursor_mods = OVERLAY_CURSOR_MODS.load(Ordering::Relaxed);
  if dismiss == u32::MAX || cursor == u32::MAX || dismiss_mods == u32::MAX || cursor_mods == u32::MAX {
    return None;
  }
  Some(((dismiss, dismiss_mods), (cursor, cursor_mods)))
}

/// Build the app-level rows the overlay is asked to watch.
///
/// Two rows are deliberately left out: the overlay's own show/hide and cursor
/// keys already travel as their own published pair, with behaviour the generic
/// table cannot express (one toggles `shown`, the other flips the pointer).  A
/// row is a scan verb or a function, and the index is its position in
/// [`GlobalRow::all`] -- the same list the Settings tab renders -- so the
/// overlay can echo an index back without knowing any of the host's ids.
///
/// Duplicates collapse to the first binding, matching [`fire`]: the host fires
/// one owner per combo, and the overlay must not turn one press into two
/// commands.  A combo that cannot be resolved to a keysym is skipped rather
/// than published as a key nobody can press.
fn build_overlay_table() -> Vec<black_box::overlay::OverlayHotkeyBind> {
  let consume = OVERLAY_CONSUME.load(Ordering::Relaxed);
  let rows = GlobalRow::all();
  let mut out: Vec<black_box::overlay::OverlayHotkeyBind> = Vec::new();
  // Deduplicated by the same case-insensitive canonical combo `fire` uses, not
  // by the resolved keysym: `Control+A` and `Control+a` are one binding to the
  // user, and publishing both would ask the overlay to grab the same physical
  // key twice -- an X11 protocol error.
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  for bind in GLOBAL_BINDS.lock().unwrap().iter() {
    if bind.combo.is_empty() || matches!(bind.row, GlobalRow::Fn(GlobalFn::OverlayCapture | GlobalFn::CursorToggle)) {
      continue;
    }
    let canon = canon_combo(&bind.combo);
    if !seen.insert(canon.to_ascii_lowercase()) {
      continue;
    }
    let Some((keysym, mods)) = bind_for_combo(&canon) else { continue };
    let Some(row) = rows.iter().position(|r| *r == bind.row) else { continue };
    out.push(black_box::overlay::OverlayHotkeyBind { keysym, mods: u32::from(mods), row: row as u32, consume });
  }
  out
}

/// Set whether overlay hotkeys are withheld from the target, and republish.
///
/// The table carries the flag, so a change has to be pushed for an overlay that
/// is already up.  Nothing is published before a bind table exists: the startup
/// sequence sets this before the first [`set_global_binds`], and an empty
/// publish then would only write nothing over nothing.
pub(crate) fn set_overlay_consume(on: bool) {
  if OVERLAY_CONSUME.swap(on, Ordering::SeqCst) == on {
    return;
  }
  if !GLOBAL_BINDS.lock().unwrap().is_empty() {
    sync_overlay_keys();
  }
}

/// The app-level rows last resolved for the overlay.
///
/// Read by the injection worker right after the region appears, so an overlay
/// that came up between bind changes still learns the table.  The values are
/// already resolved keysyms and masks, so this touches no GDK and is safe off
/// the GTK thread.
pub(crate) fn overlay_table_cached() -> Vec<black_box::overlay::OverlayHotkeyBind> {
  OVERLAY_TABLE.lock().unwrap().clone()
}

/// Publish the overlay's own hotkeys and the app-level table to the injected
/// overlay.
///
/// Called when the app-level binds change and again just before the overlay is
/// shown, so a rebind reaches it whether or not it happened to be up at the
/// time.  A missing region (nothing injected) is not an error: the write is
/// retried on the next change or the next show.
pub(crate) fn sync_overlay_keys() {
  let (dismiss, cursor) = refresh_overlay_hotkeys();
  let table = build_overlay_table();
  *OVERLAY_TABLE.lock().unwrap() = table.clone();
  crate::ui::gtk::overlay::push_keys(dismiss, cursor);
  crate::ui::gtk::overlay::push_hotkeys(&table);
}

/// How long a key may stay down before the next report of it is a fresh press.
///
/// The platform's auto-repeat is far quicker than this -- X and the toolkits
/// repeat at 25 to 50 ms, after an initial delay of up to a second -- so
/// anything inside the window is the same press.  The window only decides
/// what to do when a release was never seen: a key held while the keyboard
/// was taken away never reports its release, and without this the next press
/// of it would be swallowed as a repeat for the rest of the session.
const REPEAT_GAP: std::time::Duration = std::time::Duration::from_millis(1200);

/// The keys a backend has seen go down, and when it last saw them.
///
/// The platform's auto-repeat arrives as another press of a key that is
/// already down, and the only thing that tells the two apart is that the key
/// was already there.  Each backend keeps this for the keys it can see, and
/// asks it whether a report is a repeat or a fresh press.
struct HeldKeys<K: std::hash::Hash + Eq + Copy> {
  seen: std::collections::HashMap<K, std::time::Instant>,
}

impl<K: std::hash::Hash + Eq + Copy> Default for HeldKeys<K> {
  fn default() -> Self {
    Self { seen: std::collections::HashMap::new() }
  }
}

impl<K: std::hash::Hash + Eq + Copy> HeldKeys<K> {
  /// Whether the report about `key` is the platform repeating a press already
  /// seen.  A report inside [`REPEAT_GAP`] of the last one is; a later one is
  /// a fresh press.  Either way the key is down as of now.
  fn is_repeat(&mut self, key: K) -> bool {
    let now = std::time::Instant::now();
    let repeat = self.seen.get(&key).is_some_and(|t| now.duration_since(*t) < REPEAT_GAP);
    self.seen.insert(key, now);
    repeat
  }

  /// The key went up.
  fn released(&mut self, key: K) {
    self.seen.remove(&key);
  }

  /// Forget every key: they went up without the backend hearing it.
  fn clear(&mut self) {
    self.seen.clear();
  }
}

/// One report of a combo, from a backend.
///
/// `repeat` says whether this report is the platform's auto-repeat talking
/// rather than a fresh press.  A key held down produces a report after another
/// -- the X server repeats it, the toolkit repeats it, a poller sees it still
/// down -- and only the first of them is a press.  The backends know which is
/// which, because each of them sees the platform's own way of saying "still
/// held"; the dispatcher does not, and does not need to.
#[derive(Clone, Debug)]
pub(crate) struct FireEvent {
  /// The canonical combo that was pressed.
  pub combo: String,
  /// True when the key was already down when this report was made.
  pub repeat: bool,
}

impl FireEvent {
  /// A fresh press of `combo`.
  pub(crate) fn press(combo: impl Into<String>) -> Self {
    Self { combo: combo.into(), repeat: false }
  }

  /// Another report of a combo whose key is still down.
  pub(crate) fn repeat(combo: impl Into<String>) -> Self {
    Self { combo: combo.into(), repeat: true }
  }
}

/// What a report of a combo did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FireOutcome {
  /// Nobody owns the combo, so the keystroke belongs to the application.
  Unowned,
  /// A hotkey owns the combo, but this report asked for nothing: a repeat
  /// that every owner of the combo chose to ignore.
  Ignored,
  /// Something acted on the report.
  Acted,
}

/// Fire every owner of the combo: per-entry actions over `ACTION_CHANNEL` and
/// at most one app-level function over the bridge.  Redundant fires (a combo
/// nobody owns, or a global grab report for an unregistered combo) simply
/// match nothing.
///
/// A repeat is the platform talking about a key that is still held, not a new
/// press, so it only reaches the hotkeys that asked for it: an entry hotkey
/// with `fire_once` off, and never an app-level function, whose actions are
/// not written to survive being fired twenty times a second.
pub(crate) fn fire(ev: &FireEvent) -> FireOutcome {
  if BACKEND_PAUSED.load(Ordering::SeqCst) {
    return FireOutcome::Unowned;
  }
  let combo = ev.combo.as_str();
  let mut acted = false;
  let mut owned = false;

  // Per-entry actions.
  let mut pending: Vec<(u64, String, String, String)> = Vec::new();
  {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    if let Some(entries) = guard.as_ref() {
      let r = entries.read();
      for e in r.iter() {
        for hk in &e.hotkeys {
          if hk.active && combos_eq(&hk.combo, combo) {
            owned = true;
            // A hotkey that fires once ignores the repeat: the key is still
            // down, so this is the same press the first report was.
            if ev.repeat && hk.fire_once {
              continue;
            }
            pending.push((e.id, hk.action.clone(), hk.value.clone(), hk.value2.clone()));
          }
        }
      }
    }
  }
  if !pending.is_empty() && let Some(tx) = ACTION_CHANNEL.lock().unwrap().as_ref() {
    for (id, action, value, value2) in pending {
      let _ = tx.send((id, encode_action(&action, &value, &value2)));
      acted = true;
    }
  }

  // At most one app-level row owns a combo.
  let app_row = GLOBAL_BINDS.lock().unwrap().iter().find(|b| !b.combo.is_empty() && combos_eq(&b.combo, combo)).map(|b| b.row);
  if let Some(row) = app_row {
    owned = true;
    if !ev.repeat {
      dispatch_row(row);
      acted = true;
    }
  }

  if acted {
    FireOutcome::Acted
  } else if owned {
    FireOutcome::Ignored
  } else {
    FireOutcome::Unowned
  }
}

/// The separator between a verb and its operands on the `ACTION_CHANNEL`.  A
/// control character, because it has no business in a combo, a verb or a number —
/// and the one place it can appear is a string scan's comparison value, which is
/// arbitrary text.
pub(crate) const OPERAND_SEP: char = '\u{1f}';

/// Strip the field separator out of an operand.
///
/// A scan of type "exact value" takes a string operand, so unlike every other
/// operand this one can hold anything the user pastes in — including the
/// separator, which would silently split the operand in two and run a scan
/// against half the value the user asked for.  Dropping the character is
/// lossy but visible; keeping it would be neither.
pub(crate) fn sanitize_operand(s: &str) -> String { s.replace(OPERAND_SEP, "") }

/// Pack a hotkey action plus its operands into the single string the
/// `ACTION_CHANNEL` already carries, e.g. `set_value\x1f100` or
/// `rescan_between\x1f10\x1f20`.
///
/// Both operands always ride along, even when empty, so the wire format has one
/// shape instead of "one field or two depending on the verb" — a decoder that
/// had to guess would be a decoder that could guess wrong.  Operands are
/// sanitised here as well as on save, so this is the one place the invariant
/// `decode(encode(x)) == x` is actually enforced.
pub(crate) fn encode_action(action: &str, value: &str, value2: &str) -> String {
  let (value, value2) = (sanitize_operand(value), sanitize_operand(value2));
  if value.is_empty() && value2.is_empty() {
    action.to_string()
  } else {
    format!("{action}{OPERAND_SEP}{value}{OPERAND_SEP}{value2}")
  }
}

/// Split a packed `ACTION_CHANNEL` payload back into `(action, value, value2)`.
///
/// A payload with one separator is a hotkey stored before the second operand
/// existed, so the second field is simply empty.
pub(crate) fn decode_action(payload: &str) -> (&str, &str, &str) {
  let mut it = payload.split(OPERAND_SEP);
  let action = it.next().unwrap_or_default();
  let value = it.next().unwrap_or_default();
  let value2 = it.next().unwrap_or_default();
  (action, value, value2)
}

/// Wire up the backend worker + channels and attach the in-app controller.
/// Must be called on the GTK thread after `scroll_ui` has populated
/// `SCROLL_ENTRIES` / `ACTION_CHANNEL`.
pub(crate) fn init(mwin: &gtk::ApplicationWindow, kind: BackendKind, poll_ms: u32) {
  // One controller, whose job follows the backend that is actually running.
  // Attached for every backend because the worker can fall back after startup
  // and the controller has to be there when it does.
  attach_inapp(mwin, wayland_display());

  // Backend worker → GTK thread (fired combos, with the press/repeat edge).
  let (fire_tx, fire_rx) = crossbeam::channel::unbounded::<FireEvent>();
  let fire_tx_worker = fire_tx.clone();
  bridge_channel(fire_rx, std::time::Duration::from_millis(25), move |chmsg| match chmsg {
    ChMsg::Data(ev) => {
      fire(&ev);
      gtk::glib::ControlFlow::Continue
    }
    _ => gtk::glib::ControlFlow::Continue,
  });

  // GTK thread → worker (bind snapshots and pause requests).
  let (resync_tx, resync_rx) = crossbeam::channel::unbounded::<WorkerMsg>();
  *RESYNC_TX.lock().unwrap() = Some(resync_tx);

  *ACTIVE_BACKEND.lock().unwrap() = kind;
  std::thread::spawn(move || backend_worker(kind, poll_ms, resync_rx, fire_tx_worker));

  resync();
}

/// Human-readable active backend name for the Settings Hotkeys tab.
pub(crate) fn hotkey_backend_name() -> String {
  ACTIVE_BACKEND.lock().unwrap().label().to_string()
}

// ── In-app backend ──────────────────────────────────────────────────────────

/// What the in-app controller does for the backend that is actually running.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct InAppMode {
  /// Report app-level and per-entry hotkeys from this window's key events.
  dispatch: bool,
  /// Maintain the modifier shadow the X11 poller reads.
  shadow: bool,
}

/// The in-app controller's job for `backend` on this display server.
///
/// Dispatch and the poller are both correct at once on Wayland: a key pressed
/// in this window is handed to the Wayland client and never reaches XWayland,
/// so the poller cannot see it, while the poller is the only thing that sees a
/// key pressed while another window has the keyboard.  Any backend that *can*
/// see the same press is the case where dispatching would fire a hotkey twice,
/// so it only shadows there: `X11Poll` on X11.
fn inapp_mode(backend: BackendKind, wayland: bool) -> InAppMode {
  match backend {
    BackendKind::InApp => InAppMode { dispatch: true, shadow: false },
    BackendKind::X11Poll if wayland => InAppMode { dispatch: true, shadow: true },
    BackendKind::X11Poll => InAppMode { dispatch: false, shadow: true },
    _ => InAppMode { dispatch: false, shadow: false },
  }
}

/// Whether the window is talking to the Wayland compositor.
///
/// [`on_wayland`] answers "is this a Wayland session", which is what backend
/// resolution needs.  This answers "did GDK pick the Wayland backend", which is
/// what the in-app controller needs; forcing `GDK_BACKEND=x11` inside a Wayland
/// session is exactly the case where the two disagree, and where dispatching
/// while the poller runs would fire twice.
fn wayland_display() -> bool {
  gtk::gdk::Display::default().is_some_and(|d| d.type_().name().contains("Wayland"))
}

/// Keep only the four real modifiers; lock modifiers (CapsLock, NumLock,
/// ScrollLock) must not influence matching.
#[cfg(target_os = "linux")]
const REAL_MODS: u16 = (1 << 0) | (1 << 2) | (1 << 3) | (1 << 6);

// Modifier mask shadow for the polling backend.  The poller needs to know when
// a modifier goes *down* (to set an edge) and when everything is released (to
// re-arm), and a key-press signal alone cannot express either.
thread_local! {
  static POLL_SHADOW: Cell<u16> = const { Cell::new(0) };
}

/// `EventControllerKey` on the main window.
///
/// It runs in the capture phase so a bound combo is seen before a focused list,
/// entry or scrollable consumes it -- `Page_Up` and `Home` are exactly the keys
/// those widgets use.  Anything no hotkey owns is returned to the widget chain.
///
/// The toolkit repeats a key that stays down, and the repeat arrives as another
/// press of it; the keys that are down are tracked here so the two can be told
/// apart.  The X11 poller needs the same observation for the *release* edges it
/// cannot see itself, so the shadow is maintained here too -- for whichever
/// backends [`inapp_mode`] says need it.
fn attach_inapp(mwin: &gtk::ApplicationWindow, wayland: bool) {
  let ctrl = gtk::EventControllerKey::new();
  ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
  let held: Rc<RefCell<HeldKeys<gtk::gdk::Key>>> = Rc::new(RefCell::new(HeldKeys::default()));

  let held_press = held.clone();
  ctrl.connect_key_pressed(move |_, keyval, _code, state| {
    let mode = inapp_mode(*ACTIVE_BACKEND.lock().unwrap(), wayland);
    if mode.shadow && let Some(mask) = gdk_mod_mask(state) {
      let _ = POLL_SHADOW.try_with(|s| s.set(s.get() | mask));
    }
    if !mode.dispatch {
      return gtk::glib::Propagation::Proceed;
    }
    let Some(combo) = combo_from_gdk(keyval, state) else {
      return gtk::glib::Propagation::Proceed;
    };
    let repeat = held_press.borrow_mut().is_repeat(keyval);
    // A repeat that every owner of the combo ignored still belongs to the
    // hotkey: the keystroke must not leak into the focused widget.
    if fire(&FireEvent { combo, repeat }) != FireOutcome::Unowned {
      return gtk::glib::Propagation::Stop;
    }
    gtk::glib::Propagation::Proceed
  });

  let held_release = held.clone();
  ctrl.connect_key_released(move |_, keyval, _code, state| {
    let mode = inapp_mode(*ACTIVE_BACKEND.lock().unwrap(), wayland);
    if mode.shadow && let Some(mask) = gdk_mod_mask(state) {
      let _ = POLL_SHADOW.try_with(|s| s.set(s.get() & !mask));
    }
    if mode.dispatch {
      held_release.borrow_mut().released(keyval);
    }
  });
  mwin.add_controller(ctrl);

  // A key held while the window lost the keyboard never reports its release, so
  // the next press of it would look like a repeat.  The shadow only means
  // anything while this window holds the keyboard, and a modifier released
  // after focus moved on reports to whoever has focus now -- so one stale bit
  // would stop every modifier-less binding from matching for the session.
  // Losing focus is exactly when both records have to go.
  let focus = gtk::EventControllerFocus::new();
  let held_focus = held.clone();
  focus.connect_leave(move |_| {
    let _ = POLL_SHADOW.try_with(|s| s.set(0));
    held_focus.borrow_mut().clear();
  });
  mwin.add_controller(focus);
}

/// GDK modifier state → X11 ModMask bits for the four real modifiers.  Only the
/// X11 poller consumes the bits, but the controller that maintains them is
/// platform-independent, so this is too.
fn gdk_mod_mask(state: gtk::gdk::ModifierType) -> Option<u16> {
  let mut mask = 0u16;
  if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
    mask |= 1 << 0;
  }
  if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
    mask |= 1 << 2;
  }
  if state.contains(gtk::gdk::ModifierType::ALT_MASK) {
    mask |= 1 << 3;
  }
  if state.contains(gtk::gdk::ModifierType::SUPER_MASK) || state.contains(gtk::gdk::ModifierType::META_MASK) {
    mask |= 1 << 6;
  }
  if mask == 0 { None } else { Some(mask) }
}

// ── Backend worker ──────────────────────────────────────────────────────────

/// Bring up the requested backend.  A global backend that cannot start (no
/// X11 display) is not a reason to give up on global hotkeys: the platform's
/// other global backends are tried first, and in-app — which needs nothing but
/// only fires while the main window is focused — is the last resort rather than
/// the first fallback.
fn backend_worker(kind: BackendKind, poll_ms: u32, resync_rx: crossbeam::channel::Receiver<WorkerMsg>, fire_tx: crossbeam::channel::Sender<FireEvent>) {
  let poll_ms = poll_ms.clamp(15, 500);
  #[cfg(target_os = "linux")]
  if kind != BackendKind::InApp {
    let mut order: Vec<BackendKind> = vec![kind];
    for k in [BackendKind::platform_default(), BackendKind::X11Poll, BackendKind::X11Grab] {
      if !order.contains(&k) {
        order.push(k);
      }
    }
    for k in order {
      let started = match k {
        BackendKind::X11Grab => x11_grab_worker(resync_rx.clone(), fire_tx.clone()),
        BackendKind::X11Poll => { crate::log!("[hotkeys] X11Poll worker starting with poll_ms={}", poll_ms); x11_poll_worker(resync_rx.clone(), fire_tx.clone(), poll_ms) },
        BackendKind::InApp => false,
      };
      if started {
        return;
      }
      crate::log!("[hotkeys] {} backend unavailable", k.id());
    }
  }
  #[cfg(target_os = "windows")]
  match kind {
    BackendKind::WinGlobal => {
      if win_hotkey_worker(resync_rx.clone(), fire_tx.clone()) {
        return;
      }
      crate::log!("[hotkeys] Windows global backend unavailable - falling back to in-app");
    }
    _ => {}
  }
  #[cfg(not(target_os = "linux"))]
  {
    let _ = (kind, poll_ms, resync_rx, fire_tx);
  }
  *ACTIVE_BACKEND.lock().unwrap() = BackendKind::InApp;
  crate::log!("[hotkeys] in-app hotkeys active (main window must stay focused)");
}

// -- Windows backend: system-wide RegisterHotKey ----------------------------

/// Map a canonical key token to its Windows virtual-key code.
#[cfg(target_os = "windows")]
fn win_vk_for_key(key: &str) -> Option<u32> {
  // Single alphanumerics reuse their ASCII code as the VK (letters upper-case).
  if key.len() == 1 {
    let ch = key.chars().next().unwrap().to_ascii_uppercase();
    if ch.is_ascii_alphanumeric() {
      return Some(ch as u32);
    }
  }
  // F1..F24.
  if let Some(n) = key.strip_prefix('F').and_then(|d| d.parse::<u32>().ok()) {
    if (1..=24).contains(&n) {
      return Some(0x70 + (n - 1));
    }
  }
  // Named keys, using the GDK keyval names a captured combo stores.
  const NAMED: &[(&str, u32)] = &[
    ("space", 0x20),
    ("Return", 0x0D),
    ("KP_Enter", 0x0D),
    ("Escape", 0x1B),
    ("Tab", 0x09),
    ("BackSpace", 0x08),
    ("Delete", 0x2E),
    ("Insert", 0x2D),
    ("Home", 0x24),
    ("End", 0x23),
    ("Page_Up", 0x21),
    ("Page_Down", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Print", 0x2C),
    ("Pause", 0x13),
    ("Menu", 0x5D),
    ("Scroll_Lock", 0x91),
    ("Num_Lock", 0x90),
    ("Caps_Lock", 0x14),
    ("minus", 0xBD),
    ("equal", 0xBB),
    ("bracketleft", 0xDB),
    ("bracketright", 0xDD),
    ("backslash", 0xDC),
    ("semicolon", 0xBA),
    ("apostrophe", 0xDE),
    ("grave", 0xC0),
    ("comma", 0xBC),
    ("period", 0xBE),
    ("slash", 0xBF),
  ];
  NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(key)).map(|(_, v)| *v)
}

/// Canonical combo to (`RegisterHotKey` modifiers, virtual-key code).
#[cfg(target_os = "windows")]
fn win_register_params(combo: &str) -> Option<(windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS, u32)> {
  use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
  let (mods, key) = parse_combo(combo)?;
  let mut mask = HOT_KEY_MODIFIERS(0);
  for m in &mods {
    mask = mask
      | match m.as_str() {
        "Control" => MOD_CONTROL,
        "Alt" => MOD_ALT,
        "Shift" => MOD_SHIFT,
        "Super" => MOD_WIN,
        _ => HOT_KEY_MODIFIERS(0),
      };
  }
  Some((mask, win_vk_for_key(&key)?))
}

/// Drop every registration currently held by this thread.
#[cfg(target_os = "windows")]
fn win_release(registered: &mut Vec<(i32, String)>) {
  use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
  for (id, _) in registered.drain(..) {
    unsafe {
      let _ = UnregisterHotKey(None, id);
    }
  }
}

/// Replace this thread's registrations with `binds`.
#[cfg(target_os = "windows")]
fn win_rebind(binds: Vec<HotkeyBind>, registered: &mut Vec<(i32, String)>, next_id: &mut i32) {
  use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey};
  win_release(registered);
  for b in binds {
    let Some((mods, vk)) = win_register_params(&b.combo) else {
      crate::log!("[hotkeys] cannot map {} to a Windows hotkey", b.combo);
      continue;
    };
    let id = *next_id;
    *next_id += 1;
    match unsafe { RegisterHotKey(None, id, mods | MOD_NOREPEAT, vk) } {
      Ok(()) => registered.push((id, b.combo)),
      Err(e) => crate::log!("[hotkeys] RegisterHotKey({}) failed: {e}", b.combo),
    }
  }
}

/// Poll `RegisterHotKey` registrations off this thread's message queue.  Like
/// the X11 grab worker it never returns: the thread owns the registrations, so
/// it must stay alive to pump `WM_HOTKEY` and to honour rebind/pause requests.
#[cfg(target_os = "windows")]
fn win_hotkey_worker(resync_rx: crossbeam::channel::Receiver<WorkerMsg>, fire_tx: crossbeam::channel::Sender<FireEvent>) -> bool {
  use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};

  let mut registered: Vec<(i32, String)> = Vec::new();
  let mut next_id: i32 = 1;

  // Blocking wait for the first bind set (sent by init() right after spawn).
  // A `Pause` may overtake it, so keep reading until a `Binds` shows up.
  while let Ok(msg) = resync_rx.recv() {
    match msg {
      WorkerMsg::Binds(binds) => {
        win_rebind(binds, &mut registered, &mut next_id);
        break;
      }
      WorkerMsg::Pause(true) => win_release(&mut registered),
      WorkerMsg::Pause(false) => {}
    }
  }

  *ACTIVE_BACKEND.lock().unwrap() = BackendKind::WinGlobal;
  crate::log!("[hotkeys] Windows global hotkeys active (RegisterHotKey)");

  loop {
    while let Ok(msg) = resync_rx.try_recv() {
      match msg {
        WorkerMsg::Binds(binds) => win_rebind(binds, &mut registered, &mut next_id),
        WorkerMsg::Pause(true) => win_release(&mut registered),
        WorkerMsg::Pause(false) => {}
      }
    }
    // Drain any `WM_HOTKEY` messages posted to this thread's queue.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
      if msg.message == WM_HOTKEY {
        let id = msg.wParam.0 as i32;
        if let Some((_, combo)) = registered.iter().find(|(rid, _)| *rid == id) {
          // `MOD_NOREPEAT` keeps Windows from repeating a held key, so every
          // report here is a fresh press.
          let _ = fire_tx.send(FireEvent::press(combo.clone()));
        }
      }
    }
    std::thread::sleep(std::time::Duration::from_millis(10));
  }
}
// ── X11 shared helpers ─────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
const LOCK_BITS: [u16; 3] = [1 << 1, 1 << 4, 1 << 7];

/// The 8 lock-modifier grab combinations (LOCK / MOD2 / MOD5 on/off).
#[cfg(target_os = "linux")]
fn lock_variants() -> [u16; 8] {
  let mut out = [0u16; 8];
  let mut i = 0;
  for &a in &[0u16, LOCK_BITS[0]] {
    for &b in &[0u16, LOCK_BITS[1]] {
      for &c in &[0u16, LOCK_BITS[2]] {
        out[i] = a | b | c;
        i += 1;
      }
    }
  }
  out
}

/// `keycode → keysyms` straight from the server's keyboard mapping.
#[cfg(target_os = "linux")]
fn keyboard_map<Conn: x11rb::connection::RequestConnection + x11rb::connection::Connection + ?Sized>(conn: &Conn) -> Vec<Vec<u32>> {
  use x11rb::protocol::xproto::get_keyboard_mapping;
  let setup = conn.setup();
  let first = setup.min_keycode;
  let count = setup.max_keycode.checked_sub(first).map(|c| c + 1).unwrap_or(0);
  if count == 0 {
    return Vec::new();
  }
  let Ok(reply) = get_keyboard_mapping(conn, first, count) else {
    return Vec::new();
  };
  let Ok(reply) = reply.reply() else {
    return Vec::new();
  };
  let per = reply.keysyms_per_keycode.max(1) as usize;
  let mut out: Vec<Vec<u32>> = Vec::with_capacity(count as usize);
  for chunk in reply.keysyms.chunks(per) {
    out.push(chunk.to_vec());
  }
  out
}

/// Keysym → keycode via a pre-fetched keyboard map.
#[cfg(target_os = "linux")]
fn keycode_of(map: &[Vec<u32>], min_keycode: u8, keysym: u32) -> Option<u8> {
  for (i, syms) in map.iter().enumerate() {
    if syms.contains(&keysym) {
      let kc = min_keycode.checked_add(i as u8)?;
      return Some(kc);
    }
  }
  None
}

// ── X11 backend: passive root-window grabs ─────────────────────────────────

#[cfg(target_os = "linux")]
struct X11Grab {
  keycode: u8,
  base_mask: u16,
  combo: String,
}

#[cfg(target_os = "linux")]
fn keycode_for_keysym<Conn: x11rb::connection::RequestConnection + x11rb::connection::Connection + ?Sized>(conn: &Conn, keysym: u32) -> Option<u8> {
  use x11rb::protocol::xproto::get_keyboard_mapping;
  let setup = conn.setup();
  let first = setup.min_keycode;
  let count = setup.max_keycode.checked_sub(first)?.checked_add(1)?;
  let reply = get_keyboard_mapping(conn, first, count).ok()?.reply().ok()?;
  let per = reply.keysyms_per_keycode.max(1) as usize;
  for (i, ks) in reply.keysyms.iter().enumerate() {
    if *ks == keysym {
      return Some(first + (i / per) as u8);
    }
  }
  None
}

#[cfg(target_os = "linux")]
fn x11_rebind<Conn: x11rb::connection::RequestConnection + x11rb::connection::Connection + ?Sized>(conn: &Conn, root: x11rb::protocol::xproto::Window, binds: Vec<HotkeyBind>, old: &[X11Grab]) -> Vec<X11Grab> {
  use x11rb::protocol::xproto::{GrabMode, ModMask, grab_key, ungrab_key};
  for g in old {
    for v in lock_variants() {
      let _ = ungrab_key(conn, g.keycode, root, ModMask::from(g.base_mask | v));
    }
  }
  let mut grabs = Vec::new();
  for b in binds {
    let Some(kc) = keycode_for_keysym(conn, b.keysym) else {
      crate::log!("[hotkeys] no keycode for {} (keysym 0x{:x})", b.combo, b.keysym);
      continue;
    };
    for v in lock_variants() {
      let mask = ModMask::from(b.mod_mask | v);
      if let Ok(cookie) = grab_key(conn, false, root, mask, kc, GrabMode::ASYNC, GrabMode::ASYNC) {
        let _ = cookie.check();
      }
    }
    grabs.push(X11Grab { keycode: kc, base_mask: b.mod_mask, combo: b.combo });
  }
  grabs
}

#[cfg(target_os = "linux")]
fn x11_match(grabs: &[X11Grab], kp: &x11rb::protocol::xproto::KeyPressEvent) -> Option<String> {
  /// SHIFT | CONTROL | MOD1 | MOD4 — the real hotkey modifiers; LOCK/MOD2/MOD5
  /// are captured by the lock-variant grabs and ignored for matching.
  const BASE: u16 = (1 << 0) | (1 << 2) | (1 << 3) | (1 << 6);
  let state = u16::from(kp.state);
  for g in grabs {
    if g.keycode == kp.detail && (state & BASE) == g.base_mask {
      return Some(g.combo.clone());
    }
  }
  None
}

#[cfg(target_os = "linux")]
fn x11_grab_worker(resync_rx: crossbeam::channel::Receiver<WorkerMsg>, fire_tx: crossbeam::channel::Sender<FireEvent>) -> bool {
  use x11rb::connection::Connection as _X11ConnectionTrait;
  use x11rb::protocol::Event;

  let (conn, screen) = match x11rb::connect(None) {
    Ok(v) => v,
    Err(e) => {
      crate::log!("[hotkeys] X11 connect failed: {e}");
      return false;
    }
  };
  let root = conn.setup().roots[screen].root;
  *ACTIVE_BACKEND.lock().unwrap() = BackendKind::X11Grab;
  crate::log!("[hotkeys] X11 grab backend active (root 0x{root:x})");

  // Blocking wait for the first bind set (sent by init() right after spawn).
  // A `Pause` may overtake it, so keep reading until a `Binds` shows up.
  let mut grabs: Vec<X11Grab> = Vec::new();
  while let Ok(msg) = resync_rx.recv() {
    match msg {
      WorkerMsg::Binds(binds) => {
        grabs = x11_rebind(&conn, root, binds, &grabs);
        break;
      }
      WorkerMsg::Pause(true) => grabs = x11_rebind(&conn, root, Vec::new(), &grabs),
      WorkerMsg::Pause(false) => {}
    }
  }

  // The keys that are down, so the server's auto-repeat -- which arrives as
  // another press of a key that never came up -- can be told from a new one.
  let mut held = HeldKeys::default();

  loop {
    while let Ok(msg) = resync_rx.try_recv() {
      match msg {
        WorkerMsg::Binds(binds) => {
          grabs = x11_rebind(&conn, root, binds, &grabs);
          // The grabs were just re-installed, so a key that was down across the
          // change has not reported its release to the new grab.
          held.clear();
        }
        // `true` = release, `false` = re-grab the last bind set.
        WorkerMsg::Pause(true) => {
          grabs = x11_rebind(&conn, root, Vec::new(), &grabs);
          held.clear();
        }
        WorkerMsg::Pause(false) => {}
      }
    }
    while let Ok(Some(event)) = conn.poll_for_event() {
      match event {
        Event::KeyPress(kp) => {
          let repeat = held.is_repeat(kp.detail);
          if let Some(combo) = x11_match(&grabs, &kp) {
            let _ = fire_tx.send(FireEvent { combo, repeat });
          }
        }
        Event::KeyRelease(kr) => held.released(kr.detail),
        _ => {}
      }
    }
    std::thread::sleep(std::time::Duration::from_millis(10));
  }
}

// ── X11 backend: keymap polling (no grab) ──────────────────────────────────

/// One binding, resolved to a keycode so the poller needs no X requests per
/// tick beyond the keymap itself.
#[cfg(target_os = "linux")]
struct PollBind {
  combo: String,
  keycode: u8,
  /// `HotkeyBind::mod_mask` narrowed to the four real modifiers.
  base: u16,
}

/// X11 keysyms of the physical modifiers, grouped by the ModMask bit they set.
#[cfg(target_os = "linux")]
const MODIFIER_KEYSYMS: [(u16, &[u32]); 4] = [
  (1 << 0, &[0xFFE1, 0xFFE2]),                                       // Shift_L / Shift_R
  (1 << 2, &[0xFFE3, 0xFFE4]),                                       // Control_L / Control_R
  (1 << 3, &[0xFFE9, 0xFFEA, 0xFFE7, 0xFFE8]),                       // Alt_L/R, Meta_L/R
  (1 << 6, &[0xFFEB, 0xFFEC]),                                       // Super_L / Super_R
];

/// Is `keycode` currently held down according to the keymap bitmap?
///
/// `QueryKeymap` returns 32 bytes where the LSB of byte 0 is `min_keycode`.
#[cfg(target_os = "linux")]
fn key_down(keys: &[u8; 32], min_keycode: u8, keycode: u8) -> bool {
  let bit = keycode.checked_sub(min_keycode).map(|b| b as usize);
  let Some(bit) = bit else { return false };
  let (byte, off) = (bit / 8, bit % 8);
  keys.get(byte).is_some_and(|b| b & (1 << off) != 0)
}

/// The real-modifier mask implied by the keymap, combined with the in-app
/// shadow that supplies release edges GDK alone does not report here.
#[cfg(target_os = "linux")]
fn pressed_mod_mask(keys: &[u8; 32], min_keycode: u8, map: &[Vec<u32>]) -> u16 {
  let mut mask = POLL_SHADOW.with(|s| s.get()) & REAL_MODS;
  for (bit, syms) in MODIFIER_KEYSYMS {
    if mask & bit != 0 {
      continue;
    }
    if syms.iter().any(|ks| keycode_of(map, min_keycode, *ks).is_some_and(|kc| key_down(keys, min_keycode, kc))) {
      mask |= bit;
    }
  }
  mask
}

/// Poll the X server keymap and fire a combo while its key is down.
///
/// This installs no grab, so unlike the grab backend it cannot consume a click
/// GTK needed (a `DropDown` popover always stays dismissable).  The trade-off
/// is up to `poll_ms` of latency and a busy-ish poll of the X connection.
///
/// The keymap says only whether a key is down, never whether it just went
/// down, so the poller keeps the previous tick's answer per binding: the tick
/// where the answer changes is the press, and the ticks after it are the key
/// still being held.  Those are reported as repeats, which the dispatch
/// filters for every hotkey that asked to fire once.
#[cfg(target_os = "linux")]
fn x11_poll_worker(resync_rx: crossbeam::channel::Receiver<WorkerMsg>, fire_tx: crossbeam::channel::Sender<FireEvent>, poll_ms: u32) -> bool {
  use x11rb::connection::Connection as _X11ConnTrait;
  use x11rb::protocol::xproto::ConnectionExt as _;

  let (conn, _screen) = match x11rb::connect(None) {
    Ok(v) => v,
    Err(e) => {
      crate::log!("[hotkeys] X11 connect failed: {e}");
      return false;
    }
  };
  let min_keycode = conn.setup().min_keycode;
  let map = keyboard_map(&conn);
  if map.is_empty() {
    crate::log!("[hotkeys] empty X11 keyboard map");
    return false;
  }
  *ACTIVE_BACKEND.lock().unwrap() = BackendKind::X11Poll;
  crate::log!("[hotkeys] X11 poll backend active (every {poll_ms} ms, no grab)");

  let resolve = |binds: &[HotkeyBind]| -> Vec<PollBind> {
    let res: Vec<_> = binds
      .iter()
      .filter_map(|b| {
        let kc = keycode_of(&map, min_keycode, b.keysym)?;
        Some(PollBind { combo: b.combo.clone(), keycode: kc, base: b.mod_mask & REAL_MODS })
      })
      .collect();
    res
  };

  // Blocking wait for the first bind set (sent by init() right after spawn).
  // A `Pause` may overtake it, so keep reading until a `Binds` shows up.
  let mut binds: Vec<PollBind> = Vec::new();
  let mut held: Vec<bool>;
  while let Ok(msg) = resync_rx.recv() {
    match msg {
      WorkerMsg::Binds(b) => {
        binds = resolve(&b);
        break;
      }
      WorkerMsg::Pause(true) => binds = Vec::new(),
      WorkerMsg::Pause(false) => {}
    }
  }
  crate::log!("[hotkeys] poll worker got initial binds: {}", binds.len());
  held = vec![false; binds.len()];

  loop {
    while let Ok(msg) = resync_rx.try_recv() {
      match msg {
        WorkerMsg::Binds(b) => {
          binds = resolve(&b);
          held = vec![false; binds.len()];
        }
        WorkerMsg::Pause(true) => {
          binds = Vec::new();
          held = Vec::new();
        }
        // `false` = un-pause; `set_paused` always follows it with a `Binds`.
        WorkerMsg::Pause(false) => {}
      }
    }
    if binds.is_empty() {
      std::thread::sleep(std::time::Duration::from_millis(poll_ms as u64));
      continue;
    }

    let keys = conn.query_keymap().ok().and_then(|c| c.reply().ok()).map(|r| r.keys);
    if let Some(keys) = keys {
      let mods = pressed_mod_mask(&keys, min_keycode, &map);
      for (i, b) in binds.iter().enumerate() {
        let pressed = key_down(&keys, min_keycode, b.keycode) && mods == b.base;
        if pressed {
          let _ = fire_tx.send(FireEvent { combo: b.combo.clone(), repeat: held[i] });
        }
        held[i] = pressed;
      }
    }
    std::thread::sleep(std::time::Duration::from_millis(poll_ms as u64));
  }
}
// ── Capture dialog ──────────────────────────────────────────────────────────

/// Shared, exactly-once completion for a capture session.  Every exit path —
/// OK, Cancel, Escape, Return, or the window manager closing the window — goes
/// through [`CaptureDone::call`], and the first one wins.
struct CaptureDone {
  fired: Cell<bool>,
  on_done: Box<dyn Fn(Option<String>)>,
}

/// Open the modal capture dialog and return immediately.
///
/// The caller learns the combo through `on_done` instead of a return value.
/// That is the whole point: an earlier version of this function ran a nested
/// `glib::MainLoop` and returned a value, and GLib silently *discards* a
/// `g_main_loop_quit` issued before `g_main_loop_run`, so any path that closed
/// the window between `present()` and `run()` left the GTK thread blocked
/// inside a signal handler forever — the application stopped responding to all
/// input and the only recovery was destroying the window from the GTK
/// inspector.  A dialog that never blocks the loop cannot wedge it.
///
/// The backends are paused for the duration so a combo that is already bound
/// does not eat the keystroke being recorded (an X11 grab would swallow it at
/// the server level, below GTK entirely).
pub(crate) fn capture_hotkey(parent: &gtk::ApplicationWindow, on_done: impl Fn(Option<String>) + 'static) {
  use crate::ui::gtk::strings::Strings;

  // Release grabs/binds before the window appears, so nothing competes for the
  // keystrokes we are about to record.
  set_paused(true);

  // Latest capture-valid combo, and a mirror for the OK button to read.
  let current: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
  // Guards against calling `on_done` twice, and remembers the window so the
  // completion path can close it.
  let win_cell: Rc<RefCell<Option<gtk::ApplicationWindow>>> = Rc::new(RefCell::new(None));
  let done: Rc<CaptureDone> = Rc::new(CaptureDone { fired: Cell::new(false), on_done: Box::new(on_done) });

  let win = gtk::ApplicationWindow::builder().transient_for(parent).modal(true).resizable(false).title(Strings::SetHkCapTitle.get()).default_width(360).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  *win_cell.borrow_mut() = Some(win.clone());

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 8);
  vbox.set_margin_all(12);
  win.set_child(Some(&vbox));

  let hint = gtk::Label::new(Some(&Strings::SetHkCapHint.get()));
  hint.set_wrap(true);
  hint.set_xalign(0.0);
  vbox.append(&hint);

  let combo_lbl = gtk::Label::new(None);
  combo_lbl.set_markup("<b>—</b>");
  combo_lbl.set_margin_top(4);
  vbox.append(&combo_lbl);

  // One completion closure, shared by every exit path.  It carries the *final*
  // answer: `Some(combo)` to bind, `None` to cancel.  It deliberately does not
  // fall back to the last captured combo — Cancel, Escape and a window close all
  // mean "change nothing", and an earlier version resolved `None` that way, so
  // cancelling committed whatever had been captured just before.
  let finish: Rc<dyn Fn(Option<String>)> = {
    let done = done.clone();
    let win_cell = win_cell.clone();
    Rc::new(move |answer: Option<String>| {
      if done.fired.replace(true) {
        return;
      }
      set_paused(false);
      (done.on_done)(answer);
      if let Some(w) = win_cell.borrow().as_ref() {
        w.close();
      }
    })
  };

  let key_ctrl = gtk::EventControllerKey::new();
  {
    let current = current.clone();
    let combo_lbl = combo_lbl.clone();
    let finish = finish.clone();
    key_ctrl.connect_key_pressed(move |_, keyval, _code, state| {
      if keyval == gtk::gdk::Key::Escape {
        // Escape is a cancel, not a confirm: the combo shown may have been
        // typed a moment ago and then reconsidered.
        finish(None);
        return gtk::glib::Propagation::Stop;
      }
      if keyval == gtk::gdk::Key::Return || keyval == gtk::gdk::Key::KP_Enter {
        // Return confirms whatever is on screen, exactly like OK.
        finish(current.borrow().clone());
        return gtk::glib::Propagation::Stop;
      }
      if let Some(combo) = combo_from_gdk(keyval, state)
        && combo_capture_valid(&combo)
      {
        combo_lbl.set_markup(&format!("<b>{}</b>", glib_escape(&combo)));
        *current.borrow_mut() = Some(combo);
      }
      // Swallow the keystroke: it belongs to the combo being recorded, not to
      // whatever widget the dialog's default focus would otherwise activate.
      gtk::glib::Propagation::Stop
    });
  }
  win.add_controller(key_ctrl);

  let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  btn_row.set_halign(gtk::Align::End);
  let ok_btn = gtk::Button::with_label(&Strings::SetHkBtnOk.get());
  let cancel_btn = gtk::Button::with_label(&Strings::SetHkBtnCancel.get());
  btn_row.append(&ok_btn);
  btn_row.append(&cancel_btn);
  vbox.append(&btn_row);

  {
    let finish = finish.clone();
    let current = current.clone();
    ok_btn.connect_clicked(move |_| finish(current.borrow().clone()));
  }
  {
    let finish = finish.clone();
    cancel_btn.connect_clicked(move |_| finish(None));
  }
  {
    let finish = finish.clone();
    // `Proceed` destroys the window, which is what we want; the `fired` flag
    // makes this a no-op when a button already finished the capture.  A close
    // that is not preceded by a button is a cancel, so it passes `None`.
    win.connect_close_request(move |_| {
      finish(None);
      gtk::glib::Propagation::Proceed
    });
  }

  win.present();
}

/// Minimal XML-escape for combo strings shown as Pango markup.
fn glib_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

#[cfg(test)]
mod tests {
  use super::*;

  /// A per-entry operand rides along in the same string the `ACTION_CHANNEL`
  /// already carries, so the split has to survive every value shape a user can
  /// type.
  #[test]
  fn packed_action_round_trips_its_operand() {
    for (action, value) in [("toggle", ""), ("set_value", "100"), ("increase_value", "0x10"), ("decrease_value", "-1"), ("new_scan_equal", "hello world"), ("new_scan_equal", "  padded  ")] {
      let packed = encode_action(action, value, "");
      assert_eq!(decode_action(&packed), (action, value, ""), "{action:?} / {value:?}");
    }
  }

  /// A string scan's operand is the one place arbitrary text can reach the
  /// separator, so packing has to neutralise it rather than split on it.
  #[test]
  fn a_separator_in_an_operand_cannot_forge_a_field() {
    let packed = encode_action("new_scan_equal", "ab\u{1f}cd", "");
    assert_eq!(decode_action(&packed), ("new_scan_equal", "abcd", ""), "the separator must not become a field boundary");
    // Which is why the editor strips it on save too, so the RON matches what is
    // actually sent rather than quietly disagreeing with it.
    assert_eq!(sanitize_operand("a\u{1f}b"), "ab");
  }

  /// A verb with no operand must not gain a trailing separator, because the
  /// handler matches the verb by exact string.
  #[test]
  fn verb_without_operand_stays_bare() {
    assert_eq!(encode_action("freeze", "", ""), "freeze");
    assert_eq!(decode_action("freeze"), ("freeze", "", ""));
    // "Between" is the one verb with two operands, and both have to survive the
    // round trip or the upper bound would be silently dropped.
    let both = encode_action("rescan_between", "10", "20");
    assert_eq!(both, "rescan_between\u{1f}10\u{1f}20");
    assert_eq!(decode_action(&both), ("rescan_between", "10", "20"));
    // A hotkey stored before the second operand existed decodes with it empty.
    assert_eq!(decode_action("set_value\u{1f}100"), ("set_value", "100", ""));
  }

  /// Binding comparison is semantic: modifier aliases and token order are
  /// normalised, and the key is compared case-insensitively.
  ///
  /// The case-insensitive part is not a shortcut.  A GDK key event reports the
  /// keysym *after* the modifiers are applied, so pressing Ctrl+A yields `a`
  /// and Ctrl+Shift+A yields `A` — the same physical key.  A scroll-list row
  /// that asks for plain `A` therefore has to match the event that reports `a`, and
  /// the extra Shift is already distinguished by the mod mask.
  #[test]
  fn combos_compare_semantically() {
    for (a, b) in [
      ("Control+F1", "ctrl+F1"),
      ("Control+Shift+F1", "Shift+Control+F1"),
      ("Ctrl+Alt+Shift+Super+K", "Super+Shift+Alt+Ctrl+K"),
      ("Meta+A", "Super+A"),
      ("Win+A", "Super+a"),
    ] {
      assert!(combos_eq(a, b), "{a:?} should equal {b:?}");
    }
    // Different keys, or a different modifier set, must not collide.
    for (a, b) in [("Control+F1", "Control+F2"), ("Control+F1", "Shift+F1"), ("Control+A", "Control+Alt+A"), ("Control+A", "Control+B")] {
      assert!(!combos_eq(a, b), "{a:?} should not equal {b:?}");
    }
  }

  /// `canon_combo` is the storage form, so it normalises modifier aliases and
  /// order.  It deliberately keeps the key's case, which is what tells a
  /// shifted key from an unshifted one.
  #[test]
  fn canon_combo_normalises_only_the_modifiers() {
    for (a, b) in [("Control+F1", "ctrl+F1"), ("Control+Shift+F1", "Shift+Control+F1"), ("Ctrl+Alt+Shift+Super+K", "Super+Shift+Alt+Ctrl+K"), ("Win+K", "Super+K")] {
      assert_eq!(canon_combo(a), canon_combo(b), "{a:?} vs {b:?}");
    }
    assert_eq!(canon_combo("Win+A"), "Super+A");
    // Case survives canonicalisation, and an unparseable combo passes through
    // trimmed rather than being dropped.
    assert_ne!(canon_combo("A"), canon_combo("a"));
    assert_eq!(canon_combo("  Control+A  "), "Control+A");
  }

  /// A capture is only accepted when it cannot be triggered by accident, so a
  /// bare letter is rejected while a bare function key or one of the navigation
  /// keys an overlay conventionally answers to is not.
  #[test]
  fn capture_requires_a_modifier_or_an_unambiguous_bare_key() {
    assert!(combo_capture_valid("Control+F1"));
    assert!(combo_capture_valid("Shift+A"));
    assert!(combo_capture_valid("F5"), "a bare F-key is unambiguous enough");
    assert!(combo_capture_valid("Home"), "the overlay's own default has to be capturable");
    for k in ["End", "Insert", "Delete", "Page_Up", "Page_Down", "end", "page_down"] {
      assert!(combo_capture_valid(k), "{k} is a navigation key, not text");
    }
    assert!(!combo_capture_valid("A"), "a bare letter would fire while typing");
    assert!(!combo_capture_valid("1"));
    assert!(!combo_capture_valid("Space"));
    for k in ["Return", "Tab", "BackSpace"] {
      assert!(!combo_capture_valid(k), "{k} is typed");
    }
    // A modifier on its own carries no key, so it cannot be captured.
    assert!(!combo_capture_valid("Control"));
  }

  /// The verbs and their labels must stay in step: the editor writes an index
  /// into `ENTRY_ACTIONS`, so a mismatch would silently save the wrong action.
  #[test]
  fn entry_action_indices_round_trip() {
    assert_eq!(ENTRY_ACTIONS.len(), 25, "eight entry verbs, eleven rescan rows, six fresh-scan rows");
    for (i, (verb, label)) in ENTRY_ACTIONS.iter().enumerate() {
      assert_eq!(action_index(verb), i as u32, "{verb}");
      assert_eq!(&action_label(verb), &label.get(), "{verb}");
      // Every row is one distinct verb: the editor addresses them by position, so
      // two rows sharing a name would make the second unreachable.
      assert!(!ENTRY_ACTIONS[..i].iter().any(|(v, _)| v == verb), "{verb} appears twice");
    }
    // An unknown verb degrades to the first entry rather than panicking, and
    // its raw name is still shown so it is not hidden from the user.
    assert_eq!(action_index("from_the_future"), 0);
    assert_eq!(action_label("from_the_future"), "from_the_future");
  }

  /// The verb table and the scanner's dropdown models are two descriptions of the
  /// same thing — which comparisons a panel can run — and this asserts they are
  /// the *same* thing, in both directions, against the scanner's own row lookup
  /// rather than a copy of the lists.
  ///
  /// Both directions matter.  "Every offered comparison has a row" would still
  /// pass with a row for a comparison no panel offers, which can only ever be
  /// refused; "every row is offered" would still pass with a comparison no hotkey
  /// can reach, which is the gap this table exists to close.
  #[test]
  fn a_row_exists_exactly_when_a_panel_can_run_it() {
    use crate::ui::gtk::scanner::{model_row, ScanKind as K};
    use strum::IntoEnumIterator;

    // The numeric panel is the reference: it offers the most, so the table is
    // exactly its comparison list, once per scan kind.
    for is_initial in [false, true] {
      let kind = if is_initial { K::New } else { K::Rescan };
      let name = if is_initial { "new_scan" } else { "rescan" };
      for st in black_box::ScanType::iter() {
        let rows: Vec<&str> = ENTRY_ACTIONS.iter().map(|(v, _)| *v).filter(|v| scan_verb(v) == Some((kind, Some(st)))).collect();
        if model_row(st, false, is_initial).is_some() {
          assert_eq!(rows.len(), 1, "{st} is offered for a {name}, so it needs exactly one row");
          assert!(rows[0].starts_with(name), "{st}'s row is spelled {rows:?}");
        } else {
          assert!(rows.is_empty(), "{st} is not offered for a {name}, so {rows:?} would only ever be refused");
        }
      }
    }

    // A byte-array or string panel offers less, and the comparisons it lacks are
    // not absent from the table: numeric panels still need them, and a hotkey
    // aimed at a byte-array panel is refused at press time instead.  That side is
    // `scanner`'s to state, and it does — see `model_row_is_the_inverse_of_the_
    // decoder` and `aob_panels_reject_the_ordering_comparisons`, which pin down
    // both that the refusal happens and that it is a refusal rather than a
    // different row.

    // And the coverage the table exists to provide: between the two kinds, every
    // scan type is reachable from some hotkey.  No single kind covers all of
    // them — an initial scan has no previous value, so increased, decreased,
    // changed and unchanged are rescan-only, and "unknown initial value" is the
    // mirror of that.  Between the two groups, every type is covered.
    for st in black_box::ScanType::iter() {
      let reachable = [(K::New, "new_scan"), (K::Rescan, "rescan")]
        .iter()
        .any(|(kind, name)| ENTRY_ACTIONS.iter().any(|(v, _)| v.starts_with(name) && scan_verb(v) == Some((*kind, Some(st)))));
      assert!(reachable, "no hotkey runs a {st} scan");
    }
  }

  /// A held key is one press, not many.  The backends report the difference
  /// between the two, and the dispatcher has to honour it: a hotkey that fires
  /// once must not fire again while the key is down, and one that was told to
  /// repeat must.
  #[test]
  fn a_repeat_only_reaches_the_hotkeys_that_asked_for_it() {
    let (tx, rx) = crossbeam::channel::unbounded::<(u64, String)>();
    let hk = |combo: &str, fire_once: bool| black_box::EntryHotkey {
      combo: combo.into(),
      action: "toggle".into(),
      description: String::new(),
      value: String::new(),
      value2: String::new(),
      active: true,
      fire_once,
    };
    let entries = std::sync::Arc::new(parking_lot::RwLock::new(vec![black_box::ScrollEntry {
      id: 7,
      hotkeys: vec![hk("F1", true), hk("F2", false)],
      ..Default::default()
    }]));

    let prev_entries = SCROLL_ENTRIES.lock().unwrap().clone();
    let prev_action = ACTION_CHANNEL.lock().unwrap().clone();
    *SCROLL_ENTRIES.lock().unwrap() = Some(entries);
    *ACTION_CHANNEL.lock().unwrap() = Some(tx);

    assert_eq!(fire(&FireEvent::press("F1")), FireOutcome::Acted, "the press reaches the hotkey");
    assert!(rx.try_recv().is_ok(), "the press reaches the hotkey");
    assert_eq!(fire(&FireEvent::repeat("F1")), FireOutcome::Ignored, "a repeat nobody wants acts on nothing");
    assert!(rx.try_recv().is_err(), "a hotkey that fires once ignores the repeat");

    assert_eq!(fire(&FireEvent::press("F2")), FireOutcome::Acted, "the press reaches the hotkey");
    assert!(rx.try_recv().is_ok(), "the press reaches the hotkey");
    assert_eq!(fire(&FireEvent::repeat("F2")), FireOutcome::Acted, "a hotkey set to repeat fires again");
    assert!(rx.try_recv().is_ok(), "a hotkey set to repeat fires again");

    *SCROLL_ENTRIES.lock().unwrap() = prev_entries;
    *ACTION_CHANNEL.lock().unwrap() = prev_action;
  }

  /// The scan verbs have to be recognised as a group, and only as a group:
  /// `scan_verb` is what routes a verb to the scanner instead of to the entry, so
  /// a verb wrongly in or out of it either scans when it should not or refuses.
  #[test]
  fn scan_verbs_cover_the_family_and_nothing_else() {
    use crate::ui::gtk::scanner::ScanKind as K;
    // The bare verbs keep the panel's own comparison, so they carry no type.
    assert_eq!(scan_verb("rescan"), Some((K::Rescan, None)));
    assert_eq!(scan_verb("new_scan"), Some((K::New, None)));
    for (verb, kind) in [("rescan_equal", K::Rescan), ("new_scan_equal", K::New)] {
      assert_eq!(scan_verb(verb), Some((kind, Some(black_box::ScanType::Equal))), "{verb}");
    }
    for verb in ["toggle", "freeze", "unfreeze", "set_value", "increase_value", "decrease_value", "toggle_allow_increase", "enable", "disable", "disable_all", "", "next", "scan", "stop"] {
      assert_eq!(scan_verb(verb), None, "{verb:?} acts on the entry");
    }
    // Every scan verb in the table is one `scan_verb` recognises, in order.
    let family: Vec<&str> = ENTRY_ACTIONS.iter().map(|(v, _)| *v).filter(|v| scan_verb(v).is_some()).collect();
    assert_eq!(family.len(), 17, "six fresh-scan rows and eleven rescan rows");
    assert_eq!(family.first(), Some(&"new_scan"), "the entry verbs come first, then a fresh scan, then rescans");
    assert_eq!(family.last(), Some(&"rescan_changed"));
  }

  /// The Settings tab must offer the same scan rows the per-entry editor does:
  /// one per scan type, for a fresh scan and for a rescan.  `GlobalRow::all`
  /// derives them from `ENTRY_ACTIONS` rather than restating them, so what is
  /// left to check is that the derivation is the one the tab renders — no gap,
  /// no duplicate, and the non-scan functions kept alongside.
  #[test]
  fn the_settings_tab_offers_the_same_scan_rows_as_the_entry_editor() {
    let rows = GlobalRow::all();
    let scan_rows: Vec<&str> = rows.iter().filter(|r| r.scan().is_some()).map(|r| r.id()).collect();
    let from_table: Vec<&str> = ENTRY_ACTIONS.iter().map(|(v, _)| *v).filter(|v| scan_verb(v).is_some()).collect();
    assert_eq!(scan_rows, from_table, "the tab's scan rows are the editor's, in the same order");
    assert_eq!(scan_rows.len(), 17, "six fresh-scan rows and eleven rescan rows");
    assert_eq!(scan_rows.first(), Some(&"new_scan"), "the fresh scans lead; the editor lists them that way too");
    // The bare rows are still offered, with the typed ones beside them.
    for verb in ["new_scan", "new_scan_unknown", "new_scan_equal", "rescan", "rescan_equal", "rescan_between"] {
      assert!(scan_rows.contains(&verb), "{verb} has no row in the tab");
    }
    // Then the app-level functions that are not about scanning.
    let fns: Vec<&str> = rows.iter().filter_map(|r| match r {
      GlobalRow::Fn(f) => Some(f.id()),
      GlobalRow::Scan(_) => None,
    }).collect();
    assert_eq!(fns, ["stop_scan", "toggle_window", "dbg_run", "dbg_pause", "overlay_capture", "cursor_toggle", "studio_shapes_toggle"]);
    assert_eq!(rows.len(), 24, "seventeen scan rows and seven other functions");
    // Every row's id survives a round trip, so a saved binding finds its row
    // again on the next launch.
    for r in &rows {
      assert_eq!(GlobalRow::from_id(r.id()), Some(*r), "{}", r.id());
    }
    // The ids a settings file already holds for the two scan rows that used to
    // be `GlobalFn` variants still resolve — now to the scan rows, so a binding
    // made before this change keeps working.
    assert_eq!(GlobalRow::from_id("new_scan"), Some(GlobalRow::Scan("new_scan")));
    assert_eq!(GlobalRow::from_id("rescan"), Some(GlobalRow::Scan("rescan")));
    // An id nothing claims is dropped rather than inventing a row.
    assert_eq!(GlobalRow::from_id("toggle"), None, "an entry verb is not an app-level row");
    assert_eq!(GlobalRow::from_id("nonsense"), None);
  }

  /// How many operands a verb takes is read off the scan type, not written out
  /// by hand, so the editor can never offer a field the scanner ignores or hide
  /// one it needs.  Between is the only type with an upper bound.
  #[test]
  fn operand_count_follows_the_scan_type() {
    use black_box::ScanType as T;
    for (verb, st) in ENTRY_ACTIONS.iter().filter_map(|(v, _)| scan_verb(v).map(|(_, st)| (*v, st))) {
      let Some(st) = st else {
        // The bare verbs set nothing, so they must not ask the user for anything.
        assert!(!action_needs_value(verb), "{verb} sets no comparison but wants an operand");
        assert!(!action_needs_value2(verb), "{verb} sets no comparison but wants a second operand");
        continue;
      };
      assert_eq!(action_needs_value(verb), st.needs_value(), "{verb} / {st}");
      assert_eq!(action_needs_value2(verb), st.needs_value2(), "{verb} / {st}");
    }
    // The entry-side verbs that carry an operand, and the ones that do not.
    for verb in ["set_value", "increase_value", "decrease_value"] {
      assert!(action_needs_value(verb), "{verb}");
    }
    for verb in ["toggle", "freeze", "unfreeze", "toggle_allow_increase", "toggle_allow_decrease"] {
      assert!(!action_needs_value(verb), "{verb}");
    }
    // Exactly one type wants two operands, and it is the only verb that does.
    let two: Vec<&str> = ENTRY_ACTIONS.iter().map(|(v, _)| *v).filter(|v| action_needs_value2(v)).collect();
    assert_eq!(two, ["new_scan_between", "rescan_between"]);
    assert!(T::Between.needs_value2(), "between is the only two-bound type");
  }

  /// The app-level function table is persisted by id, so every id has to map
  /// back to exactly one function.
  #[test]
  fn global_function_ids_round_trip() {
    let ids: Vec<&str> = GlobalFn::ALL.iter().map(|f| f.id()).collect();
    for f in GlobalFn::ALL {
      assert_eq!(GlobalFn::from_id(f.id()), Some(f));
      assert!(!f.label().is_empty());
    }
    assert_eq!(GlobalFn::from_id("nope"), None);
    // Ids must be unique, or a settings file could not tell two rows apart.
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len());
  }

  /// A stored backend runs as itself, with the one exception that cannot work:
  /// an X11 root grab under Wayland, where the overlay holds the keyboard for as
  /// long as it is up and the grab therefore never fires.  Upgrading it is what
  /// gives the overlay a way back.
  #[test]
  fn a_stored_backend_runs_as_itself_except_the_root_grab_under_wayland() {
    assert_eq!(resolve_backend("in_app"), BackendKind::InApp);
    assert_eq!(resolve_backend("nope"), BackendKind::platform_default(), "an id nothing claims falls back to the platform default");
    #[cfg(target_os = "linux")]
    if on_wayland() {
      assert_eq!(resolve_backend("x11_grab"), BackendKind::platform_default());
      assert_ne!(resolve_backend("x11_grab"), BackendKind::X11Grab, "a root grab sees nothing while the overlay holds the keyboard");
      assert_eq!(resolve_backend("x11_poll"), BackendKind::X11Poll, "polling works under Wayland and is a deliberate choice, so it is kept");
    } else {
      assert_eq!(resolve_backend("x11_grab"), BackendKind::X11Grab, "off Wayland the grab is fine and is kept");
    }
  }

  /// A compiled-in default is a combo the user never chose, so it has to be one
  /// they could have: the capture dialog's own rule.  Only the two overlay keys
  /// have one, and both are bare navigation keys -- the overlay watches them
  /// itself while it holds the keyboard.
  #[test]
  fn only_the_two_overlay_keys_have_defaults_and_they_are_capturable() {
    let defaults = [GlobalFn::OverlayCapture, GlobalFn::CursorToggle];
    for row in GlobalRow::all() {
      let default = row.default_combo();
      let f = match row {
        GlobalRow::Fn(f) => f,
        GlobalRow::Scan(_) => {
          assert!(default.is_empty(), "{} must not be bound without asking", row.id());
          continue;
        }
      };
      if !defaults.contains(&f) {
        assert!(default.is_empty(), "{} must not be bound without asking", row.id());
        continue;
      }
      assert!(combo_capture_valid(default), "default {default} could not be typed back in");
      let (mods, key) = parse_combo(default).expect("a default has to parse");
      assert!(mods.is_empty() && is_bare_hotkey(&key), "expected a bare key nothing types, got {default}");
    }
    assert_eq!(GlobalFn::OverlayCapture.default_combo(), "Home");
    assert_eq!(GlobalFn::CursorToggle.default_combo(), "End");
  }

  /// Backend ids are persisted the same way, so `from_id` has to be lossless.
  #[test]
  fn backend_ids_round_trip() {
    for b in BackendKind::ALL {
      assert_eq!(BackendKind::from_id(b.id()), Some(b));
      assert!(!b.label().is_empty());
    }
    assert_eq!(BackendKind::from_id("nope"), None);
    let mut ids: Vec<&str> = BackendKind::ALL.iter().map(|b| b.id()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), BackendKind::ALL.len(), "backend ids must be unique");
  }

  /// Dispatch and the poller can both see a press, or neither can, and which
  /// one it is depends on the backend that is actually running.  The table is
  /// the whole rule; a mistake here is a hotkey that fires twice or not at all.
  #[test]
  fn inapp_roles_follow_the_running_backend() {
    let m = inapp_mode;
    assert_eq!(m(BackendKind::InApp, false), InAppMode { dispatch: true, shadow: false });
    assert_eq!(m(BackendKind::InApp, true), InAppMode { dispatch: true, shadow: false });
    assert_eq!(m(BackendKind::X11Poll, true), InAppMode { dispatch: true, shadow: true }, "the poller cannot see this window's keys under Wayland");
    assert_eq!(m(BackendKind::X11Poll, false), InAppMode { dispatch: false, shadow: true }, "the poller already sees the press on X11");
    assert_eq!(m(BackendKind::X11Grab, false), InAppMode { dispatch: false, shadow: false });
    #[cfg(target_os = "windows")]
    assert_eq!(m(BackendKind::WinGlobal, false), InAppMode { dispatch: false, shadow: false });
  }

  /// The overlay's table names each row by its position in `GlobalRow::all`, so
  /// the index the overlay echoes back resolves to the same row the Settings tab
  /// shows.  The two overlay-owned keys stay out -- they already travel as their
  /// own pair -- and a duplicated combo collapses to the first row, matching
  /// `fire`.
  #[test]
  fn the_overlay_table_names_rows_by_their_settings_position() {
    crate::ui::gtk::test_support::run_gtk(|| {
      OVERLAY_CONSUME.store(true, Ordering::SeqCst);
      let make = |row, combo: &str| GlobalBind { row, combo: combo.into() };
      *GLOBAL_BINDS.lock().unwrap() = vec![
        make(GlobalRow::Fn(GlobalFn::StopScan), "Control+F9"),
        make(GlobalRow::Fn(GlobalFn::DbgRun), "Control+F10"),
        make(GlobalRow::Fn(GlobalFn::OverlayCapture), "Control+F11"),
        make(GlobalRow::Scan("new_scan_equal"), "Control+F9"),
      ];
      let table = build_overlay_table();
      let all = GlobalRow::all();
      assert_eq!(table.len(), 2, "the overlay key and the duplicate combo are not published");
      assert_eq!(table[0].row as usize, all.iter().position(|r| *r == GlobalRow::Fn(GlobalFn::StopScan)).unwrap());
      assert_eq!(table[1].row as usize, all.iter().position(|r| *r == GlobalRow::Fn(GlobalFn::DbgRun)).unwrap());
      assert!(table.iter().all(|b| b.consume && b.keysym != 0));

      OVERLAY_CONSUME.store(false, Ordering::SeqCst);
      assert!(build_overlay_table().iter().all(|b| !b.consume), "the user's pass-through choice travels with every row");
      OVERLAY_CONSUME.store(true, Ordering::SeqCst);
      *GLOBAL_BINDS.lock().unwrap() = Vec::new();
    });
  }

  #[test]
  fn clearing_thread_state_drops_gtk_owners() {
    set_global_handler(|_| {});
    POLL_SHADOW.with(|s| s.set(7));
    GLOBAL_HANDLER.with(|slot| assert!(slot.borrow().is_some()));
    clear_thread_state();
    GLOBAL_HANDLER.with(|slot| assert!(slot.borrow().is_none()));
    POLL_SHADOW.with(|s| assert_eq!(s.get(), 0));
  }
}

#[cfg(all(test, target_os = "windows"))]
mod win_backend_tests {
  use super::*;
  use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey};

  /// The VK table has to cover the tokens a captured combo can actually store.
  #[test]
  fn vk_mapping_covers_common_keys() {
    assert_eq!(win_vk_for_key("A"), Some(0x41));
    assert_eq!(win_vk_for_key("Z"), Some(0x5A));
    assert_eq!(win_vk_for_key("0"), Some(0x30));
    assert_eq!(win_vk_for_key("9"), Some(0x39));
    assert_eq!(win_vk_for_key("F1"), Some(0x70));
    assert_eq!(win_vk_for_key("F12"), Some(0x7B));
    assert_eq!(win_vk_for_key("F24"), Some(0x87));
    assert_eq!(win_vk_for_key("F25"), None);
    assert_eq!(win_vk_for_key("space"), Some(0x20));
    assert_eq!(win_vk_for_key("Return"), Some(0x0D));
    assert_eq!(win_vk_for_key("escape"), Some(0x1B));
    assert_eq!(win_vk_for_key("Page_Up"), Some(0x21));
    assert_eq!(win_vk_for_key("minus"), Some(0xBD));
    assert_eq!(win_vk_for_key("NoSuchKey"), None);
  }

  #[test]
  fn register_params_decodes_modifiers() {
    let (m, vk) = win_register_params("Control+Shift+F2").unwrap();
    assert_eq!(vk, 0x71);
    assert!(m.contains(MOD_CONTROL));
    assert!(m.contains(MOD_SHIFT));
    assert!(!m.contains(MOD_ALT));
    assert!(win_register_params("Control+Nope").is_none());
    assert!(win_register_params("").is_none());
  }

  /// `RegisterHotKey` needs a live thread message queue; this exercises the same
  /// call shape `win_rebind` uses, then releases it.
  #[test]
  fn register_and_unregister_round_trips() {
    let (m, vk) = win_register_params("Control+Alt+F13").unwrap();
    let r = unsafe { RegisterHotKey(None, 0x4D55, m, vk) };
    assert!(r.is_ok(), "RegisterHotKey failed: {r:?}");
    unsafe {
      let _ = UnregisterHotKey(None, 0x4D55);
    }
  }
}
