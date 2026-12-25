pub(crate) mod saved_locations;
pub(crate) mod dialog;
pub(crate) mod dnd;
pub(crate) mod dnd_preview;
pub(crate) mod ex_edit;
pub(crate) mod history;
pub(crate) mod hk_edit;
pub(crate) mod row;
pub(crate) mod tree_ops;
pub(crate) mod symbols;

pub(crate) use self::dialog::show_entry_dialog;
pub(crate) use self::dnd::{cancel_preview, entry_drop_target, refresh_listbox};
pub(crate) use self::history::ScrollHistory;
pub(crate) use self::row::{ScrollRowObject, unix_ms};

pub use black_box::{DropdownItem, ENTRY_SIZE, OverwriteMode, ScrollEntry, colour_to_string, entry_from_bytes, flatten_tree, value_to_bytes, value_to_bytes_e, value_to_bytes_hex, value_to_bytes_hex_e, write_entries, write_entries_bytes, write_entry_value, write_entry_value_e};

use kutility::gtk::ChMsg;
use std::sync::Mutex;

pub(crate) static EXPAND_CHANNEL: Mutex<Option<crossbeam::channel::Sender<u64>>> = Mutex::new(None);
pub(crate) static ACTION_CHANNEL: Mutex<Option<crossbeam::channel::Sender<(u64, String)>>> = Mutex::new(None);
/// Write-through channel for Lua `EntryBridge::set_attr` (description /
/// address / value / script).  Handled on the GTK thread next to the ACTION
/// handler so persistence + rows stay in sync.
pub(crate) static SCROLL_ATTR_CHANNEL: Mutex<Option<crossbeam::channel::Sender<(u64, String, String)>>> = Mutex::new(None);
pub(crate) static JUMP_CHANNEL: Mutex<Option<crossbeam::channel::Sender<(u64, String)>>> = Mutex::new(None);
pub(crate) static FILE_IO_CHANNEL: Mutex<Option<crossbeam::channel::Sender<ScrollFileCmd>>> = Mutex::new(None);
pub(crate) static SAVED_LOCATIONS: Mutex<Vec<black_box::SavedLocation>> = Mutex::new(Vec::new());
/// Handle to the live scroll entries list (set once by `scroll_ui`) so the
/// exit/crash path can find which scripts are active and disable them.
pub(crate) static SCROLL_ENTRIES: Mutex<Option<Arc<RwLock<Vec<ScrollEntry>>>>> = Mutex::new(None);
/// Registered by `scroll_ui` so the Settings Hotkeys tab can trigger a
/// full RON + bin persist after editing an entry's hotkeys.
static PERSIST_HOOK: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);
thread_local! {
  static ACTIONS_HOOK: RefCell<Option<Box<dyn Fn()>>> = RefCell::new(None);
}

/// The one persist path. Dialogs used to duplicate RON + bin writing, which
/// meant their changes bypassed undo observation and hotkey resync.
pub(crate) fn persist_now() {
  if let Some(hook) = PERSIST_HOOK.lock().unwrap().as_ref() {
    hook();
  }
}

pub(crate) fn has_scroll_data() -> bool {
  let has_entries = SCROLL_ENTRIES.lock().unwrap().as_ref().map_or(false, |e| !e.read().is_empty());
  has_entries || !SAVED_LOCATIONS.lock().unwrap().is_empty()
}

pub(crate) fn set_actions_hook<F: Fn() + 'static>(f: F) {
  ACTIONS_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
  refresh_actions();
}

pub(crate) fn refresh_actions() {
  ACTIONS_HOOK.with(|h| {
    if let Some(hook) = h.borrow().as_ref() {
      hook();
    }
  });
}

pub(crate) fn filtered_entries(entries: &[ScrollEntry], filter: &str) -> Vec<ScrollEntry> {
  if filter.is_empty() {
    return entries.to_vec();
  }
  let lower = filter.to_lowercase();
  entries.iter().filter(|entry| entry.name.to_lowercase().contains(&lower)).cloned().collect()
}

/// Where a script the editor is holding should be saved.
///
/// Three shapes because the three callers are three different situations, and
/// one "save" verb cannot be honest about all of them. What they share is who
/// does the work: the list owns the entries, the ids, the snapshot file and the
/// rows, so a save decided anywhere else would have to guess at all four. An id
/// minted by the editor would collide with a row the list added in the meantime,
/// and a list rebuilt from a stale snapshot would lose the script on the next
/// launch -- both quiet, both bad.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SaveTarget {
  /// An entry that already exists: its script and language are replaced.
  Entry(u64),
  /// Nothing exists yet. The first save names the entry and makes it, and the
  /// editor keeps the id the list hands back so the next save is an overwrite
  /// rather than a second row.
  NewEntry {
    name: String,
    address: Option<String>,
  },
  /// The caller wants the text and not an entry -- the entry dialog, which has
  /// not committed a row yet and will make one itself. Nothing is added.
  TextOnly,
}

/// One script on its way into the list.
pub(crate) struct ScriptSave {
  pub target: SaveTarget,
  pub script: String,
  pub lang: u32,
  /// Where the answer goes. The editor needs the id -- a created entry is a
  /// different entry to save into next time -- and a caller keeping its own text
  /// needs to know the save happened at all.
  pub done: crossbeam::channel::Sender<SaveOutcome>,
}

/// What the list did with a [`ScriptSave`].
///
/// Every arm carries the text back, and the language it was saved as, because
/// the two callers that care about it are the two that cannot see it: the
/// editor reports a save and the entry dialog keeps a staging copy of the
/// script that would otherwise be a version behind the row. Echoing what was
/// accepted is cheaper for both than either re-reading the entry or guessing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SaveOutcome {
  /// The text is entry `id` now, and the row is called `name`.
  Entry { id: u64, name: String, script: String, lang: u32 },
  /// Nothing was added, because the caller asked for the text and not a row.
  TextOnly { script: String, lang: u32 },
  /// The target named an entry that is not in the list any more -- most likely
  /// deleted while the editor was open. The text is untouched, and the editor
  /// falls back to asking for a new name rather than saving into nothing.
  Gone,
}

/// Save requests from a script editor, served by the panel that owns the list.
///
/// Installed by `scroll_ui` like the other write-through channels, and for the
/// same reason: the one thing a save needs that a caller cannot have is an id
/// the list will not hand out twice.
pub(crate) static SCRIPT_SAVE_CHANNEL: Mutex<Option<crossbeam::channel::Sender<ScriptSave>>> = Mutex::new(None);

/// A finished entry on its way into the list from another window.
///
/// Pointer-scan results become scroll rows, and the list is the only thing
/// that can mint an id, place the row, persist and redraw in one step.  The
/// caller supplies the facts it knows and nothing else: the owner fills the rest
/// from defaults, exactly as the add dialog does.
#[derive(Debug)]
pub(crate) struct EntryDraft {
  pub name: String,
  pub typ: VType,
  pub address: Option<String>,
  pub value: Option<String>,
  pub pointer: bool,
  pub offsets: Vec<u64>,
}

/// Requests served by the panel that owns the list, and the single way another
/// window adds an entry to it.
pub(crate) static ENTRY_ADD_CHANNEL: Mutex<Option<crossbeam::channel::Sender<EntryDraft>>> = Mutex::new(None);

/// Add `draft` to the scroll list.
///
/// Served on the GTK thread beside the script-save channel: the panel owns the
/// ids, the snapshot file and the rows, so an add decided anywhere else would
/// have to guess at all three.  Returns an error only when the list is not open.
pub(crate) fn add_entry(draft: EntryDraft) -> Result<(), String> {
  let tx = ENTRY_ADD_CHANNEL.lock().unwrap().clone().ok_or_else(|| "the scroll list is not open".to_string())?;
  tx.send(draft).map_err(|e| format!("the scroll list is not accepting entries: {e}"))
}

/// The name and address of an entry, for a save that has to start over.
///
/// Used when the row an editor was saving into has been deleted: the editor
/// still knows the script, and re-creating the entry under the name it had is a
/// better answer than losing the text or inventing a name. Falls back to the
/// same default the create path uses, so the two agree.
pub(crate) fn entry_identity(id: u64) -> (String, Option<String>) {
  let guard = SCROLL_ENTRIES.lock().unwrap();
  let Some(entries) = guard.as_ref() else { return (Strings::ScrSaveNameDefault.get(), None) };
  let r = entries.read();
  match r.iter().find(|e| e.id == id) {
    Some(e) => (e.name.clone(), e.address.clone()),
    None => (Strings::ScrSaveNameDefault.get(), None),
  }
}

/// The session facts an address string is resolved against.
///
/// Snapshotted once per lookup rather than once per row. Enumerating a process's
/// modules and copying its symbols costs far more than evaluating one
/// expression, and a lookup walks every row in the list: without this, finding
/// the row for one address would pay the price of the whole session as many times
/// as the list has scripts in it.
///
/// The snapshot is only of the *tables*. Following a pointer still reads the
/// live process, because a dereference means whatever it means now.
pub(crate) struct AddrResolver {
  bitness: u32,
  syms: Vec<(String, u64)>,
  mods: Vec<(String, u64, usize)>,
}

impl AddrResolver {
  pub(crate) fn of(aps: &AppState) -> Self {
    let host = aps.script_host.read().clone();
    let mods: Vec<(String, u64, usize)> = aps.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
    AddrResolver { bitness: aps.bitness, syms: host.as_ref().map(|h| h.symbols()).unwrap_or_default(), mods }
  }

  /// The address `text` names, read exactly as the entry dialog reads it.
  pub(crate) fn resolve(&self, aps: &AppState, text: &str) -> u64 {
    let read_ptr = |addr: u64| -> Option<u64> {
      let psz = black_box::pointer_size(self.bitness) as u64;
      let pi = aps.proc_info.as_ref()?;
      let bytes = black_box::read(&pi.proc, addr as usize, psz as usize).ok()?;
      Some(black_box::bytes_to_ptr(&bytes, self.bitness))
    };
    black_box::resolve_expr(text, &self.syms, &self.mods, &read_ptr, self.bitness)
  }
}

/// The address a stored address string names.
///
/// Shared with the entry dialog on purpose, because "what does this row point
/// at" has to have exactly one answer. An editor that finds a row by address
/// while the form that wrote the address resolves it differently would be the
/// exact confusion this is here to remove, and the two agreeing by accident
/// would not survive the next change to either.
///
/// The text itself cannot be compared: the same place is spelled `0x7FF6...` by
/// a save, `target.exe+0x1234` by the display, a bare symbol by a symbol lookup,
/// and a dereference by the pointer-chain editor. The number underneath is one
/// value with four spellings, so that is what gets compared.
pub(crate) fn resolve_entry_address(aps: &AppState, text: &str) -> u64 {
  AddrResolver::of(aps).resolve(aps, text)
}

/// Put one script into the list, and say which row it landed in.
///
/// Pure on purpose. The two ways a save goes quietly wrong -- an id that was
/// already taken, and a "create" that lands on top of an existing row -- are
/// both decided here, where a test can reach them without a GTK thread, a
/// channel or a file. The caller persists and refreshes; this function only
/// decides.
///
/// `next_id` is advanced past the id it hands out, in the same call, because the
/// only safe moment to do that is while the list is already being written.
pub(crate) fn apply_script_save(entries: &mut Vec<ScrollEntry>, next_id: &mut u64, target: SaveTarget, script: String, lang: u32) -> SaveOutcome {
  match target {
    SaveTarget::TextOnly => SaveOutcome::TextOnly { script, lang },
    SaveTarget::Entry(id) => match entries.iter_mut().find(|e| e.id == id) {
      Some(e) => {
        e.script = script.clone();
        e.lang = lang;
        SaveOutcome::Entry { id, name: e.name.clone(), script, lang }
      },
      // Not an error the editor can do anything clever about: the row is gone.
      // Said plainly, so it can be handled by asking for a name again.
      None => SaveOutcome::Gone,
    },
    SaveTarget::NewEntry { name, address } => {
      let id = *next_id;
      *next_id = next_id.saturating_add(1);
      let named = name.clone();
      entries.push(ScrollEntry {
        id,
        // The row's own place in the list. Only the drag-and-drop indent maths
        // and the bin format read it, and both renumber on the next move, so
        // this only has to be right now.
        index: entries.len() as u64,
        name,
        typ: VType::Script,
        address,
        script: script.clone(),
        lang,
        ..Default::default()
      });
      SaveOutcome::Entry { id, name: named, script, lang }
    },
  }
}

/// Active hotkey backend label for the Settings Hotkeys tab.
pub(crate) fn hotkey_backend_name() -> String {
  crate::ui::gtk::hotkeys::hotkey_backend_name()
}

/// Bridge the CE Lua engine's `EntryBridge` to the scroll list.  Reads come
/// straight off `SCROLL_ENTRIES`; every mutation is funnelled through the
/// ACTION / ATTR channels so persistence + refresh stay on the GTK thread.
pub(crate) struct ScrollBridge;

fn snapshot_from_entry(e: &ScrollEntry) -> black_box::EntrySnapshot {
  black_box::EntrySnapshot {
    id: e.id,
    description: e.name.clone(),
    address: e.address.clone(),
    value: e.value.clone(),
    typ: e.typ as u32,
    script: e.script.clone(),
    lang: e.lang,
    enabled: e.enabled,
    // The UI `sel` set is not thread-shared; ensure Lua `selected` reads false.
    selected: false,
    offsets: e.offsets.clone(),
    hotkeys: e.hotkeys.iter().map(|h| h.combo.clone()).collect(),
  }
}

impl black_box::EntryBridge for ScrollBridge {
  fn snapshot(&self) -> Vec<black_box::EntrySnapshot> {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    let Some(entries) = guard.as_ref() else { return Vec::new() };
    let r = entries.read();
    r.iter().map(snapshot_from_entry).collect()
  }

  fn by_id(&self, id: u64) -> Option<black_box::EntrySnapshot> {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    let entries = guard.as_ref()?;
    let r = entries.read();
    r.iter().find(|e| e.id == id).map(snapshot_from_entry)
  }

  fn by_description(&self, desc: &str) -> Option<u64> {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    let entries = guard.as_ref()?;
    let r = entries.read();
    r.iter().find(|e| e.name.trim_matches('"') == desc).map(|e| e.id)
  }

  fn action(&self, id: u64, action: &str) {
    if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
      let _ = tx.send((id, action.to_string()));
    }
  }

  fn set_attr(&self, id: u64, key: &str, value: String) {
    if let Some(ref tx) = *SCROLL_ATTR_CHANNEL.lock().unwrap() {
      let _ = tx.send((id, key.to_string(), value));
    }
  }

  fn output(&self, text: String) {
    crate::diag::publish_line(text);
  }
}

pub(crate) fn now_ts() -> String {
  let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
  format!("{secs}")
}

/// Default length (in bytes) read for `str`-typed entries.
pub(crate) const STR_READ_LEN: usize = 16;

/// Compare a display value against a configured value, tolerant of hex vs
/// decimal formatting (e.g. "1" vs "0x1").
pub(crate) fn vals_equal(a: &str, b: &str) -> bool {
  if a == b {
    return true;
  }
  let norm = |s: &str| -> Option<f64> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
      u64::from_str_radix(h, 16).ok().map(|n| n as f64)
    } else {
      t.parse::<f64>().ok()
    }
  };
  match (norm(a), norm(b)) {
    (Some(na), Some(nb)) => na == nb,
    _ => false,
  }
}

/// Decode raw bytes as an NUL-terminated UTF-8 string (lossy, trimmed).
pub(crate) fn bytes_to_display_string(bytes: &[u8]) -> String {
  let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
  String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// Format a raw value for display according to its type; `str` is shown as
/// its text content, everything else honours the hex toggle.
pub(crate) fn format_display_bytes(vt: VType, bytes: &[u8], hex_on: bool, endian: black_box::Endian) -> String {
  if vt == VType::Str {
    bytes_to_display_string(bytes)
  } else if hex_on {
    vt.format_value_hex_e(bytes, endian)
  } else {
    vt.format_value_e(bytes, endian)
  }
}

/// Validate that `value` can be parsed for the given `VType` and hex mode.
/// Returns Ok(()) on success, Err(message) on failure.
pub(crate) fn validate_value(value: &str, vt: VType, hex: bool) -> Result<(), String> {
  if value.is_empty() {
    return Err("empty value".into());
  }
  match vt {
    VType::Bit8 if hex => u8::from_str_radix(value, 16).map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit16 if hex => u16::from_str_radix(value, 16).map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit32 if hex => u32::from_str_radix(value, 16).map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit64 if hex => u64::from_str_radix(value, 16).map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit128 if hex => u128::from_str_radix(value, 16).map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit8 => value.parse::<u8>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit16 => value.parse::<u16>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit32 => value.parse::<u32>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit64 => value.parse::<u64>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Bit128 => value.parse::<u128>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Float32 => value.parse::<f32>().map(|_| ()).map_err(|e| e.to_string()),
    VType::Float64 => value.parse::<f64>().map(|_| ()).map_err(|e| e.to_string()),
    VType::ByteArray | VType::Str | VType::Script => Ok(()),
    VType::None => Err("no type set".into()),
  }
}

/// Apply a hotkey's `+` / `-` operand to an entry's current value, returning
/// the result in the same notation.
///
/// Integer types wrap like the underlying machine word, because that is what a
/// freeze of that width can actually hold — clamping instead would silently
/// refuse writes the user expects.  Only the scalar types have arithmetic;
/// arrays, strings and scripts are rejected rather than guessed at.
pub(crate) fn arith_value(current: &str, operand: &str, vt: VType, hex: bool, increase: bool) -> Result<String, String> {
  let cur_s = current.trim();
  let op_s = operand.trim();
  if cur_s.is_empty() {
    return Err("no current value to work from".into());
  }
  if op_s.is_empty() {
    return Err("no operand".into());
  }
  // Hex operands are commonly written `0x…`; the integer parser wants bare
  // digits, so strip the prefix in both directions.
  fn strip(v: &str) -> &str { v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")).unwrap_or(v) }

  macro_rules! ints {
    ($($t:ty),*) => {$({
      let cur = if hex { <$t>::from_str_radix(strip(cur_s), 16) } else { cur_s.parse::<$t>() }.map_err(|e| e.to_string())?;
      let op = if hex { <$t>::from_str_radix(strip(op_s), 16) } else { op_s.parse::<$t>() }.map_err(|e| e.to_string())?;
      let out = if increase { cur.wrapping_add(op) } else { cur.wrapping_sub(op) };
      Ok(if hex { format!("{:X}", out) } else { out.to_string() })
    })*};
  }

  match vt {
    VType::Bit8 => ints!(u8),
    VType::Bit16 => ints!(u16),
    VType::Bit32 => ints!(u32),
    VType::Bit64 => ints!(u64),
    VType::Bit128 => ints!(u128),
    VType::Float32 => {
      let cur = cur_s.parse::<f32>().map_err(|e| e.to_string())?;
      let op = op_s.parse::<f32>().map_err(|e| e.to_string())?;
      Ok(if increase { cur + op } else { cur - op }.to_string())
    }
    VType::Float64 => {
      let cur = cur_s.parse::<f64>().map_err(|e| e.to_string())?;
      let op = op_s.parse::<f64>().map_err(|e| e.to_string())?;
      Ok(if increase { cur + op } else { cur - op }.to_string())
    }
    VType::ByteArray | VType::Str | VType::Script | VType::None => Err("this type has no arithmetic".into()),
  }
}

pub(crate) fn save_locations(locations: &[black_box::SavedLocation]) {
  *SAVED_LOCATIONS.lock().unwrap() = locations.to_vec();
  let ron_path = snapshot_path();
  let (entries, _) = load_snapshot(&ron_path);
  write_snapshot(&ron_path, &entries, locations);
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ScrollData {
  pub entries: Vec<ScrollEntry>,
  #[serde(default)]
  pub saved_locations: Vec<black_box::SavedLocation>,
}

/// Where the scroll list snapshot lives.
///
/// It used to be under `<temp dir>/muramasa/`, and the system temp dir is a
/// tmpfs on a normal Linux desktop, so every reboot took the list with it.  The
/// config dir is where the settings file already lives, so the list now
/// survives a reboot exactly like settings do.
pub(crate) fn snapshot_path() -> std::path::PathBuf { crate::CONSTS.conf_dir.join("scrolls.bbl") }

/// Row-value cache for the listbox.  Derived from the entries, so losing it
/// only costs a redraw — it just lives beside the snapshot now.
pub(crate) fn snapshot_bin_path() -> std::path::PathBuf { crate::CONSTS.conf_dir.join("scrolls.bin") }

/// `path.tmp` → fsync → rename.  An interrupted write leaves the previous file
/// intact instead of a truncated one that no longer parses.
fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
  use std::io::Write;
  if let Some(parent) = path.parent() {
    std::fs::create_dir_all(parent)?;
  }
  let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("snapshot").to_string();
  let tmp = path.with_file_name(format!("{name}.tmp"));
  {
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
  }
  match std::fs::rename(&tmp, path) {
    Ok(()) => Ok(()),
    Err(e) => {
      // Windows will not rename onto an existing file.
      if cfg!(windows) {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path)
      } else {
        Err(e)
      }
    }
  }
}

/// The one writer for the scroll snapshot.  Every mutating path (add, edit,
/// reorder, saved-location save, exit deactivation) goes through here, so the
/// file is always a `ScrollData` and is always written atomically.
pub(crate) fn write_snapshot(ron_path: &std::path::Path, entries: &[ScrollEntry], locations: &[black_box::SavedLocation]) {
  let data = ScrollData { entries: entries.to_vec(), saved_locations: locations.to_vec() };
  match ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default()) {
    Ok(s) => {
      if let Err(e) = write_atomic(ron_path, s.as_bytes()) {
        crate::log!("[scroll] snapshot write failed: {e}");
      }
    }
    Err(e) => crate::log!("[scroll] snapshot serialize failed: {e}"),
  }
}

/// Whether any of `ids` is currently frozen/on and whether any is off, so a
/// menu can offer exactly the verbs that would do something.  A script row is
/// "on" while `enabled`; every other row is "on" while it is set to overwrite
/// its target exactly.
pub(crate) fn selection_power_state(entries: &[ScrollEntry], ids: &[u64]) -> (bool, bool) {
  let mut enabled = false;
  let mut disabled = false;
  for id in ids {
    if let Some(e) = entries.iter().find(|x| x.id == *id) {
      let on = if e.typ == VType::Script { e.enabled } else { e.overwrite == OverwriteMode::Exact };
      if on {
        enabled = true;
      } else {
        disabled = true;
      }
    }
  }
  (enabled, disabled)
}

/// Accept either clipboard shape: a bare entry list (what Copy writes) or a
/// whole snapshot.
pub(crate) fn parse_pasted_entries(text: &str) -> Result<Vec<ScrollEntry>, String> {
  if let Ok(sd) = ron::from_str::<ScrollData>(text) {
    return Ok(sd.entries);
  }
  ron::from_str::<Vec<ScrollEntry>>(text).map_err(|e| e.to_string())
}

/// Give freshly pasted rows fresh ids, remapping every `child` link that points
/// inside the pasted set.  A link to a row that is not being pasted is left
/// alone — it belongs to the list, not to the clipboard.
pub(crate) fn reid_entries(entries: &mut [ScrollEntry], next_id: &mut u64) {
  let mut map = std::collections::HashMap::new();
  for e in entries.iter_mut() {
    let old = e.id;
    let new = *next_id;
    *next_id += 1;
    map.insert(old, new);
    e.id = new;
  }
  for e in entries.iter_mut() {
    if let Some(child) = e.child
      && let Some(&new) = map.get(&child)
    {
      e.child = Some(new);
    }
  }
}

/// Expand or collapse every parent in one pass.  Returns whether anything
/// actually changed, so the caller only refreshes the rows when it did.
pub(crate) fn set_all_expanded(entries: &mut [ScrollEntry], expanded: bool) -> bool {
  let parents: std::collections::HashSet<u64> = entries.iter().filter_map(|e| e.child).collect();
  let mut changed = false;
  for e in entries.iter_mut() {
    if parents.contains(&e.id) && e.expanded != expanded {
      e.expanded = expanded;
      changed = true;
    }
  }
  changed
}

/// Read the snapshot back.  A parse failure is logged and the bytes are kept
/// beside the file as `<name>.bad` rather than swallowed: the old fallback
/// returned an empty list, which is indistinguishable from "the user has no
/// entries" and was then written straight back over the real data.
pub(crate) fn load_snapshot(ron_path: &std::path::Path) -> (Vec<ScrollEntry>, Vec<black_box::SavedLocation>) {
  let data = match std::fs::read_to_string(ron_path) {
    Ok(d) => d,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), Vec::new()),
    Err(e) => {
      crate::log!("[scroll] snapshot read failed: {e}");
      return (Vec::new(), Vec::new());
    }
  };
  match ron::from_str::<ScrollData>(&data) {
    Ok(sd) => (sd.entries, sd.saved_locations),
    Err(e) => {
      if let Some(name) = ron_path.file_name().and_then(|n| n.to_str()) {
        let bad = ron_path.with_file_name(format!("{name}.bad"));
        let _ = std::fs::rename(ron_path, &bad);
        crate::log!("[scroll] snapshot unreadable ({e}); kept as {}", bad.display());
      } else {
        crate::log!("[scroll] snapshot unreadable ({e})");
      }
      (Vec::new(), Vec::new())
    }
  }
}

fn load_scroll_file(path: &str) -> Result<ScrollData, String> {
  let data = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
  ron::from_str::<ScrollData>(&data).map_err(|e| e.to_string())
}

fn scroll_file_text(entries: &[ScrollEntry], locations: &[black_box::SavedLocation]) -> Result<String, String> {
  let data = ScrollData { entries: entries.to_vec(), saved_locations: locations.to_vec() };
  ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())
}

fn entry_content_identity(e: &ScrollEntry) -> String {
  let mut c = e.clone();
  c.id = 0;
  c.index = 0;
  ron::ser::to_string(&c).unwrap_or_default()
}

fn location_identity(l: &black_box::SavedLocation) -> String {
  ron::ser::to_string(l).unwrap_or_default()
}

fn merge_scroll_data(current_entries: &mut Vec<ScrollEntry>, current_locations: &mut Vec<black_box::SavedLocation>, incoming: ScrollData, next_id: &mut u64) {
  let mut existing_by_key: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
  for e in current_entries.iter() {
    existing_by_key.entry(entry_content_identity(e)).or_insert(e.id);
  }
  let mut id_map: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
  // assign fresh ids first
  let mut incoming_entries = incoming.entries;
  for e in &mut incoming_entries {
    let old_id = e.id;
    let new_id = *next_id;
    *next_id += 1;
    id_map.insert(old_id, new_id);
    e.id = new_id;
  }
  // remap children using incoming map where possible
  for e in &mut incoming_entries {
    if let Some(child) = e.child {
      if let Some(mapped) = id_map.get(&child) {
        e.child = Some(*mapped);
      }
    }
  }
  // build key after remap for entries whose child stayed within incoming set;
  // for children pointing to existing entries we keep as-is.
  for e in incoming_entries {
    let key = entry_content_identity(&e);
    if let Some(existing_id) = existing_by_key.get(&key) {
      let new_id = e.id;
      if let Some((&old, _)) = id_map.iter().find(|&(_, &v)| v == new_id) {
        id_map.insert(old, *existing_id);
      }
      id_map.insert(new_id, *existing_id);
      continue;
    }
    existing_by_key.insert(key, e.id);
    current_entries.push(e);
  }
  // second pass: fix children that pointed to deduped incoming entries
  let valid: std::collections::HashSet<u64> = current_entries.iter().map(|e| e.id).collect();
  for e in current_entries.iter_mut() {
    if let Some(child) = e.child {
      if let Some(mapped) = id_map.get(&child).copied() {
        e.child = Some(mapped);
      }
      if let Some(ch) = e.child {
        if !valid.contains(&ch) {
          // leave unresolved only if truly unknown
        }
      }
    }
  }

  let mut seen_loc: std::collections::HashSet<String> = current_locations.iter().map(location_identity).collect();
  for l in incoming.saved_locations {
    if seen_loc.insert(location_identity(&l)) {
      current_locations.push(l);
    }
  }
}

#[derive(Clone)]
pub(crate) enum ScrollFileCmd {
  Open(String, bool),
  Save(Option<String>),
  SaveAs(String),
  Export(String),
  ImportCT(String),
  CloseClear,
}
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::Model;
use crate::ui::gtk::widgets::lb::virtual_scroll::VirtualScrollList;
use crate::{AppState, WorkerTask};
use black_box::{HostApi, ModuleInfo, VType};
use gtk::prelude::*;
use gtk4 as gtk;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Guards the deactivation path so a panic + crash signal (or two signals)
/// can't run it twice.
static DEACTIVATING: AtomicBool = AtomicBool::new(false);

/// Run the `[DISABLE]` section of every active CE script entry (lang == 1),
/// then flip their `enabled` flags back and persist.  Called on graceful quit,
/// Rust panic, and crash signals (best-effort).  Each script goes through the
/// normal `WorkerTask::RunScript` pipeline and we wait (bounded) for it to
/// finish so the patches are reverted before the process exits.
pub(crate) fn deactivate_all_scripts(aps: &Arc<RwLock<AppState>>) {
  if DEACTIVATING.swap(true, Ordering::SeqCst) {
    return;
  }
  struct Reset;
  impl Drop for Reset {
    fn drop(&mut self) {
      DEACTIVATING.store(false, Ordering::SeqCst);
    }
  }
  let _reset = Reset;

  let scripts: Vec<(u64, String)> = {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    let Some(entries) = guard.as_ref() else { return };
    let r = entries.read();
    r.iter().filter(|e| e.typ == VType::Script && e.enabled && e.lang == 1).map(|e| (e.id, e.script.clone())).collect()
  };
  if scripts.is_empty() {
    return;
  }

  for (id, script) in &scripts {
    let section = black_box::extract_ce_section(script, "DISABLE");
    if section.trim().is_empty() {
      continue;
    }
    let pid = aps.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0);
    if pid <= 0 {
      continue;
    }
    let (tx, rx) = crossbeam::channel::bounded(1);
    let _ = aps.read().tsk.ch.0.send(WorkerTask::RunScript(section, 1, tx, *id, false));
    // Bounded wait so a broken DISABLE can't hang the exit/crash path.
    let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
  }

  let ron_path = snapshot_path();
  let bin_path = snapshot_bin_path();
  let mut entries = None;
  {
    let guard = SCROLL_ENTRIES.lock().unwrap();
    if let Some(e) = guard.as_ref() {
      let mut w = e.write();
      for ent in w.iter_mut() {
        if ent.typ == VType::Script {
          ent.enabled = false;
        }
      }
      entries = Some(w.clone());
    }
  }
  if let Some(entries) = entries {
    let locations = SAVED_LOCATIONS.lock().unwrap().clone();
    write_snapshot(&ron_path, &entries, &locations);
    if let Err(e) = write_entries(&bin_path, &entries) {
      crate::log!("write_entries failed: {e}");
    }
  }
}

/// Ask the scroll UI (GTK thread) to mark every entry disabled.  Used when
/// the target process is detached or exits: scripts/freezes are no longer
/// active, so the UI must reflect that.  No scripts are executed here — the
/// target may already be gone.
pub(crate) fn request_disable_all() {
  if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
    let _ = tx.send((0, "disable_all".to_string()));
  }
}

/// Resolve a pointer chain through the target process.
///
/// CE semantics: the base address holds a pointer, so it is dereferenced
/// once *before* the offsets are applied. For `{address: "adr_player",
/// offsets: [0x10]}` this resolves `[[adr_player]+0x10]`:
///   1. `addr = [adr_player]` (the base pointer)
///   2. `addr = [addr + 0x10]` (follow each offset)
/// The result is the final dereferenced value.
pub fn resolve_pointer_chain(proc: &black_box::Process, bitness: u32, base_addr: usize, offsets: &[u64]) -> Option<usize> {
  let psz = black_box::pointer_size(bitness);
  let buf = black_box::read(proc, base_addr, psz).ok()?;
  let mut addr = black_box::bytes_to_ptr(&buf, bitness) as usize;
  for &off in offsets {
    let read_at = addr.wrapping_add(off as usize);
    let buf = black_box::read(proc, read_at, psz).ok()?;
    addr = black_box::bytes_to_ptr(&buf, bitness) as usize;
  }
  Some(addr)
}

/// Returns the **write address** for a pointer chain: the address that was read
/// to obtain the final pointer value. This is equivalent to one fewer
/// dereference than `resolve_pointer_chain` — use this when you need to write
/// a value back through the chain (freeze loop, OK button).
pub fn resolve_pointer_chain_addr(proc: &black_box::Process, bitness: u32, base_addr: usize, offsets: &[u64]) -> Option<usize> {
  let psz = black_box::pointer_size(bitness);
  let buf = black_box::read(proc, base_addr, psz).ok()?;
  let mut addr = black_box::bytes_to_ptr(&buf, bitness) as usize;
  if offsets.is_empty() {
    return Some(base_addr);
  }
  let mut last_read_at = base_addr;
  for &off in offsets {
    let read_at = addr.wrapping_add(off as usize);
    let buf = black_box::read(proc, read_at, psz).ok()?;
    addr = black_box::bytes_to_ptr(&buf, bitness) as usize;
    last_read_at = read_at;
  }
  Some(last_read_at)
}

fn sync_scroll_sel(lb: &gtk::ListBox, model: &Model, sel: &std::collections::HashSet<u64>) {
  dnd::set_drag_selection(sel);
  for i in 0..model.len() {
    if let Some(item) = model.item(i as u32) {
      if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
        if let Some(row) = lb.row_at_index(i as i32) {
          if sel.contains(&obj.id().parse::<u64>().unwrap_or(0)) {
            row.set_state_flags(gtk::StateFlags::SELECTED, false);
          } else {
            row.unset_state_flags(gtk::StateFlags::SELECTED);
          }
        }
      }
    }
  }
}

fn copy_entries_to_clipboard(entries: &[ScrollEntry], ids: &std::collections::HashSet<u64>) {
  let selected: Vec<&ScrollEntry> = entries.iter().filter(|e| ids.contains(&e.id)).collect();
  if selected.is_empty() {
    return;
  }
  match ron::ser::to_string_pretty(&selected, ron::ser::PrettyConfig::default()) {
    Ok(text) => kutility::GTKutility::copy_text(&text),
    Err(e) => crate::log!("copy ron failed: {}", e),
  }
}

#[derive(Clone, Copy)]
enum ScrollCopyField {
  Value,
  Address,
  BaseAddress,
  Name,
}

fn copy_scroll_field(entries: &[ScrollEntry], ids: &std::collections::HashSet<u64>, field: ScrollCopyField, aps: &Arc<RwLock<AppState>>) {
  let mut lines = Vec::new();
  for e in entries.iter().filter(|e| ids.contains(&e.id)) {
    let text = match field {
      ScrollCopyField::Value => e.value.clone().unwrap_or_default(),
      ScrollCopyField::Address => e.address.clone().unwrap_or_default(),
      ScrollCopyField::Name => e.name.clone(),
      ScrollCopyField::BaseAddress => {
        if !e.pointer {
          continue;
        }
        let Some(address) = e.address.as_ref() else { continue };
        let base = eval_addr(&*aps.read(), address) as usize;
        if base == 0 {
          continue;
        }
        format!("{base:#X}")
      }
    };
    if !text.is_empty() {
      lines.push(text);
    }
  }
  if !lines.is_empty() {
    kutility::GTKutility::copy_text(&lines.join("\n"));
  }
}

fn ce_type_to_vtype(s: &str) -> Option<VType> {
  match s {
    "Byte" => Some(VType::Bit8),
    "Word" | "2 Bytes" => Some(VType::Bit16),
    "Dword" | "4 Bytes" => Some(VType::Bit32),
    "Qword" | "8 Bytes" => Some(VType::Bit64),
    "Single" | "Float" => Some(VType::Float32),
    "Double" => Some(VType::Float64),
    "String" => Some(VType::Str),
    "Array of byte" | "Array of bytes" | "Binary" => Some(VType::ByteArray),
    "Auto Assembler" | "Auto Assembler Script" => Some(VType::Script),
    _ => None,
  }
}

// ── CE `<Hotkey>` keys are Windows virtual-key codes ──────────────────────

/// Windows virtual-key code → GDK keyval name.  CE writes the shift state
/// first (as a virtual-key code of its own) and then the key(s); mouse and
/// OEM keys have no GDK keysym and are reported as `None` so the caller can
/// drop them instead of inventing a hotkey that could never fire.
fn ce_vk_name(vk: u32) -> Option<String> {
  let name = match vk {
    // Modifiers — these become the leading part of the combo.
    0x10 => "Shift",
    0x11 => "Control",
    0x12 => "Alt",
    0x5B | 0x5C => "Super",
    // Editing and navigation.
    0x06 | 0x0D => "Return",
    0x09 => "Tab",
    0x1B => "Escape",
    0x08 => "BackSpace",
    0x20 => "space",
    0x2E => "Delete",
    0x2D => "Insert",
    0x23 => "End",
    0x24 => "Home",
    0x21 => "Page_Up",
    0x22 => "Page_Down",
    0x25 => "Left",
    0x26 => "Up",
    0x27 => "Right",
    0x28 => "Down",
    0x2C => "Print",
    0x14 => "Caps_Lock",
    0x90 => "Num_Lock",
    0x91 => "Scroll_Lock",
    0x6A => "KP_Multiply",
    0x6B => "KP_Add",
    0x6C => "KP_Separator",
    0x6D => "KP_Subtract",
    0x6E => "KP_Decimal",
    0x6F => "KP_Divide",
    _ => {
      return match vk {
        0x30..=0x39 => Some(char::from(b'0' + (vk - 0x30) as u8).to_string()),
        0x41..=0x5A => Some(char::from(b'A' + (vk - 0x41) as u8).to_string()),
        0x60..=0x69 => Some(format!("KP_{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => None,
      };
    }
  };
  Some(name.to_string())
}

/// Convert a CE `<Hotkey><Keys>` token list into one canonical combo string.
/// Literal `+` tokens are tolerated (hand-edited tables use them as
/// separators) and dropped, since the canonical form joins with `+` itself.
fn ce_hotkey_combo(keys: &[String]) -> Result<String, String> {
  let mut combo = String::new();
  for tok in keys {
    let t = tok.trim();
    if t.is_empty() || t == "+" {
      continue;
    }
    // Numeric tokens are virtual-key codes; spelled-out ones pass through.
    let name = if t.bytes().all(|b| b.is_ascii_digit()) {
      match t.parse::<u32>() {
        Ok(v) => ce_vk_name(v).ok_or_else(|| {
          // Worth naming the likely cause: CE hands out codes of its own for
          // mouse and gamehackingdojo buttons, and no backend here can bind those --
          // `RegisterHotKey` and an X11 keygrab both want a keyboard key.
          // Reporting only "no name" reads like a bug in
          // the importer rather than a limit of the platform.
          format!("key code {v} (0x{v:X}) has no keyboard equivalent to bind -- CE mouse/gamehackingdojo keys are not bindable")
        })?,
        Err(_) => return Err(format!("{t:?} is not a number")),
      }
    } else {
      t.to_string()
    };
    if !combo.is_empty() {
      combo.push('+');
    }
    combo.push_str(&name);
  }
  if combo.is_empty() {
    return Err("no keys".to_string());
  }
  let canon = crate::ui::gtk::hotkeys::canon_combo(&combo);
  // `canon_combo` keeps the last non-modifier token as the key; a combo with
  // only modifiers is not bindable, so reject it.
  crate::ui::gtk::hotkeys::parse_combo(&canon).ok_or_else(|| format!("{canon:?} is not a bindable combo"))?;
  Ok(canon)
}

/// The hotkeys on one CE entry, and the reasons for the ones that cannot become
/// one of ours.
///
/// A hotkey is dropped rather than imported when its key code has no name here
/// or the resulting combo could never fire — a bare mouse button, say, which the
/// backends never see.  Dropping is right, because a binding that cannot work is
/// worse than no binding, but dropping *silently* is the bug this function exists
/// to prevent: a table can lose most of its hotkeys and look like a clean import.
fn ce_hotkeys_of(ce: &black_box::CtEntry) -> (Vec<black_box::EntryHotkey>, Vec<String>) {
  let mut rejected = Vec::new();
  let hotkeys = ce
    .hotkeys
    .iter()
    .filter_map(|hk| match ce_hotkey_combo(&hk.keys) {
      Ok(combo) => {
        let action = ce_hotkey_action(hk.action.as_deref());
        Some(black_box::EntryHotkey {
          combo,
          value: ce_hotkey_operand(hk, &action),
          action,
          description: hk.description.clone().unwrap_or_default(),
          // CE has no second operand element, and none of the verbs it names
          // take one, so there is nothing to parse back.
          value2: String::new(),
          active: true,
          fire_once: true,
        })
      }
      Err(why) => {
        rejected.push(format!("{}: {} (keys {:?})", ce.description.trim_matches('"'), why, hk.keys));
        None
      }
    })
    .collect();
  (hotkeys, rejected)
}

/// Every hotkey a whole table could not import, with the reason, in table order.
fn ce_hotkey_rejects(ce: &black_box::CtEntry, out: &mut Vec<String>) {
  out.extend(ce_hotkeys_of(ce).1);
  for child in &ce.ct_entries {
    ce_hotkey_rejects(child, out);
  }
}

/// CE `<Action>` verb → our per-entry verb.
///
/// CE writes the `TMemrecHotkeyAction` enum by name (`hotkeyactiontostring`),
/// so a table carries e.g. `Toggle Activation Allow Increase` or `Activate`.
/// Matching is done on a normalised form (lowercased, `_`/space collapsed)
/// rather than on substrings, because `Deactivate` contains `activate` and a
/// naive `contains("activate")` would send it to the freeze verb.
///
/// `Activate`/`Deactivate` deliberately map to `freeze`/`unfreeze`, not to
/// `enable`/`disable`: those two names already belong to Lua's
/// `MemoryRecord:setActive`, which only flips the entry's active flag and
/// never starts or stops a freeze.  See `black_box::EntryHotkey`.
fn ce_hotkey_action(action: Option<&str>) -> String {
  // CE appends the operand to the action for the value variants, e.g.
  // `Set Value: 100`; drop it before matching the verb.
  let a = action.unwrap_or_default().split(':').next().unwrap_or_default().to_ascii_lowercase();
  let a = a.trim().replace(['_', '-'], " ");
  let a = a.split_whitespace().collect::<Vec<_>>().join(" ");
  match a.as_str() {
    "activate" | "freeze" | "enable script" => "freeze",
    "deactivate" | "unfreeze" | "disable script" => "unfreeze",
    "set value" | "setvalue" => "set_value",
    "decrease value" | "decreasevalue" => "decrease_value",
    "increase value" | "increasevalue" => "increase_value",
    "toggle activation allow increase" | "toggle activation and allow increase" => "toggle_allow_increase",
    "toggle activation allow decrease" | "toggle activation and allow decrease" => "toggle_allow_decrease",
    // The rescan family.  CE hangs these on a scan result row and spells both the
    // action and the comparison into the name after a hyphen.  CE's own words are
    // kept verbatim on this side of the mapping — they are the literal text in
    // the file, so rewriting them would stop the match — but the verb they land on
    // is named `rescan_*`, after the button they press.  A bare `Next Scan` keeps
    // whatever comparison the panel is set to, so it maps to the unconditional
    // verb.
    "next scan" => "rescan",
    "next scan exact value" | "next scan equal value" => "rescan_equal",
    "next scan smaller than value" | "next scan less than value" => "rescan_less",
    "next scan bigger than value" | "next scan greater than value" => "rescan_greater",
    "next scan value between" | "next scan between value" => "rescan_between",
    "next scan increased value" => "rescan_increased",
    "next scan increased value by" => "rescan_increased_by",
    "next scan decreased value" => "rescan_decreased",
    "next scan decreased value by" => "rescan_decreased_by",
    "next scan unchanged value" => "rescan_unchanged",
    "next scan changed value" => "rescan_changed",
    // CE only ever names rescans, never a fresh scan, so this group exists for
    // the hotkeys a CT cannot express.  Kept because a table that imported every
    // CE verb would still be missing them.
    "new scan" => "new_scan",
    "new scan unknown initial value" | "new scan unknown value" => "new_scan_unknown",
    "new scan exact value" | "new scan equal value" => "new_scan_equal",
    "new scan smaller than value" | "new scan less than value" => "new_scan_less",
    "new scan bigger than value" | "new scan greater than value" => "new_scan_greater",
    "new scan value between" | "new scan between value" => "new_scan_between",
    // Bare "Toggle", "Toggle Activation" and anything unrecognised flip the
    // freeze / script, which is the least surprising fallback.
    _ => "toggle",
  }
  .to_string()
}

/// The operand a verb writes, from wherever CE happened to put it.
///
/// `action` is the already-mapped verb, and it decides whether there is an
/// operand at all.  `<Value>` belongs to every THotkey record rather than to the
/// verbs that use one, so a table can carry a stale `7` beside an `Activate`
/// that has no use for it; storing that would break the invariant the editor
/// writes with and the dispatcher reads with, which is that a verb without an
/// operand holds an empty one.  The predicate is the system's own, so the
/// importer cannot drift away from what the editor will later save.
///
/// CE writes the operand in a `<Value>` element beside `<Action>`, which is the
/// normal case and the only one a current CE produces.  Some hand-edited and
/// older-generation tables instead glue it onto the action string as
/// `Set Value: 100`, so both are accepted; the element wins when both are
/// present, because that is the one CE itself writes.
///
/// This matters more than it looks: an operand that is lost is not a hotkey
/// that fails to import, it is a hotkey that imports *and then does nothing*,
/// because `Set Value` with no value has nothing to write.
fn ce_hotkey_operand(hk: &black_box::Hotkey, action: &str) -> String {
  if !crate::ui::gtk::hotkeys::action_needs_value(action) {
    return String::new();
  }
  match hk.value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
    Some(v) => v.to_string(),
    None => ce_hotkey_value(hk.action.as_deref()),
  }
}

/// Operand CE glued onto the `<Action>` string for the value variants, e.g.
/// the `100` in `Set Value: 100`.  Empty for every other verb.
fn ce_hotkey_value(action: Option<&str>) -> String {
  let Some(a) = action else { return String::new() };
  let mut it = a.splitn(2, ':');
  let verb = it.next().unwrap_or_default();
  let Some(rest) = it.next() else { return String::new() };
  let verb = verb.trim().to_ascii_lowercase().replace(['_', '-'], " ");
  let verb = verb.split_whitespace().collect::<Vec<_>>().join(" ");
  if matches!(verb.as_str(), "set value" | "setvalue" | "decrease value" | "decreasevalue" | "increase value" | "increasevalue") {
    rest.trim().to_string()
  } else {
    String::new()
  }
}

fn parse_ce_dropdown(text: &str) -> Vec<DropdownItem> {
  text
    .lines()
    .filter_map(|line| {
      let line = line.trim();
      if line.is_empty() {
        return None;
      }
      let mut parts = line.splitn(2, ':');
      let val = parts.next().unwrap_or("").trim().to_string();
      let desc = parts.next().unwrap_or("").trim().to_string();
      if desc.is_empty() { None } else { Some(DropdownItem { description: desc, value: val }) }
    })
    .collect()
}

/// Resolve an address expression (`target.exe+635DB4`, `0x1234`, `sym+0x10`)
/// to a numeric address using Host symbols, module info, and `eval_expr`.
/// Returns 0 if unresolvable.
pub(crate) fn eval_addr(aps: &crate::AppState, expr: &str) -> u64 {
  let bitness = aps.bitness;
  let host = aps.script_host.read().clone();
  let syms = host.as_ref().map(|h| h.symbols()).unwrap_or_default();
  let mods: Vec<(String, u64, usize)> = aps.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
  let read_ptr = |addr: u64| -> Option<u64> {
    let psz = black_box::pointer_size(bitness) as u64;
    let pi = aps.proc_info.as_ref()?;
    let bytes = black_box::read(&pi.proc, addr as usize, psz as usize).ok()?;
    if bytes.len() as u64 == psz { Some(black_box::bytes_to_ptr(&bytes, bitness)) } else { None }
  };
  black_box::resolve_expr(expr, &syms, &mods, &read_ptr, bitness)
}

/// Convert a CE `<Color>` element (Delphi TColor hex, e.g. `C0C0C0`,
/// BGR byte order) to the internal `R<<24 | G<<16 | B<<8 | A` layout.
/// Returns 0 (no colour) for unparseable values and Delphi system-colour refs.
fn ce_colour_to_u32(c: &str) -> u32 {
  let clean = c.trim().trim_start_matches('#').trim_start_matches("0x").trim_start_matches("0X");
  let v = u32::from_str_radix(clean, 16).unwrap_or(0);
  if v == 0 || v & 0xFF00_0000 != 0 {
    return 0;
  }
  let r = v & 0xFF;
  let g = (v >> 8) & 0xFF;
  let b = (v >> 16) & 0xFF;
  (r << 24) | (g << 16) | (b << 8) | 0xFF
}

fn entry_from_ct_entry(ce: &black_box::CtEntry, id: u64) -> ScrollEntry {
  let is_none = ce.group_header == Some(true);
  let typ = if is_none { VType::None } else {
    ce.variable_type.as_deref().and_then(ce_type_to_vtype).unwrap_or(VType::Bit32)
  };


  let address = if is_none { None } else {
    ce.address.as_deref().filter(|a| !a.is_empty()).map(|a| a.to_string())
  };

  let offsets: Vec<u64> = if is_none {
    Vec::new()
  } else {
    ce.offsets
      .iter()
      .filter_map(|o| {
        let clean = o.trim_start_matches("0x").trim_start_matches("0X");
        u64::from_str_radix(clean, 16).ok()
      })
      .collect()
  };
  let pointer = if is_none { false } else { !offsets.is_empty() };

  let colour = ce.color.as_deref().map(ce_colour_to_u32).unwrap_or(0);

  let dropdown = if is_none { None } else { ce.dropdown_list.as_deref().map(parse_ce_dropdown) };

  let (script, lang) = if is_none {
    (String::new(), 0)
  } else if let Some(ref asm) = ce.assembler_script {
    (asm.clone(), 1u32)
  } else if let Some(ref lua) = ce.lua_script {
    (lua.clone(), 3u32)
  } else {
    (String::new(), 0)
  };

  let name = ce.description.trim_matches('"').to_string();

  // CE `<Hotkeys>` round-trip: `<Keys>` holds Windows virtual-key codes, so map
  // them to GDK keyval names and let the shared canonicaliser build the combo.
  // An entry may carry several, and each one becomes its own hotkey rather than
  // the last replacing the rest.
  let (hotkeys, _rejected) = ce_hotkeys_of(ce);

  ScrollEntry {
    id,
    index: id,
    name,
    typ,
    address,
    value: None,
    pointer,
    offsets,
    script,
    lang,
    colour,
    overwrite: OverwriteMode::None,
    enabled: false,
    readonly: false,
    hex: if is_none { false } else { ce.show_as_hex.unwrap_or(false) },
    signed: if is_none { false } else { ce.show_as_signed.unwrap_or(false) },
    expanded: false,
    child: None,
    dropdown,
    flag: false,
    flag_value: None,
    dropdown_desc_only: false,
    endianness: black_box::Endian::machine(),
    hotkeys,
  }
}

fn ct_entry_to_scroll_entries(ce: &black_box::CtEntry, next_id: &mut u64) -> Vec<ScrollEntry> {
  let my_id = *next_id;
  *next_id += 1;
  let parent = entry_from_ct_entry(ce, my_id);

  let children: Vec<ScrollEntry> = ce
    .ct_entries
    .iter()
    .flat_map(|child_ce| {
      let mut v = vec![];
      let child_id = *next_id;
      *next_id += 1;
      let mut child = entry_from_ct_entry(child_ce, child_id);
      child.child = Some(my_id);
      v.push(child);
      for grandchild in &child_ce.ct_entries {
        v.extend(ct_entry_flatten(grandchild, child_id, next_id));
      }
      v
    })
    .collect();

  let mut result = vec![parent];
  result.extend(children);
  result
}

fn ct_entry_flatten(ce: &black_box::CtEntry, parent_id: u64, next_id: &mut u64) -> Vec<ScrollEntry> {
  let my_id = *next_id;
  *next_id += 1;
  let mut entry = entry_from_ct_entry(ce, my_id);
  entry.child = Some(parent_id);

  let mut result = vec![entry];
  for child in &ce.ct_entries {
    result.extend(ct_entry_flatten(child, my_id, next_id));
  }
  result
}


/// True from the moment a script activation is handed to the worker until its
/// reply comes back.
///
/// Two activations genuinely cannot overlap: the worker is one thread with one
/// receiver, `dbg_handle` is global, and a single activation stops and restarts
/// the target dozens of times.  So a second request could never run at the same
/// time -- it queued, and it queued *silently*, which is the worst of the three
/// possible answers: the checkbox flipped to enabled the instant it was clicked
/// while the script that had not run yet was the thing that would actually turn
/// the target on.  Refusing it here, at the one place every activation passes, is
/// what keeps that checkbox honest.
static ACTIVATION_BUSY: AtomicBool = AtomicBool::new(false);

/// Claim the activation slot.  False means another one is already in flight and
/// the caller must not proceed.
fn activation_begin() -> bool {
  ACTIVATION_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

/// Release the activation slot.  Called from the reply bridge, including its
/// `Closed` arm: the worker dropping its sender is how a script that never
/// answers -- a dead worker thread, a send into a closed queue -- still lets the
/// next activation through instead of wedging the latch permanently.
fn activation_end() {
  ACTIVATION_BUSY.store(false, Ordering::Release);
}

fn notify_busy(mwin: &gtk::ApplicationWindow, aps_c: &Arc<RwLock<AppState>>) {
  let msg = "Another script is still being activated.";
  crate::log!("[Script] refused a second activation: {msg}");
  crate::ui::gtk::notify::notify(mwin, aps_c, kutility::UIMessage::new("Busy", msg));
}

/// Hand one script activation to the worker and bridge its reply back.
///
/// The row toggle, the Lua `setActive` hotkey and the row action all used to
/// build their own `RunScript` task and their own copy of the reply bridge, so
/// the failure path had to be kept right in three places -- and the editor's
/// Execute had no guard at all.  One function is the only version of this where
/// "an activation cannot be started while one is running" is actually true.
/// `entries_c` is `None` for a run that belongs to no row -- the editor's Execute
/// and the Lua console -- because there is no checkbox there to put back.
/// `on_result` receives the worker's reply: the scroll rows pass a no-op because
/// they surface it as a toast, and the editor windows pass something that writes
/// it into their output buffer.
///
/// The reply arrives through a bridge rather than a blocking `recv` on purpose.
/// The old editor and console paths called `rx.recv()` on the GTK thread, which
/// froze the whole window -- no repaint, no input -- for the entire activation.
pub(crate) fn dispatch_activation<F: Fn() + Clone + 'static, R: Fn(String) + Clone + 'static>(
  entries_c: Option<&Arc<RwLock<Vec<ScrollEntry>>>>,
  aps_c: &Arc<RwLock<AppState>>,
  mwin_c: gtk::ApplicationWindow,
  dr: F,
  tag: &'static str,
  code: String,
  lang: u32,
  entry_id: u64,
  is_now_enabled: bool,
  was_enabled: bool,
  on_result: R,
) {
  if aps_c.read().proc_info.as_ref().map(|p| p.id).unwrap_or(0) <= 0 {
    return;
  }
  if !activation_begin() {
    // A row caller has already flipped its flag by the time it gets here, so put
    // it back: refusing the activation but leaving the checkbox ticked would
    // report a state the target is not in, which is the exact lie this latch
    // exists to stop.
    if let Some(entries) = entries_c {
      let mut guard = entries.write();
      if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
        e.enabled = was_enabled;
      }
    }
    dr();
    notify_busy(&mwin_c, aps_c);
    return;
  }
  let (tx, rx) = crossbeam::channel::bounded(1);
  let sent = aps_c.read().tsk.ch.0.send(WorkerTask::RunScript(code, lang, tx, entry_id, is_now_enabled));
  if sent.is_err() {
    // The worker is gone, so nothing will ever reply and nothing will ever
    // release the latch.  Hand it back here rather than refusing every
    // activation for the rest of the session.
    activation_end();
    return;
  }
  let entries_c2 = entries_c.cloned();
  let aps_c2 = aps_c.clone();
  let mwin_c2 = mwin_c.clone();
  let dr_c = dr.clone();
  let on_result_c = on_result.clone();
  // One-shot idle handler: shows the result without blocking the main thread.
  kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
    ChMsg::Data(out) => {
      activation_end();
      crate::log!("[{tag}] {out}");
      on_result_c(out.clone());
      if (out.starts_with("Error:") || out.starts_with("Script panicked:")) && is_now_enabled {
        // Revert enabled flag on ENABLE failure.  A run with no row has nothing
        // to revert, so it skips rather than reporting a revert that did not
        // happen.
        if let Some(entries) = entries_c2.as_ref() {
          let mut guard = entries.write();
          if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
            e.enabled = was_enabled;
          }
          drop(guard);
          dr_c();
          crate::ui::gtk::notify::notify(&mwin_c2, &aps_c2, kutility::UIMessage::new("Script Error", &out));
        }
      }
      gtk::glib::ControlFlow::Break
    }
    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
    ChMsg::Closed => {
      activation_end();
      gtk::glib::ControlFlow::Break
    }
  });
}

pub fn scroll_ui(aps: Arc<RwLock<AppState>>, entry_rx: crossbeam::channel::Receiver<ScrollEntry>, mwin: &gtk::ApplicationWindow) -> gtk::Box {
  let consts = crate::CONSTS.clone();
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);

  let vlist = VirtualScrollList::new::<ScrollRowObject>();

  let bin_path = snapshot_bin_path();
  let ron_path = snapshot_path();
  if let Some(parent) = ron_path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }

  let entries: Arc<RwLock<Vec<ScrollEntry>>> = Arc::new(RwLock::new(Vec::new()));
  *SCROLL_ENTRIES.lock().unwrap() = Some(entries.clone());
  let current_scale: Arc<RwLock<Option<gtk::Scrollbar>>> = Arc::new(RwLock::new(None));
  let next_id: Arc<RwLock<u64>> = Arc::new(RwLock::new(1));
  let search_filter: Arc<RwLock<String>> = Arc::new(RwLock::new(String::new()));
  let history = Arc::new(ScrollHistory::new());

  // ── top bar: search + add button ─────────────────────────
  let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  top_bar.set_margin_start(consts.margin);
  top_bar.set_margin_end(consts.margin);
  top_bar.set_margin_top(consts.margin / 2);
  top_bar.set_margin_bottom(consts.margin / 2);

  let search_entry = gtk::Entry::new();
  search_entry.set_placeholder_text(Some(&Strings::RowScrSearchPh.get()));
  search_entry.set_hexpand(true);
  top_bar.append(&search_entry);

  let add_btn = gtk::Button::with_label("✚");
  add_btn.set_tooltip_text(Some("Add new entry"));
  add_btn.set_css_classes(&["flat", "circular"]);
  top_bar.append(&add_btn);

  let loc_lbl = gtk::Label::new(None);
  loc_lbl.set_use_markup(true);
  loc_lbl.set_markup("<b>&lt;/&gt;</b>");
  let loc_btn = gtk::Button::builder().child(&loc_lbl).css_classes(["flat", "circular"]).build();
  top_bar.append(&loc_btn);
  saved_locations::register_saved_locations_tooltip(&loc_btn);

  vbox.append(&top_bar);
  vbox.append(&vlist.container);

  // ── filtered refresh helper ──────────────────────────────
  // Must be a closure so all mutations go through the same filter.
  // `persist` saves RON + bin without rebuilding rows; `do_refresh`
  // additionally rebuilds the listbox.
  let persist = {
    let entries = entries.clone();
    let bin_path = bin_path.clone();
    let filter = search_filter.clone();
    let ron_path = ron_path.clone();
    let history = history.clone();
    move || {
      history.observe(&entries.read());
      let filtered = filtered_entries(&entries.read(), &filter.read());
      write_snapshot(&ron_path, &entries.read(), &SAVED_LOCATIONS.lock().unwrap());
      if let Err(e) = write_entries(&bin_path, &filtered) {
        crate::log!("write_entries failed: {e}");
      }
      // Keep the global/in-app hotkey backend in sync with the persisted set.
      crate::ui::gtk::hotkeys::resync();
      refresh_actions();
    }
  };
  // Expose the persist closure to the Settings Hotkeys tab (FEAT 1).
  *PERSIST_HOOK.lock().unwrap() = Some(Box::new(persist.clone()));
  let do_refresh = {
    let persist = persist.clone();
    let lb = vlist.container.clone();
    let vlist_c = vlist.clone();
    let model = vlist.model.clone();
    let cs = current_scale.clone();
    let bin_path = bin_path.clone();
    let aps_c = aps.clone();
    move || {
      persist();
      refresh_listbox(&lb, &vlist_c, &model, &bin_path, &cs, aps_c.read().set.scroll_step);
    }
  };

  // ── search changed ───────────────────────────────────────
  {
    let dr = do_refresh.clone();
    let sf = search_filter.clone();
    search_entry.connect_changed(move |entry| {
      *sf.write() = entry.text().to_string();
      dr();
    });
  }

  // ── restore last scroll on startup ───────────────────────
  if aps.read().set.restore_last_scroll {
    let (loaded_entries, loaded_codes) = load_snapshot(&ron_path);
    if loaded_entries.is_empty() && loaded_codes.is_empty() {
      let _ = std::fs::write(&bin_path, &[]);
    } else {
      let ids: Vec<u64> = loaded_entries.iter().map(|e| e.id).collect();
      *next_id.write() = ids.iter().max().copied().unwrap_or(0) + 1;
      *entries.write() = loaded_entries;
      *SAVED_LOCATIONS.lock().unwrap() = loaded_codes;
      do_refresh();
    }
  } else {
    // Restore disabled: skip the load, but keep the file.  This branch used
    // to delete the snapshot, so one launch with the box off destroyed the
    // list outright — there was nothing left for the next launch to read.
    crate::log!("[scroll] restore disabled; snapshot kept at {}", ron_path.display());
    let _ = std::fs::write(&bin_path, &[]);
  }

  // ── auto-hide scrollbar ──────────────────────────────────
  {
    let cs = current_scale.clone();
    let motion = gtk::EventControllerMotion::new();
    motion.connect_enter(move |_, _, _| {
      if let Some(ref scale) = *cs.read() {
        scale.set_opacity(1.0);
      }
    });
    let cs = current_scale.clone();
    motion.connect_leave(move |_| {
      if let Some(ref scale) = *cs.read() {
        scale.set_opacity(0.7);
      }
    });
    vlist.container.add_controller(motion);
  }

  // ── multi-selection state ──────────────────────────────────
  let sel: Rc<RefCell<std::collections::HashSet<u64>>> = Rc::new(RefCell::new(std::collections::HashSet::new()));
  let pending_plain: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
  let anchor_idx: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
  let right_click_row: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
  let right_click_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
  let right_click_id: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
  vlist.listbox.set_selection_mode(gtk::SelectionMode::None);

  // Primary click: handle shift+click (range) and ctrl+click (toggle)
  {
    let sel = sel.clone();
    let sel_release = sel.clone();
    let pending_press = pending_plain.clone();
    let anchor_idx = anchor_idx.clone();
    let lb = vlist.listbox.clone();
    let model = vlist.model.clone();
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_PRIMARY);
    click.connect_pressed(move |g, n_press, _, y| {
      if n_press != 1 {
        return;
      }
      pending_press.borrow_mut().take();
      dnd::take_drag_started();
      let Some(row) = lb.row_at_y(y as i32) else { return };
      let idx = row.index() as u32;
      let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
      let ctrl = g.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
      let Some(item) = model.item(idx) else { return };
      let Some(obj) = item.downcast_ref::<ScrollRowObject>() else { return };
      let id = obj.id().parse::<u64>().unwrap_or(0);

      if shift {
        let anchor = anchor_idx.borrow().unwrap_or(idx);
        let (lo, hi) = if anchor <= idx { (anchor, idx) } else { (idx, anchor) };
        let mut out = sel.borrow_mut();
        out.clear();
        for i in lo..=hi {
          if let Some(item) = model.item(i) {
            if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
              if let Ok(id) = obj.id().parse::<u64>() {
                out.insert(id);
              }
            }
          }
        }
        drop(out);
        sync_scroll_sel(&lb, &model, &sel.borrow());
      } else if ctrl {
        let mut out = sel.borrow_mut();
        if out.contains(&id) {
          out.remove(&id);
        } else {
          out.insert(id);
        }
        drop(out);
        sync_scroll_sel(&lb, &model, &sel.borrow());
      } else if sel.borrow().contains(&id) {
        *pending_press.borrow_mut() = Some(id);
      } else {
        let mut out = sel.borrow_mut();
        out.clear();
        out.insert(id);
        drop(out);
        sync_scroll_sel(&lb, &model, &sel.borrow());
      }
      *anchor_idx.borrow_mut() = Some(idx);
    });
    let pending_release = pending_plain.clone();
    let lb_release = vlist.listbox.clone();
    let model_release = vlist.model.clone();
    click.connect_released(move |_, _, _, _| {
      let Some(id) = pending_release.borrow_mut().take() else { return };
      if dnd::take_drag_started() {
        return;
      }
      let mut out = sel_release.borrow_mut();
      out.clear();
      out.insert(id);
      drop(out);
      sync_scroll_sel(&lb_release, &model_release, &sel_release.borrow());
    });
    vlist.listbox.add_controller(click);
  }

  // Re-sync visual selection whenever the model changes (e.g. after refresh)
  {
    let lb = vlist.listbox.clone();
    let model = vlist.model.clone();
    let sel = sel.clone();
    vlist.model.connect_items_changed(move |_, _, _, _| {
      sync_scroll_sel(&lb, &model, &sel.borrow());
    });
  }

  // Keyboard shortcuts: Ctrl+A (select all), Ctrl+C (copy), Ctrl+V (paste), Delete/Backspace
  {
    let lb = vlist.listbox.clone();
    let container = vlist.container.clone();
    let model = vlist.model.clone();
    let sel = sel.clone();
    let entries = entries.clone();
    let dr = do_refresh.clone();
    let mwin_owned = mwin.clone();
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.connect_key_pressed(move |_, keyval, _code, state| {
      if keyval == gtk::gdk::Key::z && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        let _ = gtk::prelude::WidgetExt::activate_action(&container, "scroll.undo", None::<&gtk::glib::Variant>);
        return gtk::glib::Propagation::Stop;
      }
      if keyval == gtk::gdk::Key::a && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        let mut out = sel.borrow_mut();
        out.clear();
        for i in 0..model.len() {
          if let Some(item) = model.item(i as u32) {
            if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
              if let Ok(id) = obj.id().parse::<u64>() {
                out.insert(id);
              }
            }
          }
        }
        drop(out);
        sync_scroll_sel(&lb, &model, &sel.borrow());
        return gtk::glib::Propagation::Stop;
      }
      if keyval == gtk::gdk::Key::c && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        let ids = sel.borrow().clone();
        if !ids.is_empty() {
          copy_entries_to_clipboard(&entries.read(), &ids);
        }
        return gtk::glib::Propagation::Stop;
      }
      if keyval == gtk::gdk::Key::v && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        let _ = gtk::prelude::WidgetExt::activate_action(&container, "scroll.paste-entries", None::<&gtk::glib::Variant>);
        return gtk::glib::Propagation::Stop;
      }
      if keyval == gtk::gdk::Key::Delete || keyval == gtk::gdk::Key::BackSpace {
        let ids_to_remove: Vec<u64> = {
          let s = sel.borrow();
          if !s.is_empty() {
            s.iter().copied().collect()
          } else {
            return gtk::glib::Propagation::Stop;
          }
        };
        let count = ids_to_remove.len();
        let msg = Strings::ScrDelMsg.get().replacen("{}", &count.to_string(), 1);
        let win = mwin_owned.clone();
        let entries_c = entries.clone();
        let sel_c = sel.clone();
        let dr_c = dr.clone();
        let dlg = gtk::AlertDialog::builder().modal(true).message(&msg).buttons(["Cancel", "Delete"]).default_button(1).cancel_button(0).build();
        dlg.choose(Some(&win), None::<&gtk::gio::Cancellable>, move |res| {
          if res == Ok(1) {
            {
              let mut guard = entries_c.write();
              guard.retain(|e| !ids_to_remove.contains(&e.id));
            }
            sel_c.borrow_mut().clear();
            dr_c();
          }
        });
        return gtk::glib::Propagation::Stop;
      }
      gtk::glib::Propagation::Proceed
    });
    vlist.listbox.add_controller(key_ctrl);
  }

  // ── expand/collapse channel ──────────────────────────────
  {
    let (expand_tx, expand_rx) = crossbeam::channel::unbounded::<u64>();
    *EXPAND_CHANNEL.lock().unwrap() = Some(expand_tx);
    let dr = do_refresh.clone();
    let entries_c = entries.clone();
    gtk::glib::source::timeout_add_local(std::time::Duration::from_millis(100), move || {
      let mut changed = false;
      {
        let mut guard = entries_c.write();
        while let Ok(entry_id) = expand_rx.try_recv() {
          if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
            e.expanded = !e.expanded;
            changed = true;
          }
        }
      }
      if changed {
        dr();
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── ACTION_CHANNEL handler (row buttons) ─────────────────
  {
    let (action_tx, action_rx) = crossbeam::channel::unbounded::<(u64, String)>();
    *ACTION_CHANNEL.lock().unwrap() = Some(action_tx);
    let dr = do_refresh.clone();
    let persist_c = persist.clone();
    let entries_c = entries.clone();
    let aps_c = aps.clone();
    let mwin_c = mwin.clone();
    let bin_path_c = bin_path.clone();
    let ron_path_c = ron_path.clone();
    let cs = current_scale.clone();
    let lb = vlist.container.clone();
    let model = vlist.model.clone();
    let vlist_c = vlist.clone();
    let sf_c = search_filter.clone();
    kutility::gtk::bridge_channel(action_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data((entry_id, raw_action)) => {
        // Per-entry hotkeys pack their operands onto the verb
        // (`set_value\x1f100`, or `rescan_between\x1f10\x1f20` for the one
        // verb with two); everything downstream sees the verb alone.
        let (action, hk_value, hk_value2) = crate::ui::gtk::hotkeys::decode_action(&raw_action);
        let action = action.to_string();
        // A scan verb is `Some((which scan, comparison to force))`; a forced
        // comparison of `None` is the bare verb, which keeps the panel's own.
        // `None` here means the verb acts on the entry instead.
        let scan_verb = crate::ui::gtk::hotkeys::scan_verb(&action);
        match action.as_str() {
          // Every verb that flips or steers the freeze / script state.  CE
          // calls these `mrhToggleActivation` (plus its allow-increase /
          // allow-decrease variants) and `mrhActivate` / `mrhDeactivate`.
          "toggle" | "toggle_allow_increase" | "toggle_allow_decrease" | "freeze" | "unfreeze" => {
            let script_info;
            {
              let mut guard = entries_c.write();
              if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
                if e.typ == VType::Script {
                  let prev = e.enabled;
                  // `mrhActivate` / `mrhDeactivate` steer the script; only the
                  // `toggle*` verbs flip it.  Steering to the state it is
                  // already in is a no-op rather than a second ENABLE run.
                  let want = match action.as_str() {
                    "freeze" => true,
                    "unfreeze" => false,
                    _ => !prev,
                  };
                  e.enabled = want;
                  script_info = if want != prev { Some((e.script.clone(), e.lang, prev)) } else { None };
                } else {
                  script_info = None;
                  // The allow-increase / allow-decrease variants select the
                  // matching `OverwriteMode`, which the freeze worker already
                  // knows how to honour; `freeze` is the plain exact freeze.
                  e.overwrite = match action.as_str() {
                    "freeze" => OverwriteMode::Exact,
                    "unfreeze" => OverwriteMode::None,
                    "toggle_allow_increase" => if e.overwrite == OverwriteMode::None { OverwriteMode::Increasable } else { OverwriteMode::None },
                    "toggle_allow_decrease" => if e.overwrite == OverwriteMode::None { OverwriteMode::Decreasable } else { OverwriteMode::None },
                    _ => if e.overwrite == OverwriteMode::None { OverwriteMode::Exact } else { OverwriteMode::None },
                  };
                  if e.overwrite == OverwriteMode::Exact {
                    // Freezing needs a target value: adopt the row's current
                    // (live-read) value when it is meaningful.
                    for i in 0..model.len() {
                      if let Some(item) = model.item(i as u32)
                        && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
                        && obj.id() == entry_id.to_string()
                      {
                        let v = obj.value().to_string();
                        if !v.is_empty() && v != Strings::ErrRead.get() {
                          e.value = Some(v);
                        }
                        break;
                      }
                    }
                  } else {
                    e.value = None;
                  }
                }
              } else {
                script_info = None;
              }
            }
            // Execute script section on toggle
            if let Some((script, lang, was_enabled)) = script_info {
              let is_now_enabled = !was_enabled;
              let run_script = match lang {
                1 => {
                  // CE: extract appropriate section
                  let section = if is_now_enabled { "ENABLE" } else { "DISABLE" };
                  let section_code = black_box::extract_ce_section(&script, section);
                  if section_code.trim().is_empty() { None } else { Some((section_code, lang)) }
                }
                _ => {
                  // BBS/Rhai: run whole script only on enable
                  if is_now_enabled && !script.trim().is_empty() {
                    Some((script, lang))
                  } else {
                    None
                  }
                }
              };
              if let Some((code, l)) = run_script {
                dispatch_activation(Some(&entries_c), &aps_c, mwin_c.clone(), dr.clone(), "Script toggle", code, l, entry_id, is_now_enabled, was_enabled, |_| {});
              }
            }
            // Update just the toggled row in place: a full listbox rebuild
            // re-creates every row from the bin, so unfrozen rows briefly
            // show an empty value until the live refresh fills them in again
            // (the "all values flash" effect when freezing one entry).
            {
              let b01 = {
                let guard = entries_c.read();
                guard.iter().find(|e| e.id == entry_id).map(|e| if e.typ == VType::Script || e.typ == VType::None {
                  (if e.enabled { 1 } else { 0 }) | (if e.readonly { 2 } else { 0 })
                } else {
                  ((e.overwrite as u32) & 0b11) | (if e.readonly { 2 } else { 0 })
                })
              };
              if let Some(b01) = b01 {
                for i in 0..model.len() {
                  if let Some(item) = model.item(i as u32)
                    && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
                    && obj.id() == entry_id.to_string()
                  {
                    obj.set_flags((obj.flags() & !0b11) | b01);
                    break;
                  }
                }
              }
            }
            persist_c();
          }
          // The scan family.  These act on the scanner rather than on the entry,
          // so no entry state changes and there is nothing to persist — the scan
          // itself is the whole effect.  The operands are forwarded untouched,
          // including an empty one, because a per-entry hotkey carries its own
          // value; it is the comparison, not this arm, that knows how many it
          // wants.
          _ if let Some((kind, st)) = scan_verb => {
            if !crate::ui::gtk::scanner::run_scan_hotkey_at(kind, st, None, Some(hk_value), Some(hk_value2)) {
              crate::log!("[hotkey] {action} on entry {entry_id} ignored: no scanner panel can run that right now");
            }
          }
          "enable" | "disable" => {
            // Lua `mr:setActive(...)` / `mr["Active"] = ...` forces the entry's
            // active flag in a given direction rather than flipping it.  If the
            // state actually changes, run the script exactly like a toggle that
            // arrives at that state; value entries just mark the flag (no
            // overwrite/freeze change).
            let target = action == "enable";
            let script_info;
            {
              let mut guard = entries_c.write();
              if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
                if e.typ == VType::Script {
                  let prev = e.enabled;
                  e.enabled = target;
                  script_info = if prev != target { Some((e.script.clone(), e.lang, prev)) } else { None };
                } else {
                  e.enabled = target;
                  script_info = None;
                }
              } else {
                script_info = None;
              }
            }
            // Execute the script section exactly like a toggle into that state.
            if let Some((script, lang, was_enabled)) = script_info {
              let is_now_enabled = target;
              let run_script = match lang {
                1 => {
                  let section = if is_now_enabled { "ENABLE" } else { "DISABLE" };
                  let section_code = black_box::extract_ce_section(&script, section);
                  if section_code.trim().is_empty() { None } else { Some((section_code, lang)) }
                }
                _ => {
                  if is_now_enabled && !script.trim().is_empty() {
                    Some((script, lang))
                  } else {
                    None
                  }
                }
              };
              if let Some((code, l)) = run_script {
                dispatch_activation(Some(&entries_c), &aps_c, mwin_c.clone(), dr.clone(), "Script enable/disable", code, l, entry_id, is_now_enabled, was_enabled, |_| {});
              }
            }
            // Update just the changed row in place + persist.
            {
              let b01 = {
                let guard = entries_c.read();
                guard.iter().find(|e| e.id == entry_id).map(|e| if e.typ == VType::Script || e.typ == VType::None {
                  (if e.enabled { 1 } else { 0 }) | (if e.readonly { 2 } else { 0 })
                } else {
                  ((e.overwrite as u32) & 0b11) | (if e.readonly { 2 } else { 0 })
                })
              };
              if let Some(b01) = b01 {
                for i in 0..model.len() {
                  if let Some(item) = model.item(i as u32)
                    && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
                    && obj.id() == entry_id.to_string()
                  {
                    obj.set_flags((obj.flags() & !0b11) | b01);
                    break;
                  }
                }
              }
            }
            persist_c();
          }
          "disable_all" => {
            // Target process detached/exited: mark every entry disabled so
            // the UI reflects that no scripts/freezes are active anymore.
            let changed = {
              let mut guard = entries_c.write();
              let mut changed = false;
              for e in guard.iter_mut() {
                if e.typ == VType::Script {
                  changed |= e.enabled;
                  e.enabled = false;
                } else {
                  changed |= e.overwrite == OverwriteMode::Exact;
                  e.overwrite = OverwriteMode::None;
                }
              }
              changed
            };
            if changed {
              persist_c();
              dr();
            }
          }
          // CE's value verbs.  `set_value` writes the operand directly; the two
          // arithmetic forms apply it to whatever the row is currently showing
          // and then reuse the `setval:` path, so validation, pointer chasing
          // and read-back verification all behave identically.
          "set_value" | "increase_value" | "decrease_value" => {
            let operand = hk_value.trim();
            if operand.is_empty() {
              crate::log!("[hotkey] {action} on entry {entry_id} ignored: no value configured");
            } else {
              let mut value = operand.to_string();
              if action != "set_value" {
                let (vt, hex_on) = { entries_c.read().iter().find(|e| e.id == entry_id).map(|e| (e.typ, e.hex)).unwrap_or((VType::None, false)) };
                // Prefer the live value the row displays, falling back to the
                // stored one, which is what a frozen entry reports.
                let mut current = (0..model.len())
                  .filter_map(|i| model.item(i as u32))
                  .find_map(|item| item.downcast_ref::<ScrollRowObject>().filter(|o| o.id() == entry_id.to_string()).map(|o| o.value().to_string()))
                  .unwrap_or_default();
                if current.is_empty() || current == Strings::ErrRead.get() {
                  current = entries_c.read().iter().find(|e| e.id == entry_id).and_then(|e| e.value.clone()).unwrap_or_default();
                }
                match arith_value(&current, operand, vt, hex_on, action == "increase_value") {
                  Ok(v) => value = v,
                  Err(e) => crate::log!("[hotkey] {action} on entry {entry_id} failed: {e}"),
                }
              }
              if !value.is_empty()
                && let Some(tx) = ACTION_CHANNEL.lock().unwrap().as_ref()
              {
                let _ = tx.send((entry_id, format!("setval:{value}")));
              }
            }
          }
          a if a.starts_with("setval:") => {
            let value = a["setval:".len()..].to_string();
            let info = {
              let guard = entries_c.read();
              guard.iter().find(|e| e.id == entry_id).map(|e| (e.address.clone(), e.typ, e.hex, e.pointer, e.offsets.clone(), e.endianness))
            };
            let mut write_ok = false;
            let proc = { aps_c.read().proc_info.as_ref().map(|pi| pi.id).filter(|&p| p > 0) };
            if let (Some((addr, vt, hex_on, pointer, offsets, endian)), Some(proc)) = (info, proc) {
              if let Err(e) = validate_value(&value, vt, hex_on) {
                crate::log!("[scroll] setval id={entry_id} rejected (invalid value for {:?}): {e}", vt);
                crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), format!("Invalid value: {e}")));
              } else {
                let aps = aps_c.read();
                let base = eval_addr(&aps, addr.as_deref().unwrap_or("")) as usize;
                let target = if pointer && !offsets.is_empty() {
                  match crate::ui::gtk::scroll::resolve_pointer_chain_addr(&aps.proc_info.as_ref().unwrap().proc, aps.bitness, base, &offsets) {
                    Some(resolved) => resolved,
                    None => {
                      // Written at the base rather than dropped, so the write
                      // still lands somewhere the user can see -- but at an
                      // address the chain did not ask for, which is exactly the
                      // kind of write a later fault would be blamed on.
                      crate::log!("[scroll] setval id={entry_id} chain {offsets:?} did not resolve (base {base:#x}) -- writing the base");
                      base
                    }
                  }
                } else {
                  base
                };
                drop(aps);
                if target != 0 {
                  let bytes = if hex_on { value_to_bytes_hex_e(&value, vt, endian) } else { value_to_bytes_e(&value, vt, endian) };
                  match black_box::write(&black_box::Process::Unix(proc), target, &bytes) {
                    Ok(()) => {
                      write_ok = true;
                      // Single immediate verify read (no delay window, no burst).
                      // A mismatch just means the target rewrote the cell — the
                      // write itself succeeded, so the UI still confirms it.
                      let readback = black_box::read(&black_box::Process::Unix(proc), target, bytes.len()).map(|rb| rb == bytes).unwrap_or(true);
                      crate::log!(
                        "[scroll] setval id={} addr={:#x} addr_str={:?} len={} readback={}",
                        entry_id, target, addr, bytes.len(),
                        if readback { "match" } else { "reverted" }
                      );
                    }
                    Err(e) => {
                      let es = e.to_string();
                      crate::log!("[scroll] setval id={entry_id} write to {target:#x} ({:?}) failed: {es}", addr);
                      crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), format!("Write failed: {es}")));
                    }
                  }
                } else {
                  crate::log!("[scroll] setval id={entry_id} rejected (address {addr:?} resolved to 0)");
                  crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), "Write failed: address resolved to 0"));
                }
              }
            } else {
              crate::log!("[scroll] setval id={entry_id} rejected (no process attached, or the entry has no address)");
              crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), "Write failed: no process attached or no address"));
            }
            if write_ok {
              crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MsgTitleWritten.get(), format!("Written: {value}")));
              {
                let mut guard = entries_c.write();
                if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
                  // Only frozen entries carry a stored value; unfrozen ones
                  // always display the current read, so the set value is not
                  // stored or persisted.
                  if e.overwrite != OverwriteMode::None {
                    e.value = Some(value.clone());
                  } else {
                    e.value = None;
                  }
                }
              }
              for i in 0..model.len() {
                if let Some(item) = model.item(i as u32)
                  && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
                  && obj.id() == entry_id.to_string()
                {
                  obj.set_value(value.as_str());
                  break;
                }
              }
              persist_c();
            }
          }
          "flag" => {
            let info = {
              let guard = entries_c.read();
              guard.iter().find(|e| e.id == entry_id).map(|e| (e.address.clone(), e.flag_value.clone().unwrap_or_else(|| "1".into()), e.typ, e.hex, e.pointer, e.offsets.clone(), e.endianness))
            };
            let mut flag_val = String::from("1");
            let mut ok = false;
            let proc = { aps_c.read().proc_info.as_ref().map(|pi| pi.id).filter(|&p| p > 0) };
            if let (Some((addr, value, vt, hex_on, pointer, offsets, endian)), Some(proc)) = (info, proc) {
              flag_val = value.clone();
              let aps = aps_c.read();
              let base = eval_addr(&aps, addr.as_deref().unwrap_or("")) as usize;
              let target = if pointer && !offsets.is_empty() {
                crate::ui::gtk::scroll::resolve_pointer_chain_addr(&aps.proc_info.as_ref().unwrap().proc, aps.bitness, base, &offsets).unwrap_or(base)
              } else {
                base
              };
              drop(aps);
              if target != 0 {
                let bytes = if hex_on { value_to_bytes_hex_e(&value, vt, endian) } else { value_to_bytes_e(&value, vt, endian) };
                ok = black_box::write(&black_box::Process::Unix(proc), target, &bytes).is_ok();
              }
            }
            // Arm the flag only if the write succeeded; otherwise leave the
            // row's checkbox unchecked.
            let now = unix_ms();
            for i in 0..model.len() {
              if let Some(item) = model.item(i as u32) {
                if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
                  if obj.id() == entry_id.to_string() {
                    obj.set_flag_active(ok);
                    obj.set_flag_armed_at(if ok { now } else { 0 });
                    if ok {
                      obj.set_flag_activated_at(0);
                      obj.set_value(flag_val.as_str());
                    }
                    break;
                  }
                }
              }
            }
          }
          "edit" => {
            let entry = entries_c.read().iter().find(|e| e.id == entry_id).cloned();
            if let Some(e) = entry {
              if e.typ == VType::Script {
                // Resolved, not parsed: rows spell one place several ways, and a
                // header that omits the address for a `target.exe+0x1234` row is a
                // row that looks like it is about nowhere. The same resolver the
                // address lookup uses, so the two cannot disagree.
                let addr = e.address.as_deref().map(|s| resolve_entry_address(&aps_c.read(), s)).filter(|&a| a != 0);
                // Save goes back through the panel's own channel rather than
                // through a handler of its own: the row already exists, so there
                // is no id to mint and no name to ask for, and the one thing a
                // second persist path would add is a second way to get the
                // snapshot and the rows out of step.
                let route = crate::ui::gtk::script::editor::save_route(SaveTarget::Entry(entry_id));
                crate::ui::gtk::script::editor::long_script_editor(aps_c.clone(), &mwin_c, Some(e.script), addr, e.lang, route).present();
              } else {
                show_entry_dialog(&mwin_c, aps_c.clone(), entries_c.clone(), None, Some(entry_id), bin_path_c.clone(), ron_path_c.clone(), lb.clone(), vlist_c.clone(), model.clone(), cs.clone(), sf_c.clone());
              }
            }
          }
          "ex_edit" => {
            let entry = entries_c.read().iter().find(|e| e.id == entry_id).cloned();
            if let Some(e) = entry {
              if e.typ == VType::Script {
                let ext = match e.lang {
                  0 => "bbs",
                  1 => "ce",
                  2 => "rhai",
                  _ => "lua",
                };
                let scripts_dir = std::env::temp_dir().join("muramasa").join("scripts");
                let _ = std::fs::create_dir_all(&scripts_dir);
                let file_path = scripts_dir.join(format!("{entry_id}.{ext}"));
                let editor_cfg = match aps_c.read().set.editor.clone() {
                  Some(c) => c,
                  None => {
                    crate::log!("[ExEdit] no external editor configured");
                    return gtk::glib::ControlFlow::Continue;
                  }
                };
                let binary = editor_cfg.binary.clone();
                let editor_args: Vec<String> = if editor_cfg.args.is_empty() {
                  Vec::new()
                } else {
                  editor_cfg.args.split_whitespace().map(|s| s.to_string()).collect()
                };
                let entries_p = entries_c.clone();
                let eid_p = entry_id;
                let bin_p = bin_path_c.clone();
                let ron_p = ron_path_c.clone();
                let lb_p = lb.clone();
                let vlist_p = vlist_c.clone();
                let model_p = model.clone();
                let cs_p = cs.clone();
                let aps_p = aps_c.clone();
                if !ex_edit::spawn_external_edit(binary, editor_args, file_path, e.script.clone(), move |script| {
                  let mut guard = entries_p.write();
                  if let Some(ee) = guard.iter_mut().find(|ee| ee.id == eid_p) {
                    if ee.script != script {
                      ee.script = script;
                      drop(guard);
                      write_snapshot(&ron_p, &entries_p.read(), &SAVED_LOCATIONS.lock().unwrap());
                      if write_entries(&bin_p, &entries_p.read()).is_ok() {
                        refresh_listbox(&lb_p, &vlist_p, &model_p, &bin_p, &cs_p, aps_p.read().set.scroll_step);
                      }
                    }
                  }
                }) {
                  crate::log!("[ExEdit] failed to launch external editor");
                }
              }
            }
          }
          other => crate::log!("unknown action: {other}"),
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  // ── SCROLL_ATTR_CHANNEL handler (Lua EntryBridge::set_attr) ──
  {
    let (attr_tx, attr_rx) = crossbeam::channel::unbounded::<(u64, String, String)>();
    *SCROLL_ATTR_CHANNEL.lock().unwrap() = Some(attr_tx);
    let entries_c = entries.clone();
    let persist_c = persist.clone();
    let dr = do_refresh.clone();
    kutility::gtk::bridge_channel(attr_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data((entry_id, key, value)) => {
        let mut changed = false;
        {
          let mut guard = entries_c.write();
          if let Some(e) = guard.iter_mut().find(|e| e.id == entry_id) {
            match key.as_str() {
              "description" => {
                e.name = value.trim_matches('"').to_string();
                changed = true;
              }
              "address" => {
                e.address = if value.trim().is_empty() { None } else { Some(value) };
                changed = true;
              }
              "value" => {
                e.value = if value.trim().is_empty() { None } else { Some(value) };
                changed = true;
              }
              "script" => {
                e.script = value;
                changed = true;
              }
              other => crate::log!("unknown set_attr key: {other}"),
            }
          }
        }
        if changed {
          persist_c();
          dr();
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  // ── SCRIPT_SAVE_CHANNEL handler (the script editor's Save) ──
  //
  // Served here rather than by the caller for the reason the channel exists at
  // all: `next_id` and the snapshot writer are locals of this function, and an
  // entry created anywhere else would be a row this panel does not know it owns.
  // Every save therefore lands in the same place, takes the same id, and leaves
  // the same trail on disk -- and `do_refresh` is what persists, so a save
  // cannot be half-done: the file and the rows move together or not at all.
  {
    let (save_tx, save_rx) = crossbeam::channel::unbounded::<ScriptSave>();
    *SCRIPT_SAVE_CHANNEL.lock().unwrap() = Some(save_tx);
    let entries_c = entries.clone();
    let next_id_c = next_id.clone();
    let dr = do_refresh.clone();
    kutility::gtk::bridge_channel(save_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(req) => {
        let outcome = {
          let mut guard = entries_c.write();
          let mut next = next_id_c.write();
          apply_script_save(&mut guard, &mut next, req.target, req.script, req.lang)
        };
        // A caller that only wanted the text has not changed the list, so there
        // is nothing to write and nothing to redraw.
        if !matches!(outcome, SaveOutcome::TextOnly { .. }) {
          dr();
        }
        // Answered after the refresh, so an editor that follows this with a
        // second save is talking to a list that has already caught up.
        let _ = req.done.send(outcome);
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  // ── ENTRY_ADD_CHANNEL handler (entries from other windows) ──
  //
  // The pointer scanner hands finished pointer paths here rather than writing
  // `SCROLL_ENTRIES` itself, so the id, the row index, the snapshot and the
  // redraw are decided in one place.  `do_refresh` is the persist owner; a
  // caller that pushed the row directly would have to reproduce all of it.
  {
    let (add_tx, add_rx) = crossbeam::channel::unbounded::<EntryDraft>();
    *ENTRY_ADD_CHANNEL.lock().unwrap() = Some(add_tx);
    let entries_c = entries.clone();
    let next_id_c = next_id.clone();
    let dr = do_refresh.clone();
    kutility::gtk::bridge_channel(add_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(draft) => {
        let mut guard = entries_c.write();
        let mut nid = next_id_c.write();
        let id = *nid;
        *nid = nid.saturating_add(1);
        let index = guard.len() as u64;
        guard.push(ScrollEntry {
          id,
          index,
          name: draft.name,
          typ: draft.typ,
          address: draft.address,
          value: draft.value,
          pointer: draft.pointer,
          offsets: draft.offsets,
          ..Default::default()
        });
        let flat = flatten_tree(&guard);
        for (pos, &(ei, _)) in flat.iter().enumerate() {
          guard[ei].index = pos as u64;
        }
        drop(nid);
        drop(guard);
        dr();
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  // ── FILE_IO_CHANNEL handler (import/export/CT) ──────────
  {
    let (fio_tx, fio_rx) = crossbeam::channel::unbounded::<ScrollFileCmd>();
    *FILE_IO_CHANNEL.lock().unwrap() = Some(fio_tx);
    let entries_c = entries.clone();
    let next_id_c = next_id.clone();
    let mwin_c = mwin.clone();
    let dr = do_refresh.clone();
    let bin_path_c = bin_path.clone();
    let ron_path_c = ron_path.clone();
    let aps_c = aps.clone();
    let aps_i = aps_c.clone();
    let do_import_ct = {
      let entries_c = entries_c.clone();
      let next_id_c = next_id_c.clone();
      let mwin_c = mwin_c.clone();
      let dr = dr.clone();
      move |path: &str| {
        let table = match black_box::CtFile::from_xml(path) {
          Ok(t) => t,
          Err(e) => {
            crate::ui::gtk::notify::notify(&mwin_c, &aps_i, kutility::UIMessage::new("Import", format!("CT parse failed: {e}")));
            return;
          }
        };
        let mut imported: Vec<ScrollEntry> = Vec::new();
        let mut rejected: Vec<String> = Vec::new();
        let mut nid = next_id_c.write();
        for ce in &table.ct_entries {
          ce_hotkey_rejects(ce, &mut rejected);
          let converted = ct_entry_to_scroll_entries(ce, &mut nid);
          imported.extend(converted);
        }
        drop(nid);

        {
          let mut loc = SAVED_LOCATIONS.lock().unwrap();
          loc.clear();
          let now = now_ts();
          for mut entry in table.saved_locations {
            entry.version = 1;
            entry.last_modified = now.clone();
            let has_opcode = entry.actual.first().map_or(false, |l| l.contains(':'));
            if !has_opcode {
              if let Some(colon_pos) = entry.description.rfind(':') {
                let opcode_part = entry.description[colon_pos + 1..].trim();
                if !opcode_part.is_empty() {
                  let bytes_part = entry.actual.first().map(|s| s.as_str()).unwrap_or("");
                  entry.actual = vec![format!("{}:{}", bytes_part, opcode_part)];
                  entry.description = entry.description[..colon_pos].trim().to_string();
                }
              }
            }
            loc.push(entry);
          }
        }

        if imported.is_empty() {
          crate::ui::gtk::notify::notify(&mwin_c, &aps_i, kutility::UIMessage::new("Import", "No entries found in CT file."));
        } else {
          let count = imported.len();
          let mut guard = entries_c.write();
          guard.extend(imported);
          drop(guard);
          dr();
          for r in &rejected {
            crate::log!("[ct import] hotkey not imported — {r}");
          }
          let msg = if rejected.is_empty() {
            format!("Imported {count} entries from CT file.")
          } else {
            format!("Imported {count} entries from CT file. {} hotkey(s) could not be imported — see the log.", rejected.len())
          };
          crate::ui::gtk::notify::notify(&mwin_c, &aps_i, kutility::UIMessage::new("Import", msg));
        }
      }
    };
    gtk::glib::source::timeout_add_local(std::time::Duration::from_millis(100), move || {
      while let Ok(cmd) = fio_rx.try_recv() {
        match cmd {
          ScrollFileCmd::Open(path, merge) => {
            match load_scroll_file(&path) {
              Ok(incoming) => {
                {
                  let mut guard = entries_c.write();
                  let mut nid = next_id_c.write();
                  if merge {
                    let mut loc = SAVED_LOCATIONS.lock().unwrap();
                    merge_scroll_data(&mut guard, &mut loc, incoming, &mut nid);
                  } else {
                    let mut loc = SAVED_LOCATIONS.lock().unwrap();
                    *guard = incoming.entries;
                    *loc = incoming.saved_locations;
                    *nid = guard.iter().map(|e| e.id).max().unwrap_or(0) + 1;
                  }
                }
                aps_c.write().set.last_scroll_path = Some(path.clone());
                let _ = aps_c.read().set.export();
                dr();
              }
              Err(e) => {
                crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MenuScrollOpenTitle.get(), format!("{}: {e}", Strings::MenuScrollOpenFailed.get())));
              }
            }
          }
          ScrollFileCmd::Save(path_opt) => {
            let path = path_opt.or_else(|| aps_c.read().set.last_scroll_path.clone());
            if let Some(path) = path {
              let guard = entries_c.read();
              let loc = SAVED_LOCATIONS.lock().unwrap();
              let text = scroll_file_text(&guard, &loc);
              drop(loc);
              drop(guard);
              match text.and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                Ok(_) => {
                  aps_c.write().set.last_scroll_path = Some(path);
                  let _ = aps_c.read().set.export();
                  refresh_actions();
                }
                Err(e) => {
                  crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MenuFileSaveScroll.get(), format!("{}: {e}", Strings::MenuScrollSaveFailed.get())));
                }
              }
            }
          }
          ScrollFileCmd::SaveAs(path) => {
            let guard = entries_c.read();
            let loc = SAVED_LOCATIONS.lock().unwrap();
            let text = scroll_file_text(&guard, &loc);
            drop(loc);
            drop(guard);
            match text.and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
              Ok(_) => {
                aps_c.write().set.last_scroll_path = Some(path);
                let _ = aps_c.read().set.export();
                refresh_actions();
              }
              Err(e) => {
                crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MenuFileSaveScrollAs.get(), format!("{}: {e}", Strings::MenuScrollSaveFailed.get())));
              }
            }
          }
          ScrollFileCmd::Export(path) => {
            let guard = entries_c.read();
            let loc = SAVED_LOCATIONS.lock().unwrap();
            let text = scroll_file_text(&guard, &loc);
            drop(loc);
            drop(guard);
            match text.and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
              Ok(_) => {}
              Err(e) => {
                crate::ui::gtk::notify::notify(&mwin_c, &aps_c, kutility::UIMessage::new(Strings::MenuScrollExport.get(), format!("{}: {e}", Strings::MenuScrollExportFailed.get())));
              }
            }
          }
          ScrollFileCmd::ImportCT(path) => {
            do_import_ct(&path);
            aps_c.write().set.last_scroll_path = Some(path);
            let _ = aps_c.read().set.export();
            refresh_actions();
          }
          ScrollFileCmd::CloseClear => {
            entries_c.write().clear();
            *SAVED_LOCATIONS.lock().unwrap() = Vec::new();
            let _ = std::fs::write(&bin_path_c, &[] as &[u8]);
            // An explicit clear writes a valid empty snapshot.  A zero-byte
            // file is not parseable RON, so it came back as a corrupt
            // snapshot on the next launch.
            write_snapshot(&ron_path_c, &[], &[]);
            aps_c.write().set.last_scroll_path = None;
            let _ = aps_c.read().set.export();
            dr();
            refresh_actions();
          }
        }
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── right-click context menu ────────────────────────────
  {
    let entries_base = entries.clone();
    let sel_base = sel.clone();
    let right_click_row_base = right_click_row.clone();
    let right_click_addr_base = right_click_addr.clone();
    let right_click_id_base = right_click_id.clone();
    let display_base = gtk::gdk::Display::default();
    let model_base = vlist.model.clone();

    // Undo: restore the entry set to the state before the last persisted change.
    let undo_action = gtk::gio::SimpleAction::new("undo", None);
    {
      let history_c = history.clone();
      let entries_c = entries_base.clone();
      let dr = do_refresh.clone();
      undo_action.connect_activate(move |_, _| {
        let Some(previous) = history_c.begin_undo() else { return };
        *entries_c.write() = previous;
        dr();
        history_c.end_undo();
      });
    }

    // Delete: remove all selected entries, or the right-clicked row if none selected
    let delete_action = gtk::gio::SimpleAction::new("delete-entry", None);
    {
      let dr = do_refresh.clone();
      let entries_c = entries_base.clone();
      let sel = sel_base.clone();
      let right_click_id_c = right_click_id_base.clone();
      let mwin_c = mwin.clone();
      delete_action.connect_activate(move |_, _| {
        let ids_to_remove: Vec<u64> = {
          let s = sel.borrow();
          if !s.is_empty() {
            s.iter().copied().collect()
          } else if let Some(id) = *right_click_id_c.borrow() {
            vec![id]
          } else {
            return;
          }
        };
        if ids_to_remove.is_empty() {
          return;
        }
        let count = ids_to_remove.len();
        let msg = Strings::ScrDelMsg.get().replacen("{}", &count.to_string(), 1);
        let entries_d = entries_c.clone();
        let sel_d = sel.clone();
        let dr_d = dr.clone();
        let dlg = gtk::AlertDialog::builder().modal(true).message(&msg).buttons(["Cancel", "Delete"]).default_button(1).cancel_button(0).build();
        dlg.choose(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |res| {
          if res == Ok(1) {
            {
              let mut guard = entries_d.write();
              guard.retain(|e| !ids_to_remove.contains(&e.id));
            }
            sel_d.borrow_mut().clear();
            dr_d();
          }
        });
      });
    }

    // Edit: open the full entry dialog for the right-clicked row
    let edit_entry_action = gtk::gio::SimpleAction::new("edit-entry", None);
    {
      let mwin_e = mwin.clone();
      let aps_e = aps.clone();
      let entries_e = entries_base.clone();
      let bin_path_e = bin_path.clone();
      let ron_path_e = ron_path.clone();
      let lb_e = vlist.container.clone();
      let vlist_e = vlist.clone();
      let model_e = vlist.model.clone();
      let cs_e = current_scale.clone();
      let sf_e = search_filter.clone();
      let right_click_id_e = right_click_id_base.clone();
      edit_entry_action.connect_activate(move |_, _| {
        if let Some(id) = *right_click_id_e.borrow() {
          show_entry_dialog(&mwin_e, aps_e.clone(), entries_e.clone(), None, Some(id), bin_path_e.clone(), ron_path_e.clone(), lb_e.clone(), vlist_e.clone(), model_e.clone(), cs_e.clone(), sf_e.clone());
        }
      });
    }

    // Indent: make the right-clicked row a child of its predecessor
    let indent_action = gtk::gio::SimpleAction::new("indent-entry", None);
    {
      let dr = do_refresh.clone();
      let entries_c = entries_base.clone();
      let right_click_id_c = right_click_id_base.clone();
      indent_action.connect_activate(move |_, _| {
        let target_id = match *right_click_id_c.borrow() {
          Some(id) => id,
          None => return,
        };
        let mut guard = entries_c.write();
        let flat = flatten_tree(&guard);
        let idx = flat.iter().position(|&(ei, _)| guard[ei].id == target_id);
        let idx = match idx {
          Some(i) => i,
          None => return,
        };
        if idx > 0 && idx < flat.len() {
          let (entry_idx, _depth) = flat[idx];
          let (prev_idx, _) = flat[idx - 1];
          let prev_id = guard[prev_idx].id;
          guard[entry_idx].child = Some(prev_id);
          guard[entry_idx].index = {
            let max_child = guard.iter().filter(|c| c.child == Some(prev_id)).map(|c| c.index).max().unwrap_or(0);
            max_child + 1
          };
          guard[prev_idx].expanded = true;
          let reflat = flatten_tree(&guard);
          for (pos, &(ei, _)) in reflat.iter().enumerate() {
            guard[ei].index = pos as u64;
          }
          drop(guard);
          dr();
        }
      });
    }

    // Outdent: unparent the right-clicked row
    let outdent_action = gtk::gio::SimpleAction::new("outdent-entry", None);
    {
      let dr = do_refresh.clone();
      let entries_c = entries_base.clone();
      let right_click_id_c = right_click_id_base.clone();
      outdent_action.connect_activate(move |_, _| {
        let target_id = match *right_click_id_c.borrow() {
          Some(id) => id,
          None => return,
        };
        let mut guard = entries_c.write();
        let flat = flatten_tree(&guard);
        let idx = flat.iter().position(|&(ei, _)| guard[ei].id == target_id);
        let idx = match idx {
          Some(i) => i,
          None => return,
        };
        if idx < flat.len() {
          let (entry_idx, _) = flat[idx];
          guard[entry_idx].child = None;
          let reflat = flatten_tree(&guard);
          for (pos, &(ei, _)) in reflat.iter().enumerate() {
            guard[ei].index = pos as u64;
          }
          drop(guard);
          dr();
        }
      });
    }

    // Select all visible entries
    let select_all_action = gtk::gio::SimpleAction::new("select-all", None);
    {
      let model = model_base.clone();
      let lb = vlist.listbox.clone();
      let sel = sel_base.clone();
      select_all_action.connect_activate(move |_, _| {
        let mut out = sel.borrow_mut();
        out.clear();
        for i in 0..model.len() {
          if let Some(item) = model.item(i as u32) {
            if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
              if let Ok(id) = obj.id().parse::<u64>() {
                out.insert(id);
              }
            }
          }
        }
        drop(out);
        sync_scroll_sel(&lb, &model, &sel.borrow());
      });
    }

    let copy_entry_action = gtk::gio::SimpleAction::new("copy-entry", None);
    {
      let entries_c = entries_base.clone();
      let sel_c = sel_base.clone();
      let id_c = right_click_id_base.clone();
      copy_entry_action.connect_activate(move |_, _| {
        let ids = {
          let selected = sel_c.borrow();
          if !selected.is_empty() {
            selected.clone()
          } else {
            let mut ids = std::collections::HashSet::new();
            if let Some(id) = *id_c.borrow() {
              ids.insert(id);
            }
            ids
          }
        };
        if !ids.is_empty() {
          copy_entries_to_clipboard(&entries_c.read(), &ids);
        }
      });
    }

    let make_copy_field_action = |name: &'static str, field: ScrollCopyField| {
      let act = gtk::gio::SimpleAction::new(name, None);
      let entries_c = entries_base.clone();
      let sel_c = sel_base.clone();
      let id_c = right_click_id_base.clone();
      let aps_c = aps.clone();
      act.connect_activate(move |_, _| {
        let ids = {
          let selected = sel_c.borrow();
          if !selected.is_empty() {
            selected.clone()
          } else {
            let mut ids = std::collections::HashSet::new();
            if let Some(id) = *id_c.borrow() {
              ids.insert(id);
            }
            ids
          }
        };
        if !ids.is_empty() {
          copy_scroll_field(&entries_c.read(), &ids, field, &aps_c);
        }
      });
      act
    };
    let copy_value_action = make_copy_field_action("copy-value", ScrollCopyField::Value);
    let copy_address_action = make_copy_field_action("copy-address", ScrollCopyField::Address);
    let copy_base_address_action = make_copy_field_action("copy-base-address", ScrollCopyField::BaseAddress);
    let copy_name_action = make_copy_field_action("copy-name", ScrollCopyField::Name);

    // Run one entry's script (ENABLE/DISABLE section) through the worker
    // pipeline, mirroring the row toggle.  Reverts the flag on ENABLE failure.
    let run_script_for_entry = {
      let entries_c = entries_base.clone();
      let aps_c = aps.clone();
      let mwin_c = mwin.clone();
      let dr = do_refresh.clone();
      move |entry_id: u64, script: String, lang: u32, was_enabled: bool| {
        let is_now_enabled = !was_enabled;
        let run_script = match lang {
          1 => {
            // CE: extract the matching section
            let section = if is_now_enabled { "ENABLE" } else { "DISABLE" };
            let section_code = black_box::extract_ce_section(&script, section);
            if section_code.trim().is_empty() { None } else { Some((section_code, lang)) }
          }
          _ => {
            // BBS/Rhai: run whole script only on enable
            if is_now_enabled && !script.trim().is_empty() {
              Some((script, lang))
            } else {
              None
            }
          }
        };
        if let Some((code, l)) = run_script {
          dispatch_activation(Some(&entries_c), &aps_c, mwin_c.clone(), dr.clone(), "Script toggle", code, l, entry_id, is_now_enabled, was_enabled, |_| {});
        }
      }
    };

    // Enable / Disable the selection.  Scripts are executed in list order:
    // top-down for enable, bottom-up for disable — script pairs may depend on
    // the order (e.g. stack/anti-debug chains).  Only entries whose state
    // differs from the target are touched.
    let run_batch = {
      let dr = do_refresh.clone();
      let entries_c = entries_base.clone();
      let sel = sel_base.clone();
      let right_click_id = right_click_id_base.clone();
      move |enable: bool| {
        let ids: Vec<u64> = {
          let s = sel.borrow();
          if !s.is_empty() {
            s.iter().copied().collect()
          } else if let Some(id) = *right_click_id.borrow() {
            vec![id]
          } else {
            return;
          }
        };
        // Order by display (flattened) position so the required top-down /
        // bottom-up order holds regardless of `index` values.
        let ordered: Vec<u64> = {
          let guard = entries_c.read();
          let flat = flatten_tree(&guard);
          let mut pos: Vec<(u64, usize)> = ids.iter().filter_map(|id| flat.iter().enumerate().find(|&(_, &(ei, _))| guard[ei].id == *id).map(|(p, _)| (*id, p))).collect();
          if enable {
            pos.sort_by_key(|&(_, p)| p);
          } else {
            pos.sort_by_key(|&(_, p)| std::cmp::Reverse(p));
          }
          pos.into_iter().map(|(id, _)| id).collect()
        };
        // Collect script infos (pre-flip state) + the ids that actually change.
        let mut script_infos: Vec<(u64, String, u32, bool)> = Vec::new();
        let mut flip_ids: Vec<u64> = Vec::new();
        {
          let guard = entries_c.read();
          for &id in &ordered {
            if let Some(e) = guard.iter().find(|x| x.id == id) {
              if e.typ == VType::Script {
                if e.enabled != enable {
                  script_infos.push((e.id, e.script.clone(), e.lang, e.enabled));
                  flip_ids.push(e.id);
                }
              } else {
                let target = if enable { OverwriteMode::Exact } else { OverwriteMode::None };
                if e.overwrite != target {
                  flip_ids.push(e.id);
                }
              }
            }
          }
        }
        {
          let mut guard = entries_c.write();
          for &id in &flip_ids {
            if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
              if e.typ == VType::Script {
                e.enabled = enable;
              } else {
                e.overwrite = if enable { OverwriteMode::Exact } else { OverwriteMode::None };
              }
            }
          }
        }
        sel.borrow_mut().clear();
        // Queue scripts in the required order (worker processes tasks FIFO).
        for (id, script, lang, was_enabled) in script_infos {
          run_script_for_entry(id, script, lang, was_enabled);
        }
        dr();
      }
    };

    let enable_selection_action = gtk::gio::SimpleAction::new("enable-selection", None);
    {
      let run_batch = run_batch.clone();
      enable_selection_action.connect_activate(move |_, _| run_batch(true));
    }
    let disable_selection_action = gtk::gio::SimpleAction::new("disable-selection", None);
    {
      let run_batch = run_batch.clone();
      disable_selection_action.connect_activate(move |_, _| run_batch(false));
    }

    // Show entry address in hex dump
    let show_hex_action = gtk::gio::SimpleAction::new("show-hex", None);
    {
      let addr_r = right_click_addr_base.clone();
      show_hex_action.connect_activate(move |_, _| {
        if let Some(addr) = *addr_r.borrow() {
          if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
            let _ = sender.send((addr, "hex".to_string()));
          }
        }
      });
    }

    // Show entry address in disasm
    let show_disasm_action = gtk::gio::SimpleAction::new("show-disasm", None);
    {
      let addr_r = right_click_addr_base.clone();
      show_disasm_action.connect_activate(move |_, _| {
        if let Some(addr) = *addr_r.borrow() {
          if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
            let _ = sender.send((addr, "disasm".to_string()));
          }
        }
      });
    }

    // Trace the entry's address with pointer-scan discovery
    let pointer_scan_action = gtk::gio::SimpleAction::new("pointer-scan", None);
    {
      let addr_r = right_click_addr_base.clone();
      let mw_c = mwin.clone();
      let aps_c = aps.clone();
      pointer_scan_action.connect_activate(move |_, _| {
        if let Some(addr) = *addr_r.borrow() {
          super::wins::ptrscan::open_ptrscan_for_address(&mw_c, aps_c.clone(), addr);
        }
      });
    }

    // Compare structure at entry address
    let compare_struct_action = gtk::gio::SimpleAction::new("compare-struct", None);
    {
      let addr_r = right_click_addr_base.clone();
      let aps_c = aps.clone();
      let mw_c = mwin.clone();
      compare_struct_action.connect_activate(move |_, _| {
        if let Some(addr) = *addr_r.borrow() {
          super::wins::struct_compare::open_struct_compare(&aps_c, vec![addr], "Scroll Entry", &mw_c);
        }
      });
    }

    // Edit Script action (sends "edit" via ACTION_CHANNEL)
    let edit_script_action = gtk::gio::SimpleAction::new("edit-script", None);
    {
      let entries_c = entries_base.clone();
      let rc_id = right_click_id_base.clone();
      edit_script_action.connect_activate(move |_, _| {
        let id = match *rc_id.borrow() {
          Some(id) => id,
          None => return,
        };
        let is_script = entries_c.read().iter().any(|e| e.id == id && e.typ == VType::Script);
        if is_script {
          if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
            let _ = tx.send((id, "edit".into()));
          }
        }
      });
    }

    // Ex Edit Script action (sends "ex_edit" via ACTION_CHANNEL)
    let ex_edit_script_action = gtk::gio::SimpleAction::new("ex-edit-script", None);
    {
      let entries_c = entries_base.clone();
      let rc_id = right_click_id_base.clone();
      ex_edit_script_action.connect_activate(move |_, _| {
        let id = match *rc_id.borrow() {
          Some(id) => id,
          None => return,
        };
        let is_script = entries_c.read().iter().any(|e| e.id == id && e.typ == VType::Script);
        if is_script {
          if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
            let _ = tx.send((id, "ex_edit".into()));
          }
        }
      });
    }

    let set_tp_action = {
      let act = gtk::gio::SimpleAction::new("set-watchpoint", None);
      let addr_r = right_click_addr_base.clone();
      let id_r = right_click_id_base.clone();
      let entries_r = entries_base.clone();
      let mw = mwin.clone();
      let aps_a = aps.clone();
      act.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) if a != 0 => a,
          _ => return,
        };
        let spec = crate::ui::gtk::dbg::watchpoint::WatchpointSpec { address: addr, size: 4, condition: black_box::HwCondition::Write };
        let pointer_entry = (*id_r.borrow()).and_then(|id| entries_r.read().iter().find(|e| e.id == id).cloned()).filter(|e| e.pointer);
        if let Some(entry) = pointer_entry {
          let destination = {
            let aps_g = aps_a.read();
            aps_g.proc_info.as_ref().and_then(|pi| resolve_pointer_chain_addr(&pi.proc, aps_g.bitness, addr as usize, &entry.offsets)).map(|a| a as u64).unwrap_or(0)
          };
          if destination != 0 && destination != addr {
            crate::ui::gtk::dbg::watchpoint::prompt(&mw, &aps_a, spec, Some(crate::ui::gtk::dbg::watchpoint::WatchpointTargets { base: addr, destination }));
            return;
          }
        }
        crate::ui::gtk::dbg::watchpoint::prompt(&mw, &aps_a, spec, None);
      });
      act
    };

    // Add Entry: same dialog the ✚ button opens, so the list-level context
    // menu and the toolbar cannot drift apart.
    let add_entry_action = gtk::gio::SimpleAction::new("add-entry", None);
    {
      let mwin_a = mwin.clone();
      let aps_a = aps.clone();
      let entries_a = entries_base.clone();
      let next_id_a = next_id.clone();
      let bin_path_a = bin_path.clone();
      let ron_path_a = ron_path.clone();
      let lb_a = vlist.container.clone();
      let vlist_a = vlist.clone();
      let model_a = vlist.model.clone();
      let cs_a = current_scale.clone();
      let sf_a = search_filter.clone();
      add_entry_action.connect_activate(move |_, _| {
        show_entry_dialog(&mwin_a, aps_a.clone(), entries_a.clone(), Some(next_id_a.clone()), None, bin_path_a.clone(), ron_path_a.clone(), lb_a.clone(), vlist_a.clone(), model_a.clone(), cs_a.clone(), sf_a.clone());
      });
    }

    // Paste: the clipboard counterpart of Copy.  Copy puts a bare RON entry
    // list there, so the ids and every `child` link inside the pasted set have
    // to be renumbered before they are appended or they would collide with the
    // entries already in the list.
    let paste_entries_action = gtk::gio::SimpleAction::new("paste-entries", None);
    {
      let display_p = display_base.clone();
      let entries_p = entries_base.clone();
      let next_id_p = next_id.clone();
      let dr_p = do_refresh.clone();
      let mwin_p = mwin.clone();
      let aps_p = aps.clone();
      paste_entries_action.connect_activate(move |_, _| {
        let Some(display) = display_p.clone() else { return };
        let entries_p = entries_p.clone();
        let next_id_p = next_id_p.clone();
        let dr_p = dr_p.clone();
        let mwin_p = mwin_p.clone();
        let aps_p = aps_p.clone();
        display.clipboard().read_text_async(None::<&gtk::gio::Cancellable>, move |res| {
          let text = match res {
            Ok(Some(t)) => t.to_string(),
            Ok(None) => {
              crate::ui::gtk::notify::notify(&mwin_p, &aps_p, kutility::UIMessage::new("Paste", "Nothing to paste."));
              return;
            }
            Err(e) => {
              crate::ui::gtk::notify::notify(&mwin_p, &aps_p, kutility::UIMessage::new("Paste", format!("Paste failed: {e}")));
              return;
            }
          };
          let mut pasted = match parse_pasted_entries(&text) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
              crate::ui::gtk::notify::notify(&mwin_p, &aps_p, kutility::UIMessage::new("Paste", "Nothing to paste."));
              return;
            }
            Err(e) => {
              crate::ui::gtk::notify::notify(&mwin_p, &aps_p, kutility::UIMessage::new("Paste", format!("Clipboard does not hold copied entries: {e}")));
              return;
            }
          };
          reid_entries(&mut pasted, &mut next_id_p.write());
          {
            let mut guard = entries_p.write();
            guard.extend(pasted);
            // The pasted rows land at the end, so re-index to whatever order
            // the tree now flattens to (same fix-up a drag-reorder does).
            let flat = flatten_tree(&guard);
            for (pos, &(ei, _)) in flat.iter().enumerate() {
              guard[ei].index = pos as u64;
            }
          }
          dr_p();
        });
      });
    }

    // Expand/Collapse All: the per-row twisty only exists on rows that have
    // children, so only those rows carry the flag.
    let expand_all_action = gtk::gio::SimpleAction::new("expand-all", None);
    {
      let entries_x = entries_base.clone();
      let dr_x = do_refresh.clone();
      expand_all_action.connect_activate(move |_, _| {
        if set_all_expanded(&mut entries_x.write(), true) {
          dr_x();
        }
      });
    }
    let collapse_all_action = gtk::gio::SimpleAction::new("collapse-all", None);
    {
      let entries_c2 = entries_base.clone();
      let dr_c2 = do_refresh.clone();
      collapse_all_action.connect_activate(move |_, _| {
        if set_all_expanded(&mut entries_c2.write(), false) {
          dr_c2();
        }
      });
    }

    let action_group = gtk::gio::SimpleActionGroup::new();
    action_group.add_action(&delete_action);
    action_group.add_action(&undo_action);
    action_group.add_action(&edit_entry_action);
    action_group.add_action(&indent_action);
    action_group.add_action(&outdent_action);
    action_group.add_action(&select_all_action);
    action_group.add_action(&copy_entry_action);
    action_group.add_action(&copy_value_action);
    action_group.add_action(&copy_address_action);
    action_group.add_action(&copy_base_address_action);
    action_group.add_action(&copy_name_action);
    action_group.add_action(&enable_selection_action);
    action_group.add_action(&disable_selection_action);
    action_group.add_action(&show_hex_action);
    action_group.add_action(&show_disasm_action);
    action_group.add_action(&pointer_scan_action);
    action_group.add_action(&compare_struct_action);
    action_group.add_action(&edit_script_action);
    action_group.add_action(&ex_edit_script_action);
    action_group.add_action(&set_tp_action);
    action_group.add_action(&add_entry_action);
    action_group.add_action(&paste_entries_action);
    action_group.add_action(&expand_all_action);
    action_group.add_action(&collapse_all_action);
    vlist.container.insert_action_group("scroll", Some(&action_group));

    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    let model_gest = model_base.clone();
    let addr_click = right_click_addr_base.clone();
    let row_click = right_click_row_base.clone();
    let id_click = right_click_id_base.clone();
    let container_gest = vlist.container.clone();
    let container_for_gesture = vlist.container.clone();
    let aps_gest = aps.clone();
    let entries_ctx = entries_base.clone();
    let sel_ctx = sel_base.clone();
    gesture.connect_released(move |_g, _n_press, x, y| {
      // The gesture lives on the container, not on the listbox: a ListBox is
      // only as tall as its rows, so the empty space under the last row
      // belongs to the ScrolledWindow and a listbox-scoped controller never
      // sees a click there.  Hit-testing picks the widget under the pointer and
      // walks up to its row, which needs no coordinate translation.
      let mut picked = container_gest.pick(x, y, gtk::PickFlags::DEFAULT);
      let mut row_idx: Option<u32> = None;
      while let Some(w) = picked {
        if let Some(r) = w.downcast_ref::<gtk::ListBoxRow>() {
          row_idx = Some(r.index() as u32);
          break;
        }
        picked = w.parent();
      }
      let on_row = row_idx.and_then(|idx| model_gest.item(idx).map(|item| (idx, item)));
      if let Some((_idx, item)) = on_row
        && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
      {
        *row_click.borrow_mut() = row_idx;
        let eid = obj.id().parse::<u64>().unwrap_or(0);
        *id_click.borrow_mut() = Some(eid);
        *addr_click.borrow_mut() = {
          let aps_g = aps_gest.read();
          let addr = eval_addr(&aps_g, &obj.address());
          if addr == 0 { u64::from_str_radix(obj.address().trim_start_matches("0x").trim_start_matches("0X"), 16).ok() } else { Some(addr) }
        };
        let is_script = entries_ctx.read().iter().any(|e| e.id == eid && e.typ == VType::Script);

        // State-aware enable/disable: target = selection, else the row.
        let target_ids: Vec<u64> = {
          let s = sel_ctx.borrow();
          if !s.is_empty() { s.iter().copied().collect() } else { vec![eid] }
        };
        let (any_enabled, any_disabled) = selection_power_state(&entries_ctx.read(), &target_ids);

        // Build context menu dynamically
        let ctx_menu = gtk::gio::Menu::new();
        ctx_menu.append(Some("Undo"), Some("scroll.undo"));
        ctx_menu.append(Some("Select All"), Some("scroll.select-all"));
        let copy_sub = gtk::gio::Menu::new();
        copy_sub.append(Some("Entry"), Some("scroll.copy-entry"));
        copy_sub.append(Some("Value"), Some("scroll.copy-value"));
        copy_sub.append(Some("Address"), Some("scroll.copy-address"));
        let copy_has_pointer = {
          let selected = sel_ctx.borrow();
          let mut ids = Vec::new();
          if selected.is_empty() {
            if let Some(id) = *id_click.borrow() {
              ids.push(id);
            }
          } else {
            ids.extend(selected.iter().copied());
          }
          entries_ctx.read().iter().any(|e| ids.contains(&e.id) && e.pointer)
        };
        if copy_has_pointer {
          copy_sub.append(Some("Base Address"), Some("scroll.copy-base-address"));
        }
        copy_sub.append(Some("Name"), Some("scroll.copy-name"));
        ctx_menu.append_submenu(Some("Copy"), &copy_sub);
        ctx_menu.append(Some("Delete"), Some("scroll.delete-entry"));
        if any_disabled {
          ctx_menu.append(Some("Enable Selection"), Some("scroll.enable-selection"));
        }
        if any_enabled {
          ctx_menu.append(Some("Disable Selection"), Some("scroll.disable-selection"));
        }

        let edit_sub = gtk::gio::Menu::new();
        edit_sub.append(Some("Entry"), Some("scroll.edit-entry"));
        if is_script {
          edit_sub.append(Some("Script"), Some("scroll.edit-script"));
          edit_sub.append(Some("Ex Script"), Some("scroll.ex-edit-script"));
        }
        ctx_menu.append_submenu(Some("Edit"), &edit_sub);

        let struct_sub = gtk::gio::Menu::new();
        struct_sub.append(Some("Indent (make child of above)"), Some("scroll.indent-entry"));
        struct_sub.append(Some("Outdent (unparent)"), Some("scroll.outdent-entry"));
        ctx_menu.append_submenu(Some("Structure"), &struct_sub);

        let view_sub = gtk::gio::Menu::new();
        view_sub.append(Some("Show in Hex Dump"), Some("scroll.show-hex"));
        view_sub.append(Some("Show in Disasm"), Some("scroll.show-disasm"));
        view_sub.append(Some("Compare Structure"), Some("scroll.compare-struct"));
        ctx_menu.append_submenu(Some("View"), &view_sub);
        if right_click_addr.borrow().is_some() {
          ctx_menu.append(Some("Pointer Scan"), Some("scroll.pointer-scan"));
        }
        ctx_menu.append(Some(&Strings::DbgCtxSetWatchpoint.get()), Some("scroll.set-watchpoint"));

        let popover = gtk::PopoverMenu::from_model(Some(&ctx_menu));
        popover.set_parent(&container_gest);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
        return;
      }

      // ── list-level menu: everything that needs no row at all ──
      // Reached when the click missed every row, which used to mean no menu
      // whatsoever even for verbs like Select All that never needed one.
      let sel_ids: Vec<u64> = sel_ctx.borrow().iter().copied().collect();
      let list_menu = gtk::gio::Menu::new();
      list_menu.append(Some("Undo"), Some("scroll.undo"));
      list_menu.append(Some("Add Entry"), Some("scroll.add-entry"));
      list_menu.append(Some("Paste"), Some("scroll.paste-entries"));
      if model_gest.len() > 0 {
        list_menu.append(Some("Select All"), Some("scroll.select-all"));
      }
      let view_list = gtk::gio::Menu::new();
      view_list.append(Some("Expand All"), Some("scroll.expand-all"));
      view_list.append(Some("Collapse All"), Some("scroll.collapse-all"));
      list_menu.append_submenu(Some("View"), &view_list);
      if !sel_ids.is_empty() {
        // These act on the selection rather than on a clicked row, so they
        // stay reachable when the click landed on nothing.
        let (any_enabled, any_disabled) = selection_power_state(&entries_ctx.read(), &sel_ids);
        let sel_sub = gtk::gio::Menu::new();
        let copy_sub = gtk::gio::Menu::new();
        copy_sub.append(Some("Entry"), Some("scroll.copy-entry"));
        copy_sub.append(Some("Value"), Some("scroll.copy-value"));
        copy_sub.append(Some("Address"), Some("scroll.copy-address"));
        if entries_ctx.read().iter().any(|e| sel_ids.contains(&e.id) && e.pointer) {
          copy_sub.append(Some("Base Address"), Some("scroll.copy-base-address"));
        }
        copy_sub.append(Some("Name"), Some("scroll.copy-name"));
        sel_sub.append_submenu(Some("Copy"), &copy_sub);
        sel_sub.append(Some("Delete"), Some("scroll.delete-entry"));
        if any_disabled {
          sel_sub.append(Some("Enable Selection"), Some("scroll.enable-selection"));
        }
        if any_enabled {
          sel_sub.append(Some("Disable Selection"), Some("scroll.disable-selection"));
        }
        list_menu.append_submenu(Some("Selection"), &sel_sub);
      }
      let list_popover = gtk::PopoverMenu::from_model(Some(&list_menu));
      list_popover.set_parent(&container_gest);
      list_popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
      list_popover.popup();
    });
    container_for_gesture.add_controller(gesture);
  }

  // ── drop target for drag-and-drop ────────────────────────
  let refresh_for_drop: Rc<dyn Fn()> = Rc::new(do_refresh.clone());
  entry_drop_target(&vlist.listbox, &vlist.model, &vlist, &entries, &sel, &search_filter, &refresh_for_drop);

  // ── add button click ────────────────────────────────────
  {
    let aps_c = aps.clone();
    let entries_c = entries.clone();
    let next_id_c = next_id.clone();
    let bin_path_c = bin_path.clone();
    let ron_path_c = ron_path.clone();
    let cs = current_scale.clone();
    let mwin_c = mwin.clone();
    let lb = vlist.container.clone();
    let model = vlist.model.clone();
    let vlist_c = vlist.clone();
    let sf = search_filter.clone();
    add_btn.connect_clicked(move |_| {
      show_entry_dialog(&mwin_c, aps_c.clone(), entries_c.clone(), Some(next_id_c.clone()), None, bin_path_c.clone(), ron_path_c.clone(), lb.clone(), vlist_c.clone(), model.clone(), cs.clone(), sf.clone());
    });
  }

  // ── Saved Locations button ──────────────────────────────────
  {
    let mwin_loc = mwin.clone();
    let aps_loc = aps.clone();
    loc_btn.connect_clicked(move |_| {
      let locations = {
        let guard = SAVED_LOCATIONS.lock().unwrap();
        Vec::clone(&guard)
      };
      let dbg = aps_loc.read().d.clone().unwrap_or_else(|| std::sync::Arc::new(parking_lot::RwLock::new(black_box::Accessor::default())));
      let cols = aps_loc.read().set.syntax_colors.clone();
      crate::ui::gtk::scroll::saved_locations::toggle_saved_locations_window(Rc::new(RefCell::new(locations)), &dbg, &mwin_loc, cols, aps_loc.clone());
    });
  }

  // ── double-click to edit entry ──────────────────────────
  {
    let aps_c = aps.clone();
    let entries_c = entries.clone();
    let bin_path_c = bin_path.clone();
    let ron_path_c = ron_path.clone();
    let cs = current_scale.clone();
    let mwin_c = mwin.clone();
    let lb = vlist.container.clone();
    let model = vlist.model.clone();
    let listbox = vlist.listbox.clone();
    let vlist_c = vlist.clone();
    let sf = search_filter.clone();
    listbox.set_activate_on_single_click(false);
    listbox.connect_row_activated(move |_lb, row| {
      let idx = row.index() as u32;
      if let Some(item) = model.item(idx) {
        if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
          let entry_id: u64 = obj.id().parse().unwrap_or(0);
          if entry_id > 0 {
            show_entry_dialog(&mwin_c, aps_c.clone(), entries_c.clone(), None, Some(entry_id), bin_path_c.clone(), ron_path_c.clone(), lb.clone(), vlist_c.clone(), model.clone(), cs.clone(), sf.clone());
          }
        }
      }
    });
  }

  // ── idle handler: receive entries from scanner ──────────
  {
    let dr = do_refresh.clone();
    let entries_c = entries.clone();
    let next_id_c = next_id.clone();
    gtk::glib::source::timeout_add_local(std::time::Duration::from_millis(100), move || {
      if let Ok(entry) = entry_rx.try_recv() {
        let id = {
          let mut n = next_id_c.write();
          let v = *n;
          *n += 1;
          v
        };
        let entry = ScrollEntry { id, ..entry };
        entries_c.write().push(entry);
        dr();
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── freeze loop (rate-limited by freeze_rate) ────────────
  {
    let entries_c = entries.clone();
    let aps_c_f = aps.clone();
    let last_write: Arc<RwLock<std::time::Instant>> = Arc::new(RwLock::new(std::time::Instant::now()));
    let freeze_busy: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let freeze_errored: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
      let rate = aps_c_f.read().set.freeze_rate;
      if rate == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      {
        let mut lw = last_write.write();
        if std::time::Instant::now().duration_since(*lw).as_millis() < rate as u128 {
          return gtk::glib::ControlFlow::Continue;
        }
        *lw = std::time::Instant::now();
      }

      if !freeze_busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        return gtk::glib::ControlFlow::Continue;
      }

      let to_disable: Vec<u64> = freeze_errored.lock().unwrap().drain(..).collect();
      if !to_disable.is_empty() {
        let mut guard = entries_c.write();
        for e in guard.iter_mut() {
          if to_disable.contains(&e.id) {
            e.overwrite = OverwriteMode::None;
          }
        }
      }

      let mut ops: Vec<(u64, usize, VType, bool, String, OverwriteMode, black_box::Endian)> = Vec::new();
      {
        let aps_guard = aps_c_f.read();
        if let Some(ref pi) = aps_guard.proc_info {
          if pi.id > 0 {
            let guard = entries_c.read();
            for e in guard.iter() {
              if e.overwrite == OverwriteMode::None || e.typ == VType::Script || e.typ == VType::None {
                continue;
              }
              if let (Some(addr), Some(val)) = (&e.address, &e.value) {
                if addr.is_empty() || val.is_empty() {
                  continue;
                }
                let mut a = eval_addr(&aps_guard, addr) as usize;
                if a == 0 {
                  continue;
                }
                if e.pointer && !e.offsets.is_empty() {
                  if let Some(write_addr) = resolve_pointer_chain_addr(&pi.proc, aps_guard.bitness, a, &e.offsets) {
                    a = write_addr;
                  } else {
                    continue;
                  }
                }
                ops.push((e.id, a, e.typ, e.hex, val.clone(), e.overwrite, e.endianness));
              }
            }
          }
        }
      }
      if ops.is_empty() {
        freeze_busy.store(false, Ordering::Release);
        return gtk::glib::ControlFlow::Continue;
      }

      let pid = {
        let aps_guard = aps_c_f.read();
        aps_guard.proc_info.as_ref().map(|p| p.id).unwrap_or(0)
      };
      if pid == 0 {
        freeze_busy.store(false, Ordering::Release);
        return gtk::glib::ControlFlow::Continue;
      }

      let errored_arc = freeze_errored.clone();
      let busy_arc = freeze_busy.clone();
      let wt = aps_c_f.read().wt.clone();
      wt.send(move || {
        let proc = black_box::Process::Unix(pid);
        let mut result = Vec::new();
        use black_box::{FromBytes, ToBytes};
        for (id, addr, typ, hex, val, overwrite, endian) in ops {
          match overwrite {
            OverwriteMode::Exact => {
              let bytes = (if hex { value_to_bytes_hex_e } else { value_to_bytes_e })(&val, typ, endian);
              if black_box::write(&proc, addr, &bytes).is_err() {
                result.push(id);
              }
            }
            OverwriteMode::Increasable => {
              let size = typ.size();
              if size == 0 {

                continue;

              }
              let target_bytes = (if hex { value_to_bytes_hex_e } else { value_to_bytes_e })(&val, typ, endian);
              match black_box::read(&proc, addr, size) {
                Ok(cur_bytes) => match typ {
                  VType::Bit8 => {
                    let cur = u8::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u8::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit16 => {
                    let cur = u16::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u16::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit32 => {
                    let cur = u32::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u32::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit64 => {
                    let cur = u64::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u64::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit128 => {
                    let cur = u128::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u128::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Float32 => {
                    let cur = f32::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = f32::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Float64 => {
                    let cur = f64::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = f64::from_bytes(target_bytes.as_ref(), endian);
                    if cur < tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  _ => {
                    let bytes = (if hex { value_to_bytes_hex_e } else { value_to_bytes_e })(&val, typ, endian);
                    if black_box::write(&proc, addr, &bytes).is_err() {
                      result.push(id);
                    }
                  }
                },
                Err(_) => {
                  result.push(id);
                }
              }
            }
            OverwriteMode::Decreasable => {
              let size = typ.size();
              if size == 0 {

                continue;

              }
              let target_bytes = (if hex { value_to_bytes_hex_e } else { value_to_bytes_e })(&val, typ, endian);
              match black_box::read(&proc, addr, size) {
                Ok(cur_bytes) => match typ {
                  VType::Bit8 => {
                    let cur = u8::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u8::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit16 => {
                    let cur = u16::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u16::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit32 => {
                    let cur = u32::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u32::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit64 => {
                    let cur = u64::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u64::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Bit128 => {
                    let cur = u128::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = u128::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Float32 => {
                    let cur = f32::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = f32::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  VType::Float64 => {
                    let cur = f64::from_bytes(cur_bytes.as_ref(), endian);
                    let tgt = f64::from_bytes(target_bytes.as_ref(), endian);
                    if cur > tgt {
                      let _ = black_box::write(&proc, addr, &tgt.to_bytes(endian));
                    }
                  }
                  _ => {
                    let bytes = (if hex { value_to_bytes_hex_e } else { value_to_bytes_e })(&val, typ, endian);
                    if black_box::write(&proc, addr, &bytes).is_err() {
                      result.push(id);
                    }
                  }
                },
                Err(_) => {
                  result.push(id);
                }
              }
            }
            OverwriteMode::None => {}
          }
        }
        *errored_arc.lock().unwrap() = result;
        busy_arc.store(false, Ordering::Release);
      });
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── display update: read current values for visible rows ──
  {
    let aps_c = aps.clone();
    let model = vlist.model.clone();
    let entries_r = entries.clone();
    let search_filter_r = search_filter.clone();
    let vlist_r = vlist.clone();
    let worker = crate::ui::gtk::live::spawn_worker("scroll-refresh");
    let refresh_busy: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let refresh_results: Arc<Mutex<Vec<(usize, String, String, u64, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    // What the list is currently showing for each entry, keyed by the entry's
    // id.  The overlay's rows read it, so a value there is the value the user
    // sees in the list rather than a second read of the target with its own
    // idea of what an entry's type is.  Filled from the reads below, which are
    // the only thing that reads values off-thread.
    let overlay_values: Arc<Mutex<std::collections::HashMap<u64, String>>> = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let fail_count: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<usize, u32>>> = std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new()));
    let last_refresh: Arc<std::sync::Mutex<std::time::Instant>> = Arc::new(std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1)));
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
      // The overlay's frame is published before any of the value-refresh gates
      // below, and deliberately so.  It carries the entry table, the telemetry
      // and the command ring, none of which are the values: a user who has turned
      // auto-refresh off, or whose target has died, still has to be able to hide
      // the overlay, unpause it, and see that it is detached.  `rate == 0`
      // silences the values, not the overlay.
      {
        crate::ui::gtk::overlay::tick(&aps_c, &entries_r, &search_filter_r, &overlay_values);
      }

      let rate = aps_c.read().set.refresh_rate;
      if rate == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      {
        let mut last = last_refresh.lock().unwrap();
        if last.elapsed() < std::time::Duration::from_millis(rate) {
          return gtk::glib::ControlFlow::Continue;
        }
        *last = std::time::Instant::now();
      }
      if refresh_busy.load(Ordering::Acquire) {
        return gtk::glib::ControlFlow::Continue;
      }

      let (pid, bitness) = {
        let aps = aps_c.read();
        let pid = aps.proc_info.as_ref().map(|p| p.id).filter(|&p| p > 0);
        (pid, aps.bitness)
      };

      // Target gone (PS_DEAD or /proc says it died): skip value dispatch so we
      // never hammer a dead target's SHM with N×timeout read batches.  Rows go
      // stale/ErrRead via the existing None-pid path below; the worker clears
      // proc_info on detach anyway.
      if pid.is_some() && aps_c.read().process_status.load(Ordering::SeqCst) == crate::PS_DEAD {
        return gtk::glib::ControlFlow::Continue;
      }

      // Authoritative row source: the live entries (same as the edit dialog),
      // in flattened display order — never the binary-file round-trip.
      let (flat_ids, by_id) = {
        let filtered = filtered_entries(&entries_r.read(), &search_filter_r.read());
        let ids: Vec<u64> = flatten_tree(&filtered).iter().map(|&(ei, _)| filtered[ei].id).collect();
        let by_id: std::collections::HashMap<u64, ScrollEntry> = filtered.into_iter().map(|e| (e.id, e)).collect();
        (ids, by_id)
      };

      // Apply the previous worker's reads to the visible rows, and watch armed
      // flag entries: when the address stops holding the flag value, uncheck
      // and flash "Activated".
      {
        let results = refresh_results.lock().unwrap().drain(..).collect::<Vec<_>>();
        let now = unix_ms();
        for (i, disp_str, val_str, read_at, ok) in results {
          if let Some(item) = model.item(i as u32) {
            if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
              if obj.address() != disp_str {
                obj.set_address(disp_str.as_str());
              }
              if ok {
                fail_count.borrow_mut().remove(&i);
                if obj.value() != val_str {
                  obj.set_value(val_str.as_str());
                }
                // Kept beside the row object rather than derived from it: a row
                // object only exists for a row the list has realized, and the
                // overlay's list is a different set of rows than the one on
                // screen.  A row the read failed for keeps the last value it
                // had, which is what the list shows too.
                if let Some(&id) = flat_ids.get(i) {
                  overlay_values.lock().unwrap().insert(id, val_str.clone());
                }
              } else {
                let s = Strings::ErrRead.get();
                let c = {
                  let mut m = fail_count.borrow_mut();
                  let e = m.entry(i).or_insert(0);
                  *e += 1;
                  *e
                };
                if c >= 2 && obj.value() != s {
                  obj.set_value(s.as_str());
                }
              }
              if let Some(&id) = flat_ids.get(i) {
                if let Some(entry) = by_id.get(&id) {
                  if entry.flag {
                    let fv = entry.flag_value.clone().unwrap_or_else(|| "1".into());
                    if obj.flag_value() != fv {
                      obj.set_flag_value(fv.as_str());
                    }
                    if obj.flag_active() && read_at > obj.flag_armed_at() && !vals_equal(&val_str, &fv) {
                      obj.set_flag_active(false);
                      obj.set_flag_armed_at(0);
                      obj.set_flag_activated_at(now);
                    }
                  }
                }
              }
            }
          }
        }
      }

      let len = model.len().min(flat_ids.len());
      let pixel_vadj = vlist_r.scrolled.vadjustment();
      let (r0, r1) = crate::ui::gtk::live::visible_model_range(len, &vlist_r.listbox, &pixel_vadj);

      // Push dropdown item lists to rows that have them (id → serialized).
      for i in r0..r1 {
        let Some(&id) = flat_ids.get(i) else { continue };
        let Some(entry) = by_id.get(&id) else { continue };
        let active = entry.dropdown.as_ref().map(|d| !d.is_empty()).unwrap_or(false);
        if !active {
          continue;
        }
        let s = entry.dropdown.as_ref().map(|d| d.iter().map(|it| format!("{}\x1F{}", it.description, it.value)).collect::<Vec<_>>().join("\x1F")).unwrap_or_default();
        if let Some(item) = model.item(i as u32) {
          if let Some(obj) = item.downcast_ref::<ScrollRowObject>() {
            if obj.dropdown_items() != s {
              obj.set_dropdown_items(s.as_str());
            }
          }
        }
      }

      let Some(pid) = pid else {
        let s = Strings::ErrRead.get();
        for i in r0..r1 {
          if let Some(item) = model.item(i as u32)
            && let Some(obj) = item.downcast_ref::<ScrollRowObject>()
          {
            let can_read = match flat_ids.get(i).and_then(|id| by_id.get(id)) {
              Some(e) => e.address.as_deref().map(str::trim).filter(|a| !a.is_empty()).is_some(),
              None => false,
            };
            if can_read {
              let c = {
                let mut m = fail_count.borrow_mut();
                let e = m.entry(i).or_insert(0);
                *e += 1;
                *e
              };
              if c >= 2 && obj.value() != s {
                obj.set_value(s.as_str());
              }
            } else {
              fail_count.borrow_mut().remove(&i);
            }
          }
        }
        return gtk::glib::ControlFlow::Continue;
      };

      // Resolve symbols/modules once per tick instead of once per row.
      let (syms, mods, read_ptr) = {
        let aps = aps_c.read();
        let host = aps.script_host.read().clone();
        let syms = host.as_ref().map(|h| h.symbols()).unwrap_or_default();
        let mods: Vec<(String, u64, usize)> = aps.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
        let pi = aps.proc_info.clone();
        let read_ptr = move |addr: u64| -> Option<u64> {
          let pi = pi.as_ref()?;
          let psz = black_box::pointer_size(bitness) as u64;
          let bytes = black_box::read(&pi.proc, addr as usize, psz as usize).ok()?;
          if bytes.len() as u64 == psz { Some(black_box::bytes_to_ptr(&bytes, bitness)) } else { None }
        };
        (syms, mods, read_ptr)
      };

      let mut ops: Vec<(usize, usize, Vec<u64>, VType, bool, bool, usize, black_box::Endian, String)> = Vec::new();
      for i in r0..r1 {
        let Some(&id) = flat_ids.get(i) else { continue };
        let Some(entry) = by_id.get(&id) else { continue };
        let vt = entry.typ;
        let size = vt.size();
        if size == 0 && vt != VType::Str {


          continue;


        }
        if entry.overwrite != OverwriteMode::None {


          continue;


        }
        let addr_str = entry.address.as_deref().map(str::trim).unwrap_or("");
        if addr_str.is_empty() {

          continue;

        }
        let disp_str = addr_str.to_string();
        let base_addr = black_box::resolve_expr(addr_str, &syms, &mods, &read_ptr, bitness) as usize;
        if base_addr == 0 {

          continue;

        }
        let hex_on = entry.hex;
        let pointer = entry.pointer;
        let offsets = entry.offsets.clone();
        let endian = entry.endianness;
        let read_len = if vt == VType::Str { STR_READ_LEN } else { size };
        if pointer && !offsets.is_empty() {
          ops.push((i, base_addr, offsets, vt, hex_on, true, read_len, endian, disp_str));
        } else {
          ops.push((i, base_addr, Vec::new(), vt, hex_on, false, read_len, endian, disp_str));
        }
      }
      if ops.is_empty() {
        return gtk::glib::ControlFlow::Continue;
      }

      let results_arc = refresh_results.clone();
      let busy_arc = refresh_busy.clone();
      let wt = worker.clone();
      let read_at = unix_ms();
      wt.send(Box::new(move || {
        let _guard = crate::ui::gtk::live::BusyGuard::set(&busy_arc);
        let proc = black_box::Process::Unix(pid);
        let mut results = Vec::new();

        // Batch all direct (non-pointer) reads into a single syscall.
        let mut non_ptr: Vec<(usize, usize, VType, bool, usize, black_box::Endian, String)> = Vec::new();
        let mut non_ptr_ranges: Vec<(usize, usize)> = Vec::new();
        for op in ops.iter() {
          if !op.5 {
            non_ptr.push((op.0, op.1, op.3, op.4, op.6, op.7, op.8.clone()));
            non_ptr_ranges.push((op.1, op.6));
          }
        }
        let batch = black_box::read_multi(&proc, &non_ptr_ranges);
        let mut by_row: std::collections::BTreeMap<usize, (String, String, bool)> = std::collections::BTreeMap::new();
        for (k, (row, base_addr, vt, hex_on, _, endian, disp_str)) in non_ptr.into_iter().enumerate() {
          let (vs, ok) = match batch.get(k) {
            Some(Ok(b)) => (format_display_bytes(vt, b, hex_on, endian), true),
            _ => (Strings::ErrRead.get(), false),
          };
          by_row.insert(row, (vs, disp_str, ok));
        }

        // Pointer rows: resolve the chain (data-dependent, sequential reads).
        for (row, base_addr, offsets, vt, hex_on, _, read_len, endian, disp_str) in ops.into_iter().filter(|op| op.5) {
          let write_addr = resolve_pointer_chain_addr(&proc, bitness, base_addr, &offsets).unwrap_or(base_addr);
          if vt == VType::Str {
            let r = black_box::read(&proc, write_addr, read_len);
            let vs = r.as_ref().map(|b| bytes_to_display_string(&b)).unwrap_or_else(|_| Strings::ErrRead.get());
            by_row.insert(row, (vs, disp_str, r.is_ok()));
            continue;
          }
          let chain_val = match resolve_pointer_chain(&proc, bitness, base_addr, &offsets) {
            Some(v) => v,
            None => {
              by_row.insert(row, (Strings::ErrRead.get(), disp_str, false));
              continue;
            }
          };
          let vs = match vt {
            VType::Bit8 => {
              if hex_on {


                vt.format_value_hex_e(&(chain_val as u8).to_ne_bytes(), endian)


              } else {


                vt.format_value_e(&(chain_val as u8).to_ne_bytes(), endian)


              }
            }
            VType::Bit16 => {
              if hex_on {


                vt.format_value_hex_e(&(chain_val as u16).to_ne_bytes(), endian)


              } else {


                vt.format_value_e(&(chain_val as u16).to_ne_bytes(), endian)


              }
            }
            VType::Bit32 => {
              if hex_on {


                vt.format_value_hex_e(&(chain_val as u32).to_ne_bytes(), endian)


              } else {


                vt.format_value_e(&(chain_val as u32).to_ne_bytes(), endian)


              }
            }
            VType::Bit64 => {
              if hex_on {


                vt.format_value_hex_e(&(chain_val as u64).to_ne_bytes(), endian)


              } else {


                vt.format_value_e(&(chain_val as u64).to_ne_bytes(), endian)


              }
            }
            VType::Bit128 => {
              if hex_on {


                vt.format_value_hex_e(&(chain_val as u128).to_ne_bytes(), endian)


              } else {


                vt.format_value_e(&(chain_val as u128).to_ne_bytes(), endian)


              }
            }
            VType::Float32 => vt.format_value_e(&(chain_val as f32).to_ne_bytes(), endian),
            VType::Float64 => vt.format_value_e(&(chain_val as f64).to_ne_bytes(), endian),
            _ => {
              by_row.insert(row, (Strings::ErrRead.get(), disp_str, false));
              continue;
            }
          };
          by_row.insert(row, (vs, disp_str, true));
        }

        for (row, (vs, disp_str, ok)) in by_row {
          results.push((row, disp_str, vs, read_at, ok));
        }
        *results_arc.lock().unwrap() = results;
      }))
      .ok();
      gtk::glib::ControlFlow::Continue
    });
  }

  vbox
}

#[cfg(test)]
mod tests {
  use super::*;


  #[test]
  fn parse_ce_dropdown_keeps_ct_value_description_order() {
    // CE stores each DropDownList line as VALUE:DESCRIPTION.
    let items = parse_ce_dropdown("160:Pistols\n161:Shotgun\n\n109:100%");
    let got: Vec<(String, String)> = items.into_iter().map(|d| (d.description, d.value)).collect();
    assert_eq!(
      got,
      vec![
        ("Pistols".to_string(), "160".to_string()),
        ("Shotgun".to_string(), "161".to_string()),
        ("100%".to_string(), "109".to_string()),
      ]
    );
  }

  #[test]
  fn scroll_data_ron_roundtrip_full_snapshot() {
    // The snapshot format is the source of truth for "restore last scroll".
    // Exercise the whole ScrollData: parent/child entries (pointer + dropdown),
    // collapsed groups, and saved locations, serialized exactly like `persist` does.
    let data = ScrollData {
      entries: vec![
        ScrollEntry {
          id: 1,
          index: 0,
          name: "Group header".into(),
          ..Default::default()
        },
        ScrollEntry {
          id: 2,
          index: 1,
          name: "Pointer chain".into(),
          typ: VType::Bit32,
          address: Some("0x7ff1a2b3c4d5".into()),
          value: Some("0x10203040".into()),
          pointer: true,
          offsets: vec![0x10, 0x20, 0x40],
          colour: 0xff0000,
          overwrite: OverwriteMode::Exact,
          readonly: true,
          hex: true,
          expanded: false,
          child: Some(1),
          dropdown: Some(vec![DropdownItem { description: "Off".into(), value: "0".into() }]),
          dropdown_desc_only: true,
          ..Default::default()
        },
      ],
      saved_locations: vec![black_box::SavedLocation {
        description: "Test code".into(),
        address_string: "Target.exe+0x1234".into(),
        before: Vec::new(),
        actual: vec!["89 48 01".into()],
        after: Vec::new(),
        version: 1,
        last_modified: "2026-08-08T04:00:00".into(),
        signature: String::new(),
      }],
    };

    let text = ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default()).expect("serialize snapshot");
    let decoded: ScrollData = ron::from_str(&text).expect("deserialize snapshot");

    assert_eq!(decoded.entries.len(), 2);
    assert_eq!(decoded.entries[0].name, "Group header");
    assert_eq!(decoded.entries[0].expanded, true);
    let child = &decoded.entries[1];
    assert_eq!(child.name, "Pointer chain");
    assert_eq!(child.address.as_deref(), Some("0x7ff1a2b3c4d5"));
    assert_eq!(child.value.as_deref(), Some("0x10203040"));
    assert!(child.pointer);
    assert_eq!(child.offsets, vec![0x10, 0x20, 0x40]);
    assert_eq!(child.colour, 0xff0000);
    assert_eq!(child.overwrite, OverwriteMode::Exact);
    assert!(child.readonly);
    assert!(child.hex);
    // collapsed state survives the round-trip now that `expanded` is persisted
    assert_eq!(child.expanded, false);
    assert_eq!(child.child, Some(1));
    let dd = child.dropdown.as_ref().expect("dropdown");
    assert_eq!(dd[0].description, "Off");
    assert_eq!(dd[0].value, "0");
    assert!(child.dropdown_desc_only);
    // restore always loads disabled, never re-enables entries
    assert!(!child.enabled);
    // saved locations round-trip
    assert_eq!(decoded.saved_locations.len(), 1);
    assert_eq!(decoded.saved_locations[0].description, "Test code");
    assert_eq!(decoded.saved_locations[0].actual, vec!["89 48 01"]);
    assert_eq!(decoded.saved_locations[0].version, 1);
  }

  #[test]
  fn real_ct_import_pipeline_roundtrip() {
    // Run the exact production import chain against the user's real CT file:
    // from_xml -> ct_entry_to_scroll_entries -> ScrollData -> RON -> back.
    // Skips if the file is not present on this machine.
    let path = std::path::Path::new("/home/ken/Desktop/2.CT");
    if !path.exists() {
      crate::log!("SKIP: 2.CT not present on this machine");
      return;
    }
    let table = black_box::CtFile::from_xml(path).map_err(|e| format!("from_xml failed: {e}")).expect("parse 2.CT");
    assert!(!table.ct_entries.is_empty(), "from_xml returned no ct_entries");

    let mut next_id: u64 = 1;
    let mut imported: Vec<ScrollEntry> = Vec::new();
    for ce in &table.ct_entries {
      imported.extend(ct_entry_to_scroll_entries(ce, &mut next_id));
    }
    assert!(!imported.is_empty(), "conversion produced no entries");

    let mut saved_locations: Vec<black_box::SavedLocation> = Vec::new();
    let now = now_ts();
    for mut entry in table.saved_locations {
      entry.version = 1;
      entry.last_modified = now.clone();
      let has_opcode = entry.actual.first().map_or(false, |l| l.contains(':'));
      if !has_opcode {
        if let Some(colon_pos) = entry.description.rfind(':') {
          let opcode_part = entry.description[colon_pos + 1..].trim();
          if !opcode_part.is_empty() {
            let bytes_part = entry.actual.first().map(|s| s.as_str()).unwrap_or("");
            entry.actual = vec![format!("{}:{}", bytes_part, opcode_part)];
            entry.description = entry.description[..colon_pos].trim().to_string();
          }
        }
      }
      saved_locations.push(entry);
    }

    let data = ScrollData {
      entries: imported.clone(),
      saved_locations: saved_locations.clone()
    };
    let text = ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default()).expect("serialize snapshot of real import");
    let decoded: ScrollData = ron::from_str(&text).expect("deserialize snapshot of real import");

    assert_eq!(decoded.entries.len(), imported.len());
    assert_eq!(decoded.saved_locations.len(), saved_locations.len());
    assert_eq!(decoded.entries[0].name, imported[0].name);
  }

  #[test]
  fn ct_hotkey_vk_codes_map_to_canonical_combo() {
    // FEAT 1: CE stores `<Hotkey><Keys>` as decimal Windows virtual-key codes,
    // so Ctrl+Shift+F1 is written as 17 / 16 / 112 (0x70).  Import must turn
    // that into the canonical "Control+Shift+F1" and keep it through the
    // RON snapshot.
    //
    // The fixture is wrapped in `<Hotkeys>` because that is the only shape CE
    // ever writes: a reader that only knew the bare `<Hotkey>` element skipped
    // the container and imported nothing at all, which a bare-element fixture
    // cannot catch — it agreed with the parser by being wrong.
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).expect("create test dir");
    let path = dir.join("hotkey_roundtrip.CT");
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable>
  <CheatEntries>
    <CheatEntry>
      <ID>1</ID>
      <Description>"Toggle test"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1000</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Toggle Activation</Action>
          <Keys>
            <Key>17</Key>
            <Key>16</Key>
            <Key>112</Key>
          </Keys>
          <Description>Toggle test</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>2</ID>
      <Description>"Shift digit"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1004</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>16</Key>
            <Key>49</Key>
          </Keys>
          <Description>Activate Map Reveal</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>3</ID>
      <Description>"Letter key"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1008</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Deactivate</Action>
          <Keys>
            <Key>17</Key>
            <Key>65</Key>
          </Keys>
          <Description>Unfreeze value</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>4</ID>
      <Description>"No hotkey"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>100C</Address>
    </CheatEntry>
    <CheatEntry>
      <ID>5</ID>
      <Description>"Modifiers only"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1010</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>16</Key>
            <Key>17</Key>
          </Keys>
          <Description>Unbindable</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>6</ID>
      <Description>"Two hotkeys"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1014</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>17</Key>
            <Key>18</Key>
            <Key>66</Key>
          </Keys>
          <Description>First</Description>
        </Hotkey>
        <Hotkey>
          <Action>Toggle Activation</Action>
          <Keys>
            <Key>17</Key>
            <Key>18</Key>
            <Key>67</Key>
          </Keys>
          <Description>Second</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
"#;
    std::fs::write(&path, xml).expect("write synthetic CT");

    let table = black_box::CtFile::from_xml(&path).expect("parse synthetic CT");
    assert_eq!(table.ct_entries.len(), 6, "all six entries parsed");

    let mut next_id: u64 = 1;
    let mut imported: Vec<ScrollEntry> = Vec::new();
    for ce in &table.ct_entries {
      imported.extend(ct_entry_to_scroll_entries(ce, &mut next_id));
    }
    assert_eq!(imported.len(), 6, "one ScrollEntry per CT entry");

    // 17=VK_CONTROL, 16=VK_SHIFT, 112=VK_F1 → canonical order Control, Shift, F1.
    assert_eq!(imported[0].hotkeys.len(), 1, "one <Hotkey> → one EntryHotkey");
    assert_eq!(imported[0].hotkeys[0].combo, "Control+Shift+F1");
    assert_eq!(imported[0].hotkeys[0].action, "toggle", "\"Toggle Activation\" → toggle");
    assert_eq!(imported[0].hotkeys[0].description, "Toggle test");

    // 16=VK_SHIFT, 49=VK_1 — the shape CE writes for a Shift+digit binding.
    assert_eq!(imported[1].hotkeys.len(), 1);
    assert_eq!(imported[1].hotkeys[0].combo, "Shift+1");
    assert_eq!(imported[1].hotkeys[0].action, "freeze", "\"Activate\" → freeze (CE's mrhActivate)");
    assert_eq!(imported[1].hotkeys[0].description, "Activate Map Reveal");

    // 17=VK_CONTROL, 65=VK_A — letters go through the A-Z range, and
    // "Deactivate" is the unfreeze verb.  Note it must not be matched as
    // "activate": a substring test would send it to the freeze verb.
    assert_eq!(imported[2].hotkeys.len(), 1);
    assert_eq!(imported[2].hotkeys[0].combo, "Control+A");
    assert_eq!(imported[2].hotkeys[0].action, "unfreeze", "\"Deactivate\" → unfreeze");
    assert_eq!(imported[2].hotkeys[0].description, "Unfreeze value");

    // No <Hotkey> element at all.
    assert!(imported[3].hotkeys.is_empty(), "entry without <Hotkey> has no hotkeys");

    // Modifiers with no actual key cannot be bound, so they are dropped
    // rather than surfaced as a hotkey that could never fire.
    assert!(imported[4].hotkeys.is_empty(), "modifier-only combo is dropped");

    // An entry may carry more than one hotkey, and every one of them is a
    // hotkey of its own — the container is a list, not a slot, so the second
    // must not quietly replace the first.
    assert_eq!(imported[5].hotkeys.len(), 2, "both <Hotkey> siblings are kept");
    // 17=VK_CONTROL, 18=VK_MENU(Alt), 66=VK_B and 67=VK_C.
    assert_eq!(imported[5].hotkeys[0].combo, "Control+Alt+B");
    assert_eq!(imported[5].hotkeys[0].description, "First");
    assert_eq!(imported[5].hotkeys[0].action, "freeze");
    assert_eq!(imported[5].hotkeys[1].combo, "Control+Alt+C");
    assert_eq!(imported[5].hotkeys[1].description, "Second");
    assert_eq!(imported[5].hotkeys[1].action, "toggle");

    // And the whole set must survive the on-disk snapshot format unchanged.
    let data = ScrollData {
      entries: imported.clone(),
      saved_locations: Vec::new()
    };
    let text = ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default()).expect("serialize");
    let decoded: ScrollData = ron::from_str(&text).expect("deserialize");
    for (a, b) in imported.iter().zip(decoded.entries.iter()) {
      assert_eq!(a.hotkeys, b.hotkeys, "hotkeys round-trip through RON");
    }
    assert_eq!(decoded.entries[0].hotkeys[0].combo, "Control+Shift+F1");

    let _ = std::fs::remove_file(&path);
  }

  /// A hotkey we cannot bind has to be reported, not swallowed.
  ///
  /// A real table binds keys this side has no name for, and the whole point of
  /// reporting is that a lossy import does not look like a clean one.  Both
  /// rejection reasons have to survive: an unknown key code and a combo that
  /// could never fire.
  #[test]
  fn an_unbindable_ct_hotkey_is_reported_with_its_reason() {
    use super::*;
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).expect("create test dir");
    let path = dir.join("hotkey_rejects.CT");
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable>
  <CheatEntries>
    <CheatEntry>
      <ID>1</ID>
      <Description>"Modifiers only"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>2000</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>16</Key>
            <Key>17</Key>
          </Keys>
          <Description>Shift+Ctrl</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>2</ID>
      <Description>"Unnamed key code"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>2004</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>22534</Key>
            <Key>17</Key>
            <Key>65</Key>
          </Keys>
          <Description>Unknown code plus a known one</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>3</ID>
      <Description>"Nested"</Description>
      <GroupHeader>1</GroupHeader>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>4</Key>
          </Keys>
          <Description>Middle mouse</Description>
        </Hotkey>
      </Hotkeys>
      <CheatEntries>
        <CheatEntry>
          <ID>4</ID>
          <Description>"Buried"</Description>
          <VariableType>4 Bytes</VariableType>
          <Address>2008</Address>
          <Hotkeys>
            <Hotkey>
              <Action>Activate</Action>
              <Keys>
                <Key>16</Key>
                <Key>17</Key>
              </Keys>
              <Description>Shift+Ctrl</Description>
            </Hotkey>
          </Hotkeys>
        </CheatEntry>
      </CheatEntries>
    </CheatEntry>
  </CheatEntries>
</CheatTable>
"#;
    std::fs::write(&path, xml).expect("write synthetic CT");

    let table = black_box::CtFile::from_xml(&path).expect("parse synthetic CT");
    let mut rejected: Vec<String> = Vec::new();
    for ce in &table.ct_entries {
      ce_hotkey_rejects(ce, &mut rejected);
    }

    // One per unbindable hotkey, in table order: the two top-level ones, the
    // group header's own, and the one buried in the subgroup — a hotkey nobody
    // sees is exactly the one that has to be reported.
    assert_eq!(rejected.len(), 4, "every unbindable hotkey is reported: {rejected:?}");
    // The entry name travels with the reason, so the user can find the row.
    assert!(rejected[0].contains("Modifiers only"), "{rejected:?}");
    assert!(rejected[1].contains("Unnamed key code"), "{rejected:?}");
    assert!(rejected[2].contains("Nested"), "{rejected:?}");
    assert!(rejected[3].contains("Buried"), "{rejected:?}");
    // The offending key code is named, and in hex as well as decimal, because
    // that is how CE writes it and how it has to be looked up.
    assert!(rejected[1].contains("22534"), "{rejected:?}");
    assert!(rejected[1].contains("0x5806"), "{rejected:?}");

    // The reported ones are dropped from the entry, not stored as dead bindings.
    let mut next_id: u64 = 1;
    let mut imported: Vec<ScrollEntry> = Vec::new();
    for ce in &table.ct_entries {
      imported.extend(ct_entry_to_scroll_entries(ce, &mut next_id));
    }
    assert_eq!(imported.iter().map(|e| e.hotkeys.len()).sum::<usize>(), 0, "nothing unusable is stored");

    let _ = std::fs::remove_file(&path);
  }

  /// A hotkey's `+` / `-` operand has to come back in the same notation the
  /// entry was read in, and integer types wrap like the machine word a freeze
  /// of that width can actually hold.
  #[test]
  fn arith_value_wraps_like_the_stored_width() {
    use super::*;
    // Decimal integers, both directions.
    assert_eq!(arith_value("41", "1", VType::Bit8, false, true), Ok("42".into()));
    assert_eq!(arith_value("41", "1", VType::Bit8, false, false), Ok("40".into()));
    // Wrap-around is intentional: a 1-byte freeze can hold 0..=255, not more.
    assert_eq!(arith_value("255", "1", VType::Bit8, false, true), Ok("0".into()));
    assert_eq!(arith_value("0", "1", VType::Bit8, false, false), Ok("255".into()));
    assert_eq!(arith_value("65535", "2", VType::Bit16, false, true), Ok("1".into()));
    assert_eq!(arith_value("0x1000", "0x10", VType::Bit32, true, true), Ok("1010".into()));
    assert_eq!(arith_value("0x1000", "0x10", VType::Bit32, true, false), Ok("FF0".into()));
    // A `0x` prefix on the operand is accepted even in hex mode.
    assert_eq!(arith_value("0x10", "0x2", VType::Bit32, true, true), Ok("12".into()));
    // Floats do not wrap; they are ordinary arithmetic.
    assert_eq!(arith_value("1.5", "0.25", VType::Float32, false, true), Ok("1.75".into()));
    assert_eq!(arith_value("1.5", "0.25", VType::Float64, false, false), Ok("1.25".into()));
    // Unparseable input is an error, not a silent zero.
    assert!(arith_value("abc", "1", VType::Bit32, false, true).is_err());
    assert!(arith_value("1", "abc", VType::Bit32, false, true).is_err());
    assert!(arith_value("", "1", VType::Bit32, false, true).is_err());
    assert!(arith_value("1", "", VType::Bit32, false, true).is_err());
    // Only scalars have arithmetic.
    for vt in [VType::ByteArray, VType::Str, VType::Script, VType::None] {
      assert!(arith_value("1", "1", vt, false, true).is_err(), "{vt:?} has no arithmetic");
    }
  }

  /// CE writes the `TMemrecHotkeyAction` enum by name, so every one of the
  /// eight verbs has to survive the round trip into our own verb set.
  #[test]
  fn ce_hotkey_actions_map_to_every_entry_verb() {
    // Every verb in the action table, spelled the way CE writes it, so an
    // imported table cannot silently collapse two actions into the `toggle`
    // fallback.  The order mirrors `hotkeys::ENTRY_ACTIONS`.
    let cases: [(&str, &str); 14] = [
      ("Toggle Activation", "toggle"),
      ("Toggle Activation Allow Increase", "toggle_allow_increase"),
      ("Toggle Activation Allow Decrease", "toggle_allow_decrease"),
      ("Activate", "freeze"),
      ("Deactivate", "unfreeze"),
      ("Set Value", "set_value"),
      ("Increase Value", "increase_value"),
      ("Decrease Value", "decrease_value"),
      ("Next Scan", "rescan"),
      ("Next Scan-Exact Value", "rescan_equal"),
      ("Next Scan-Increased Value", "rescan_increased"),
      ("Next Scan-Decreased Value", "rescan_decreased"),
      ("Next Scan-Unchanged Value", "rescan_unchanged"),
      ("Next Scan-Changed Value", "rescan_changed"),
    ];
    for (ce, ours) in cases {
      assert_eq!(ce_hotkey_action(Some(ce)), ours, "{ce:?}");
      assert_eq!(ce_hotkey_value(Some(ce)), "", "{ce:?} carries no operand");
    }
    // Every CE spelling above lands on a real verb, and every verb import can
    // produce is spelled here, so the two lists cannot drift apart.  The
    // fresh-scan rows are the deliberate exception: CE never names a fresh scan,
    // so those six exist for hand-made hotkeys and import cannot reach them.
    for (ce, ours) in cases {
      let table: Vec<&str> = crate::ui::gtk::hotkeys::ENTRY_ACTIONS.iter().map(|(v, _)| *v).collect();
      assert!(table.contains(&ours), "{ce:?} maps to {ours:?}, which is not in the table");
    }
    let fresh: Vec<&str> = crate::ui::gtk::hotkeys::ENTRY_ACTIONS.iter().map(|(v, _)| *v).filter(|v| v.starts_with("new_scan")).collect();
    assert_eq!(fresh, ["new_scan", "new_scan_unknown", "new_scan_equal", "new_scan_less", "new_scan_greater", "new_scan_between"]);
    for v in fresh {
      assert!(!cases.iter().any(|(_, ours)| *ours == v), "{v} is not a CE spelling, by design");
    }
  }

  /// CE writes the comparison into the action name after a hyphen, and the
  /// normalisation turns that hyphen into a space.  Each variant has to stay
  /// distinct: `Changed` and `Unchanged` differ by one letter, and a
  /// `contains`-style match would swap them.
  #[test]
  fn ce_rescan_spellings_stay_distinct() {
    for (ce, ours) in [
      ("Next Scan-Exact Value", "rescan_equal"),
      ("Next Scan-Increased Value", "rescan_increased"),
      ("Next Scan-Decreased Value", "rescan_decreased"),
      ("Next Scan-Unchanged Value", "rescan_unchanged"),
      ("Next Scan-Changed Value", "rescan_changed"),
    ] {
      assert_eq!(ce_hotkey_action(Some(ce)), ours, "{ce:?}");
    }
    // The bare form is the unconditional one, and must not be swallowed by a
    // longer name that merely starts the same way.
    assert_eq!(ce_hotkey_action(Some("Next Scan")), "rescan");
    // An unrecognised comparison falls back rather than being invented.
    assert_eq!(ce_hotkey_action(Some("Next Scan-Sideways Value")), "toggle");
  }

  /// No scan verb picks up an operand, not even one glued on with a colon, so an
  /// import cannot turn a scan into a value write.
  ///
  /// A typed scan verb does take one — `Next Scan-Exact Value` needs a value to
  /// be exact *about* — but CE has nowhere to put it, so the field arrives empty
  /// and the user fills it in.  The two facts are separate and both are asserted,
  /// because conflating them would either drop a needed field or invent one.
  #[test]
  fn ce_scan_verbs_never_carry_an_operand() {
    for ce in ["Next Scan", "Next Scan-Exact Value", "Next Scan-Changed Value", "Next Scan-Increased Value By"] {
      assert_eq!(ce_hotkey_value(Some(ce)), "", "{ce:?}");
      assert_eq!(ce_hotkey_value(Some(&format!("{ce}: 100"))), "", "{ce:?} with a glued operand");
    }
    // The bare verb asks for nothing; a typed one asks the user to fill the field.
    assert!(!crate::ui::gtk::hotkeys::action_needs_value(&ce_hotkey_action(Some("Next Scan"))));
    assert!(crate::ui::gtk::hotkeys::action_needs_value(&ce_hotkey_action(Some("Next Scan-Exact Value"))), "exact needs a value to compare against");
  }

  /// The value variants glue their operand onto the action string
  /// (`Set Value: 100`), and only those three should pick it up.
  #[test]
  fn a_ct_hotkey_operand_survives_import() {
    // CE puts the operand of a value verb in a `<Value>` element beside
    // `<Action>`, not in the action string.  Dropping it produced a hotkey that
    // imported cleanly and then did nothing when pressed -- `Set Value` with no
    // value has nothing to write -- so the loss was invisible in every count the
    // import reports.  Built from the shape CE actually writes.
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).expect("create test dir");
    let path = dir.join("hotkey_operand.CT");
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable>
  <CheatEntries>
    <CheatEntry>
      <ID>1</ID>
      <Description>"Element operand"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1000</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Set Value</Action>
          <Keys>
            <Key>17</Key>
            <Key>97</Key>
          </Keys>
          <Value>10000</Value>
          <Description>2B</Description>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>2</ID>
      <Description>"Inline operand"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1004</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Set Value: 250</Action>
          <Keys>
            <Key>17</Key>
            <Key>98</Key>
          </Keys>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
    <CheatEntry>
      <ID>3</ID>
      <Description>"Verb with no operand"</Description>
      <VariableType>4 Bytes</VariableType>
      <Address>1008</Address>
      <Hotkeys>
        <Hotkey>
          <Action>Activate</Action>
          <Keys>
            <Key>17</Key>
            <Key>99</Key>
          </Keys>
          <Value>7</Value>
        </Hotkey>
      </Hotkeys>
    </CheatEntry>
  </CheatEntries>
</CheatTable>
"#;
    std::fs::write(&path, xml).expect("write CT");

    let table = black_box::CtFile::from_xml(&path).expect("parse synthetic CT");
    let mut nid = 1u64;
    let mut imported: Vec<black_box::EntryHotkey> = Vec::new();
    for ce in &table.ct_entries {
      for e in ct_entry_to_scroll_entries(ce, &mut nid) {
        imported.extend(e.hotkeys);
      }
    }

    assert_eq!(imported.len(), 3, "every hotkey in the file is imported");

    // The element form, which is what CE writes.
    assert_eq!(imported[0].action, "set_value");
    assert_eq!(imported[0].value, "10000", "<Value> element carries the operand");

    // The inline form, kept working for hand-edited tables.
    assert_eq!(imported[1].action, "set_value", "operand is not read as part of the verb");
    assert_eq!(imported[1].value, "250", "inline `Set Value: 250` still works");

    // A verb that takes no operand must not pick one up, even when the table
    // carries a stray <Value> beside it.
    assert_eq!(imported[2].action, "freeze");
    assert_eq!(imported[2].value, "", "a verb with no operand does not gain one");

    let _ = std::fs::remove_file(&path);
  }

  #[test]
  fn ce_hotkey_value_is_read_from_the_action_suffix() {
    assert_eq!(ce_hotkey_value(Some("Set Value: 100")), "100");
    assert_eq!(ce_hotkey_value(Some("Decrease Value: 0x10")), "0x10");
    assert_eq!(ce_hotkey_value(Some("Increase Value: -1")), "-1");
    // The operand must not confuse verb matching...
    assert_eq!(ce_hotkey_action(Some("Set Value: 100")), "set_value");
    assert_eq!(ce_hotkey_action(Some("Deactivate: 5")), "unfreeze");
    // ...nor be lifted off a verb that does not take one.
    assert_eq!(ce_hotkey_value(Some("Activate: 5")), "");
    assert_eq!(ce_hotkey_value(None), "");
  }

  /// The scroll list's extension is part of its file identity now: the live
  /// snapshot, the Import dialog and the Export name all say `.bbl`.
  #[test]
  fn the_scroll_snapshot_is_a_bbl_file() {
    assert_eq!(snapshot_path().file_name().and_then(|n| n.to_str()), Some("scrolls.bbl"));
  }

  /// The snapshot is the only copy of the user's list, so it has to survive a
  /// round trip through `write_snapshot` with both halves intact — and it has
  /// to land as a `ScrollData`, never as a bare entry list (which no longer
  /// parses, so it would be quarantined as `.bad` on the next launch).
  #[test]
  fn write_snapshot_roundtrips_entries_and_saved_locations() {
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("snapshot_roundtrip.bbl");
    let _ = std::fs::remove_file(&path);
    let entries = vec![
      ScrollEntry { id: 1, index: 0, name: "money".into(), typ: VType::Bit32, address: Some("Target.exe+0x1234".into()), child: Some(2), ..Default::default() },
      ScrollEntry { id: 2, index: 1, name: "child".into(), ..Default::default() },
    ];
    let locations = vec![black_box::SavedLocation {
      description: "Test code".into(),
      address_string: "Target.exe+0x1234".into(),
      before: Vec::new(),
      actual: vec!["89 48 01".into()],
      after: Vec::new(),
      version: 1,
      last_modified: "2026-09-30T04:00:00".into(),
      signature: String::new(),
    }];
    write_snapshot(&path, &entries, &locations);

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("saved_locations"), "snapshot must be a ScrollData, got: {text}");
    // The atomic write leaves no scratch file behind on the happy path.
    assert!(!path.with_file_name("snapshot_roundtrip.bbl.tmp").exists());

    let (got_entries, got_locations) = load_snapshot(&path);
    assert_eq!(got_entries.len(), 2);
    assert_eq!(got_entries[0].name, "money");
    assert_eq!(got_entries[0].address.as_deref(), Some("Target.exe+0x1234"));
    assert_eq!(got_entries[0].child, Some(2));
    assert_eq!(got_locations.len(), 1);
    assert_eq!(got_locations[0].description, "Test code");
    let _ = std::fs::remove_file(&path);
  }

  /// Unparseable bytes must not turn into a silent empty list: the old restore
  /// returned an empty vec for anything it could not read, and the next persist
  /// then wrote that empty list straight back over the real data.  The bytes are
  /// kept beside the file so they can still be recovered by hand.
  #[test]
  fn load_snapshot_keeps_unreadable_bytes() {
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("snapshot_corrupt.bbl");
    let bad_path = dir.join("snapshot_corrupt.bbl.bad");
    let _ = std::fs::remove_file(&bad_path);
    std::fs::write(&path, b"}\nthis is not ron at all\n").unwrap();

    let (got_entries, got_locations) = load_snapshot(&path);
    assert!(got_entries.is_empty());
    assert!(got_locations.is_empty());
    assert!(!path.exists(), "the bad file is moved aside, not left in place");
    assert_eq!(std::fs::read(&bad_path).unwrap(), b"}\nthis is not ron at all\n");
    let _ = std::fs::remove_file(&bad_path);
  }

  /// A missing snapshot is not an error — it is a first run.
  #[test]
  fn load_snapshot_missing_file_is_empty_not_an_error() {
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    let path = dir.join("snapshot_absent.bbl");
    let _ = std::fs::remove_file(&path);
    let (entries, locations) = load_snapshot(&path);
    assert!(entries.is_empty());
    assert!(locations.is_empty());
    assert!(!path.with_file_name("snapshot_absent.bbl.bad").exists());
  }

  /// Rewriting replaces the file outright: a shorter second write must not
  /// leave a tail of the first one behind.
  #[test]
  fn write_atomic_replaces_the_previous_contents() {
    let dir = std::env::temp_dir().join("muramasa").join("tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("snapshot_atomic.bin");
    write_atomic(&path, b"aaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    write_atomic(&path, b"bb").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"bb");
    assert!(!path.with_file_name("snapshot_atomic.bin.tmp").exists());
    let _ = std::fs::remove_file(&path);
  }
  /// A script row is on while `enabled`; any other row is on while it is set
  /// to overwrite exactly.  The menu offers Enable only when something is off
  /// and Disable only when something is on, so both flags have to be right.
  #[test]
  fn selection_power_state_reads_each_row_kind() {
    let entries = vec![
      ScrollEntry { id: 1, typ: VType::Script, enabled: true, ..Default::default() },
      ScrollEntry { id: 2, typ: VType::Script, enabled: false, ..Default::default() },
      ScrollEntry { id: 3, typ: VType::Bit32, overwrite: OverwriteMode::Exact, ..Default::default() },
      ScrollEntry { id: 4, typ: VType::Bit32, overwrite: OverwriteMode::Increasable, ..Default::default() },
    ];
    assert_eq!(selection_power_state(&entries, &[1]), (true, false));
    assert_eq!(selection_power_state(&entries, &[2]), (false, true));
    assert_eq!(selection_power_state(&entries, &[3]), (true, false));
    assert_eq!(selection_power_state(&entries, &[4]), (false, true));
    // A mixed selection is both, so both verbs show up.
    assert_eq!(selection_power_state(&entries, &[1, 4]), (true, true));
    // An id that is not in the list contributes nothing.
    assert_eq!(selection_power_state(&entries, &[99]), (false, false));
  }

  /// Paste has to take whatever Copy produced (a bare entry list) as well as a
  /// full snapshot, and reject anything else with a message worth showing.
  #[test]
  fn parse_pasted_entries_takes_both_clipboard_shapes() {
    let entries = vec![ScrollEntry { id: 4, index: 0, name: "pasted".into(), child: Some(5), ..Default::default() }, ScrollEntry { id: 5, index: 1, name: "child".into(), ..Default::default() }];
    let bare = ron::ser::to_string_pretty(&entries, ron::ser::PrettyConfig::default()).unwrap();
    let got = parse_pasted_entries(&bare).expect("bare list parses");
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].name, "pasted");

    let snap = ron::ser::to_string_pretty(&ScrollData { entries: entries.clone(), saved_locations: Vec::new() }, ron::ser::PrettyConfig::default()).unwrap();
    let got = parse_pasted_entries(&snap).expect("snapshot parses");
    assert_eq!(got.len(), 2);

    assert!(parse_pasted_entries("not ron").is_err());
    assert!(parse_pasted_entries("").is_err());
  }

  /// Pasted ids have to move onto unused ones, and the `child` links inside the
  /// pasted set have to follow them — otherwise a pasted row adopts whatever
  /// row happens to already own the old id.  (`child` holds the *parent* id, so
  /// a link is internal when the id it names is also in the pasted set.)
  #[test]
  fn reid_entries_remaps_ids_and_internal_child_links() {
    let mut entries = vec![
      ScrollEntry { id: 1, index: 0, name: "group".into(), ..Default::default() },
      ScrollEntry { id: 2, index: 1, name: "inside".into(), child: Some(1), ..Default::default() },
      // Parent is not part of the paste: leave the link pointing at it.
      ScrollEntry { id: 3, index: 2, name: "outsider".into(), child: Some(77), ..Default::default() },
    ];
    let mut next_id = 10;
    reid_entries(&mut entries, &mut next_id);
    assert_eq!(entries[0].id, 10);
    assert_eq!(entries[1].id, 11);
    assert_eq!(entries[2].id, 12);
    assert_eq!(next_id, 13);
    assert_eq!(entries[1].child, Some(10), "internal link follows the renumber");
    assert_eq!(entries[2].child, Some(77), "external link is left alone");
  }

  /// What a save is allowed to change about the list, as something comparable.
  ///
  /// `ScrollEntry` has no `PartialEq` (a row holds live handles as well as
  /// data), so "nothing changed" is asserted on the fields a save touches.
  fn saved_shape(entries: &[ScrollEntry]) -> Vec<(u64, String, String, u32, Option<String>)> {
    entries.iter().map(|e| (e.id, e.name.clone(), e.script.clone(), e.lang, e.address.clone())).collect()
  }

  /// A first save with nothing behind it makes the row, and says which one.
  ///
  /// The id has to come out of `next_id` and `next_id` has to move past it in
  /// the same breath, because that is the only moment the list is already being
  /// written and the id is known not to be taken.
  #[test]
  fn apply_script_save_makes_the_row_and_hands_back_its_id() {
    let mut entries: Vec<ScrollEntry> = vec![ScrollEntry { id: 1, index: 0, name: "first".into(), ..Default::default() }];
    let mut next_id = 2u64;
    let outcome = apply_script_save(&mut entries, &mut next_id, SaveTarget::NewEntry { name: "hook".into(), address: Some("0x7FF6A12B".into()) }, "mov eax, 1".into(), 1);
    assert_eq!(outcome, SaveOutcome::Entry { id: 2, name: "hook".into(), script: "mov eax, 1".into(), lang: 1 });
    assert_eq!(next_id, 3, "the id that was handed out must not be handed out again");
    assert_eq!(entries.len(), 2);
    let made = &entries[1];
    assert_eq!(made.id, 2);
    assert_eq!(made.typ, VType::Script, "a script is a script, whatever else it is");
    assert_eq!(made.name, "hook");
    assert_eq!(made.address.as_deref(), Some("0x7FF6A12B"));
    assert_eq!(made.script, "mov eax, 1");
    assert_eq!(made.lang, 1);
    assert_eq!(made.index, 1, "the row knows where it landed");
  }

  /// An existing row is overwritten, not appended to, and not given a new name.
  ///
  /// The name is the user's, set wherever they set it; a save that renamed the
  /// row would quietly undo that every time a script was edited.
  #[test]
  fn apply_script_save_overwrites_the_row_it_was_aimed_at() {
    let mut entries: Vec<ScrollEntry> = vec![
      ScrollEntry { id: 4, index: 0, name: "speed".into(), typ: VType::Script, address: Some("0x1000".into()), script: "old".into(), lang: 0, ..Default::default() },
      ScrollEntry { id: 5, index: 1, name: "other".into(), ..Default::default() },
    ];
    let mut next_id = 6u64;
    let outcome = apply_script_save(&mut entries, &mut next_id, SaveTarget::Entry(4), "new".into(), 3);
    assert_eq!(outcome, SaveOutcome::Entry { id: 4, name: "speed".into(), script: "new".into(), lang: 3 });
    assert_eq!(entries.len(), 2, "an overwrite does not add a row");
    assert_eq!(entries[0].script, "new");
    assert_eq!(entries[0].lang, 3);
    assert_eq!(entries[0].name, "speed");
    assert_eq!(entries[0].address.as_deref(), Some("0x1000"), "only the script and its language are replaced");
    assert_eq!(next_id, 6, "an overwrite mints no id");
  }

  /// A row that has been deleted under an open editor is reported, not replaced.
  ///
  /// The tempting thing to do is create it again, and it is the wrong thing: the
  /// name the editor would use is the one it was given when the row was made,
  /// which may since have been changed, and re-creating a row the user deleted
  /// on purpose is worse than telling them it is gone. The editor asks again.
  #[test]
  fn apply_script_save_reports_a_row_that_is_gone() {
    let mut entries: Vec<ScrollEntry> = vec![ScrollEntry { id: 1, index: 0, name: "kept".into(), ..Default::default() }];
    let before = entries.clone();
    let mut next_id = 2u64;
    let outcome = apply_script_save(&mut entries, &mut next_id, SaveTarget::Entry(99), "orphan".into(), 0);
    assert_eq!(outcome, SaveOutcome::Gone);
    assert_eq!(saved_shape(&entries), saved_shape(&before), "nothing was created and nothing was changed");
    assert_eq!(next_id, 2, "a failed save must not consume an id");
  }

  /// A caller that only wanted the text gets the text and no row.
  ///
  /// The entry dialog is that caller: it has not decided the row is worth
  /// creating, so adding one here would put a script in the list that the dialog
  /// is still waiting to hear about.
  #[test]
  fn apply_script_save_text_only_touches_nothing() {
    let mut entries: Vec<ScrollEntry> = vec![ScrollEntry { id: 1, index: 0, name: "kept".into(), ..Default::default() }];
    let before = entries.clone();
    let mut next_id = 2u64;
    let outcome = apply_script_save(&mut entries, &mut next_id, SaveTarget::TextOnly, "draft".into(), 2);
    assert_eq!(outcome, SaveOutcome::TextOnly { script: "draft".into(), lang: 2 });
    assert_eq!(saved_shape(&entries), saved_shape(&before));
    assert_eq!(next_id, 2);
  }

  /// Two creates never share an id, even when the second one is the same script.
  ///
  /// This is the property that lets the editor treat "I created it" and "I
  /// overwrote it" as two different targets: if an id could be handed out twice,
  /// the second save could land on a row the user added in between.
  #[test]
  fn apply_script_save_never_hands_out_an_id_twice() {
    let mut entries: Vec<ScrollEntry> = Vec::new();
    let mut next_id = 1u64;
    let first = apply_script_save(&mut entries, &mut next_id, SaveTarget::NewEntry { name: "one".into(), address: None }, "a".into(), 0);
    let second = apply_script_save(&mut entries, &mut next_id, SaveTarget::NewEntry { name: "two".into(), address: None }, "b".into(), 0);
    let (SaveOutcome::Entry { id: a, .. }, SaveOutcome::Entry { id: b, .. }) = (first, second) else { panic!("both saves create a row") };
    assert_ne!(a, b, "two rows, two ids");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![a, b]);
  }

  /// Only rows that have children carry the twisty, so only they are worth
  /// touching — and "nothing to do" must not trigger a pointless refresh.
  #[test]
  fn set_all_expanded_only_touches_parents() {
    // A parent is a row some other row points at through `child`.
    let mut entries = vec![
      ScrollEntry { id: 1, index: 0, name: "group".into(), expanded: false, ..Default::default() },
      ScrollEntry { id: 2, index: 1, name: "leaf".into(), child: Some(1), expanded: false, ..Default::default() },
      ScrollEntry { id: 3, index: 2, name: "other group".into(), expanded: true, ..Default::default() },
      ScrollEntry { id: 4, index: 3, name: "leaf".into(), child: Some(3), ..Default::default() },
    ];
    assert!(set_all_expanded(&mut entries, true), "one parent left to open");
    assert_eq!(entries[0].expanded, true);
    assert_eq!(entries[2].expanded, true, "already open, left alone");
    assert_eq!(entries[1].expanded, false, "a row with no children keeps its flag");
    assert!(!set_all_expanded(&mut entries, true), "nothing left to open: no refresh");
    assert!(set_all_expanded(&mut entries, false));
    assert_eq!(entries[0].expanded, false);
    assert_eq!(entries[2].expanded, false);
    assert!(!set_all_expanded(&mut entries, false), "already closed: no refresh");
  }
}
