//! The host's single publisher for the in-target overlay.
//!
//! Everything the overlay shows, and everything it asks for, leaves through
//! [`tick`]: the entry table, the telemetry snapshot, and the command ring.  One
//! function rather than one per stream, because all three share a frame and a
//! direction -- collect before publish -- and a split that got the order wrong
//! on one of them would read a handshake the other had already moved.
//!
//! # Where the rows come from
//!
//! The overlay's entry table is projected from the live scroll entries, in tree
//! order, and slot N of that table is entry N of the projection *by
//! construction*: ids and rows are pushed in one pass, so the two cannot drift.
//! They are projected here rather than handed over by the scroll list because
//! this tick runs on its own clock -- it must keep working with auto-refresh
//! off, and with a target that has died, neither of which the value refresh
//! does -- and a projection that had to be built by the caller could only be
//! built at the caller's rate.  It reads the entries through the same lock the
//! list writes and copies nothing but the two fields a row shows.
//!
//! The list's search box is honoured, so the overlay shows what the user has
//! narrowed the list to.  Indentation is not: a row here is a name, an address
//! and a checkbox, and nesting is the last thing that fits across a target.
//!
//! Both locks are taken in the same order the list itself takes them -- entries
//! first, then the filter -- so this tick cannot sit in the middle of a lock
//! order that only one of the two callers knows about.
//!
//! # Why the direction is fixed
//!
//! The overlay is a second writer to the same region, so the two must never
//! decide the same thing.  Rows, telemetry and `shown` are host-owned and written
//! here; toggles and commands are overlay-owned and only ever read here.  `shown`
//! is the one value that looks like it could go either way, and it is host-owned
//! on purpose: taking the overlay down has to be possible from outside the grab
//! -- the hotkey, and the moment the overlay is deinjected -- and only the host
//! is ever outside it.  The overlay's own dismiss key comes back through the
//! command ring as `Hide`, so the host's flag follows the user rather than the
//! other way round.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use parking_lot::RwLock;

use black_box::overlay::{DisasmLine, OverlayAction, OverlayCommand, OverlayRow, ScanState, Telemetry};
use black_box::{OverwriteMode, ScanType, ScrollEntry, VType, flatten_tree};

use crate::ui::gtk::hotkeys;
use crate::ui::gtk::scanner::{self, ScanKind};
use crate::ui::gtk::wins::set::OverlayCursorStyle;
use crate::{AppState, PS_DEAD, PS_PAUSED, WorkerTask};

/// Publish one frame of overlay state and act on what the user did in it.
///
/// `entries` is the live scroll list -- the same `Arc` its own rows read -- and
/// `filter` is that list's search box, so the overlay shows the same entries the
/// user has narrowed it to.  `values` is the cache of what the list currently
/// shows for each entry, which is what lets a row carry a value the overlay
/// would otherwise have to read the target itself to get.  Nothing is copied out
/// of `entries`: a row borrows its name and address for the length of this call.
pub(crate) fn tick(
  aps: &Arc<RwLock<AppState>>,
  entries: &Arc<RwLock<Vec<ScrollEntry>>>,
  filter: &Arc<RwLock<String>>,
  values: &Mutex<HashMap<u64, String>>,
) {
  // Collected before anything is published, and before the row lock is taken:
  // the toggles are indexed against the table this tick is about to write, and
  // reading them first is what keeps the host from diffing against its own
  // fresh output and reporting the user's click back to them.
  let toggles = black_box::overlay::collect().unwrap_or_default();
  let commands = black_box::overlay::commands().unwrap_or_default();
  // Published with the rest of what the overlay draws from.  The tick is what
  // keeps the region in step with the settings, which can change at any time;
  // the moments a tick cannot reach -- the overlay coming up, a settings
  // handler firing -- publish for themselves.
  push_appearance(aps);
  // The studio's gate travels with the rest of what the overlay draws from: a
  // document published while nothing was injected must start drawing as soon as
  // the region exists, and a toggle must survive an overlay that came up later.
  push_studio_gate(aps);

  // The read locks are held across the projection *and* the publish, because a
  // row borrows its name and address rather than copying them.  The toggles
  // below only need the ids, and the entry writes they ask for happen on the
  // list's own thread when it drains the action channel.
  let ids = {
    let entries = entries.read();
    let filter = filter.read();
    let values = values.lock().unwrap();
    // The type label has one owner -- the type's own name, so it is formatted
    // here rather than in the overlay, which cannot see the types.  Held for the
    // projection's lifetime because a row borrows it, and built from every entry
    // rather than only the filtered ones so the index a row borrows by stays the
    // entry's own.
    let types: Vec<String> = entries.iter().map(|e| e.typ.to_string()).collect();
    let (ids, rows) = project(&entries, &filter, &types, &values);
    let _ = black_box::overlay::publish(&rows);
    ids
  };

  // Filed by id rather than by position: a row can be reordered or removed
  // between the overlay filing the request and this reading it, and the id
  // survives that where the slot number does not.
  //
  // `freeze` / `unfreeze` steer activation in a direction rather than flipping
  // it -- what a checkbox means -- and they travel over the list's own action
  // channel because the list's handler is the whole job: it runs a script's
  // ENABLE/DISABLE section, freezes a value entry at the value the list is
  // showing, updates that row's checkbox in place and persists.  Writing
  // `entry.enabled` here instead would do none of that, and for a value entry
  // it would not even touch the field the list's checkbox reflects.
  for (slot, active) in toggles {
    let Some(&id) = ids.get(slot) else { continue };
    // Bound rather than chained: the channel guard has to outlive `tx`, and
    // chaining `.lock().unwrap().as_ref()` borrows from a temporary that dies
    // at the end of the statement.
    let actions = crate::ui::gtk::scroll::ACTION_CHANNEL.lock().unwrap();
    let Some(tx) = actions.as_ref() else {
      crate::log!("[overlay] toggle ignored (the scroll list is not up)");
      continue;
    };
    let action = if active { "freeze" } else { "unfreeze" };
    if tx.send((id, action.into())).is_err() {
      crate::log!("[overlay] toggle could not be sent");
    }
  }

  for command in &commands {
    dispatch(aps, &ids, command);
  }

  // Assembled after the commands have run, so a pause or a scan start filed this
  // tick is already reflected in the telemetry the overlay draws from -- the
  // buttons would otherwise lag a frame behind the state they changed.
  let frame = snapshot(aps);
  let _ = black_box::overlay::publish_telemetry(&frame.telemetry());
}

/// The overlay's entry table: the ids the toggles come back as, and the rows
/// they pair with, in the same order.
///
/// One pass, so slot N of the table is entry N of the projection by
/// construction -- the overlay hands back slot numbers, and two lists built
/// separately could disagree about which entry a slot means.
///
/// `types` and `values` are indexed and keyed by the same entry as `entries`:
/// the types are formatted from every entry so a row can borrow by the entry's
/// own index, and `values` is the host's cache of what the list currently shows
/// for each id, filled by the value refresh.  An entry the refresh has not
/// reached yet has no value in it, which is exactly what the overlay should show.
fn project<'a>(entries: &'a [ScrollEntry], filter: &str, types: &'a [String], values: &'a HashMap<u64, String>) -> (Vec<u64>, Vec<OverlayRow<'a>>) {
  let lower = filter.to_lowercase();
  let mut ids = Vec::with_capacity(entries.len());
  let mut rows = Vec::with_capacity(entries.len());
  for (index, _depth) in flatten_tree(entries) {
    let entry = &entries[index];
    if !lower.is_empty() && !entry.name.to_lowercase().contains(&lower) {
      continue;
    }
    ids.push(entry.id);
    // A script is a name and a type and nothing to point at: it has no address
    // to read and no value to write, and an address under it would be a number
    // the row's own type says cannot exist.  The list already hides it, and
    // this is the same rule so the two agree.
    let is_script = entry.typ == VType::Script;
    let address = if is_script { "" } else { entry.address.as_deref().unwrap_or("") };
    // The value the list is showing right now: the frozen value for an entry
    // that has one, and the last live read for everything else.  Both come from
    // the same place the list reads them from, so the overlay shows what the
    // user sees rather than a second opinion about it.  A script is checked
    // first because the list draws no value area for one at all (row.rs skips
    // the whole block) -- a script row is a name, a type and a checkbox, and
    // anything read for it is not something the list shows either.
    let value = if is_script {
      ""
    } else if entry.overwrite != OverwriteMode::None {
      entry.value.as_deref().unwrap_or("")
    } else {
      values.get(&entry.id).map(String::as_str).unwrap_or("")
    };
    // The list draws an activation checkbox wherever the type is real and the
    // entry is not marked read-only, and the overlay offers one in exactly the
    // same places: a box where the list has none would be a control over state
    // nothing displays, and a missing box where the list has one would put
    // activation out of reach mid-target.
    let enabled = entry.typ != VType::None && !entry.readonly;
    // Writable where the list gives a row a value to change: not a script and
    // not a type with no value in it, and an address to write the new value
    // back to.  A `readonly` entry stays read-only here even though the list's
    // own value field is not gated on it -- the field the user ticked in the
    // dialog says what the entry is, and the overlay would otherwise be a
    // second way to change something they marked not to be changed.
    let writable = !entry.readonly && !is_script && entry.typ != VType::None && !address.trim().is_empty();
    // What the list's own checkbox shows, read the way its flags-notify mirror
    // reads it: the entry's own active flag for a script (a typeless row
    // carries its flag the same way), and the freeze state for everything
    // else.  Publishing `entry.enabled` across the board would leave a frozen
    // value row unchecked here while Muramasa itself shows it frozen.
    let active = if entry.typ == VType::Script || entry.typ == VType::None {
      entry.enabled
    } else {
      entry.overwrite != OverwriteMode::None
    };
    rows.push(OverlayRow {
      name: entry.name.as_str(),
      desc: address,
      typ: if entry.typ == VType::None { "" } else { types.get(index).map(String::as_str).unwrap_or("") },
      value,
      enabled,
      writable,
      active,
    });
  }
  (ids, rows)
}

/// Which control the overlay just acted on, for a press the host is likely to
/// hear as well.
///
/// The kind is part of the note because the two overlay keys are separate rows:
/// a `Home` press must not excuse an `End` press that arrives moments later, or
/// one toggle would be swallowed for the other's benefit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayAct {
  Shown,
  Cursor,
}

/// What the overlay itself last acted on, and when.
///
/// One press of an overlay key can reach the host twice.  Once as the host's
/// hotkey, and once as the command the overlay files when it watches the same
/// key itself: polling the keymap sees the key whether or not the overlay has
/// it, where a root grab does not.  Both reports are the same press, and acting
/// on both would undo the first.  They carry no shared sequence number, so how
/// close together they arrive is what identifies them.
///
/// Armed only by the overlay's own report, never by the host's own action.  A
/// note the host wrote about its own work would have nothing to pair with -- the
/// host acting and the overlay reporting the same press is already handled,
/// because the overlay checks the state and finds nothing left to do -- and it
/// would sit there until it expired, swallowing the next real press.  That was
/// the extra press the toggle key used to cost.
static LAST_CHANGE: Mutex<Option<(Instant, OverlayAct)>> = Mutex::new(None);

/// How far apart the two reports of one press can arrive.
///
/// Neither report is immediate.  The overlay's has to wait for the target's
/// next frame before it can file the command, and the host has to come round
/// on the overlay tick's clock to read it; the hotkey's has to wait for the
/// backend to notice the key -- up to a whole poll interval -- and then for
/// the fire bridge to carry it over.  The window is therefore wider than the
/// sum of those latencies rather than merely wider than the gap between the
/// two reports, which is what it actually has to cover: whichever report is
/// read second has to still find the note the first one left.
///
/// It is deliberately *not* used to tell one press from the next -- a person can
/// press twice inside it, and did, which is why the guard is spent on the first
/// read rather than held for the window.
const SAME_PRESS: Duration = Duration::from_millis(250);

/// Record that the overlay just acted on `act`, on its own initiative.
///
/// Called only from the overlay's own commands, so the note always has a twin to
/// answer for: the host's report of the very same press.
fn note_change(act: OverlayAct) {
  *LAST_CHANGE.lock().unwrap() = Some((Instant::now(), act));
}

/// Whether the overlay acted on `act` within the last [`SAME_PRESS`], consuming
/// the note if so.
///
/// Consuming it is what keeps a *later* press from being swallowed.  The window
/// exists to absorb the twin of one press, and it can only excuse one follow-up:
/// a deliberate second press arriving a tenth of a second after the first is a
/// real key the user means, and a guard that stayed set for its whole 250 ms
/// would eat it.  Clearing on the read means the second report is absorbed and
/// the third is not — which is the count the two mechanisms actually produce per
/// press.  A note for the *other* key is left alone: it still has its own twin
/// to absorb.
fn take_changed_just_now(act: OverlayAct) -> bool {
  let mut guard = LAST_CHANGE.lock().unwrap();
  match *guard {
    // Spent either way.  A note that has expired says nothing about the press in
    // front of us, and leaving it behind would keep the mutex holding a stale
    // instant for the rest of the session.
    Some((t, _)) if t.elapsed() >= SAME_PRESS => {
      *guard = None;
      false
    }
    Some((_, noted)) if noted == act => {
      *guard = None;
      true
    }
    _ => false,
  }
}

/// Publish the two hotkeys the overlay watches for itself, each as
/// `(keysym, modifier mask)`.
///
/// The overlay cannot learn the host's hotkeys from the host's grab: while it is
/// up it holds the keyboard actively, so the host's passive grab never fires.
/// It reads these keys from the shared region instead, which is what makes a
/// rebind take effect without re-injecting anything.  The mask is published with
/// the keysym because the overlay withholds a key only on an exact match.  A
/// missing region means nothing is injected yet; the write is simply retried
/// when the binds next change or the overlay is next shown.
pub(crate) fn push_keys(dismiss: (u32, u32), cursor: (u32, u32)) {
  if let Err(e) = black_box::overlay::set_dismiss_hotkey(dismiss.0, dismiss.1) {
    crate::log!("[overlay] dismiss key not published: {e}");
  }
  if let Err(e) = black_box::overlay::set_cursor_hotkey(cursor.0, cursor.1) {
    crate::log!("[overlay] cursor key not published: {e}");
  }
}

/// Publish the app-level hotkey table the overlay watches for itself.
///
/// While the overlay is injected it is the only half inside the target's input
/// path, so it is the source that still sees a press when the target's Xwayland
/// never receives it -- a gamescope window on its own display, or simply the
/// overlay's own active grab.  The rows are already-resolved keysyms and masks,
/// so this is safe from any thread.  A missing region means nothing is injected;
/// the write is retried when the binds next change or the overlay is next shown.
pub(crate) fn push_hotkeys(binds: &[black_box::overlay::OverlayHotkeyBind]) {
  if let Err(e) = black_box::overlay::set_hotkeys(binds) {
    crate::log!("[overlay] hotkey table not published: {e}");
  }
}

/// Publish the studio's compiled shapes and its visibility gate.
///
/// The one owner of "what the target draws from the studio": the studio window
/// on an edit, [`tick`] on a setting change, and the toggle itself all come
/// through here, so a document and the gate that shows it are always written
/// from the same state at the same moment.  `shapes` is `None` for the callers
/// that have not changed the document and only need the gate republished.
pub(crate) fn push_studio(aps: &Arc<RwLock<AppState>>, shapes: Option<&[black_box::studio::OverlayShape]>) {
  let enabled = aps.read().set.studio_show_in_target;
  let published = match shapes {
    Some(shapes) => black_box::overlay::publish_studio(shapes, enabled),
    None => black_box::overlay::set_studio_enabled(enabled),
  };
  // No region means nothing is injected, which is the normal case at startup and
  // after a detach; the next publish tries again, so there is nothing to report.
  let _ = published;
}

/// Republish the studio's gate only, for the paths that do not hold a document.
pub(crate) fn push_studio_gate(aps: &Arc<RwLock<AppState>>) {
  push_studio(aps, None);
}

/// Flip whether the studio draws its shapes in the target.
pub(crate) fn toggle_studio_show(aps: &Arc<RwLock<AppState>>) -> bool {
  let next = !aps.read().set.studio_show_in_target;
  set_studio_show(aps, next);
  next
}

/// Write the studio's show-in-target gate and publish it.
///
/// The one owner of that write: the studio's switch, the hotkey and any settings
/// control all come through here, so the config, the widget and the region
/// cannot disagree about whether the target should draw the document.
pub(crate) fn set_studio_show(aps: &Arc<RwLock<AppState>>, on: bool) {
  aps.write().set.studio_show_in_target = on;
  let _ = aps.read().set.export();
  push_studio_gate(aps);
}

/// Publish the overlay's appearance: how opaque its panel is, and which colour
/// theme it is drawn in.
///
/// Both come from the settings, and both are published here rather than being
/// read by the overlay out of the host's config, because the overlay cannot see
/// the host's config -- the region is the only thing the two halves share, and
/// it is also the only channel that works with the target's graphics stack
/// already up.
///
/// Published from [`tick`] as well as on a settings change, so a region that
/// appeared with a re-inject is never left on the built-in default, and a
/// change made while nothing is injected is not lost.  A missing region is the
/// normal case with the overlay down, which is why its error is dropped rather
/// than logged: the next tick tries again.
pub(crate) fn push_appearance(aps: &Arc<RwLock<AppState>>) {
  let (opacity, theme, draw_cursor, cursor_style) = {
    let aps = aps.read();
    (aps.set.overlay_opacity, aps.set.overlay_theme, aps.set.overlay_draw_cursor, aps.set.overlay_cursor_style)
  };
  // Percent here, per-mille on the wire, and clamped to the overlay's own
  // floor: a hand-edited config can hold anything, and a panel the user cannot
  // see is a panel they think broke.
  let floor = black_box::overlay::OVERLAY_OPACITY_MIN as f64 / 10.0;
  let opacity_permille = (opacity.clamp(floor, 100.0) * 10.0).round() as u32;
  let appearance = black_box::overlay::Appearance { opacity_permille, theme: theme.id(), draw_cursor, cursor_style: cursor_style.id() };
  let _ = black_box::overlay::set_appearance(appearance);
}

/// Show the overlay, or hide it, returning the state now wanted.
///
/// This is the overlay hotkey's toggle, and it is deliberately not a host-side
/// flag: the overlay's on-screen state *is* its claim on the pointer and
/// keyboard, so writing `shown` here both brings the mini-GUI up and hands it the
/// input.  Reading it back first is what lets one key do both.
///
/// A toggle that arrives hard on the heels of a change is the same press by the
/// other path -- the overlay files its own `Hide` for a key it can see -- and is
/// reported rather than applied, or the two would undo each other.
///
/// The guard is armed by the overlay's own report, never by this function: the
/// note means "the overlay already acted for a press the host is about to hear
/// too", which is a fact only the overlay knows.  Arming it here as well is what
/// used to eat the next press, because the host acts first and its own note then
/// sat unread for the whole window.
pub(crate) fn toggle_shown(aps: &Arc<RwLock<AppState>>) -> Result<bool, String> {
  apply_toggle(aps, false)
}

/// The hotkey's toggle: the same toggle, with the cross-path guard on.
///
/// One press of the toggle key reaches the host twice: once as the global
/// hotkey, and once as the `Show` / `Hide` the overlay files for the same key
/// when it can see it.  Both reports are the same press, and acting on both
/// would put the overlay away and immediately bring it back -- which is what
/// made the toggle cost two presses to bring the overlay up.
///
/// The menu's own toggle is a click, not a press, and there is no second report
/// of a click to reconcile with, so it goes through [`toggle_shown`] instead.
pub(crate) fn toggle_shown_from_hotkey(aps: &Arc<RwLock<AppState>>) -> Result<bool, String> {
  apply_toggle(aps, true)
}

/// The one implementation of the toggle, for both of its callers.
///
/// `guarded` says whether the cross-path guard applies.  It does for the
/// hotkey, whose press the overlay may also have seen; it does not for a
/// click, which nothing else reports.
fn apply_toggle(aps: &Arc<RwLock<AppState>>, guarded: bool) -> Result<bool, String> {
  if guarded && take_changed_just_now(OverlayAct::Shown) {
    // The overlay already acted for this press, so the state it left behind is
    // the answer.  Toggling from it would undo what it just did.
    let shown = black_box::overlay::is_shown();
    crate::log!("[overlay] toggle not applied (the overlay already acted for this press): shown={shown}");
    return Ok(shown);
  }
  let cur = black_box::overlay::is_shown();
  if !cur {
    crate::ui::gtk::hotkeys::sync_overlay_keys();
    push_appearance(aps);
    let _ = black_box::overlay::show();
    crate::log!("[overlay] shown by the host");
    Ok(true)
  } else {
    let _ = black_box::overlay::hide();
    crate::log!("[overlay] hidden by the host");
    Ok(false)
  }
}

/// Flip whether the overlay draws the pointer, and publish it.
///
/// The setting's owner is the config, so this writes there and republishes --
/// the same two steps the Overlay settings tab takes, which is what keeps the
/// hotkey and the tab from disagreeing.  Returns the state now set, which is the
/// opposite of what it was.
///
/// The cross-path guard applies here for the same reason it does to
/// [`toggle_shown`]: the overlay watches the same key while it holds the
/// keyboard, and files its own `SetCursor` for the press the host may also hear.
/// The overlay sends an absolute value, but this half flips relative to the
/// config the overlay's command may already have written, so both reports
/// landing would put the pointer straight back where it started.
pub(crate) fn toggle_cursor(aps: &Arc<RwLock<AppState>>) -> bool {
  if take_changed_just_now(OverlayAct::Cursor) {
    let on = black_box::overlay::appearance().draw_cursor;
    crate::log!("[overlay] cursor toggle not applied (the overlay already acted for this press): on={on}");
    return on;
  }
  let next = {
    let mut aps = aps.write();
    aps.set.overlay_draw_cursor = !aps.set.overlay_draw_cursor;
    aps.set.overlay_draw_cursor
  };
  let _ = aps.read().set.export();
  push_appearance(aps);
  next
}

/// Act on one command the overlay filed.
///
/// `ids` is the slot-to-entry map for the table just published, so a command
/// that names a slot -- an edit to one entry's value -- can be resolved back to
/// the entry it means even if the list moved between the overlay rendering it
/// and this reading it.
///
/// Every branch is best-effort: the overlay already consumed the command, so
/// there is nothing to retry and the user's own panel is where a refusal shows
/// up.  A command that cannot be acted on is logged rather than reported, for
/// the same reason the hotkey path logs its refusals -- it is not worth
/// interrupting the user over.
fn dispatch(aps: &Arc<RwLock<AppState>>, ids: &[u64], command: &OverlayCommand) {
  let Some(action) = command.action() else {
    return;
  };
  match action {
    OverlayAction::Hide => {
      // Noted only when it actually put the overlay away: this is the overlay's
      // report of the toggle press, and the guard above needs to see it.
      let was_shown = black_box::overlay::is_shown();
      match black_box::overlay::hide() {
        Ok(()) => {
          if was_shown {
            note_change(OverlayAct::Shown);
          }
        }
        Err(e) => crate::log!("[overlay] hide ignored: {e}"),
      }
    }
    OverlayAction::Show => {
      // The same note as the hide above, and for the same reason.  The overlay
      // files this when it is *down* and the toggle key reaches it through its
      // passive grab -- which is exactly the press the host's hotkey is about to
      // hear as well.  Arming the guard only on the hide left this half
      // unguarded, and the host's hotkey then toggled the overlay straight back
      // down: the overlay took two presses to come up.
      let was_shown = black_box::overlay::is_shown();
      match black_box::overlay::show() {
        Ok(()) => {
          if !was_shown {
            note_change(OverlayAct::Shown);
          }
        }
        Err(e) => crate::log!("[overlay] show ignored: {e}"),
      }
    }
    OverlayAction::Pause | OverlayAction::Resume | OverlayAction::StepIn | OverlayAction::StepOver | OverlayAction::StepOut => {
      let task = match action {
        OverlayAction::Pause => WorkerTask::Pause,
        OverlayAction::Resume => WorkerTask::Resume,
        OverlayAction::StepIn => WorkerTask::StepIn(None),
        OverlayAction::StepOver => WorkerTask::StepOver(None),
        _ => WorkerTask::StepOut(None),
      };
      if let Err(e) = aps.read().tsk.ch.0.send(task) {
        crate::log!("[overlay] {action:?} could not be sent: {e}");
      }
    }
    OverlayAction::ScanNew | OverlayAction::ScanRescan => {
      // The overlay echoes its pickers back explicitly: `arg0` is the
      // comparison and `arg1` the value type, with the two values in the text
      // fields.  Zero is a real comparison (`Unknown`) and a real value type
      // (`Bit8`), so there is no "keep the panel's" value here -- what the user
      // chose is what the scan runs with.
      let kind = if action == OverlayAction::ScanNew { ScanKind::New } else { ScanKind::Rescan };
      let label = if action == OverlayAction::ScanNew { "new scan" } else { "rescan" };
      let st = ScanType::from_u32(command.arg0);
      let Some(vt) = VType::from_repr(command.arg1 as usize) else {
        crate::log!("[overlay] {label} ignored (unknown value type {})", command.arg1);
        return;
      };
      if !scanner::run_scan_hotkey_at(kind, Some(st), Some(vt), Some(&command.text), Some(&command.text2)) {
        crate::log!("[overlay] {label} ignored (no scanner panel, or it cannot offer that scan)");
      }
    }
    OverlayAction::ScanStop => {
      if !scanner::stop_scan_hotkey() {
        crate::log!("[overlay] stop scan ignored (no scan running)");
      }
    }
    OverlayAction::ScanReset => {
      if !scanner::reset_scan_hotkey() {
        crate::log!("[overlay] scan reset ignored (no results, or a scan is running)");
      }
    }
    OverlayAction::Terminate | OverlayAction::Restart => {
      // End-of-session commands.  Both funnel through the worker, which owns the
      // debugger handle and the attach/detach lifecycle -- the overlay lives
      // inside the target and dies with it, so all it can do is ask.
      let task = if action == OverlayAction::Terminate { WorkerTask::Terminate } else { WorkerTask::Restart };
      if let Err(e) = aps.read().tsk.ch.0.send(task) {
        crate::log!("[overlay] {action:?} could not be sent: {e}");
      }
    }
    OverlayAction::SetValue => {
      // Handed to the same action the list's own editor writes, so a value
      // typed into the overlay is parsed, chased through a pointer, written,
      // read back and persisted by the one place that does all of that.  The
      // overlay cannot name a slot it was not given, and an empty value is
      // "nothing to write" rather than "clear this row".
      let value = command.text.trim();
      if value.is_empty() {
        return;
      }
      let Some(&id) = ids.get(command.arg0 as usize) else {
        crate::log!("[overlay] value write ignored (slot {} is not a published row)", command.arg0);
        return;
      };
      // Bound rather than chained: the channel guard has to outlive `tx`, and
      // chaining `.lock().unwrap().as_ref()` borrows from a temporary that dies
      // at the end of the statement.
      let actions = crate::ui::gtk::scroll::ACTION_CHANNEL.lock().unwrap();
      let Some(tx) = actions.as_ref() else {
        crate::log!("[overlay] value write ignored (the scroll list is not up)");
        return;
      };
      if tx.send((id, format!("setval:{value}"))).is_err() {
        crate::log!("[overlay] value write could not be sent");
      } else {
        // Logged because the write itself is reported by the list's own
        // handler, not from here: what this line pins down is that the overlay
        // asked, and which entry it named -- the one thing that cannot be
        // recovered from the write's own log line if that write is the thing
        // that took the target down.
        crate::log!("[overlay] value write requested (slot {} → entry {id}, value {value:?})", command.arg0);
      }
    }
    OverlayAction::SetCursor => {
      // The settings tab and the overlay's toolbar are two views of one value,
      // so the toolbar's edit lands in the same place the tab writes: the
      // config, then the shared region.  Without the persist step the change
      // would look right until the next attach and then revert, which is
      // exactly the surprise the settings tab exists to avoid.
      let changed = {
        let mut set = aps.write();
        let on = command.arg1 != 0;
        let style = OverlayCursorStyle::from_id(command.arg0);
        let changed = set.set.overlay_draw_cursor != on || style.is_some_and(|s| set.set.overlay_cursor_style != s);
        set.set.overlay_draw_cursor = on;
        if let Some(style) = style {
          set.set.overlay_cursor_style = style;
        }
        changed
      };
      if !changed {
        return;
      }
      let _ = aps.read().set.export();
      push_appearance(aps);
      // Noted so the host's report of this same press answers with the state
      // instead of flipping it straight back.  Only a real change is noted: a
      // command that asked for what is already set has no twin to absorb, and a
      // note for it would swallow the next press.
      note_change(OverlayAct::Cursor);
      // No widget refresh here: the settings window is modal and built fresh
      // from the config each time it opens, so it cannot be on screen while the
      // overlay's toolbar is being clicked -- the next open reads the value this
      // just wrote.
    }
    OverlayAction::Hotkey => {
      // The row index is the overlay echoing the host's own table back, so the
      // host resolves it against the list it published rather than trusting a
      // name it cannot check.  A row that is no longer in the list is dropped:
      // the overlay's table can lag one bind change, and firing whatever now
      // occupies that index would run a function the user never pressed for.
      let Some(row) = hotkeys::GlobalRow::all().get(command.arg0 as usize).copied() else {
        crate::log!("[overlay] hotkey row {} is not one this build knows", command.arg0);
        return;
      };
      hotkeys::dispatch_row(row);
    }
  }
}

/// Read the host's own state into the block the overlay draws from.
///
/// One owned `String` per tick for the status line, plus a copy of whatever
/// disassembly page the debug listing has loaded.  Nothing else: the scan value
/// is borrowed from the scanner.  The tick runs at the scroll list's refresh
/// rate rather than per frame, so even that is off the hot path -- and the
/// disassembly rows are already built by the listing, so this only reads them
/// back.
fn snapshot(aps: &Arc<RwLock<AppState>>) -> Snapshot {
  let (attached, paused, status) = {
    let aps = aps.read();
    let state = aps.process_status.load(Ordering::Relaxed);
    // `proc_info` is set at attach and cleared at detach, but a stale one can
    // outlive the process, so the status word is what decides whether the
    // overlay's buttons may do anything.
    let live = aps.proc_info.as_ref().filter(|p| p.id > 0);
    let attached = live.is_some() && state != PS_DEAD;
    let status = live.map_or_else(|| "No process".to_string(), |p| format!("{} ({})", p.name, p.id));
    (attached, state == PS_PAUSED, status)
  };

  let scan = scanner::scan_status();
  let scan_state = match &scan {
    Some(s) if s.running => ScanState::Running,
    Some(_) => ScanState::Done,
    None => ScanState::Idle,
  };
  // The pickers live in the overlay, but every rule behind them comes from the
  // panel here: the comparison masks are the panel's own models, the operand
  // masks the comparisons' own properties, and the names the labels the main
  // window draws.
  let (scan_panel, comparison, vtype, types_numeric, types_aob, needs_value, needs_value2, vtypes, byte_types) = match &scan {
    Some(s) => (true, s.comparison.to_u32(), s.vtype as u32, s.types_numeric, s.types_aob, s.needs_value, s.needs_value2, s.vtypes, s.byte_types),
    None => (false, 0, 0, 0, 0, 0, 0, 0, 0),
  };
  let (scan_type_names, scan_vtype_names) = scanner::scan_names();

  Snapshot {
    attached,
    paused,
    status,
    scan_state,
    // No panel at all reads the same as a panel with no results: either way a
    // new scan is available, which is all the overlay makes of this.
    scan_initial: scan.as_ref().is_none_or(|s| s.initial),
    progress: scan.as_ref().map_or(0.0, |s| s.progress as f64),
    results: scan.as_ref().map_or(0, |s| s.results),
    scan_value: scan.map(|s| s.value).unwrap_or_default(),
    disasm: disasm_rows(),
    scan_panel,
    scan_comparison: comparison,
    scan_vtype: vtype,
    types_numeric,
    types_aob,
    needs_value,
    needs_value2,
    vtypes,
    byte_types,
    scan_type_names,
    scan_vtype_names,
  }
}

/// The block's owned storage, kept in one place so the borrows the protocol
/// layer needs outlive the call.
struct Snapshot {
  attached: bool,
  paused: bool,
  status: String,
  scan_state: ScanState,
  scan_initial: bool,
  progress: f64,
  results: u64,
  scan_value: String,
  disasm: Vec<DisasmLine>,
  scan_panel: bool,
  scan_comparison: u32,
  scan_vtype: u32,
  types_numeric: u32,
  types_aob: u32,
  needs_value: u32,
  needs_value2: u32,
  vtypes: u32,
  byte_types: u32,
  scan_type_names: &'static [String],
  scan_vtype_names: &'static [String],
}

impl Snapshot {
  /// Borrow the block in the shape the protocol layer wants.
  fn telemetry(&self) -> Telemetry<'_> {
    Telemetry {
      attached: self.attached,
      paused: self.paused,
      status: &self.status,
      scan_state: self.scan_state,
      scan_kind: self.scan_comparison,
      scan_vtype: self.scan_vtype,
      scan_initial: self.scan_initial,
      progress: self.progress,
      results: self.results,
      scan_value: &self.scan_value,
      disasm: &self.disasm,
      scan_panel: self.scan_panel,
      scan_types_numeric: self.types_numeric,
      scan_types_aob: self.types_aob,
      scan_needs_value: self.needs_value,
      scan_needs_value2: self.needs_value2,
      scan_vtypes: self.vtypes,
      scan_byte_types: self.byte_types,
      scan_type_names: self.scan_type_names,
      scan_vtype_names: self.scan_vtype_names,
    }
  }
}

/// The disassembly rows the overlay lays out.
///
/// These come from the debug listing itself rather than a fetch of the overlay's
/// own, so the tab shows the page the debugger is on: the loader deposits what
/// it decoded in the debug module as it decodes it, in plain text, and this
/// reads that back.  Empty until the listing has decoded a page, which the tab
/// shows as "No disassembly" rather than an invented listing.
fn disasm_rows() -> Vec<DisasmLine> {
  crate::ui::gtk::dbg::overlay_disasm_rows()
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The cross-path guard is one global, so the tests that read and write it
  /// have to take turns: a test harness runs them in parallel, and one test's
  /// drain would otherwise spend another's note.
  static GUARD_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

  /// One press can be reported twice -- by the host's own listener, which sees
  /// the key whether or not the overlay holds the keyboard, and by the overlay
  /// itself.  The second report has to be answered with the state rather than
  /// applied, or the two would undo each other.
  #[test]
  fn a_second_report_of_the_same_press_is_not_toggled() {
    let _lock = GUARD_TEST_LOCK.lock().unwrap();
    // Another test in this module arms the same global; drain anything it left
    // so this test starts from a known state.
    let _ = take_changed_just_now(OverlayAct::Shown);
    note_change(OverlayAct::Shown);
    // A test process has no overlay region, so a real toggle would fail rather
    // than answer: an `Ok` here is the guard at work.
    assert_eq!(toggle_shown_from_hotkey(&Arc::new(RwLock::new(AppState::default()))), Ok(false), "the guard reports the state instead of applying a second toggle");
  }

  /// A click on the menu's own toggle is a press of its own, and nothing else
  /// reports it, so the guard must not stand in its way -- nor be spent by it.
  #[test]
  fn a_menu_toggle_is_not_guarded() {
    let _lock = GUARD_TEST_LOCK.lock().unwrap();
    let _ = take_changed_just_now(OverlayAct::Shown);
    note_change(OverlayAct::Shown);
    assert_eq!(toggle_shown(&Arc::new(RwLock::new(AppState::default()))), Ok(true), "the menu's toggle is applied even with the guard armed");
    assert!(take_changed_just_now(OverlayAct::Shown), "the menu's toggle leaves the guard alone for the hotkey's own press");
  }

  /// The guard absorbs the twin of one press, not the next press.  It used to be
  /// a plain time window that the host re-armed with a note about its own work,
  /// so a deliberate second press arriving inside the window was answered with
  /// the state and never applied -- the toggle key cost two presses to use.
  #[test]
  fn the_guard_is_spent_after_one_report() {
    let _lock = GUARD_TEST_LOCK.lock().unwrap();
    // Another test in this module arms the same global; drain anything it left
    // so this test starts from a known state.
    let _ = take_changed_just_now(OverlayAct::Shown);
    note_change(OverlayAct::Shown);
    assert!(take_changed_just_now(OverlayAct::Shown), "the overlay's own report is the twin the host is about to hear");
    assert!(!take_changed_just_now(OverlayAct::Shown), "the guard can excuse one follow-up only, or it eats the next press");
  }

  /// The two overlay keys are separate rows, so a note for one must not excuse a
  /// press of the other: `Home` followed closely by `End` is two controls and two
  /// actions, not one press reported twice.
  #[test]
  fn a_note_for_one_key_does_not_excuse_the_other() {
    let _lock = GUARD_TEST_LOCK.lock().unwrap();
    let _ = take_changed_just_now(OverlayAct::Cursor);
    note_change(OverlayAct::Shown);
    assert!(!take_changed_just_now(OverlayAct::Cursor), "the shown note says nothing about a cursor press");
    assert!(take_changed_just_now(OverlayAct::Shown), "and the cursor read left it for its own twin");
  }

  /// The list draws a script as a name, a type and a checkbox.  `scrolls.bbl`
  /// gives a script an address (the data behind it), and publishing that put a
  /// number under the row as though the script wrote to it -- while the type
  /// beside it says it cannot.  Neither the address nor a value travels.
  #[test]
  fn a_script_row_has_no_address_no_value_and_stays_toggleable() {
    let entries = vec![ScrollEntry {
      id: 5,
      name: "infinite money".into(),
      typ: VType::Script,
      address: Some("0x6FFFF8D874FB".into()),
      value: Some("42".into()),
      script: "while true do end".into(),
      ..Default::default()
    }];
    let types = vec!["script".to_string()];
    let values = HashMap::new();
    let (ids, rows) = project(&entries, "", &types, &values);
    assert_eq!(ids, vec![5]);
    assert_eq!(rows[0].name, "infinite money");
    assert_eq!(rows[0].typ, "script");
    assert_eq!(rows[0].desc, "", "a script has no address to publish");
    assert_eq!(rows[0].value, "");
    assert!(!rows[0].writable, "a script has no value to write");
    assert!(rows[0].enabled, "a script is still toggleable");
    assert!(!rows[0].active, "an idle script shows unchecked");

    let running = vec![ScrollEntry { enabled: true, ..entries[0].clone() }];
    let empty = HashMap::new();
    let (_, rows) = project(&running, "", &types, &empty);
    assert!(rows[0].active, "a running script shows checked -- the flag the list's box carries");
  }

  /// A value row carries the three facts the list shows: address, type, and the
  /// value as it stands -- the host's cache of the last read while the entry is
  /// live, the stored one once it is frozen, because a frozen entry's read is
  /// suspended and the stored value is what the list shows.
  #[test]
  fn a_value_row_carries_its_type_and_its_current_value() {
    let entries = vec![ScrollEntry {
      id: 11,
      name: "money 1".into(),
      typ: VType::Bit32,
      address: Some("0x1234".into()),
      ..Default::default()
    }];
    let types = vec!["32-bit".to_string()];
    let mut values = HashMap::new();
    values.insert(11, "42".to_string());
    let (ids, rows) = project(&entries, "", &types, &values);
    assert_eq!(ids, vec![11]);
    assert_eq!(rows[0].desc, "0x1234");
    assert_eq!(rows[0].typ, "32-bit");
    assert_eq!(rows[0].value, "42", "a live row shows the host's last read");
    assert!(rows[0].writable, "a live row with an address takes an edit");
    assert!(!rows[0].active, "an unfrozen row shows unchecked");

    // The list's box on a value row shows the freeze state, not `enabled` --
    // the field the overlay used to publish, which no checkbox in Muramasa
    // reflects for a value entry.
    let armed = vec![ScrollEntry { enabled: true, ..entries[0].clone() }];
    let empty = HashMap::new();
    let (_, rows) = project(&armed, "", &types, &empty);
    assert!(!rows[0].active, "an armed but unfrozen row still shows unchecked");

    let frozen = vec![ScrollEntry { overwrite: OverwriteMode::Exact, value: Some("7".into()), ..entries[0].clone() }];
    let empty = HashMap::new();
    let (_, rows) = project(&frozen, "", &types, &empty);
    assert_eq!(rows[0].value, "7", "a frozen row shows its stored value, cache or no cache");
    assert!(rows[0].writable, "editing a frozen row writes the stored value, as the list does");
    assert!(rows[0].active, "a frozen row shows checked -- the state Muramasa shows");
  }

  /// The list hides the type label for a `none` entry, and the host publishes
  /// an empty type rather than making the overlay re-derive which labels are
  /// worth showing -- the rule lives with the types.
  #[test]
  fn a_none_type_publishes_no_type_label_and_no_value_cell() {
    let entries = vec![ScrollEntry { id: 3, name: "placeholder".into(), typ: VType::None, address: Some("0x1".into()), ..Default::default() }];
    let types = vec!["none".to_string()];
    let values = HashMap::new();
    let (_, rows) = project(&entries, "", &types, &values);
    assert_eq!(rows[0].typ, "", "the type label is the list's to hide");
    assert!(!rows[0].writable, "a none entry has no value to write");
    assert!(!rows[0].enabled, "the list draws no checkbox for a none entry, so the overlay offers none");
  }

  /// The list's checkbox lands wherever the type is real and the entry is not
  /// read-only, and nowhere else.  The overlay's must land in exactly the same
  /// places: a box where the list has none controls state nothing shows, and a
  /// missing box where the list has one puts activation out of reach mid-target.
  #[test]
  fn the_checkbox_lands_where_the_list_draws_one() {
    let entries = vec![
      ScrollEntry { id: 1, name: "money".into(), typ: VType::Bit32, address: Some("0x1".into()), ..Default::default() },
      ScrollEntry { id: 2, name: "locked".into(), typ: VType::Bit32, readonly: true, address: Some("0x2".into()), ..Default::default() },
      ScrollEntry { id: 3, name: "bookmark".into(), typ: VType::None, address: Some("0x3".into()), ..Default::default() },
    ];
    let types = vec!["32-bit".to_string(), "32-bit".to_string(), "none".to_string()];
    let values = HashMap::new();
    let (_, rows) = project(&entries, "", &types, &values);
    assert!(rows[0].enabled, "a real type and no read-only flag is a checkbox");
    assert!(!rows[1].enabled, "read-only is no checkbox, as in the list");
    assert!(!rows[2].enabled, "a typeless entry is no checkbox, as in the list");
  }

  /// The overlay mirrors the list's search box: same entries, same order, and
  /// the same narrowing -- the slots the overlay hands back are resolved
  /// against the filtered table, so the ids must be the filtered ids.
  #[test]
  fn the_filter_narrows_the_table_the_overlay_publishes() {
    let entries = vec![
      ScrollEntry { id: 11, name: "money 1".into(), typ: VType::Bit32, ..Default::default() },
      ScrollEntry { id: 12, name: "gravity".into(), typ: VType::Float32, ..Default::default() },
    ];
    let types = vec!["32-bit".to_string(), "float 32-bit".to_string()];
    let values = HashMap::new();
    let (ids, rows) = project(&entries, "GRAV", &types, &values);
    assert_eq!(ids, vec![12], "the id behind the slot is the filtered entry's");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "gravity");

    let (ids, rows) = project(&entries, "", &types, &values);
    assert_eq!(ids, vec![11, 12]);
    assert_eq!(rows[0].name, "money 1");
    assert_eq!(rows[1].name, "gravity");
  }
}
