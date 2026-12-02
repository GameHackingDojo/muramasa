use super::scroll::ScrollEntry;
use kutility::gtk::ChMsg;
use crate::{AppState, ui::gtk::{strings::Strings, widgets::{lb::{model::MAX_LOADED_ROWS, selection::{ListSelection, ListSetup, SelectMode}, virtual_scroll::{ListRow, VirtualScrollList}}, panel_toggle::make_panel_toggle, spin::block_spin_wheel}}};
use black_box::{CompareMode, Endian, ModuleInfo, Protection, RangeEntry, RangeGroup, RangeKind, RangePreset, RangeSelection, Scan, ScanType, SpecialRange, VType, ValueClass, ValueFilter};
use black_box::overlay::OVERLAY_SCAN_ENUM_LEN;
use gtk::{glib::subclass::prelude::ObjectSubclassIsExt, prelude::*};
use gtk4 as gtk;
use kutility::MarginAll;
use num_format::{Locale, ToFormattedString};
use parking_lot::RwLock;
use strum::IntoEnumIterator;
use std::{cell::{Cell, RefCell}, collections::HashSet, path::{Path, PathBuf}, rc::Rc, sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}}, thread::spawn};

use super::scroll::JUMP_CHANNEL;

mod scan_row_obj {
  use black_box::VType;
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::{Cell, RefCell};

  use crate::ui::gtk::{scanner, strings::Strings};

  use super::{format_value_for_copy, format_value_hex_switch};

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = scanner::ScanRowObject)]
  pub struct ScanRowObject {
    #[property(get, set)]
    address: RefCell<String>,
    #[property(get, set)]
    value: RefCell<String>,
    #[property(get, set)]
    pre_value: RefCell<String>,
    #[property(get, set)]
    init_value: RefCell<String>,
    #[property(get, set)]
    changed: RefCell<bool>,
    #[property(get, set)]
    addr: RefCell<u64>,
    #[property(get, set)]
    module: RefCell<bool>,
    raw_cur: RefCell<Vec<u8>>,
    raw_base: RefCell<Vec<u8>>,
    raw_prev: RefCell<Vec<u8>>,
    raw_init: RefCell<Vec<u8>>,
    vt: Cell<VType>,
    hex_on: Cell<bool>,
    resolved: Cell<bool>,
    failures: Cell<u32>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ScanRowObject {
    const NAME: &str = "ScanRowObject";
    type Type = scanner::ScanRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ScanRowObject {}

  impl ScanRowObject {
    pub(super) fn set_raw(&self, cur: Vec<u8>, base: Vec<u8>, prev: Vec<u8>, init: Vec<u8>) {
      *self.raw_cur.borrow_mut() = cur;
      *self.raw_base.borrow_mut() = base;
      *self.raw_prev.borrow_mut() = prev;
      *self.raw_init.borrow_mut() = init;
    }

    pub(super) fn set_resolved(&self, resolved: bool) {
      self.resolved.set(resolved);
    }

    pub(super) fn reformat(&self, vt: VType, hex_on: bool) {
      self.vt.set(vt);
      self.hex_on.set(hex_on);
      let value = if self.resolved.get() {
        format_value_hex_switch(vt, &self.raw_cur.borrow(), hex_on)
      } else {
        Strings::ErrRead.get()
      };
      let prev = format_value_hex_switch(vt, &self.raw_prev.borrow(), hex_on);
      let init = format_value_hex_switch(vt, &self.raw_init.borrow(), hex_on);
      let obj = self.obj();
      if obj.value() != value {
        obj.set_value(value.as_str());
      }
      if obj.pre_value() != prev {
        obj.set_pre_value(prev.as_str());
      }
      if obj.init_value() != init {
        obj.set_init_value(init.as_str());
      }
    }

    pub(super) fn apply_live(&self, vt: VType, bytes: &[u8], hex_on: bool) {
      self.failures.set(0);
      self.resolved.set(true);
      self.vt.set(vt);
      self.hex_on.set(hex_on);
      {
        let mut cur = self.raw_cur.borrow_mut();
        if cur.len() == bytes.len() {
          cur.copy_from_slice(bytes);
        } else {
          *cur = bytes.to_vec();
        }
      }
      let changed = self.raw_base.borrow().as_slice() != bytes;
      let value = format_value_hex_switch(vt, bytes, hex_on);
      let obj = self.obj();
      if obj.value() != value {
        obj.set_value(value.as_str());
      }
      if obj.changed() != changed {
        obj.set_changed(changed);
      }
    }

    /// The three values exactly as a copy needs them: current, previous and
    /// initial.  Floats keep their round-trip text (the row shows a shortened
    /// form), integers, hex and strings are the displayed text.  An unresolved
    /// current value copies the same message the row shows instead of stale
    /// bytes.
    pub(super) fn copy_values(&self) -> (String, String, String) {
      let vt = self.vt.get();
      let hex_on = self.hex_on.get();
      let cur = if self.resolved.get() {
        format_value_for_copy(vt, &self.raw_cur.borrow(), hex_on)
      } else {
        Strings::ErrRead.get()
      };
      let prev = format_value_for_copy(vt, &self.raw_prev.borrow(), hex_on);
      let init = format_value_for_copy(vt, &self.raw_init.borrow(), hex_on);
      (cur, prev, init)
    }

    pub(super) fn apply_read_error(&self) {
      let failures = self.failures.get().saturating_add(1);
      self.failures.set(failures);
      if failures < 2 {
        return;
      }
      self.resolved.set(false);
      let s = Strings::ErrRead.get();
      let obj = self.obj();
      if obj.value() != s {
        obj.set_value(s.as_str());
      }
      if obj.changed() {
        obj.set_changed(false);
      }
    }
  }
}

gtk::glib::wrapper! {
  pub struct ScanRowObject(ObjectSubclass<scan_row_obj::ScanRowObject>);
}

impl ScanRowObject {
  pub fn from_raw(address: &str, addr: u64, module: bool, vt: VType, hex_on: bool, cur: Vec<u8>, prev: Vec<u8>, init: Vec<u8>, resolved: bool) -> Self {
    let obj: Self = gtk::glib::Object::builder().property("address", address).property("addr", addr).property("module", module).build();
    obj.imp().set_raw(cur.clone(), cur, prev, init);
    obj.imp().set_resolved(resolved);
    obj.imp().reformat(vt, hex_on);
    obj
  }

  pub fn reformat(&self, vt: VType, hex_on: bool) {
    self.imp().reformat(vt, hex_on);
  }

  pub fn apply_live(&self, vt: VType, bytes: &[u8], hex_on: bool) {
    self.imp().apply_live(vt, bytes, hex_on);
  }

  pub fn apply_read_error(&self) {
    self.imp().apply_read_error();
  }

  /// The three values as the copy actions take them: current, previous, initial.
  pub fn copy_values(&self) -> (String, String, String) {
    self.imp().copy_values()
  }
}

impl ListRow for ScanRowObject {
  fn from_bytes(data: &[u8], entry_size: usize) -> std::collections::VecDeque<Self> {
    let usize_size = std::mem::size_of::<usize>();
    let value_size = (entry_size - usize_size) / 3;
    let vt = match value_size {
      1 => Some(VType::Bit8),
      2 => Some(VType::Bit16),
      4 => Some(VType::Bit32),
      8 => Some(VType::Bit64),
      16 => Some(VType::Bit128),
      _ => None,
    };
    let mut result = std::collections::VecDeque::new();
    let Some(vt) = vt else {
      return result;
    };
    let mut offset = 0;

    while offset + entry_size <= data.len() {
      let address = usize::from_ne_bytes(data[offset..offset + usize_size].try_into().unwrap());
      offset += usize_size;
      let cur = data[offset..offset + value_size].to_vec();
      offset += value_size;
      let prev = data[offset..offset + value_size].to_vec();
      offset += value_size;
      let init = data[offset..offset + value_size].to_vec();
      offset += value_size;
      result.push_back(Self::from_raw(&format!("{:#X}", address), address as u64, false, vt, false, cur, prev, init, true));
    }

    result
  }

  fn to_row(&self) -> gtk::Widget {
    let consts = &*crate::CONSTS;
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
    vbox.set_margin_top(consts.margin / 2);
    vbox.set_margin_bottom(consts.margin / 2);
    vbox.set_margin_start(consts.margin);
    vbox.set_margin_end(consts.margin);

    fn dim_val(vbox: &gtk::Box, label: &str, value: &str) -> gtk::Label {
      let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
      let lbl = gtk::Label::new(Some(label));
      lbl.add_css_class("dim-label");
      bx.append(&lbl);
      let val = gtk::Label::new(Some(value));
      bx.append(&val);
      vbox.append(&bx);
      val
    }

    let bx1 = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
    let addr_lbl = dim_val(&bx1, &Strings::ScnLblAddress.get(), &self.address());
    if self.module() {
      addr_lbl.add_css_class("addr-module");
    }
    let val_lbl = dim_val(&bx1, &Strings::ScnLblValue.get(), &self.value());
    vbox.append(&bx1);

    let bx2 = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
    dim_val(&bx2, &Strings::ScnLblPre.get(), &self.pre_value());
    dim_val(&bx2, &Strings::ScnLblInit.get(), &self.init_value());
    vbox.append(&bx2);

    let val_lbl_cv = val_lbl.clone();
    self.connect_value_notify(move |obj| val_lbl_cv.set_label(&obj.value()));

    let val_lbl_c = val_lbl.clone();
    self.connect_changed_notify(move |obj| {
      if obj.changed() {
        val_lbl_c.add_css_class("scan-changed");
      } else {
        val_lbl_c.remove_css_class("scan-changed");
      }
    });

    vbox.upcast::<gtk::Widget>()
  }
}

#[allow(dead_code)]
fn generate_test_file() -> std::io::Result<(usize, usize, usize)> {
  use std::io::Write;
  let path = scans_dir().join("scan.bin");
  if let Some(parent) = path.parent() {
    std::fs::create_dir_all(parent)?;
  }
  let mut file = std::fs::File::create(&path)?;
  let value_size = 4;
  let usize_size = std::mem::size_of::<usize>();
  let entry_size = usize_size + 3 * value_size;
  let total = 10000usize;

  for i in 1..=total {
    let i32 = i as u32;
    file.write_all(&i.to_ne_bytes())?;
    file.write_all(&(i32 * 10).to_ne_bytes())?;
    file.write_all(&(i32 * 100).to_ne_bytes())?;
    file.write_all(&(i32 * 1000).to_ne_bytes())?;
  }
  file.flush()?;

  Ok((entry_size, value_size, total))
}

/// The comparison a dropdown label names.
///
/// The label is the authority on which comparison a row is, not the row number.
/// The four models number their comparisons independently, and the panel's
/// phase flag can be a frame behind the model actually installed -- a restore
/// puts the rescan model up before the results that flip the flag have arrived
/// -- so a decoder keyed on the phase decodes a correct row into the wrong
/// comparison.  Labels are the one thing the row itself carries.
fn scan_type_from_label(label: &str) -> ScanType {
  match label {
    "Unknown" => ScanType::Unknown,
    "Equal" => ScanType::Equal,
    "Less" => ScanType::Less,
    "Greater" => ScanType::Greater,
    "Between" => ScanType::Between,
    "Increased" => ScanType::Increased,
    "IncreasedBy" => ScanType::IncreasedBy,
    "Decreased" => ScanType::Decreased,
    "DecreasedBy" => ScanType::DecreasedBy,
    "Changed" => ScanType::Changed,
    "Unchanged" => ScanType::Unchanged,
    _ => ScanType::Unknown,
  }
}

/// The label a comparison's row carries.  The inverse of
/// [`scan_type_from_label`], and the only place the two directions are written
/// down.
fn scan_type_label(st: ScanType) -> &'static str {
  match st {
    ScanType::Unknown => "Unknown",
    ScanType::Equal => "Equal",
    ScanType::Less => "Less",
    ScanType::Greater => "Greater",
    ScanType::Between => "Between",
    ScanType::Increased => "Increased",
    ScanType::IncreasedBy => "IncreasedBy",
    ScanType::Decreased => "Decreased",
    ScanType::DecreasedBy => "DecreasedBy",
    ScanType::Changed => "Changed",
    ScanType::Unchanged => "Unchanged",
  }
}

/// The comparison the panel's type dropdown is showing right now.
///
/// Read from the selected row rather than from a row number and a phase flag:
/// what the user sees in the dropdown is what a scan must run, whatever the
/// panel's own bookkeeping currently believes.
fn scan_type_of(dd: &gtk::DropDown) -> ScanType {
  dd.selected_item().and_then(|item| item.downcast::<gtk::StringObject>().ok()).map_or(ScanType::Unknown, |s| scan_type_from_label(s.string().as_str()))
}

/// Show exactly the operand entries the selected comparison takes.
///
/// One owner for the pair of boxes, because three paths have to agree on which
/// of them is visible: the type dropdown, the value-type dropdown (which swaps
/// the model), and the end of a run.  A second copy of this is how a restored
/// tab used to show a second box for a comparison that has none -- the phase
/// flag and the model disagreed, and only one of them was asked.
fn sync_operand_fields(type_dd: &gtk::DropDown, vtype_dd: &gtk::DropDown, value: &gtk::Entry, value2: &gtk::Entry) {
  let vt = VType::from_repr(vtype_dd.selected() as usize).unwrap_or_default();
  let st = scan_type_of(type_dd);
  // A byte array or string scan always takes its operand, even for the
  // comparisons that need no scalar to compare against.
  let shows_value = matches!(vt, VType::ByteArray | VType::Str) || st.needs_value();
  value.set_visible(shows_value);
  value.set_sensitive(shows_value);
  value2.set_visible(st.needs_value2());
}

/// Whether the Rescan button should be enabled.
///
/// A process must be attached (nothing to do otherwise), the scanner must not
/// be mid-scan, and there must be scan data to rescan: either the tab was
/// restored from disk, or we are past the initial scan.
fn rescan_should_enable(attached: bool, scan_busy: bool, has_restore: bool, is_initial_mode: bool) -> bool { attached && !scan_busy && (has_restore || !is_initial_mode) }

fn pick_scan_model(dd: &gtk::DropDown, vt: VType, is_initial: bool, models: &Models) {
  let is_aob = vt.is_byte_like();
  let new_model: &gtk::StringList = if is_aob { if is_initial { &models.aob_init } else { &models.aob_rescan } } else { if is_initial { &models.init } else { &models.rescan } };

  // If the dropdown already has this model, preserve the selection
  let cur_n = dd.model().map(|m| m.n_items()).unwrap_or(0);
  if cur_n == new_model.n_items() {
    return;
  }

  // The comparison the dropdown is on now, read from the row itself: the model
  // that used to be installed is the only thing that can decode its own rows,
  // and by the time we get here it may already have been replaced.
  let current_st = scan_type_of(dd);
  dd.set_model(Some(new_model));
  dd.set_selected(model_row(current_st, is_aob, is_initial).unwrap_or(if is_aob {
    0
  } else if !is_initial {
    // `Unknown` has no row in the rescan list: the next pass of a snapshot scan
    // is a change comparison, and defaulting to `Equal` would ask it for a value
    // the unknown scan never had.
    model_row(ScanType::Changed, is_aob, false).unwrap_or(0)
  } else {
    1
  }));
}

/// The comparisons each dropdown model offers, in row order.
///
/// These lengths are what decide which scan types a panel can run, so a
/// `rescan` / `new scan` hotkey resolves its comparison to a row against the
/// very same lists the widget is built from — there is no second table to fall
/// out of step.
const INIT_LABELS: &[&str] = &["Unknown", "Equal", "Less", "Greater", "Between"];
const RESCAN_LABELS: &[&str] = &["Equal", "Less", "Greater", "Between", "Increased", "IncreasedBy", "Decreased", "DecreasedBy", "Changed", "Unchanged"];
const AOB_INIT_LABELS: &[&str] = &["Equal"];
const AOB_RESCAN_LABELS: &[&str] = &["Changed", "Unchanged"];

/// The comparison list a panel shows for the given value type and phase.
pub(crate) fn model_labels(is_aob: bool, is_initial: bool) -> &'static [&'static str] {
  match (is_aob, is_initial) {
    (false, true) => INIT_LABELS,
    (false, false) => RESCAN_LABELS,
    (true, true) => AOB_INIT_LABELS,
    (true, false) => AOB_RESCAN_LABELS,
  }
}

/// The dropdown row for a comparison, or `None` when the model does not offer it.
///
/// The model's own labels are the table: a row number alone means nothing,
/// because the four models number their comparisons independently and row 8 is
/// `Increased` on a numeric panel and does not exist on a byte-array one.
pub(crate) fn model_row(st: ScanType, is_aob: bool, is_initial: bool) -> Option<u32> {
  model_labels(is_aob, is_initial).iter().position(|label| *label == scan_type_label(st)).map(|row| row as u32)
}

#[derive(Clone)]
struct Models {
  init: gtk::StringList,
  rescan: gtk::StringList,
  aob_init: gtk::StringList,
  aob_rescan: gtk::StringList,
}

fn log(msg: &str) {
  if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("/tmp/muramasa/scan_debug.log") {
    use std::io::Write;
    let _ = writeln!(f, "{}", msg);
  }
}

fn parse_addr(txt: &str) -> usize { usize::from_str_radix(txt.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).unwrap_or(0) }

// Short, varying identifier for the scan file: time + pid in hex.
fn unique_suffix() -> String {
  let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
  format!("{:x}{:x}", secs, std::process::id())
}

// ── Scan file persistence (survives app restarts) ────────────────────────

fn scans_dir() -> PathBuf { std::env::temp_dir().join("muramasa") }

fn meta_path(path: &Path) -> PathBuf { path.with_extension("ron") }

// Per-tab metadata: everything needed to reopen a scan tab after an app
// restart. A preset is stored as the preset, not as the modules it happened to
// cover; explicit entries store paths/special areas or hardcoded ranges, never
// absolute addresses of generated groups.
#[derive(serde::Serialize, serde::Deserialize)]
struct ScanMeta {
  name: String,
  value: String,
  value2: String,
  vt: u32,
  st: u32,
  cmp_mode: u32,
  protection: u8,
  prot_not: u8,
  hex: bool,
  utf16: bool,
  case_sen: bool,
  compress: bool,
  alignment: Option<usize>,
  selection: RangeSelection,
  #[serde(default)]
  endianness: Endian,
}

fn build_scan_meta(scan: &Scan) -> ScanMeta {
  ScanMeta {
    name: scan.name.clone(),
    value: scan.value.clone(),
    value2: scan.value2.clone(),
    vt: scan.vt as u32,
    st: scan.st.to_u32(),
    cmp_mode: scan.cmp_mode.as_u32(),
    protection: scan.protection.bits(),
    prot_not: scan.prot_not.bits(),
    hex: scan.hex,
    utf16: scan.utf16,
    case_sen: scan.case_sen,
    compress: scan.compress,
    alignment: scan.alignment,
    selection: scan.range_selection.clone(),
    endianness: scan.endianness,
  }
}

fn save_scan_meta(path: &Path, meta: &ScanMeta) -> Result<(), String> {
  let ron_string = ron::ser::to_string_pretty(meta, ron::ser::PrettyConfig::default()).map_err(|e| format!("serialize scan meta: {e}"))?;
  std::fs::write(meta_path(path), ron_string).map_err(|e| format!("write scan meta {}: {e}", meta_path(path).display()))
}

fn load_scan_meta(path: &Path) -> Option<ScanMeta> {
  let content = std::fs::read_to_string(meta_path(path)).ok()?;
  match ron::from_str(&content) {
    Ok(meta) => Some(meta),
    Err(e) => {
      crate::log!("[restore] unreadable metadata {} (an older scan format?): {}", meta_path(path).display(), e);
      None
    }
  }
}

fn remove_scan_files(path: &Path) {
  let _ = std::fs::remove_file(path);
  let _ = std::fs::remove_file(meta_path(path));
}

/// The saved scans in `dir`, one `.bin` per scan tab, sorted so the tabs reopen
/// in a stable order.
///
/// The single owner of the question "is this file a scan tab?" — restore and
/// cleanup both ask it here instead of each filtering the directory their own
/// way. `scrolls.*` is the scroll list's snapshot and shares the directory (see
/// [`delete_all_scan_files`]); a quarantined file (see [`quarantine_scan_files`])
/// is not a tab any more.
fn scan_files_in(dir: &Path) -> Vec<PathBuf> {
  let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
  let mut files: Vec<PathBuf> = rd
    .flatten()
    .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
    .map(|e| e.path())
    .filter(|p| {
      let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
      !name.starts_with("scrolls") && p.extension().and_then(|x| x.to_str()) == Some("bin")
    })
    .collect();
  files.sort();
  files
}

/// The scan tabs that may reopen: every saved scan with metadata beside it that
/// passes validation.  A file without metadata, or one that fails validation, is
/// skipped — the latter quarantined, never deleted, because restore is a read
/// path and must not be able to destroy a scan.
///
/// This runs on its own thread: a snapshot file holds gibibytes of captured
/// memory, and doing any of this on the UI thread before the window is mapped
/// held startup hostage to the largest scan file the user had open.
fn restore_plan(dir: &Path) -> Vec<(PathBuf, ScanMeta)> {
  let mut plan = Vec::new();
  for f in scan_files_in(dir) {
    let Some(meta) = load_scan_meta(&f) else {
      crate::log!("[restore] skipping {} — no metadata beside it", f.display());
      continue;
    };
    if let Err(e) = black_box::validate_scan_file(&f) {
      let bad = quarantine_scan_files(&f);
      crate::log!("[restore] skipping invalid scan file {}: {} (kept as {})", f.display(), e, bad.display());
      continue;
    }
    plan.push((f, meta));
  }
  plan
}

/// Move a scan that failed restore-time validation aside instead of deleting
/// it. The data may still be worth something to the user, and re-validating a
/// multi-GB corrupt file on every startup is wasted work: the `.bad` name keeps
/// it out of [`scan_files_in`], so it is skipped once and then left alone.
fn quarantine_scan_files(path: &Path) -> PathBuf {
  let bad = path.with_extension("bin.bad");
  let _ = std::fs::rename(path, &bad);
  let _ = std::fs::rename(meta_path(path), path.with_extension("ron.bad"));
  bad
}

fn delete_all_scan_files_in(dir: &Path) {
  for p in scan_files_in(dir) {
    remove_scan_files(&p);
  }
  // Quarantined files are the scanner's too: with restore off nothing in this
  // directory should outlive the session, or `/tmp` would collect them forever.
  if let Ok(rd) = std::fs::read_dir(dir) {
    for e in rd.flatten() {
      let name = e.file_name();
      let name = name.to_string_lossy();
      if name.ends_with(".bin.bad") || name.ends_with(".ron.bad") {
        let _ = std::fs::remove_file(e.path());
      }
    }
  }
}

// Called on app shutdown when "restore scanner tabs on restart" is off: every
// open scan tab's files (and any stale leftovers) are removed.
// The scroll snapshot (`scrolls.bin` / `scrolls.bbl`) shares this directory and
// is deliberately skipped — it is owned by the scroll list, not the scanner.
pub fn delete_all_scan_files() {
  delete_all_scan_files_in(&scans_dir());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TriState {
  Ignore,
  MustNot,
  MustBe,
}

impl TriState {
  fn next(self) -> TriState {
    match self {
      TriState::MustBe => TriState::Ignore,
      TriState::Ignore => TriState::MustNot,
      TriState::MustNot => TriState::MustBe,
    }
  }
}

// Native checkbox tri-state: tick = yes, dash = any, empty = no.
fn tri_state_to_check(s: TriState) -> (bool, bool) {
  match s {
    TriState::MustBe => (true, false),
    TriState::Ignore => (true, true),
    TriState::MustNot => (false, false),
  }
}

#[derive(Clone)]
struct TriStateWidget {
  state: Rc<RefCell<TriState>>,
  cb: gtk::CheckButton,
  applying: Rc<Cell<bool>>,
}

impl TriStateWidget {
  fn set_state(&self, s: TriState) {
    *self.state.borrow_mut() = s;
    self.apply();
  }

  // Writes the current state to the checkbox. The guard stops the toggled
  // handler from treating our own write as a user click (and recursing).
  fn apply(&self) {
    self.applying.set(true);
    let (active, inconsistent) = tri_state_to_check(*self.state.borrow());
    self.cb.set_active(active);
    self.cb.set_inconsistent(inconsistent);
    self.applying.set(false);
  }
}

fn tri_state_widget(label: &str, tip: &str, initial: TriState) -> TriStateWidget {
  let state: Rc<RefCell<TriState>> = Rc::new(RefCell::new(initial));
  let applying: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  let cb = gtk::CheckButton::with_label(label);
  cb.set_valign(gtk::Align::Center);
  cb.set_tooltip_text(Some(tip));
  let st = state.clone();
  let ap = applying.clone();
  let cb_c = cb.clone();
  // GTK fires `toggled` on every user click (it flips `active` itself), so we
  // just advance to the next state and re-apply the full visual state.
  cb.connect_toggled(move |_| {
    if ap.get() {
      return;
    }
    {
      let mut s = st.borrow_mut();
      *s = s.next();
    }
    ap.set(true);
    let (active, inconsistent) = tri_state_to_check(*st.borrow());
    cb_c.set_active(active);
    cb_c.set_inconsistent(inconsistent);
    ap.set(false);
  });
  let widget = TriStateWidget { state, cb, applying };
  widget.apply();
  widget
}

fn category_section(caption: &str, spacing: u32) -> (gtk::Box, gtk::Grid) {
  let section = gtk::Box::new(gtk::Orientation::Vertical, (spacing / 2) as i32);
  let cap = gtk::Label::new(Some(caption));
  cap.set_xalign(0.0);
  cap.add_css_class("dim-label");
  section.append(&cap);
  let grid = gtk::Grid::new();
  grid.set_column_spacing(spacing);
  grid.set_row_spacing(spacing);
  section.append(&grid);
  (section, grid)
}

fn tri_state_from_bits(required: u8, forbidden: u8, flag: Protection) -> TriState {
  let r = Protection::from_bits_truncate(required);
  let f = Protection::from_bits_truncate(forbidden);
  if r.contains(flag) {
    TriState::MustBe
  } else if f.contains(flag) {
    TriState::MustNot
  } else {
    TriState::Ignore
  }
}

fn build_protection(w: TriState, x: TriState, cow: TriState) -> (Protection, Protection) {
  let mut prot = Protection::empty();
  let mut prot_not = Protection::empty();
  if w == TriState::MustBe {
    prot |= Protection::WRITABLE;
  }
  if w == TriState::MustNot {
    prot_not |= Protection::WRITABLE;
  }
  if x == TriState::MustBe {
    prot |= Protection::EXECUTABLE;
  }
  if x == TriState::MustNot {
    prot_not |= Protection::EXECUTABLE;
  }
  if cow == TriState::MustBe {
    prot |= Protection::COPY_ON_WRITE;
  }
  if cow == TriState::MustNot {
    prot_not |= Protection::COPY_ON_WRITE;
  }
  (prot, prot_not)
}

fn ranges_window(ranges: &[(usize, usize)]) -> (usize, usize) {
  if ranges.is_empty() {
    return (0, usize::MAX);
  }
  let mut lo = usize::MAX;
  let mut hi = 0usize;
  for &(s, e) in ranges {
    lo = lo.min(s);
    hi = hi.max(e);
  }
  (lo, hi)
}

#[allow(clippy::too_many_arguments)]
fn build_initial_scan(name: &str, value: &str, value2: &str, vt: VType, st: ScanType, cmp: CompareMode, alignment: Option<usize>, hex: bool, utf16: bool, case_sen: bool, compress: bool, prot: Protection, prot_not: Protection, ranges: Vec<(usize, usize)>, range_selection: RangeSelection, path: &std::path::Path, progress_s: crossbeam::channel::Sender<f64>, count_s: crossbeam::channel::Sender<u64>, endianness: Endian, filter: ValueFilter) -> Scan {
  let (saddress, eaddress) = ranges_window(&ranges);
  Scan {
    name: name.to_string(),
    value: value.to_string(),
    value2: value2.to_string(),
    vt,
    st,
    saddress,
    eaddress,
    protection: prot,
    prot_not,
    ranges,
    range_selection,
    cmp_mode: cmp,
    alignment,
    hex,
    utf16,
    case_sen,
    compress,
    path: path.to_path_buf(),
    prog: progress_s,
    count: count_s,
    endianness,
    filter,
  }
}

/// Which float-filter controls the current settings consult.
///
/// The filter is shown for the float types only.  A first `Unknown` scan just
/// snapshots every slot, so nothing there decides anything and the whole block
/// stays inert; a class-only `Equal` (an empty value plus a class) is decided by
/// the class alone, so its tolerance has no reference value to widen.  A control
/// that is shown but not consulted must not take input either: a greyed field
/// says "not used", an editable one silently ignores what is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FloatControls {
  visible: bool,
  class: bool,
  tolerance: bool,
  noise: bool,
}

fn float_controls_state(vt: VType, is_initial: bool, st: ScanType, class_only: bool) -> FloatControls {
  let visible = matches!(vt, VType::Float32 | VType::Float64);
  let live = visible && !(is_initial && st == ScanType::Unknown);
  FloatControls { visible, class: live, tolerance: live && !class_only, noise: live }
}

/// One tolerance field: empty is exact, anything else is a plain float literal
/// (`0.005`, `1e-5`) or a maths expression (`5/1000`), evaluated as `f64`.  The
/// literal is tried first because the expression evaluator splits on `-`, which
/// would read `1e-5` as `1e` minus `5`.  A negative tolerance is rejected
/// rather than silently treated as exact.
fn parse_tolerance(text: &str) -> Result<f64, String> {
  let v = parse_field_number(text, Strings::ScnErrTol.get().as_str())?;
  if v < 0.0 {
    return Err(format!("{}{:?}", Strings::ScnErrTol.get(), text));
  }
  Ok(v)
}

/// One magnitude bound: the same literal-or-expression grammar as a tolerance,
/// but never negative — a size has no sign, so a minus there is a typo and not
/// a hidden "off" switch.  Empty is unbounded, and the window is measured
/// against `|v|`, so a one-sided window can name the side it cares about
/// instead of inventing a floor that would drop `0`.
fn parse_magnitude(text: &str) -> Result<f64, String> {
  let v = parse_field_number(text, Strings::ScnErrNoise.get().as_str())?;
  if v < 0.0 {
    return Err(format!("{}{:?}", Strings::ScnErrNoise.get(), text));
  }
  Ok(v)
}

fn parse_field_number(text: &str, prefix: &str) -> Result<f64, String> {
  let text = text.trim();
  if text.is_empty() {
    return Ok(0.0);
  }
  let v = match text.parse::<f64>() {
    Ok(v) => v,
    Err(_) => black_box::eval_maths::<f64>(text).map_err(|e| format!("{}{:?}: {}", prefix, text, e))?,
  };
  if !v.is_finite() {
    return Err(format!("{}{:?}", prefix, text));
  }
  Ok(v)
}

/// The value filter the float controls describe.
///
/// The `± %` field is a percentage (`1` is one percent) and becomes the
/// fraction [`ValueFilter::tol_rel`] stores.  The noise gate is a finite-only
/// flag plus an optional magnitude window; an empty or non-positive bound is
/// unbounded, and a positive minimum above a positive maximum is rejected
/// rather than quietly emptied.  A non-float scan ignores the controls entirely
/// and stays exact.
fn value_filter_from_inputs(vt: VType, class: ValueClass, tol_abs: &str, tol_rel: &str, min_abs: &str, max_abs: &str, finite_only: bool) -> Result<ValueFilter, String> {
  if !matches!(vt, VType::Float32 | VType::Float64) {
    return Ok(ValueFilter::ANY);
  }
  let abs = parse_tolerance(tol_abs)?;
  let rel = parse_tolerance(tol_rel)? / 100.0;
  let min = parse_magnitude(min_abs)?;
  let max = parse_magnitude(max_abs)?;
  if min > 0.0 && max > 0.0 && min > max {
    return Err(format!("{}|v| min > |v| max", Strings::ScnErrNoise.get()));
  }
  Ok(ValueFilter::new(class, abs, rel).with_noise(min, max, finite_only))
}

/// One number field rendered back: a tolerance or a magnitude bound.  Zero is
/// an empty field, so a restored scan looks exactly like one the user typed.
fn format_field_number(v: f64) -> String {
  if v == 0.0 { String::new() } else { black_box::shorten_float(&v.to_string()) }
}

/// A magnitude bound rendered back.  A bound at or below zero was never a bound,
/// and a file written before bounds were unsigned may still hold one, so it
/// reads back as the empty field that spells the same thing today.
fn format_field_bound(v: f64) -> String {
  if v <= 0.0 { String::new() } else { format_field_number(v) }
}

const DEFAULT_TOL_ABS: &str = "";
const DEFAULT_TOL_REL: &str = "";
const DEFAULT_MAG_MIN: &str = "";
const DEFAULT_MAG_MAX: &str = "";
const DEFAULT_FINITE: bool = true;

fn update_range_label(btn: &gtk::Button, ranges: &[(usize, usize)]) {
  if ranges.is_empty() {
    btn.set_label(&Strings::ScnLblRange.get());
  } else {
    btn.set_label(&format!("{}: {}", Strings::ScnLblRange.get(), ranges.len()));
  }
}

fn format_value_hex_switch(vt: VType, bytes: &[u8], hex_on: bool) -> String {
  if hex_on {
    let hex = vt.format_value_hex(bytes);
    match vt {
      VType::Bit8 | VType::Bit16 | VType::Bit32 | VType::Bit64 | VType::Bit128 | VType::Float32 | VType::Float64 => format!("0x{hex}"),
      _ => hex,
    }
  } else {
    vt.format_value(bytes)
  }
}

/// The text a copy action writes for one value.
///
/// The row shortens floats to fit, which can drop the digits that identify the
/// stored bits; a copy has to survive a paste back into the scan, so floats are
/// exact.  Hex is a bit pattern the user asked for and strings are verbatim, so
/// everything else copies the displayed text.
fn format_value_for_copy(vt: VType, bytes: &[u8], hex_on: bool) -> String {
  match vt {
    VType::Float32 | VType::Float64 if !hex_on => vt.format_value_exact(bytes),
    _ => format_value_hex_switch(vt, bytes, hex_on),
  }
}

/// Format a scan address for display: the stored module attribution first, then
/// a live module lookup (covers scan files written before module attribution
/// was recorded, e.g. Wine images whose section payload maps anonymous), then
/// the raw address.
fn fmt_addr_scanner(addr: u64, entry_name: Option<&str>, entry_off: usize, modules: &[(String, u64, usize)]) -> String {
  if let Some(name) = entry_name {
    return format!("{name}+0x{entry_off:X}");
  }
  if let Some((name, base, _)) = modules.iter().find(|(_, base, size)| addr >= *base && addr < *base + *size as u64) {
    return format!("{name}+0x{:X}", addr - base);
  }
  format!("{addr:#X}")
}

fn send_results(label: &str, scan: Scan, result_s: crossbeam::channel::Sender<(u32, usize, u32)>) {
  let msg = if let Ok((vt, count)) = black_box::read_scan_file_header(&scan.path) {
    let sent = result_s.send((vt as u32, count as usize, scan.st as u32));
    format!("[{}] sending vt={} total_entries={} st={} send_ok={}", label, vt as u32, count, scan.st as u32, sent.is_ok())
  } else {
    format!("[{}] reading header FAILED for {}", label, scan.path.display())
  };
  crate::log!("{}", msg);
  log(&msg);
}

// ── Range selection dialog ───────────────────────────────────────────

struct RangeRow {
  label: String,
  cb: gtk::CheckButton,
  group: RangeGroup,
}

const PRESET_ROWS: [RangePreset; 7] = black_box::ALL_PRESETS;
const CUSTOM_ROW: u32 = PRESET_ROWS.len() as u32;

fn default_range_selection() -> RangeSelection {
  RangeSelection::preset(RangePreset::AllNativeHeap)
}

fn preset_dropdown_row(preset: Option<RangePreset>) -> u32 {
  preset.and_then(|p| PRESET_ROWS.iter().position(|&r| r == p)).unwrap_or(CUSTOM_ROW as usize) as u32
}

fn preset_from_row(row: u32) -> Option<RangePreset> {
  PRESET_ROWS.get(row as usize).copied()
}

fn build_range_rows(aps: &Arc<RwLock<AppState>>) -> Vec<RangeRow> {
  let Some(proc) = aps.read().proc_info.as_ref().map(|p| p.proc) else {
    return Vec::new();
  };
  black_box::range_groups(&proc).unwrap_or_default().into_iter().map(|group| {
    let label = match group.kind {
      RangeKind::Heap => Strings::ScnRangeSpecialHeap.get(),
      RangeKind::Stack => Strings::ScnRangeSpecialStack.get(),
      _ => group.label.clone(),
    };
    RangeRow { label, cb: gtk::CheckButton::new(), group }
  }).collect()
}

fn group_entry(group: &RangeGroup) -> RangeEntry {
  match group.kind {
    RangeKind::Native | RangeKind::External => RangeEntry::Module(group.key.clone()),
    RangeKind::Heap => RangeEntry::Special(SpecialRange::Heap),
    RangeKind::Stack => RangeEntry::Special(SpecialRange::Stack),
  }
}

fn group_selected(group: &RangeGroup, selection: &RangeSelection) -> bool {
  if let Some(preset) = selection.preset {
    return black_box::preset_kinds(preset).contains(&group.kind);
  }
  let wanted = group_entry(group);
  selection.entries.contains(&wanted)
    || (matches!(group.kind, RangeKind::Native | RangeKind::External)
      && selection.entries.iter().any(|e| matches!(e, RangeEntry::Module(n) if n == &group.label)))
}

fn checked_kinds(rows: &[RangeRow]) -> Vec<RangeKind> {
  [RangeKind::Native, RangeKind::External, RangeKind::Heap, RangeKind::Stack].into_iter().filter(|&kind| {
    let kind_rows: Vec<&RangeRow> = rows.iter().filter(|r| r.group.kind == kind).collect();
    !kind_rows.is_empty() && kind_rows.iter().all(|r| r.cb.is_active())
  }).collect()
}

fn selection_from_rows(rows: &[RangeRow], custom: &[RangeEntry]) -> RangeSelection {
  let enabled: Vec<&RangeRow> = rows.iter().filter(|r| r.cb.is_active()).collect();
  if let Some(preset) = black_box::preset_for_kinds(&checked_kinds(rows)) {
    return RangeSelection::with_custom(preset, custom.to_vec());
  }
  let mut entries: Vec<RangeEntry> = enabled.iter().map(|r| group_entry(&r.group)).collect();
  entries.extend(custom.iter().cloned());
  RangeSelection::custom(entries)
}

fn selection_with_custom(selection: &RangeSelection, custom: &[RangeEntry]) -> RangeSelection {
  let mut entries: Vec<RangeEntry> = selection.entries.iter().filter(|e| !matches!(e, RangeEntry::Custom { .. })).cloned().collect();
  entries.extend(custom.iter().cloned());
  RangeSelection { preset: selection.preset, entries }
}

fn resolved_ranges(aps: &Arc<RwLock<AppState>>, selection: &RangeSelection) -> Vec<(usize, usize)> {
  aps.read().proc_info.as_ref().and_then(|p| black_box::resolve_selection(&p.proc, selection).ok()).unwrap_or_default()
}

fn rebuild_custom_list(list: &gtk::ListBox, custom: Rc<RefCell<Vec<(usize, usize)>>>, on_change: Rc<dyn Fn()>) {
  while let Some(child) = list.first_child() {
    list.remove(&child);
  }
  let items = custom.borrow().clone();
  for (i, (s, e)) in items.iter().enumerate() {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bx.set_margin_start(4);
    bx.set_margin_end(4);
    let lbl = gtk::Label::new(Some(&format!("{:#X} – {:#X}", s, e)));
    lbl.set_hexpand(true);
    lbl.set_xalign(0.0);
    bx.append(&lbl);
    let rm = gtk::Button::with_label(&Strings::ScnRangeBtnRemove.get());
    bx.append(&rm);
    list.append(&bx);
    let custom_c = custom.clone();
    let list_c = list.clone();
    let on_change_c = on_change.clone();
    rm.connect_clicked(move |_| {
      custom_c.borrow_mut().remove(i);
      rebuild_custom_list(&list_c, custom_c.clone(), on_change_c.clone());
      on_change_c();
    });
  }
}

fn show_range_dialog(aps: Arc<RwLock<AppState>>, mwin: &gtk::ApplicationWindow, selection: Rc<RefCell<RangeSelection>>, ranges: Rc<RefCell<Vec<(usize, usize)>>>, range_btn: gtk::Button, current_scan: Arc<RwLock<Option<Scan>>>) {
  let consts = crate::CONSTS.clone();
  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(true).default_width(620).default_height(560).build();
  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::ScnRangeTitle.get())));
  win.set_titlebar(Some(&header));

  let rows: Rc<RefCell<Vec<RangeRow>>> = Rc::new(RefCell::new(build_range_rows(&aps)));
  let custom_rows: Rc<RefCell<Vec<(usize, usize)>>> = Rc::new(RefCell::new(Vec::new()));
  let suppress_preset: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  let syncing: Rc<Cell<bool>> = Rc::new(Cell::new(false));

  let commit: Rc<dyn Fn()> = Rc::new({
    let rows = rows.clone();
    let custom_rows = custom_rows.clone();
    let selection = selection.clone();
    move || {
      let custom: Vec<RangeEntry> = custom_rows.borrow().iter().map(|&(s, e)| RangeEntry::Custom { start: s, end: e }).collect();
      let rows_g = rows.borrow();
      let current = selection.borrow().clone();
      let updated = if rows_g.is_empty() {
        selection_with_custom(&current, &custom)
      } else {
        selection_from_rows(&rows_g, &custom)
      };
      *selection.borrow_mut() = updated;
    }
  });
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  let preset_model = gtk::StringList::new(&[&Strings::ScnRangeAll.get(), &Strings::ScnRangeAllNative.get(), &Strings::ScnRangeAllNativeHeap.get(), &Strings::ScnRangeAllNativeHeapStack.get(), &Strings::ScnRangeHeap.get(), &Strings::ScnRangeHeapStack.get(), &Strings::ScnRangeStack.get(), &Strings::ScnRangeCustom.get()]);
  let preset = gtk::DropDown::builder().model(&preset_model).selected(CUSTOM_ROW).build();
  let preset_row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  let preset_lbl = gtk::Label::new(Some(&Strings::ScnRangePreset.get()));
  preset_row.append(&preset_lbl);
  preset_row.append(&preset);
  vbox.append(&preset_row);

  let sync_dropdown: Rc<dyn Fn()> = Rc::new({
    let selection = selection.clone();
    let preset = preset.clone();
    let suppress = suppress_preset.clone();
    move || {
      let row = preset_dropdown_row(selection.borrow().preset);
      suppress.set(true);
      preset.set_selected(row);
      suppress.set(false);
    }
  });

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_overlay_scrolling(false);
  scrolled.set_vexpand(true);
  vbox.append(&scrolled);
  let listbox = gtk::ListBox::new();
  listbox.set_selection_mode(gtk::SelectionMode::None);
  scrolled.set_child(Some(&listbox));

  {
    let mut last_section = None;
    let rows_g = rows.borrow();
    for row in rows_g.iter() {
      let section = match row.group.kind {
        RangeKind::Native => Some(Strings::ScnRangeHdrNative.get()),
        RangeKind::External => Some(Strings::ScnRangeHdrExternal.get()),
        RangeKind::Heap => Some(Strings::ScnRangeHdrHeap.get()),
        RangeKind::Stack => Some(Strings::ScnRangeHdrStack.get()),
      };
      if let Some(hdr) = section {
        if last_section != Some(row.group.kind) {
          let lbl = gtk::Label::new(Some(&hdr));
          lbl.add_css_class("dim-label");
          lbl.set_xalign(0.0);
          lbl.set_margin_top(consts.upad as i32);
          listbox.append(&lbl);
        }
      }
      last_section = Some(row.group.kind);
      let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
      row_box.set_margin_start(consts.ipad as i32);
      row_box.set_margin_end(consts.ipad as i32);
      let cb = row.cb.clone();
      let commit_c = commit.clone();
      let sync_c = sync_dropdown.clone();
      let syncing_c = syncing.clone();
      cb.connect_toggled(move |_| {
        if syncing_c.get() {
          return;
        }
        commit_c();
        sync_c();
      });
      row_box.append(&cb);
      let lbl = gtk::Label::new(Some(&row.label));
      lbl.set_xalign(0.0);
      lbl.set_hexpand(true);
      row_box.append(&lbl);
      listbox.append(&row_box);
    }
  }

  {
    let rows_c = rows.clone();
    let selection_c = selection.clone();
    let custom_rows_c = custom_rows.clone();
    let syncing_c = syncing.clone();
    let suppress_c = suppress_preset.clone();
    preset.connect_selected_notify(move |dd| {
      if suppress_c.get() {
        return;
      }
      if let Some(preset) = preset_from_row(dd.selected()) {
        syncing_c.set(true);
        for r in rows_c.borrow().iter() {
          r.cb.set_active(black_box::preset_kinds(preset).contains(&r.group.kind));
        }
        syncing_c.set(false);
        let custom: Vec<RangeEntry> = custom_rows_c.borrow().iter().map(|&(s, e)| RangeEntry::Custom { start: s, end: e }).collect();
        *selection_c.borrow_mut() = RangeSelection::with_custom(preset, custom);
      } else {
        syncing_c.set(true);
        for r in rows_c.borrow().iter() {
          r.cb.set_active(false);
        }
        syncing_c.set(false);
        let custom: Vec<RangeEntry> = custom_rows_c.borrow().iter().map(|&(s, e)| RangeEntry::Custom { start: s, end: e }).collect();
        *selection_c.borrow_mut() = RangeSelection::custom(custom);
      }
    });
  }

  let custom_lbl = gtk::Label::new(Some(&Strings::ScnRangeHdrCustom.get()));
  custom_lbl.add_css_class("dim-label");
  custom_lbl.set_xalign(0.0);
  custom_lbl.set_margin_top(consts.upad as i32);
  vbox.append(&custom_lbl);

  let custom_list = gtk::ListBox::new();
  custom_list.set_selection_mode(gtk::SelectionMode::None);
  let custom_sw = gtk::ScrolledWindow::new();
  custom_sw.set_overlay_scrolling(false);
  custom_sw.set_max_content_height(200);
  custom_sw.set_child(Some(&custom_list));
  vbox.append(&custom_sw);
  rebuild_custom_list(&custom_list, custom_rows.clone(), commit.clone());

  let custom_add_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let custom_start = gtk::Entry::new();
  custom_start.set_placeholder_text(Some(&Strings::ScnRangeLblStart.get()));
  custom_start.set_hexpand(true);
  let custom_end = gtk::Entry::new();
  custom_end.set_placeholder_text(Some(&Strings::ScnRangeLblEnd.get()));
  custom_end.set_hexpand(true);
  let custom_add = gtk::Button::with_label(&Strings::ScnRangeBtnAdd.get());
  custom_add_row.append(&custom_start);
  custom_add_row.append(&custom_end);
  custom_add_row.append(&custom_add);
  vbox.append(&custom_add_row);

  {
    let custom_rows_c = custom_rows.clone();
    let custom_list_c = custom_list.clone();
    let commit_c = commit.clone();
    custom_add.connect_clicked(move |_| {
      let s = parse_addr(&custom_start.text());
      let e = parse_addr(&custom_end.text());
      if s < e {
        custom_rows_c.borrow_mut().push((s, e));
        custom_start.set_text("");
        custom_end.set_text("");
        rebuild_custom_list(&custom_list_c, custom_rows_c.clone(), commit_c.clone());
        commit_c();
      }
    });
  }

  {
    let current = selection.borrow().clone();
    let seeded: Vec<(usize, usize)> = current.entries.iter().filter_map(|e| match e {
      RangeEntry::Custom { start, end } => Some((*start, *end)),
      _ => None,
    }).collect();
    *custom_rows.borrow_mut() = seeded;
    rebuild_custom_list(&custom_list, custom_rows.clone(), commit.clone());
    syncing.set(true);
    for row in rows.borrow().iter() {
      row.cb.set_active(group_selected(&row.group, &current));
    }
    syncing.set(false);
    suppress_preset.set(true);
    preset.set_selected(preset_dropdown_row(current.preset));
    suppress_preset.set(false);
  }

  let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  btn_row.set_halign(gtk::Align::End);
  let cancel_btn = gtk::Button::with_label(&Strings::ScnRangeBtnCancel.get());
  let apply_btn = gtk::Button::with_label(&Strings::ScnRangeBtnApply.get());
  apply_btn.add_css_class("suggested-action");
  btn_row.append(&cancel_btn);
  btn_row.append(&apply_btn);
  vbox.append(&btn_row);

  let win_c = win.clone();
  cancel_btn.connect_clicked(move |_| win_c.close());

  let apply_closure = {
    let selection = selection.clone();
    let ranges = ranges.clone();
    let range_btn = range_btn.clone();
    let commit = commit.clone();
    let aps = aps.clone();
    let current_scan = current_scan.clone();
    let win = win.clone();
    move |_: &gtk::Button| {
      commit();
      let current = selection.borrow().clone();
      let resolved = resolved_ranges(&aps, &current);
      *ranges.borrow_mut() = resolved.clone();
      update_range_label(&range_btn, &resolved);
      if let Some(scan) = current_scan.write().as_mut() {
        scan.range_selection = current;
        scan.ranges = resolved.clone();
        let (saddress, eaddress) = ranges_window(&resolved);
        scan.saddress = saddress;
        scan.eaddress = eaddress;
        let meta = build_scan_meta(scan);
        if let Err(e) = save_scan_meta(&scan.path, &meta) {
          crate::log!("[scan] save meta failed after range change: {}", e);
        }
      }
      win.close();
    }
  };
  apply_btn.connect_clicked(apply_closure);

  win.present();
}

// ── Scan panel (one per tab) ─────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
// ── App-level hotkey control ───────────────────────────────────────────────

/// A scanner panel's two buttons plus its initial/rescan mode, so an
/// app-level hotkey can drive the panel without reaching into its closure.
struct ScanCtl {
  /// Identifies the owning panel so closing one panel cannot deregister
  /// another.
  panel: u64,
  /// Labelled "Scan" in initial mode and "Reset" afterwards, so this single
  /// button covers both a new scan and stopping one.
  scan: gtk::Button,
  rescan: gtk::Button,
  initial: Arc<RwLock<bool>>,
  /// The rescan comparison dropdown.  A `rescan_*` hotkey that forces a
  /// comparison sets this first, so the panel shows what it actually ran and the
  /// existing rescan handler does the rest unchanged.
  scan_type: gtk::DropDown,
  /// The value type of the panel's scan data, which decides which comparisons
  /// exist: a byte-array or string scan only offers changed / unchanged.
  ///
  /// Deliberately the *data's* type rather than the value-type dropdown's
  /// selection, because that is what the rescan handler itself branches on when
  /// it decodes the comparison row.  Reading the dropdown here could disagree
  /// with the handler and run a comparison the user did not ask for.
  scan_vt: Arc<RwLock<VType>>,
  /// The value-type dropdown, which is what a *fresh* scan runs with.
  ///
  /// Kept beside `scan_vt` rather than instead of it, because the two are read
  /// by different scan paths: an initial scan takes its type from this dropdown,
  /// a rescan from the saved data's type.  Asking one field for both would let
  /// a hotkey pick a comparison the panel's loaded model does not offer.
  vtype_dd: gtk::DropDown,
  /// The panel's operand entries, which both scan handlers read their operands
  /// back out of once their comparison row is set.
  input: gtk::Entry,
  input_2: gtk::Entry,
  /// The progress bar the scan handlers drive, read back by the overlay so its
  /// scan tab shows the same completion the panel does.
  progress: gtk::ProgressBar,
  /// How many addresses the panel's result file holds.  Deliberately not the
  /// model's length: with virtual scrolling the model only materialises the
  /// rows on screen, so its length is a row count, not a result count.
  total: Rc<Cell<u64>>,
  /// The panel's own busy flag, which is the authoritative "a scan is running":
  /// the buttons' sensitivity is derived from it but also from attachment, so
  /// reading a button would confuse "detached" with "scanning".
  busy: Rc<Cell<bool>>,
}

impl ScanCtl {
  /// The value type the upcoming scan of the given kind will actually run with, and
  /// therefore the comparison model the panel currently has loaded.
  fn vt_for(&self, is_new: bool) -> VType {
    if is_new { VType::from_repr(self.vtype_dd.selected() as usize).unwrap_or_default() } else { *self.scan_vt.read() }
  }
}

thread_local! {
  /// GTK objects are not `Send`, and a fired hotkey is dispatched on the GTK
  /// thread anyway, so the registry is thread-local rather than a `static`.
  static SCAN_CTL: RefCell<Vec<ScanCtl>> = const { RefCell::new(Vec::new()) };
}

fn install_scan_ctl(ctl: ScanCtl) {
  SCAN_CTL.with(|s| {
    let mut v = s.borrow_mut();
    v.retain(|c| c.panel != ctl.panel);
    v.push(ctl);
  });
}

/// Drop a closed panel's registration so a hotkey cannot press a dead button.
fn clear_scan_ctl(panel: u64) {
  SCAN_CTL.with(|s| s.borrow_mut().retain(|c| c.panel != panel));
}

/// Which scan a hotkey runs.  `New` throws the panel's results away and starts
/// over, so it is only available before any results exist; `Rescan` filters
/// what is already there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ScanKind {
  New,
  Rescan,
}

/// What the most recent scan panel is doing, as the overlay needs to know it.
///
/// A description of the panel rather than of the scan: the overlay draws a
/// miniature of the panel, so this is the same set of facts a user reads off it,
/// and nothing about how the scan itself is implemented.
pub(crate) struct ScanStatus {
  /// A scan or rescan is in flight.
  pub running: bool,
  /// The panel is in its initial phase: it has no results yet, so a new scan is
  /// still possible.
  pub initial: bool,
  /// Completion in `0.0..=1.0`.
  pub progress: f32,
  /// How many addresses the results list is holding.
  pub results: u64,
  /// The panel's operand box.
  pub value: String,
  /// The comparison the panel's dropdown is on.
  pub comparison: ScanType,
  /// The value type the next scan of this phase runs with.
  pub vtype: VType,
  /// Comparison ids offered for a numeric scan in this phase.
  pub types_numeric: u32,
  /// Comparison ids offered for a byte-array or string scan in this phase.
  pub types_aob: u32,
  /// Comparisons that take an operand.
  pub needs_value: u32,
  /// Comparisons that take a second operand.
  pub needs_value2: u32,
  /// Value types the picker offers.
  pub vtypes: u32,
  /// The subset of `vtypes` that scans as bytes.
  pub byte_types: u32,
}

/// The bit an id occupies in a capability mask.
fn id_bit(id: u32) -> u32 {
  1u32 << id
}

/// The mask of the comparisons a model offers.
///
/// Built from the label list the dropdown itself is installed from, so the mask
/// cannot offer a comparison the panel has no row for.
fn comparison_mask(labels: &[&str]) -> u32 {
  labels.iter().fold(0, |mask, label| mask | id_bit(scan_type_from_label(label) as u32))
}

/// The operands each comparison takes, as bits by comparison id.
fn operand_masks() -> (u32, u32) {
  ScanType::iter().fold((0, 0), |(one, two), st| {
    let bit = id_bit(st.to_u32());
    (if st.needs_value() { one | bit } else { one }, if st.needs_value2() { two | bit } else { two })
  })
}

/// The value types the picker offers, and which of them scan as bytes.
fn vtype_masks() -> (u32, u32) {
  VType::SCANABLE.iter().fold((0, 0), |(all, bytes), &vt| {
    let bit = id_bit(vt as u32);
    (all | bit, if vt.is_byte_like() { bytes | bit } else { bytes })
  })
}

/// The names the overlay's scan pickers show.
///
/// The same owners the panel's widgets use -- `scan_type_label` and `VType`'s
/// `Display` -- so a name in the overlay cannot drift from the name in the main
/// window.  Cached because telemetry republishes them every tick.
pub(crate) fn scan_names() -> (&'static [String], &'static [String]) {
  static TYPES: OnceLock<Vec<String>> = OnceLock::new();
  static VTYPES: OnceLock<Vec<String>> = OnceLock::new();
  let types = TYPES.get_or_init(|| (0..OVERLAY_SCAN_ENUM_LEN).map(|id| scan_type_label(ScanType::from_u32(id as u32)).to_string()).collect());
  let vtypes = VTYPES.get_or_init(|| (0..OVERLAY_SCAN_ENUM_LEN).map(|id| VType::from_repr(id).map(|vt| vt.to_string()).unwrap_or_default()).collect());
  (types, vtypes)
}

/// Snapshot the most recent panel, or `None` when no panel is open.
///
/// The most recent rather than a named one, for the same reason the scan hotkeys
/// drive the most recent: a panel has no identity the overlay could refer to,
/// and the one in front is the one the user is looking at.
pub(crate) fn scan_status() -> Option<ScanStatus> {
  SCAN_CTL.with(|s| {
    let v = s.borrow();
    let ctl = v.last()?;
    let initial = *ctl.initial.read();
    let (needs_value, needs_value2) = operand_masks();
    let (vtypes, byte_types) = vtype_masks();
    Some(ScanStatus {
      running: ctl.busy.get(),
      initial,
      progress: ctl.progress.fraction() as f32,
      results: ctl.total.get(),
      value: ctl.input.text().to_string(),
      comparison: scan_type_of(&ctl.scan_type),
      vtype: ctl.vt_for(initial),
      types_numeric: comparison_mask(model_labels(false, initial)),
      types_aob: comparison_mask(model_labels(true, initial)),
      needs_value,
      needs_value2,
      vtypes,
      byte_types,
    })
  })
}

/// The value type a scan hotkey runs with, or `None` when the request is
/// refused.
///
/// A fresh scan may choose any scanable type.  A rescan may only confirm the
/// type its results already have: reinterpreting the list as another type is a
/// different scan of addresses that no longer match it.  `None` keeps whatever
/// the panel already has selected.
fn hotkey_vtype(is_new: bool, want: Option<VType>, current: VType) -> Option<VType> {
  match want {
    Some(v) if is_new => VType::SCANABLE.contains(&v).then_some(v),
    Some(v) => (v == current).then_some(v),
    None => Some(current),
  }
}

/// Run a scan hotkey on the most recent open panel.
///
/// `st` is the comparison to force, or `None` to keep whatever the panel's own
/// dropdown says.  The comparison model differs by kind — a fresh scan uses the
/// initial list, a rescan the filter list — so `st` is resolved against the model
/// the panel actually has loaded.  An operand the caller supplies is written into
/// the panel's matching entry before the button is pressed, which is where both
/// scan handlers read their operands from; one it does not supply is left alone,
/// and an operand the chosen comparison does not take is never written.
///
/// `vt` is the value type to force on a fresh scan, or `None` to keep the
/// panel's dropdown.  A rescan cannot choose: its results have one data type,
/// so a `vt` that disagrees with it is refused rather than silently ignored.
///
/// Returns `false` when there is no panel, when the action does not apply to the
/// panel's current mode, or when the panel's value type cannot express the
/// requested comparison: a byte-array or string scan has no ordering, so it
/// offers only changed and unchanged, and an unknown-initial-value scan can only
/// ever be a new one.
///
/// This drives the most recent panel rather than the panel a particular entry
/// came from: a scan result turned into a scroll entry does not remember its
/// panel, and binding it to whichever scanner is in front matches what the
/// app-level `Rescan` hotkey already does.
///
/// The two operands are `Option` because "no operand from the caller" and "an
/// empty operand" are different instructions.  `Some("")` clears the panel's
/// box, which is what a per-entry hotkey with no value stored means.  `None`
/// leaves the box exactly as the user left it, which is what an app-level
/// hotkey means: it names the comparison, and the current value is the value.
pub(crate) fn run_scan_hotkey_at(kind: ScanKind, st: Option<ScanType>, vt: Option<VType>, value: Option<&str>, value2: Option<&str>) -> bool {
  SCAN_CTL.with(|s| {
    let v = s.borrow();
    let Some(ctl) = v.last() else { return false };
    let is_new = kind == ScanKind::New;
    // Nothing starts while a run is in flight: the scan button is live then
    // only as the panel's Stop, so an emit here would cancel a scan the user
    // did not ask to cancel.
    if ctl.busy.get() {
      return false;
    }
    if is_new {
      // A fresh scan only means something before there are results to lose.
      if !*ctl.initial.read() {
        return false;
      }
    } else if !ctl.rescan.is_sensitive() {
      return false;
    }
    // The value type is settled before the comparison, because it decides which
    // comparison model the panel loads.  Selecting it here runs the dropdown's
    // own notify, so the row lookup below sees the model the scan will use.
    let current = ctl.vt_for(is_new);
    let Some(vt) = hotkey_vtype(is_new, vt, current) else {
      crate::log!("[hotkey] {vt:?} is not a value type this scan can use, refusing");
      return false;
    };
    if is_new && vt != current {
      ctl.vtype_dd.set_selected(vt as u32);
    }
    if let Some(want) = st {
      let Some(row) = model_row(want, vt.is_byte_like(), is_new) else {
        crate::log!("[hotkey] {want} is not offered for a {vt} scan, refusing");
        return false;
      };
      // The row's notify only flips which operand entries are shown, so the text
      // can go in afterwards.  An empty operand is written just like a full one,
      // since "compare against nothing" is a real instruction, and a stale value
      // left over from a comparison the user typed by hand would otherwise leak
      // into the scan.
      ctl.scan_type.set_selected(row);
      if want.needs_value()
        && let Some(v) = value
      {
        ctl.input.set_text(v);
      }
      if want.needs_value2()
        && let Some(v) = value2
      {
        ctl.input_2.set_text(v);
      }
    }
    if is_new { ctl.scan.emit_clicked() } else { ctl.rescan.emit_clicked() };
    true
  })
}

/// Press the stop button on the most recent open panel.  `false` when there is
/// no panel, or the panel is still in its initial mode and so has nothing to
/// stop.  While a run is in flight the same button is the panel's Cancel, so
/// this latches that instead and reports it as handled — including during the
/// very first scan, where `initial` is still set and would otherwise say
/// "nothing to stop".
///
/// Only "stop" needs an entry point of its own.  A new scan and a rescan are
/// scan verbs, so they arrive with a comparison — or without one, to keep the
/// panel's own — and go through `run_scan_hotkey_at` with the rest of the
/// family, sharing one gate.
pub(crate) fn stop_scan_hotkey() -> bool {
  SCAN_CTL.with(|s| {
    let v = s.borrow();
    let Some(ctl) = v.last() else { return false };
    if ctl.busy.get() || !*ctl.initial.read() {
      ctl.scan.emit_clicked();
      true
    } else {
      false
    }
  })
}

/// Whether the panel's Reset may run: there must be results to return from,
/// and no scan may be in flight to cancel.
fn reset_allowed(busy: bool, initial: bool) -> bool {
  !busy && !initial
}

/// Press the panel's Reset: the same click the main window's scan button
/// performs once results exist.  `false` when there is no panel, a run is in
/// flight, or the panel is already initial.
///
/// Reset only returns the panel to its setup state; it does not start anything.
/// The user then rearranges the value type, comparison and operands exactly as
/// they would in the main window before pressing Scan.
pub(crate) fn reset_scan_hotkey() -> bool {
  SCAN_CTL.with(|s| {
    let v = s.borrow();
    let Some(ctl) = v.last() else { return false };
    if !reset_allowed(ctl.busy.get(), *ctl.initial.read()) {
      return false;
    }
    ctl.scan.emit_clicked();
    true
  })
}

/// How long a finished run keeps showing its result count before the overlay
/// goes away on its own.
const SCAN_BUSY_DONE_MS: u64 = 1500;

/// A failure keeps the list locked for longer, because its message is the whole
/// point of showing the overlay — but not forever. The same message is left in
/// the progress bar, so nothing is lost when the overlay releases the list.
const SCAN_BUSY_FAILED_MS: u64 = 6000;

/// The light overlay drawn over a panel's results list.
///
/// It answers the two questions the panel could not: *is this still running?*
/// and *what is it doing right now?*  The list itself is the only part of the
/// panel covered, so the Stop button stays visible and clickable underneath,
/// but nothing in the list can be selected, activated or scrolled while a run
/// owns it.
///
/// State changes are pushed in from the panel — the button handlers start a
/// run, the idle poller reports its progress and outcome — rather than polled
/// here, so there is exactly one place that knows what a panel is doing.
#[derive(Clone)]
struct ScanBusyOverlay {
  root: gtk::Box,
  spinner: gtk::Spinner,
  label: gtk::Label,
  bar: gtk::ProgressBar,
  listbox: gtk::ListBox,
  scale: Arc<RwLock<Option<gtk::Scrollbar>>>,
  /// `Some(rescan)` while a run is comparing memory, so a progress tick knows
  /// whether to redraw and which wording to use. `None` once the run moved on.
  running: Rc<Cell<Option<bool>>>,
  /// Bumped on every state change; the "done" timer only hides the overlay if
  /// nothing else claimed it in the meantime.
  generation: Rc<Cell<u64>>,
  /// `true` while the overlay belongs to a run this panel started. A result
  /// set can also arrive from restoring a tab or re-attaching, and those do
  /// load rows worth a spinner — but announcing them as a finished scan would
  /// be a lie.
  owned: Rc<Cell<bool>>,
}

impl ScanBusyOverlay {
  fn new(listbox: &gtk::ListBox, scale: Arc<RwLock<Option<gtk::Scrollbar>>>) -> Self {
    let spinner = gtk::Spinner::new();
    spinner.set_size_request(24, 24);
    spinner.set_halign(gtk::Align::Center);

    let label = gtk::Label::new(None);
    label.add_css_class("scan-busy-label");
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label.set_max_width_chars(40);

    let bar = gtk::ProgressBar::new();
    bar.set_show_text(false);
    bar.set_hexpand(true);
    bar.set_width_request(220);
    bar.set_valign(gtk::Align::Center);
    bar.set_visible(false);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("scan-busy-card");
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::Center);
    card.set_hexpand(true);
    card.set_vexpand(true);
    card.append(&spinner);
    card.append(&label);
    card.append(&bar);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("scan-busy-overlay");
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.append(&card);
    root.set_visible(false);

    Self {
      root,
      spinner,
      label,
      bar,
      listbox: listbox.clone(),
      scale,
      running: Rc::new(Cell::new(None)),
      generation: Rc::new(Cell::new(0)),
      owned: Rc::new(Cell::new(false)),
    }
  }

  fn attach(&self, container: &gtk::Overlay) { container.add_overlay(&self.root); }

  /// Show `text`, with a determinate bar when `fraction` is known and a spinner
  /// when it is not. Every entry point goes through here, so the list can never
  /// be left interactive while the overlay is up.
  fn render(&self, text: &str, fraction: Option<f64>) {
    self.label.set_text(text);
    self.generation.set(self.generation.get() + 1);
    match fraction {
      Some(f) => {
        self.bar.set_fraction(f.clamp(0.0, 1.0));
        self.bar.set_visible(true);
        self.spinner.set_visible(false);
        self.spinner.stop();
      }
      None => {
        self.bar.set_visible(false);
        self.spinner.set_visible(true);
        self.spinner.start();
      }
    }
    self.listbox.set_sensitive(false);
    // The custom scrollbar is a separate overlay child, added above this one:
    // it has to stop taking input too, or the list could still be dragged.
    if let Some(s) = self.scale.read().as_ref() {
      s.set_can_target(false);
    }
    self.root.set_visible(true);
  }

  fn hide(&self) {
    self.generation.set(self.generation.get() + 1);
    self.running.set(None);
    self.owned.set(false);
    self.root.set_visible(false);
    self.spinner.stop();
    self.listbox.set_sensitive(true);
    if let Some(s) = self.scale.read().as_ref() {
      s.set_can_target(true);
    }
  }

  /// A scan (`rescan == false`) or a rescan started comparing memory.
  fn begin(&self, rescan: bool) {
    self.running.set(Some(rescan));
    self.owned.set(true);
    self.render(&Self::running_text(rescan, 0.0), Some(0.0));
  }

  fn running_text(rescan: bool, fraction: f64) -> String {
    let head = if rescan { Strings::ScnBusyRescanning.get() } else { Strings::ScnBusyScanning.get() };
    format!("{} · {}%", head, (fraction * 100.0).round().clamp(0.0, 100.0) as u32)
  }

  /// Update the percentage. Ignored once the run left the comparing phase, so
  /// a late tick cannot pull the overlay back from "loading results".
  fn progress(&self, fraction: f64) {
    let Some(rescan) = self.running.get() else { return };
    self.render(&Self::running_text(rescan, fraction), Some(fraction));
  }

  /// The run finished; its file is being turned into list rows.
  fn loading(&self) {
    self.running.set(None);
    self.render(&Strings::ScnBusyLoading.get(), None);
  }

  /// Stop was pressed and the worker has not unwound yet: acknowledge it at
  /// once, because the unwind is what used to look like a dead button.
  fn stopping(&self) {
    self.running.set(None);
    self.render(&Strings::ScnBusyStopping.get(), None);
  }

  fn done(&self, results: u64) {
    self.running.set(None);
    if !self.owned.get() {
      self.hide();
      return;
    }
    self.owned.set(false);
    let text = format!("{} · {}", Strings::ScnBusyDone.get(), results.to_formatted_string(&Locale::en));
    self.render(&text, None);
    self.hide_soon(SCAN_BUSY_DONE_MS);
  }

  fn stopped(&self) {
    self.running.set(None);
    self.render(&Strings::ScnBusyStopped.get(), None);
    self.hide_soon(SCAN_BUSY_DONE_MS);
  }

  fn failed(&self, msg: &str) {
    self.running.set(None);
    self.render(msg, None);
    self.hide_soon(SCAN_BUSY_FAILED_MS);
  }

  /// Hide after a moment, so a terminal state is readable without leaving the
  /// list locked behind it. Anything that claims the overlay in the meantime
  /// bumps the generation and cancels this.
  fn hide_soon(&self, after_ms: u64) {
    let mine = self.generation.get();
    let generation = self.generation.clone();
    let listbox = self.listbox.clone();
    let root = self.root.clone();
    let spinner = self.spinner.clone();
    let scale = self.scale.clone();
    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(after_ms), move || {
      if generation.get() != mine {
        return;
      }
      root.set_visible(false);
      spinner.stop();
      listbox.set_sensitive(true);
      if let Some(s) = scale.read().as_ref() {
        s.set_can_target(true);
      }
    });
  }
}

fn build_scan_panel(notebook: &gtk::Notebook, aps: Arc<RwLock<AppState>>, entry_s: Option<crossbeam::channel::Sender<ScrollEntry>>, mwin: &gtk::ApplicationWindow, path: Rc<RefCell<std::path::PathBuf>>, names: Rc<RefCell<HashSet<String>>>, counter: &Rc<RefCell<u64>>, panel_idx: u64, tabs: Rc<RefCell<Vec<Rc<dyn Fn()>>>>, restore: Option<ScanMeta>) -> (gtk::Widget, gtk::Widget) {
  let consts = crate::CONSTS.clone();

  let pane = gtk::Paned::new(gtk::Orientation::Horizontal);
  pane.set_wide_handle(true);
  pane.set_resize_end_child(false);
  pane.set_shrink_end_child(false);

  // Virtual-scrolling listbox container — handles the ScrolledWindow,
  // ListBox, model binding, scrollbar hiding, and overlay scrolling.
  let vlist = VirtualScrollList::new::<ScanRowObject>();

  pane.set_start_child(Some(&vlist.container));

  // controls

  let ctrl_box = gtk::Grid::new();
  ctrl_box.set_row_spacing(consts.upad);
  ctrl_box.set_column_spacing(consts.upad);
  ctrl_box.set_margin_all(consts.margin);
  ctrl_box.set_width_request(200);

  let progress = gtk::ProgressBar::new();
  progress.set_show_text(true);
  progress.set_hexpand(true);
  ctrl_box.attach(&progress, 0, 0, 2, 1);

  let input = gtk::Entry::new();
  input.set_placeholder_text(Some(&Strings::ScnPhValue.get()));
  input.set_hexpand(true);
  input.set_tooltip_text(Some(&Strings::ScnTipValue.get()));
  ctrl_box.attach(&input, 0, 1, 2, 1);

  let input_2 = gtk::Entry::new();
  input_2.set_placeholder_text(Some(&Strings::ScnPhValue.get()));
  input_2.set_hexpand(true);
  input_2.set_visible(false);
  ctrl_box.attach(&input_2, 0, 2, 2, 1);

  let scan_btn = gtk::Button::with_label(&Strings::ScnBtnScan.get());
  scan_btn.set_tooltip_text(Some(&Strings::ScnTipScan.get()));
  ctrl_box.attach(&scan_btn, 0, 3, 1, 1);

  let rescan_btn = gtk::Button::with_label(&Strings::ScnBtnRescan.get());
  rescan_btn.set_sensitive(false);
  rescan_btn.set_tooltip_text(Some(&Strings::ScnTipRescan.get()));
  ctrl_box.attach(&rescan_btn, 1, 3, 1, 1);

  // Create a StringList model with items
  let scan_v_model = gtk::StringList::new(&VType::list_scanable().iter().map(|s| s.as_str()).collect::<Vec<&str>>());

  // Create the DropDown widget
  let scan_v_type = gtk::DropDown::builder().model(&scan_v_model).selected(2).build();
  scan_v_type.set_tooltip_text(Some(&Strings::ScnTipVType.get()));

  ctrl_box.attach(&scan_v_type, 0, 4, 1, 1);

  let models = Models {
    init: gtk::StringList::new(INIT_LABELS),
    rescan: gtk::StringList::new(RESCAN_LABELS),
    aob_init: gtk::StringList::new(AOB_INIT_LABELS),
    aob_rescan: gtk::StringList::new(AOB_RESCAN_LABELS),
  };

  let is_initial_mode: Arc<RwLock<bool>> = Arc::new(RwLock::new(true));
  let scan_t_type = gtk::DropDown::builder().model(&models.init).selected(1).build();
  scan_t_type.set_tooltip_text(Some(&Strings::ScnTipScanType.get()));

  let input_c = input.clone();
  let input_c_2 = input_2.clone();
  let scan_v_type_c = scan_v_type.clone();

  // Connect to the "notify::selected" signal to detect changes
  scan_t_type.connect_selected_notify(move |dropdown| sync_operand_fields(dropdown, &scan_v_type_c, &input_c, &input_c_2));

  // Update the operands when VType changes (captures a fresh clone)
  {
    let scan_t_type_c2 = scan_t_type.clone();
    let input_c2 = input.clone();
    let input_c2_2 = input_2.clone();
    let im2 = is_initial_mode.clone();
    let models_c = models.clone();
    scan_v_type.connect_selected_notify(move |dd| {
      let vt = VType::from_repr(dd.selected() as usize).unwrap_or_default();
      let im = *im2.read();
      // The model swap may not move the selection, so the labels the boxes are
      // synced against are the *new* model's, not the one that was up a moment
      // ago -- which is exactly what asking the dropdown itself guarantees.
      pick_scan_model(&scan_t_type_c2, vt, im, &models_c);
      sync_operand_fields(&scan_t_type_c2, dd, &input_c2, &input_c2_2);
    });
  }

  ctrl_box.attach(&scan_t_type, 1, 4, 1, 1);

  // ── Advanced section (collapsible) ───────────────────────────────
  let advanced = gtk::Expander::new(Some(&Strings::ScnLblAdvanced.get()));
  advanced.set_expanded(false);
  let adv_grid = gtk::Grid::new();
  adv_grid.set_row_spacing(consts.upad);
  adv_grid.set_column_spacing(consts.upad);
  adv_grid.set_margin_top(consts.upad as i32);
  advanced.set_child(Some(&adv_grid));

  // ── Range ───────────────────────────────────────────────────────
  let current_scan: Arc<RwLock<Option<Scan>>> = Arc::new(RwLock::new(None));
  let selection: Rc<RefCell<RangeSelection>> = Rc::new(RefCell::new(default_range_selection()));
  let ranges: Rc<RefCell<Vec<(usize, usize)>>> = Rc::new(RefCell::new(resolved_ranges(&aps, &selection.borrow())));
  let range_btn = gtk::Button::new();
  range_btn.set_hexpand(true);
  range_btn.set_tooltip_text(Some(&Strings::ScnTipRange.get()));
  update_range_label(&range_btn, &ranges.borrow());
  adv_grid.attach(&range_btn, 0, 0, 3, 1);
  {
    let aps_r = aps.clone();
    let mwin_r = mwin.clone();
    let selection_r = selection.clone();
    let ranges_r = ranges.clone();
    let range_btn_r = range_btn.clone();
    let current_scan_r = current_scan.clone();
    range_btn.connect_clicked(move |_| {
      show_range_dialog(aps_r.clone(), &mwin_r, selection_r.clone(), ranges_r.clone(), range_btn_r.clone(), current_scan_r.clone());
    });
  }

  // ── Compare mode + Alignment ──────────────────────────────────
  let cmp_initial = gtk::CheckButton::with_label(&Strings::ScnCbInitial.get());
  cmp_initial.set_tooltip_text(Some(&Strings::ScnTipCmp.get()));
  cmp_initial.set_visible(false);

  let align_spin = gtk::SpinButton::with_range(1.0, 65536.0, 1.0);
  align_spin.set_value(4.0);
  align_spin.set_numeric(true);
  align_spin.set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
  align_spin.set_increments(1.0, 16.0);
  align_spin.set_hexpand(true);
  align_spin.set_tooltip_text(Some(&Strings::ScnTipAlign.get()));
  block_spin_wheel(&align_spin);
  let align_lbl = gtk::Label::new(Some(&Strings::ScnLblAlign.get()));
  adv_grid.attach(&align_lbl, 0, 2, 1, 1);
  adv_grid.attach(&align_spin, 1, 2, 2, 1);

  // ── Endianness ──────────────────────────────────────────────
  let endian_lbl = gtk::Label::new(Some("Endianness"));
  adv_grid.attach(&endian_lbl, 0, 3, 1, 1);
  let endian_default = restore.as_ref().map(|m| m.endianness).unwrap_or_else(|| aps.read().endianness);
  let endian_model = gtk::StringList::new(&["Little-endian", "Big-endian"]);
  let endian_selected = if endian_default == Endian::Big { 1 } else { 0 };
  let endian_dd = gtk::DropDown::builder().model(&endian_model).selected(endian_selected).hexpand(true).build();
  endian_dd.set_tooltip_text(Some("Byte order used to read values from memory"));
  adv_grid.attach(&endian_dd, 1, 3, 2, 1);

  // ── Options checkboxes ────────────────────────────────────────
  let hex_cb = gtk::CheckButton::with_label(&Strings::ScnCbHex.get());
  hex_cb.set_tooltip_text(Some(&Strings::ScnTipHex.get()));
  let utf16_cb = gtk::CheckButton::with_label(&Strings::ScnCbUTF16.get());
  utf16_cb.set_tooltip_text(Some(&Strings::ScnTipUTF16.get()));
  let case_cb = gtk::CheckButton::with_label(&Strings::ScnCbCase.get());
  case_cb.set_tooltip_text(Some(&Strings::ScnTipCase.get()));
  let compress_cb = gtk::CheckButton::with_label(&Strings::ScnCbCompress.get());
  compress_cb.set_tooltip_text(Some(&Strings::ScnTipCompress.get()));
  compress_cb.set_active(true);
  let pause_cb = gtk::CheckButton::with_label(&Strings::ScnCbPause.get());
  if aps.read().set.operation_mode == black_box::OperationMode::Internal {
    // Internal-mode scans read live memory; the pause checkbox is forced off
    // and disabled with an explanatory tooltip.
    pause_cb.set_active(false);
    pause_cb.set_sensitive(false);
    pause_cb.set_tooltip_text(Some(&Strings::ScnTipPauseInternal.get()));
  } else {
    pause_cb.set_tooltip_text(Some(&Strings::ScnTipPause.get()));
    pause_cb.set_active(aps.read().set.pause_by_default);
  }
  hex_cb.set_visible(true);
  utf16_cb.set_visible(false);
  case_cb.set_visible(false);
  compress_cb.set_visible(true);
  pause_cb.set_visible(true);

  // ── Protection filters (tri-state checkboxes: tick=Include, dash=Neutral, empty=Exclude) ──
  let prot_w = tri_state_widget(&Strings::ScnCbWritable.get(), &Strings::ScnTipProtW.get(), TriState::MustBe);
  let prot_x = tri_state_widget(&Strings::ScnCbExecutable.get(), &Strings::ScnTipProtX.get(), TriState::Ignore);
  let prot_cow = tri_state_widget(&Strings::ScnCbCoW.get(), &Strings::ScnTipProtCoW.get(), TriState::Ignore);

  let (mem_section, mem_grid) = category_section(&Strings::ScnCapMemory.get(), consts.upad);
  let (value_section, value_grid) = category_section(&Strings::ScnCapValue.get(), consts.upad);
  let (scan_section, scan_grid) = category_section(&Strings::ScnCapScan.get(), consts.upad);
  let (float_section, float_grid) = category_section(&Strings::ScnCapFilter.get(), consts.upad);
  float_section.set_visible(false);
  adv_grid.attach(&mem_section, 0, 4, 3, 1);
  adv_grid.attach(&value_section, 0, 5, 3, 1);
  adv_grid.attach(&scan_section, 0, 6, 3, 1);
  adv_grid.attach(&float_section, 0, 7, 3, 1);

  mem_grid.attach(&prot_w.cb, 0, 0, 1, 1);
  mem_grid.attach(&prot_x.cb, 1, 0, 1, 1);
  mem_grid.attach(&prot_cow.cb, 2, 0, 1, 1);
  value_grid.attach(&hex_cb, 0, 0, 1, 1);
  value_grid.attach(&utf16_cb, 0, 0, 1, 1);
  value_grid.attach(&cmp_initial, 1, 0, 1, 1);
  value_grid.attach(&case_cb, 2, 0, 1, 1);
  scan_grid.attach(&compress_cb, 0, 0, 1, 1);
  scan_grid.attach(&pause_cb, 1, 0, 1, 1);

  // Toggle checkbox visibility on VType change + update default alignment
  {
    let hex_cb_c = hex_cb.clone();
    let utf16_cb_c = utf16_cb.clone();
    let case_cb_c = case_cb.clone();
    let align_spin_c = align_spin.clone();
    scan_v_type.connect_selected_notify(move |dd| {
      let vt = VType::from_repr(dd.selected() as usize).unwrap_or_default();
      let is_str = vt == VType::Str;
      hex_cb_c.set_visible(!is_str);
      utf16_cb_c.set_visible(is_str);
      case_cb_c.set_visible(is_str);
      let align = match vt {
        VType::ByteArray | VType::Str | VType::Script => 1,
        _ => vt.size(),
      };
      align_spin_c.set_value(align as f64);
    });
  }

  // ── Float filter (value class + tolerance) ────────────────────
  // Shown only for the float types, and hidden entirely otherwise: they are
  // meaningless for an integer, a string or an AOB pattern.
  let float_model = gtk::StringList::new(&ValueClass::list());
  let float_dd = gtk::DropDown::builder().model(&float_model).selected(0).hexpand(true).build();
  float_dd.set_tooltip_text(Some(&Strings::ScnTipFloat.get()));
  float_dd.set_visible(false);
  let float_lbl = gtk::Label::new(Some(&Strings::ScnLblFloat.get()));
  float_lbl.set_visible(false);
  float_grid.attach(&float_lbl, 0, 0, 1, 1);
  float_grid.attach(&float_dd, 1, 0, 2, 1);

  let tol_abs = gtk::Entry::new();
  tol_abs.set_placeholder_text(Some(&Strings::ScnPhTolAbs.get()));
  tol_abs.set_tooltip_text(Some(&Strings::ScnTipTol.get()));
  tol_abs.set_hexpand(true);
  tol_abs.set_visible(false);
  tol_abs.set_text(DEFAULT_TOL_ABS);
  let tol_rel = gtk::Entry::new();
  tol_rel.set_placeholder_text(Some(&Strings::ScnPhTolRel.get()));
  tol_rel.set_tooltip_text(Some(&Strings::ScnTipTol.get()));
  tol_rel.set_hexpand(true);
  tol_rel.set_visible(false);
  tol_rel.set_text(DEFAULT_TOL_REL);
  let tol_lbl = gtk::Label::new(Some(&Strings::ScnLblTol.get()));
  tol_lbl.set_visible(false);
  float_grid.attach(&tol_lbl, 0, 1, 1, 1);
  float_grid.attach(&tol_abs, 1, 1, 1, 1);
  float_grid.attach(&tol_rel, 2, 1, 1, 1);

  let finite_cb = gtk::CheckButton::with_label(&Strings::ScnCbFinite.get());
  finite_cb.set_tooltip_text(Some(&Strings::ScnTipNoise.get()));
  finite_cb.set_visible(false);
  finite_cb.set_active(DEFAULT_FINITE);
  let mag_min = gtk::Entry::new();
  mag_min.set_placeholder_text(Some(&Strings::ScnPhMagMin.get()));
  mag_min.set_tooltip_text(Some(&Strings::ScnTipNoise.get()));
  mag_min.set_hexpand(true);
  mag_min.set_visible(false);
  mag_min.set_text(DEFAULT_MAG_MIN);
  let mag_max = gtk::Entry::new();
  mag_max.set_placeholder_text(Some(&Strings::ScnPhMagMax.get()));
  mag_max.set_tooltip_text(Some(&Strings::ScnTipNoise.get()));
  mag_max.set_hexpand(true);
  mag_max.set_visible(false);
  mag_max.set_text(DEFAULT_MAG_MAX);
  float_grid.attach(&finite_cb, 0, 2, 1, 1);
  float_grid.attach(&mag_min, 1, 2, 1, 1);
  float_grid.attach(&mag_max, 2, 2, 1, 1);

  ctrl_box.attach(&advanced, 0, 5, 2, 1);

  // Shared state for the custom scrollbar (replaced on each scan/rescan)
  let current_scale: Arc<RwLock<Option<gtk::Scrollbar>>> = Arc::new(RwLock::new(None));
  // Light overlay over the results list: says what the run is doing and keeps
  // the list inert until it is done.
  let busy_ui = ScanBusyOverlay::new(&vlist.listbox, current_scale.clone());
  busy_ui.attach(&vlist.container);
  // ── Shared multi-select, persisted by row address ──────────────────────
  // Selection keys are unique addresses, so a selection survives virtual
  // window swaps no matter how far the user scrolls. Keyboard navigation
  // scrolls the virtual window via the currently installed custom scrollbar.
  let scan_sel = {
    let cs_sc = current_scale.clone();
    let scroll_by_rows = Rc::new(move |rows: i64| -> bool {
      let Some(scale) = cs_sc.read().clone() else { return false };
      let adj = scale.adjustment();
      let max_val = (adj.upper() - adj.page_size()).max(adj.lower());
      let step = adj.step_increment().max(1.0);
      let cur = adj.value();
      let new_val = (cur + rows as f64 * step).clamp(adj.lower(), max_val);
      if (new_val - cur).abs() < f64::EPSILON {
        return false;
      }
      adj.set_value(new_val);
      true
    });
    ListSelection::attach(
      &vlist.listbox,
      &vlist.model,
      ListSetup {
        mode: SelectMode::Multi,
        key_of: Rc::new(|_i, obj| {
          obj.downcast_ref::<ScanRowObject>().and_then(|o| {
            let a = o.addr();
            if a == 0 { None } else { Some(a) }
          })
        }),
        keyboard: true,
        allow_select_all: false,
      },
      Some(scroll_by_rows),
    )
  };
  let scan_sel_c = scan_sel.clone();

  let (result_s, result_r) = crossbeam::channel::unbounded::<(u32, usize, u32)>();
  let (progress_s, progress_r) = crossbeam::channel::unbounded::<f64>();
  let (count_s, count_r) = crossbeam::channel::unbounded::<u64>();

  // ── Tab label + close button ──────────────────────────────────
  let default_name = Strings::ScnNameDefaultPrefix.get().replacen("{}", &panel_idx.to_string(), 1);
  let scan_name: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
  let tab_label = gtk::Label::new(Some(&default_name));
  let tab_label_rc: Rc<RefCell<gtk::Label>> = Rc::new(RefCell::new(tab_label.clone()));
  let tab_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  tab_box.append(&tab_label);
  let close_btn = gtk::Button::new();
  close_btn.set_child(Some(&gtk::Label::new(Some("✕"))));
  close_btn.add_css_class("flat");
  close_btn.add_css_class("circular");
  close_btn.set_valign(gtk::Align::Center);
  tab_box.append(&close_btn);

  let sources: Rc<RefCell<Vec<gtk::glib::SourceId>>> = Rc::new(RefCell::new(Vec::new()));
  let worker: Rc<RefCell<Option<std::thread::JoinHandle<()>>>> = Rc::new(RefCell::new(None));

  // Shared scan-busy state: while a scan/rescan runs, every control is greyed
  // out (the Advanced expander stays foldable). A "done" message is sent from
  // the worker thread on every exit path so the UI can always re-enable.
  let scan_busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  // How many results the panel's file holds, kept outside the model because a
  // virtual list only materialises the rows on screen. The overlay reads this
  // for its result count, and it is the same number the panel reports when a
  // run lands, so the two can never disagree.
  let scan_total: Rc<Cell<u64>> = Rc::new(Cell::new(0));
  // Set by the panel (the Stop button, or a hotkey through it) and read by the
  // in-flight worker: this is how a running scan/rescan is actually cancelled.
  // Kept as an AtomicBool rather than a Cell because the worker thread is the
  // reader.
  let scan_cancel: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
  let (scan_done_s, scan_done_r) = crossbeam::channel::unbounded::<()>();
  // Worker failures, handed to the GTK thread instead of only to the log: a
  // rescan that rejects its scan file was previously invisible here, which
  // read as "the rescan did nothing". The idle poller drains this and puts the
  // message where the progress/count already live.
  let (scan_err_s, scan_err_r) = crossbeam::channel::unbounded::<String>();

  // ── Float filter widgets: visibility follows the value type, sensitivity
  // follows that plus the same attach/busy gate every other control uses. ──
  let refresh_float = {
    let float_section_c = float_section.clone();
    let float_lbl_c = float_lbl.clone();
    let float_dd_c = float_dd.clone();
    let tol_lbl_c = tol_lbl.clone();
    let tol_abs_c = tol_abs.clone();
    let tol_rel_c = tol_rel.clone();
    let finite_cb_c = finite_cb.clone();
    let mag_min_c = mag_min.clone();
    let mag_max_c = mag_max.clone();
    let scan_v_type_c = scan_v_type.clone();
    let scan_t_type_c = scan_t_type.clone();
    let cmp_initial_c = cmp_initial.clone();
    let current_scan_cmp = current_scan.clone();
    let is_initial_c = is_initial_mode.clone();
    let input_c = input.clone();
    let aps_f = aps.clone();
    let scan_busy_c = scan_busy.clone();
    Rc::new(move || {
      let vt = VType::from_repr(scan_v_type_c.selected() as usize).unwrap_or_default();
      let is_initial = *is_initial_c.read();
      let st = scan_type_of(&scan_t_type_c);
      let class = ValueClass::from_u32(float_dd_c.selected());
      let class_only = black_box::is_class_only(st, &input_c.text(), ValueFilter::new(class, 0.0, 0.0));
      let c = float_controls_state(vt, is_initial, st, class_only);
      let attached = aps_f.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
      let uses = |live: bool| c.visible && live && attached && !scan_busy_c.get();
      let cmp_visible = current_scan_cmp.read().as_ref().is_some_and(|s| {
        let mut candidate = s.clone();
        candidate.st = st;
        candidate.uses_compare_mode()
      });
      cmp_initial_c.set_visible(cmp_visible);
      cmp_initial_c.set_sensitive(cmp_visible && attached && !scan_busy_c.get());
      float_section_c.set_visible(c.visible);
      float_lbl_c.set_visible(c.visible);
      float_dd_c.set_visible(c.visible);
      tol_lbl_c.set_visible(c.visible);
      tol_abs_c.set_visible(c.visible);
      tol_rel_c.set_visible(c.visible);
      finite_cb_c.set_visible(c.visible);
      mag_min_c.set_visible(c.visible);
      mag_max_c.set_visible(c.visible);
      float_dd_c.set_sensitive(uses(c.class));
      tol_abs_c.set_sensitive(uses(c.tolerance));
      tol_rel_c.set_sensitive(uses(c.tolerance));
      finite_cb_c.set_sensitive(uses(c.noise));
      mag_min_c.set_sensitive(uses(c.noise));
      mag_max_c.set_sensitive(uses(c.noise));
    }) as Rc<dyn Fn()>
  };
  refresh_float();
  {
    let rf = refresh_float.clone();
    scan_v_type.connect_selected_notify(move |_| rf());
  }
  {
    let rf = refresh_float.clone();
    scan_t_type.connect_selected_notify(move |_| rf());
  }
  {
    let rf = refresh_float.clone();
    input.connect_changed(move |_| rf());
  }
  {
    let rf = refresh_float.clone();
    float_dd.connect_selected_notify(move |_| rf());
  }

  // Disable/enable every interactive control, leaving the Advanced expander
  // itself enabled so the section can still be folded/unfolded.
  //
  // `attached` (a process is present) is a HARD gate: with nothing attached
  // there is nothing to scan, so every control is greyed out regardless of scan
  // state.  It re-arms on attach, folding in the busy flag exactly as before —
  // while attached the scanner's behavior is unchanged.
  let apply_sens = {
    let input_c = input.clone();
    let input_2_c = input_2.clone();
    let refresh_float_c = refresh_float.clone();
    let scan_btn_c = scan_btn.clone();
    let scan_v_type_c = scan_v_type.clone();
    let scan_t_type_c = scan_t_type.clone();
    let align_spin_c = align_spin.clone();
    let hex_cb_c = hex_cb.clone();
    let utf16_cb_c = utf16_cb.clone();
    let case_cb_c = case_cb.clone();
    let compress_cb_c = compress_cb.clone();
    let pause_cb_c = pause_cb.clone();
    let aps_s = aps.clone();
    let scan_busy_s = scan_busy.clone();
    let prot_w_c = prot_w.clone();
    let prot_x_c = prot_x.clone();
    let prot_cow_c = prot_cow.clone();
    let range_btn_c = range_btn.clone();
    let endian_dd_c = endian_dd.clone();
    move |sens: bool| {
      input_c.set_sensitive(sens);
      input_2_c.set_sensitive(sens);
      // The scan button is the panel's Stop while a run is in flight, so it
      // stays live through the busy call this closure makes with `false` —
      // every other control in this list is deliberately inert meanwhile.
      let attached = aps_s.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
      scan_btn_c.set_sensitive(sens || (scan_busy_s.get() && attached));
      scan_v_type_c.set_sensitive(sens);
      scan_t_type_c.set_sensitive(sens);
      align_spin_c.set_sensitive(sens);
      hex_cb_c.set_sensitive(sens);
      utf16_cb_c.set_sensitive(sens);
      case_cb_c.set_sensitive(sens);
      compress_cb_c.set_sensitive(sens);
      // Pause-while-scanning is disabled in Internal mode (scans read live
      // memory): keep the checkbox insensitive regardless of the attach gate.
      pause_cb_c.set_sensitive(sens && aps_s.read().set.operation_mode != black_box::OperationMode::Internal);
      prot_w_c.cb.set_sensitive(sens);
      prot_x_c.cb.set_sensitive(sens);
      prot_cow_c.cb.set_sensitive(sens);
      range_btn_c.set_sensitive(sens);
      endian_dd_c.set_sensitive(sens);
      // The float filter follows its own state (value type, scan type) as well
      // as this gate, so it goes through its single owner instead of being
      // greyed out here.
      refresh_float_c();
    }
  };
  // The Rescan button is kept OUT of `apply_sens` because its enablement is not
  // just `not busy && attached` — it additionally requires scan data to be
  // present (a restore, or past the initial scan). It gets its own evaluator.
  let has_restore = restore.is_some();
  let rescan_sens = {
    let rescan_btn_c = rescan_btn.clone();
    let scan_busy_c = scan_busy.clone();
    let is_initial_c = is_initial_mode.clone();
    let aps_rs = aps.clone();
    move || {
      let attached = aps_rs.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
      let enabled = rescan_should_enable(attached, scan_busy_c.get(), has_restore, *is_initial_c.read());
      rescan_btn_c.set_sensitive(enabled);
    }
  };
  let rescan_sens_c = rescan_sens.clone();
  let set_busy = {
    let apply_c = apply_sens.clone();
    let scan_busy_c = scan_busy.clone();
    let aps_b = aps.clone();
    let rescan_rs = rescan_sens.clone();
    let scan_btn_sb = scan_btn.clone();
    let initial_sb = is_initial_mode.clone();
    move |busy: bool| {
      scan_busy_c.set(busy);
      let attached = aps_b.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
      apply_c(!busy && attached);
      // The one control that stays live while a run is in flight is the scan
      // button itself: it *is* the cancellation. Its label says what pressing it
      // does now (Stop while a run is in flight, Scan/Reset otherwise), so the
      // greying-out of everything else is visibly deliberate rather than the
      // whole panel going dead with no way out.
      if busy && attached {
        scan_btn_sb.set_sensitive(true);
        scan_btn_sb.set_label(&Strings::ScnBtnStop.get());
        scan_btn_sb.set_tooltip_text(Some(&Strings::ScnTipStop.get()));
      } else {
        let idle_label = if *initial_sb.read() { Strings::ScnBtnScan.get() } else { Strings::ScnBtnReset.get() };
        scan_btn_sb.set_label(&idle_label);
        let idle_tip = if *initial_sb.read() { Strings::ScnTipScan.get() } else { Strings::ScnTipReset.get() };
        scan_btn_sb.set_tooltip_text(Some(&idle_tip));
      }
      rescan_rs();
    }
  };
  let set_busy_c = set_busy.clone();

  // Re-evaluate the attach gate on transitions only (no-op while it stays the
  // same), so rescan/reset flows keep their own sensitivity state untouched.
  let refresh_attach = {
    let apply_c = apply_sens.clone();
    let scan_busy_c = scan_busy.clone();
    let aps_ra = aps.clone();
    let rescan_ra = rescan_sens.clone();
    let current_scan_c = current_scan.clone();
    let result_s_c = result_s.clone();
    let last: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    move || {
      let attached = aps_ra.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
      if last.get() != Some(attached) {
        last.set(Some(attached));
        apply_c(!scan_busy_c.get() && attached);
        rescan_ra();
        if attached
          && !scan_busy_c.get()
          && let Some(scan) = current_scan_c.read().clone()
        {
          crate::log!("[attach] re-loading scan results to re-anchor module offsets");
          send_results("attach-reload", scan, result_s_c.clone());
        }
      }
    }
  };
  let refresh_attach_c = refresh_attach.clone();
  refresh_attach();

  // ── scan button ──────────────────────────────────────────────────
  {
    let current_scan_c = current_scan.clone();
    let aps_c = aps.clone();
    let scan_name_c = scan_name.clone();
    let tab_label_c = tab_label_rc.clone();
    let input_c = input.clone();
    let input_c_2_c = input_2.clone();
    let scan_v_type_c = scan_v_type.clone();
    let scan_t_type_c = scan_t_type.clone();
    let cmp_initial_c = cmp_initial.clone();
    let align_spin_c = align_spin.clone();
    let hex_cb_c = hex_cb.clone();
    let utf16_cb_c = utf16_cb.clone();
    let case_cb_c = case_cb.clone();
    let compress_cb_c = compress_cb.clone();
    let pause_cb_c = pause_cb.clone();
    let prot_w_c = prot_w.clone();
    let prot_x_c = prot_x.clone();
    let prot_cow_c = prot_cow.clone();
    let selection_c = selection.clone();
    let ranges_c = ranges.clone();
    let path_c = path.clone();
    let result_s_c = result_s.clone();
    let progress_s_c = progress_s.clone();
    let count_s_c = count_s.clone();
    let progress_c = progress.clone();
    let scan_v_type_c2 = scan_v_type.clone();
    let models_c = models.clone();
    let is_initial_mode_c = is_initial_mode.clone();
    let rescan_rs_btn = rescan_sens_c.clone();
    let scan_btn_b = scan_btn.clone();
    let vlist_b = vlist.clone();
    let vlist_model_b = vlist.model.clone();
    let current_scale_b = current_scale.clone();
    let lb_b = vlist.container.clone();
    let range_btn_c = range_btn.clone();
    let worker_c = worker.clone();
    let scan_busy_c = scan_busy.clone();
    let cancel_c = scan_cancel.clone();
    let scan_btn_b2 = scan_btn.clone();
    let set_busy_c = set_busy_c.clone();
    let scan_done_s_c = scan_done_s.clone();
    let scan_err_sb = scan_err_s.clone();
    let endian_dd_h = endian_dd.clone();
    let float_dd_h = float_dd.clone();
    let tol_abs_h = tol_abs.clone();
    let tol_rel_h = tol_rel.clone();
    let finite_cb_h = finite_cb.clone();
    let mag_min_h = mag_min.clone();
    let mag_max_h = mag_max.clone();
    let refresh_float_b = refresh_float.clone();
    let busy_ui_stop = busy_ui.clone();
    let busy_ui_reset = busy_ui.clone();
    let total_reset = scan_total.clone();

    scan_btn.connect_clicked(move |_| {
      if scan_busy_c.get() {
        // The button is live precisely so a running scan can be stopped. One
        // press latches the cancel; the worker notices it through the same
        // liveness hook that catches a dead target and unwinds on its own path
        // (resume, scan_done) without touching the scan file.
        cancel_c.store(true, Ordering::Relaxed);
        scan_btn_b2.set_sensitive(false);
        busy_ui_stop.stopping();
        crate::log!("[scan] cancel requested");
        return;
      }
      progress_c.set_fraction(0.0);
      progress_c.set_text(None);
      // If not in initial mode → this is a Reset click
      if !*is_initial_mode_c.read() {
        progress_c.set_fraction(0.0);
        progress_c.set_text(None);
        busy_ui_reset.hide();
        total_reset.set(0);
        vlist_model_b.replace_all(&[] as &[gtk::glib::Object]);
        vlist_b.disable_scroll_capture();
        if let Some(ref old) = *current_scale_b.read() {
          lb_b.remove_overlay(old);
        }
        *current_scale_b.write() = None;
        scan_btn_b.set_label(&Strings::ScnBtnScan.get());
        *current_scan_c.write() = None;
        scan_v_type_c.set_sensitive(true);
        align_spin_c.set_sensitive(true);
        compress_cb_c.set_sensitive(true);
        prot_w_c.cb.set_sensitive(true);
        prot_x_c.cb.set_sensitive(true);
        prot_cow_c.cb.set_sensitive(true);
        range_btn_c.set_sensitive(true);
        *is_initial_mode_c.write() = true;
        let vt = VType::from_repr(scan_v_type_c2.selected() as usize).unwrap_or_default();
        pick_scan_model(&scan_t_type_c, vt, true, &models_c);
        // Back in initial mode: the float filter follows the comparison the
        // model just landed on, exactly as it would after any other change.
        refresh_float_b();
        // Reset also empties the scan file (and its metadata) on disk.
        remove_scan_files(&path_c.borrow());
        rescan_rs_btn();
        return;
      }
      // Initial scan — build the scan-run closure, gated on a name
      let run = {
        let current_scan_c = current_scan_c.clone();
        let aps_c = aps_c.clone();
        let input_c = input_c.clone();
        let input_c_2_c = input_c_2_c.clone();
        let scan_v_type_c2 = scan_v_type_c2.clone();
        let scan_t_type_c3 = scan_t_type_c.clone();
        let cmp_initial_c = cmp_initial_c.clone();
        let align_spin_c2 = align_spin_c.clone();
        let hex_cb_c = hex_cb_c.clone();
        let utf16_cb_c = utf16_cb_c.clone();
        let case_cb_c = case_cb_c.clone();
        let compress_cb_c2 = compress_cb_c.clone();
        let pause_cb_c2 = pause_cb_c.clone();
        let prot_w_c2 = prot_w_c.clone();
        let prot_x_c2 = prot_x_c.clone();
        let prot_cow_c2 = prot_cow_c.clone();
        let selection_c2 = selection_c.clone();
        let ranges_c2 = ranges_c.clone();
        let path_c = path_c.clone();
        let result_s_c = result_s_c.clone();
        let progress_s_c = progress_s_c.clone();
        let count_s_c = count_s_c.clone();
        let tab_label_c = tab_label_c.clone();
        let worker_c = worker_c.clone();
        let range_btn_c2 = range_btn_c.clone();
        let scan_busy_c2 = scan_busy_c.clone();
        let scan_cancel_c2 = cancel_c.clone();
        let err_s_c = scan_err_sb.clone();
        let set_busy_c2 = set_busy_c.clone();
        let scan_done_s_c2 = scan_done_s_c.clone();
        let endian_dd_c = endian_dd_h.clone();
        let float_dd_c = float_dd_h.clone();
        let tol_abs_c = tol_abs_h.clone();
        let tol_rel_c = tol_rel_h.clone();
        let finite_cb_c = finite_cb_h.clone();
        let mag_min_c = mag_min_h.clone();
        let mag_max_c = mag_max_h.clone();
        let progress_err_c = progress_c.clone();
        let busy_ui_run = busy_ui_reset.clone();
        move |name: String| {
          let vt = VType::from_repr(scan_v_type_c2.selected() as usize).unwrap_or_default();
          let is_aob = vt.is_byte_like();
          let st = scan_type_of(&scan_t_type_c3);
          let value = input_c.text().to_string();
          let value2 = if st == ScanType::Between { input_c_2_c.text().to_string() } else { String::new() };
          let filter = match value_filter_from_inputs(vt, ValueClass::from_u32(float_dd_c.selected()), &tol_abs_c.text(), &tol_rel_c.text(), &mag_min_c.text(), &mag_max_c.text(), finite_cb_c.is_active()) {
            Ok(f) => f,
            Err(e) => {
              crate::log!("[scan] {}", e);
              progress_err_c.set_text(Some(&e));
              return;
            }
          };
          // A class-filtered Equal with no value asks for every value of that
          // class; anything else without a value has nothing to look for.
          let class_only = black_box::is_class_only(st, &value, filter);
          if !is_aob && st.needs_value() && value.is_empty() && !class_only {
            return;
          }
          if is_aob && value.is_empty() {
            return;
          }
          let cmp = if cmp_initial_c.is_active() { CompareMode::Initial } else { CompareMode::Previous };
          align_spin_c2.update();
          let alignment = {
            let v = align_spin_c2.value() as usize;
            if v > 0 { Some(v) } else { None }
          };
          let (prot, prot_not) = build_protection(*prot_w_c2.state.borrow(), *prot_x_c2.state.borrow(), *prot_cow_c2.state.borrow());
          let selection_v = selection_c2.borrow().clone();
          let ranges_v = resolved_ranges(&aps_c, &selection_v);
          *ranges_c2.borrow_mut() = ranges_v.clone();
          update_range_label(&range_btn_c2, &ranges_v);
          let scan = build_initial_scan(&name, &value, &value2, vt, st, cmp, alignment, hex_cb_c.is_active(), utf16_cb_c.is_active(), case_cb_c.is_active(), compress_cb_c2.is_active(), prot, prot_not, ranges_v, selection_v, &path_c.borrow(), progress_s_c.clone(), count_s_c.clone(), if endian_dd_c.selected() == 1 { Endian::Big } else { Endian::Little }, filter);
          tab_label_c.borrow().set_label(&name);
          *current_scan_c.write() = Some(scan.clone());
          let mut ranges_str = String::from("[");
          let shown = scan.ranges.iter().take(20).map(|&(s, e)| format!("(0x{:X},0x{:X})", s, e)).collect::<Vec<_>>().join(",");
          ranges_str.push_str(&shown);
          if scan.ranges.len() > 20 {
            ranges_str.push_str(&format!(",…{} more", scan.ranges.len() - 20));
          }
          ranges_str.push(']');
          crate::log!("[scan]  vt={}, st={}, value={}, value2={}, preset={:?}, explicit={}, class={:?}, tol=±{} / ±{}%, noise=|v|{}..{} finite={}, saddr={:#X}, eaddr={:#X}, ranges={}, path={}", scan.vt, scan.st, scan.value, scan.value2, scan.range_selection.preset, scan.range_selection.entries.len(), scan.filter.class, scan.filter.tol_abs, scan.filter.tol_rel * 100.0, format_field_bound(scan.filter.min_abs), format_field_bound(scan.filter.max_abs), scan.filter.finite_only, scan.saddress, scan.eaddress, ranges_str, scan.path.display());
          let procinfo = aps_c.read().proc_info.clone();
          let pause_requested = pause_cb_c2.is_active() && aps_c.read().set.operation_mode != black_box::OperationMode::Internal;
          let result_s_c = result_s_c.clone();
          scan_cancel_c2.store(false, Ordering::Relaxed);
          scan_busy_c2.set(true);
          set_busy_c2(true);
          busy_ui_run.begin(false);
          let handle = spawn(move || {
            let run = || -> Result<(), String> {
              let Some(procinfo) = procinfo else {
                return Err(Strings::ScnErrNoProc.get().to_string());
              };
              // Pause the target while scanning so in-flight writes can't race
              // the comparison. Resume on every exit path, unless the process
              // was already paused before the scan.
              let paused_by_us = if pause_requested {
                let already_paused = aps_c.read().process_status.load(Ordering::Relaxed) == crate::PS_PAUSED;
                if already_paused {
                  crate::log!("[scan] pause requested but process already paused; not resuming afterwards");
                  false
                } else if let Some(h) = aps_c.read().dbg_handle.clone() {
                  match h.pause() {
                    Ok(_) => {
                      crate::log!("[scan] process paused for scan");
                      aps_c.read().process_status.store(crate::PS_PAUSED, Ordering::Relaxed);
                      true
                    }
                    Err(e) => {
                      crate::log!("[scan] pause failed: {}", e);
                      false
                    }
                  }
                } else {
                  crate::log!("[scan] pause requested but no debugger handle attached");
                  false
                }
              } else {
                false
              };
              let cancel_ref = scan_cancel_c2.clone();
              let alive_check = || !cancel_ref.load(Ordering::Relaxed) && aps_c.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
              let result = scan.scan_with(&procinfo.proc, &alive_check);
              if paused_by_us && let Some(h) = aps_c.read().dbg_handle.clone() {
                match h.resume() {
                  Ok(_) => {
                    crate::log!("[scan] process resumed after scan");
                    aps_c.read().process_status.store(crate::PS_RUNNING, Ordering::Relaxed);
                  }
                  Err(e) => crate::log!("[scan] resume failed: {}", e),
                }
              }
              if scan_cancel_c2.load(Ordering::Relaxed) {
                // Cancelled: the scan file was never finalized (scan_with
                // unwinds before the header/chunk index are written), so there
                // are no results to publish. Log it as an ordinary outcome,
                // not an error.
                crate::log!("[scan] cancelled");
                return Ok(());
              }
              if let Err(e) = result {
                return Err(format!("{} {}", Strings::ScnErrScan.get(), e));
              }
              let meta = build_scan_meta(&scan);
              if let Err(e) = save_scan_meta(&scan.path, &meta) {
                crate::log!("[scan] save meta failed: {}", e);
              }
              send_results("scan", scan, result_s_c);
              Ok(())
            };
            if let Err(msg) = run() {
              crate::log!("{}", msg);
              log(&msg);
              err_s_c.send(msg).ok();
            }
            scan_done_s_c2.send(()).ok();
          });
          *worker_c.borrow_mut() = Some(handle);
        }
      };
      let name = scan_name_c.borrow().clone();
      if !name.is_empty() {
        run(name);
      }
    });
  }

  // ── rescan button ────────────────────────────────────────────────
  {
    let current_scan_c = current_scan.clone();
    let aps_c = aps.clone();
    let input_c = input.clone();
    let input_c_2_c = input_2.clone();
    let scan_t_type_c = scan_t_type.clone();
    let cmp_initial_c = cmp_initial.clone();
    let hex_cb_c = hex_cb.clone();
    let utf16_cb_c = utf16_cb.clone();
    let case_cb_c = case_cb.clone();
    let compress_cb_c = compress_cb.clone();
    let pause_cb_c = pause_cb.clone();
    let prot_w_c = prot_w.clone();
    let prot_x_c = prot_x.clone();
    let prot_cow_c = prot_cow.clone();
    let align_spin_c = align_spin.clone();
    let result_s_c = result_s.clone();
    let progress_s_c = progress_s.clone();
    let count_s_c = count_s.clone();
    let progress_c = progress.clone();
    let worker_c = worker.clone();
    let scan_busy_c2 = scan_busy.clone();
    let scan_cancel_r = scan_cancel.clone();
    let set_busy_c2 = set_busy_c.clone();
    let scan_done_s_c2 = scan_done_s.clone();
    let scan_err_r2 = scan_err_s.clone();
    let float_dd_c = float_dd.clone();
    let tol_abs_c = tol_abs.clone();
    let tol_rel_c = tol_rel.clone();
    let finite_cb_c = finite_cb.clone();
    let mag_min_c = mag_min.clone();
    let mag_max_c = mag_max.clone();
    let busy_ui_rescan = busy_ui.clone();

    rescan_btn.connect_clicked(move |_| {
      if scan_busy_c2.get() {
        return;
      }
      progress_c.set_fraction(0.0);
      progress_c.set_text(None);
      let aps_c = aps_c.clone();
      let guard = current_scan_c.read();
      let Some(ref saved) = *guard else {
        log("rescan: current_scan is None, returning");
        return;
      };
      let mut scan = saved.clone();
      let st = scan_type_of(&scan_t_type_c);
      scan.value = input_c.text().to_string();
      scan.value2 = if st.needs_value2() { input_c_2_c.text().to_string() } else { String::new() };
      scan.st = st;
      scan.cmp_mode = if cmp_initial_c.is_active() { CompareMode::Initial } else { CompareMode::Previous };
      scan.hex = hex_cb_c.is_active();
      scan.utf16 = utf16_cb_c.is_active();
      scan.case_sen = case_cb_c.is_active();
      scan.compress = compress_cb_c.is_active();
      let (prot, prot_not) = build_protection(*prot_w_c.state.borrow(), *prot_x_c.state.borrow(), *prot_cow_c.state.borrow());
      scan.protection = prot;
      scan.prot_not = prot_not;
      align_spin_c.update();
      let av = align_spin_c.value() as usize;
      scan.alignment = if av > 0 { Some(av) } else { None };
      scan.prog = progress_s_c.clone();
      scan.count = count_s_c.clone();
      scan.filter = match value_filter_from_inputs(scan.vt, ValueClass::from_u32(float_dd_c.selected()), &tol_abs_c.text(), &tol_rel_c.text(), &mag_min_c.text(), &mag_max_c.text(), finite_cb_c.is_active()) {
        Ok(f) => f,
        Err(e) => {
          crate::log!("[rescan] {}", e);
          progress_c.set_text(Some(&e));
          return;
        }
      };
      // Re-resolve the persisted selection against the live maps, so a rescan
      // still works after the target was restarted with new addresses.
      let has_range_selection = scan.range_selection.preset.is_some() || !scan.range_selection.entries.is_empty();
      if has_range_selection {
        if let Some(ref p) = aps_c.read().proc_info {
          if let Ok(r) = black_box::resolve_selection(&p.proc, &scan.range_selection) {
            if !r.is_empty() {
              let (saddress, eaddress) = ranges_window(&r);
              scan.ranges = r;
              scan.saddress = saddress;
              scan.eaddress = eaddress;
            }
          }
        }
      }
      crate::log!("[rescan] vt={}, st={}, value={}, value2={}, preset={:?}, explicit={}, ranges={}, class={:?}, tol=±{} / ±{}%, noise=|v|{}..{} finite={}, path={}", scan.vt, scan.st, scan.value, scan.value2, scan.range_selection.preset, scan.range_selection.entries.len(), scan.ranges.len(), scan.filter.class, scan.filter.tol_abs, scan.filter.tol_rel * 100.0, format_field_bound(scan.filter.min_abs), format_field_bound(scan.filter.max_abs), scan.filter.finite_only, scan.path.display());
      let procinfo = aps_c.read().proc_info.clone();
      let pause_requested = pause_cb_c.is_active() && aps_c.read().set.operation_mode != black_box::OperationMode::Internal;
      let result_s_c = result_s_c.clone();
      scan_cancel_r.store(false, Ordering::Relaxed);
      let scan_cancel_w = scan_cancel_r.clone();
      let err_s_r = scan_err_r2.clone();
      let scan_done_s_c3 = scan_done_s_c2.clone();
      scan_busy_c2.set(true);
      set_busy_c2(true);
      busy_ui_rescan.begin(true);
      let handle = spawn(move || {
        let run = || -> Result<(), String> {
          let Some(procinfo) = procinfo else {
            return Err(Strings::ScnErrNoProc.get().to_string());
          };
          // Same pause-around-scan semantics as the initial scan.
          let paused_by_us = if pause_requested {
            let already_paused = aps_c.read().process_status.load(Ordering::Relaxed) == crate::PS_PAUSED;
            if already_paused {
              crate::log!("[rescan] pause requested but process already paused; not resuming afterwards");
              false
            } else if let Some(h) = aps_c.read().dbg_handle.clone() {
              match h.pause() {
                Ok(_) => {
                  crate::log!("[rescan] process paused for scan");
                  aps_c.read().process_status.store(crate::PS_PAUSED, Ordering::Relaxed);
                  true
                }
                Err(e) => {
                  crate::log!("[rescan] pause failed: {}", e);
                  false
                }
              }
            } else {
              crate::log!("[rescan] pause requested but no debugger handle attached");
              false
            }
          } else {
            false
          };
          let alive_check = || !scan_cancel_w.load(Ordering::Relaxed) && aps_c.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
          let result = scan.rescan_with(&procinfo.proc, &alive_check);
          if paused_by_us && let Some(h) = aps_c.read().dbg_handle.clone() {
            match h.resume() {
              Ok(_) => {
                crate::log!("[rescan] process resumed after scan");
                aps_c.read().process_status.store(crate::PS_RUNNING, Ordering::Relaxed);
              }
              Err(e) => crate::log!("[rescan] resume failed: {}", e),
            }
          }
          if scan_cancel_w.load(Ordering::Relaxed) {
            // Cancelled: rescan_with unwinds before write_entry_file_v3, so the
            // scan file still holds exactly what it held before. Publish nothing.
            crate::log!("[rescan] cancelled");
            return Ok(());
          }
          if let Err(e) = result {
            return Err(format!("{} {}", Strings::ScnErrRescan.get(), e));
          }
          let meta = build_scan_meta(&scan);
          if let Err(e) = save_scan_meta(&scan.path, &meta) {
            crate::log!("[rescan] save meta failed: {}", e);
          }
          send_results("rescan", scan, result_s_c);
          Ok(())
        };
        if let Err(msg) = run() {
          crate::log!("{}", msg);
          log(&msg);
          err_s_r.send(msg).ok();
        }
        scan_done_s_c3.send(()).ok();
      });
      *worker_c.borrow_mut() = Some(handle);
    });
  }

  // ── single idle handler for both scan & rescan ───────────────────
  let lb = vlist.container.clone();
  let cs = current_scale.clone();
  let model_c = vlist.model.clone();
  let path_c = path.clone();
  let progress_c = progress.clone();
  let vlist_c = vlist.clone();
  let scan_v_type_c = scan_v_type.clone();
  let models_c = models.clone();
  let scan_t_type_c = scan_t_type.clone();
  let is_initial_mode_c = is_initial_mode.clone();
  let rescan_rs_idle = rescan_sens_c.clone();
  let refresh_float_idle = refresh_float.clone();
  let scan_reader: Arc<RwLock<Option<black_box::ScanFileReader>>> = Arc::new(RwLock::new(None));
  let scan_reader_c2 = scan_reader.clone();
  let scan_vt: Arc<RwLock<VType>> = Arc::new(RwLock::new(VType::Bit32));
  let scan_vt_c2 = scan_vt.clone();

  // Expose this panel to the scanner hotkeys.  Registered here rather than next
  // to the buttons, because a `rescan` hotkey also needs the comparison
  // dropdown and the value type, both of which are declared further down.
  install_scan_ctl(ScanCtl { panel: panel_idx, scan: scan_btn.clone(), rescan: rescan_btn.clone(), initial: is_initial_mode.clone(), scan_type: scan_t_type.clone(), scan_vt: scan_vt.clone(), vtype_dd: scan_v_type.clone(), input: input.clone(), input_2: input_2.clone(), progress: progress.clone(), total: scan_total.clone(), busy: scan_busy.clone() });

  {
    let model_r = vlist.model.clone();
    let scan_vt_r = scan_vt.clone();
    let vlist_r = vlist.clone();
    hex_cb.connect_toggled(move |cb| {
      let hex_on = cb.is_active();
      let vt = *scan_vt_r.read();
      let len = model_r.len();
      if len == 0 {
        return;
      }
      let vadj = vlist_r.scrolled.vadjustment();
      let (r0, r1) = crate::ui::gtk::live::visible_model_range(len, &vlist_r.listbox, &vadj);
      for i in r0..r1 {
        let Some(item) = model_r.item(i as u32) else { continue };
        let Some(obj) = item.downcast_ref::<ScanRowObject>() else { continue };
        obj.reformat(vt, hex_on);
      }
    });
  }
  let align_spin_c4 = align_spin.clone();
  let compress_cb_c4 = compress_cb.clone();
  let prot_w_c4 = prot_w.clone();
  let prot_x_c4 = prot_x.clone();
  let prot_cow_c4 = prot_cow.clone();
  let range_btn_c4 = range_btn.clone();
  let endian_dd_c4 = endian_dd.clone();
  let scan_btn_c = scan_btn.clone();
  let aps_c = aps.clone();
  let scan_busy_c3 = scan_busy.clone();
  let set_busy_c3 = set_busy_c.clone();
  let scan_done_r_c = scan_done_r.clone();
  let scan_err_r_c = scan_err_r.clone();
  let input_c3 = input.clone();
  let input_2_c3 = input_2.clone();
  let scan_t_type_c3 = scan_t_type.clone();
  let busy_ui_idle = busy_ui.clone();
  // A finished run hands over its (vt, count, scan type) and the list is built
  // from it on the *next* tick. Building takes long enough that drawing the
  // "loading results" overlay and then loading in the same turn showed the user
  // nothing at all: the frame never got a chance to paint.
  let pending_result_c: Rc<RefCell<Option<(u32, usize, u32)>>> = Rc::new(RefCell::new(None));
  let scan_cancel_idle = scan_cancel.clone();

  // Taking the panel from its initial scan into its rescan phase.
  //
  // One owner because two paths have to leave the panel in exactly the same
  // state: the first results arriving, and a tab restored from disk.  A
  // restored tab used to install the rescan model while the phase flag still
  // said "initial", and every handler that decoded a row against the flag then
  // read the wrong comparison -- which is how a restored `Increased` showed a
  // second operand box.
  let enter_rescan_phase: Rc<dyn Fn()> = Rc::new({
    let is_initial_mode = is_initial_mode_c.clone();
    let scan_v_type = scan_v_type_c.clone();
    let scan_t_type = scan_t_type_c.clone();
    let models = models_c.clone();
    let align_spin = align_spin_c4.clone();
    let compress_cb = compress_cb_c4.clone();
    let prot_w = prot_w_c4.clone();
    let prot_x = prot_x_c4.clone();
    let prot_cow = prot_cow_c4.clone();
    let range_btn = range_btn_c4.clone();
    let endian_dd = endian_dd.clone();
    let scan_btn = scan_btn_c.clone();
    let input = input_c3.clone();
    let input_2 = input_2_c3.clone();
    let refresh_float = refresh_float_idle.clone();
    move || {
      *is_initial_mode.write() = false;
      let vt = VType::from_repr(scan_v_type.selected() as usize).unwrap_or_default();
      pick_scan_model(&scan_t_type, vt, false, &models);
      // Advanced controls are fixed after the initial scan.
      scan_v_type.set_sensitive(false);
      align_spin.set_sensitive(false);
      compress_cb.set_sensitive(false);
      prot_w.cb.set_sensitive(false);
      prot_x.cb.set_sensitive(false);
      prot_cow.cb.set_sensitive(false);
      endian_dd.set_sensitive(false);
      range_btn.set_sensitive(true);
      scan_btn.set_label(&Strings::ScnBtnReset.get());
      sync_operand_fields(&scan_t_type, &scan_v_type, &input, &input_2);
      refresh_float();
    }
  });

  let hex_cb_idle = hex_cb.clone();
  let aps_idle = aps.clone();
  let total_idle = scan_total.clone();
  let enter_rescan_phase_idle = enter_rescan_phase.clone();
  let idle = gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
    let fresh = result_r.try_recv().ok();
    if let Some(res) = fresh {
      *pending_result_c.borrow_mut() = Some(res);
      busy_ui_idle.loading();
    }
    if fresh.is_none()
      && let Some((vt_repr, total_entries, st_repr)) = pending_result_c.borrow_mut().take()
    {
      total_idle.set(total_entries as u64);
      // New result set — drop the old selection (rows belong to the prior scan).
      scan_sel_c.clear();
      let vt = VType::from_repr(vt_repr as usize).unwrap_or_default();
      *scan_vt_c2.write() = vt;
      let is_unknown = st_repr == 0; // ScanType::Unknown is variant 0
      let msg = format!("[idle] received vt={:?} total_entries={} is_unknown={}", vt, total_entries.to_formatted_string(&Locale::en), is_unknown);
      let mut handle_msg = "[idle] N/A".to_string();
      let mut bar_msg = "[idle] N/A".to_string();
      if let Some(ref old) = *cs.read() {
        lb.remove_overlay(old);
        bar_msg = "[idle] removed old scrollbar".to_string();
      } else {
        bar_msg = "[idle] no old scrollbar".to_string();
      }

      if is_unknown {
        handle_msg = format!("[idle] Unknown scan — {} entries", total_entries.to_formatted_string(&Locale::en));
        progress_c.set_fraction(1.0);
        progress_c.set_text(Some(&total_entries.to_formatted_string(&Locale::en)));
        vlist_c.disable_scroll_capture();
        *cs.write() = None;
        // Drain stale progress/count so they don't overwrite our message
        while progress_r.try_recv().is_ok() {}
        while count_r.try_recv().is_ok() {}
      } else {
        // Try to open the scan file via ScanFileReader (V2 with chunk index)
        // for on-demand virtual scrolling. Fall back to full load for small sets.
        let reader = black_box::ScanFileReader::open(&path_c.borrow());
        let total = reader.as_ref().map(|r| r.entry_count).unwrap_or(0);
        // A float Equal with no tolerance is a byte-exact search: a value the
        // target computed is almost never bit-identical to one typed from what the
        // screen shows, so an empty list is usually the tolerance, not the value.
        if total == 0
          && let Ok(ref rdr) = reader
          && rdr.scan_type == ScanType::Equal
          && matches!(rdr.vt, VType::Float32 | VType::Float64)
          && rdr.filter.is_exact()
        {
          crate::log!("[scan] float Equal matched nothing: compared bit for bit, which floats rarely are. Set ± value (e.g. 0.005 for 2 decimals) to compare numerically.");
        }

        let modules: Arc<Vec<(String, u64, usize)>> = {
          let ap = aps_idle.read();
          match ap.proc_info.as_ref().map(|p| p.proc) {
            Some(proc) => ModuleInfo::modules(proc).ok().map(|ms| Arc::new(ModuleInfo::display_triples(&ms))).unwrap_or_else(|| Arc::new(Vec::new())),
            None => Arc::new(Vec::new()),
          }
        };

        if let Ok(ref rdr) = reader {
          *scan_vt_c2.write() = rdr.vt;
          *scan_reader_c2.write() = Some(rdr.clone_non_cached());

          if total > 0 && total <= MAX_LOADED_ROWS {
            // Small result set — load all directly
            match rdr.read_all_entries() {
              Ok(mut entries) => {
                rdr.anchor(&mut entries, &modules);
                let items: Vec<_> = entries
                  .iter()
                  .map(|e| {
                    let addr = e.address as u64;
                    let addr_str = fmt_addr_scanner(addr, e.module_name.as_deref(), e.module_offset, &modules);
                    ScanRowObject::from_raw(&addr_str, addr, e.module_name.is_some(), rdr.vt, hex_cb_idle.is_active(), e.cur_value.clone(), e.prev_value.clone(), e.init_value.clone(), e.is_resolved()).upcast::<gtk::glib::Object>()
                  })
                  .collect();
                model_c.replace_all(&items);
                vlist_c.disable_scroll_capture();
                *cs.write() = None;
                handle_msg = format!("[idle] loaded {} items directly (no virtual scroll)", total);
              }
              Err(e) => {
                handle_msg = format!("[idle] read_all_entries error: {}", e);
                vlist_c.disable_scroll_capture();
                *cs.write() = None;
              }
            }
          } else if total > 0 {
            // Virtual scrolling via on-demand chunk decompression
            let scan_reader_l = scan_reader_c2.clone();
            let hex_cb_l = hex_cb_idle.clone();
            let modules_l = modules.clone();
            let loader = move |start: usize, count: usize, end: &mut usize| {
              let guard = scan_reader_l.read();
              let Some(ref rdr) = *guard else {
                *end = start;
                return Vec::new();
              };
              let vt = rdr.vt;
              let total_entries = rdr.entry_count;
              let end_idx = std::cmp::min(start + count, total_entries);
              *end = end_idx;
              match rdr.read_entries_range(start, end_idx - start) {
                Ok(mut entries) => {
                  rdr.anchor(&mut entries, &modules_l);
                  entries
                    .into_iter()
                    .map(|e| {
                      let addr = e.address as u64;
                      let addr_str = fmt_addr_scanner(addr, e.module_name.as_deref(), e.module_offset, &modules_l);
                      let resolved = e.is_resolved();
                      let obj = ScanRowObject::from_raw(&addr_str, addr, e.module_name.is_some(), vt, hex_cb_l.is_active(), e.cur_value, e.prev_value, e.init_value, resolved);
                      let text = format!("{}: {}", addr_str, obj.value());
                      (addr, text, obj.upcast::<gtk::glib::Object>())
                    })
                    .collect()
                }
                Err(_) => Vec::new(),
              }
            };
            if let Some((scale, handle)) = model_c.handle_virtual_native(total, loader, &vlist_c.scrolled.vadjustment(), 0) {
              handle_msg = format!("[idle] handle_virtual_native returned Some, appending");
              handle.jump_to_force(0);
              scale.set_halign(gtk::Align::End);
              scale.set_valign(gtk::Align::Fill);
              scale.set_vexpand(true);
              scale.set_hexpand(false);
              scale.set_margin_top(2);
              scale.set_margin_bottom(2);
              scale.set_margin_end(2);
              if false {
                crate::log!("[scanner-idle] connecting wheel+vadj handlers");
              }
              vlist_c.connect_vadj_on_scroll(&scale);
              vlist_c.connect_wheel_to_adjustment(&scale.adjustment(), aps_c.read().set.scroll_step);
              lb.add_overlay(&scale);
              *cs.write() = Some(scale);
            } else {
              handle_msg = format!("[idle] handle_virtual_native returned None");
              vlist_c.disable_scroll_capture();
              *cs.write() = None;
            }
          } else {
            handle_msg = format!("[idle] total_entries=0");
            model_c.replace_all(&[] as &[gtk::glib::Object]);
            *scan_reader_c2.write() = None;
            vlist_c.disable_scroll_capture();
            *cs.write() = None;
          }
        } else {
          // Fall back to old read_scan_file_entries for V1 format
          let entries = match black_box::read_scan_file_entries(&path_c.borrow()) {
            Ok((_, e)) => e,
            Err(e) => {
              let em = format!("[idle] read_scan_file_entries error: {}", e);
              crate::log!("{}", em);
              log(&em);
              Vec::new()
            }
          };
          let total = entries.len();
          *scan_reader_c2.write() = None;
          crate::log!("[scanner-idle] V1 fallback total_entries={}", total);

          if total > 0 {
            let items: Vec<_> = entries
              .iter()
              .map(|e| {
                let addr = e.address as u64;
                let addr_str = format!("{:#X}", e.address);
                ScanRowObject::from_raw(&addr_str, addr, false, vt, hex_cb_idle.is_active(), e.cur_value.clone(), e.prev_value.clone(), e.init_value.clone(), true).upcast::<gtk::glib::Object>()
              })
              .collect();
            model_c.replace_all(&items);
            vlist_c.disable_scroll_capture();
            *cs.write() = None;
            handle_msg = format!("[idle] V1 fallback loaded {} items directly", total);
          } else {
            handle_msg = format!("[idle] V1 fallback total_entries=0");
            model_c.replace_all(&[] as &[gtk::glib::Object]);
            vlist_c.disable_scroll_capture();
            *cs.write() = None;
          }
        }
      }
      // After scan result received, switch to rescan model
      if *is_initial_mode_c.read() {
        enter_rescan_phase_idle();
      }
      rescan_rs_idle();
      // The list is built: say how much landed, then let the overlay fade.
      // The count is the scan file's entry count, not the model length — the
      // model only holds the rows currently materialised.
      busy_ui_idle.done(total_entries as u64);
      let full = format!("{}\n{}\n{}", msg, bar_msg, handle_msg);
      for line in full.lines() {
        crate::log!("{}", line);
        log(line);
      }
    }
    // Drain each feed and keep only the newest value: a scan publishes far
    // faster than this 20 Hz tick, and one message per tick would leave the bar
    // and the count crawling behind a run that had already finished.
    let mut progress = None;
    while let Ok(p) = progress_r.try_recv() {
      progress = Some(p);
    }
    if let Some(p) = progress {
      progress_c.set_fraction(p);
      busy_ui_idle.progress(p);
    }
    let mut count = None;
    while let Ok(c) = count_r.try_recv() {
      count = Some(c);
    }
    if let Some(c) = count {
      progress_c.set_text(Some(&c.to_formatted_string(&Locale::en)));
    }
    // A scan/rescan worker finished (any exit path) — bring the controls back.
    while scan_done_r_c.try_recv().is_ok() {
      // A run that was cancelled publishes no results, so this is the only
      // place that can tell the user their press took effect. A run that
      // finished normally has its results already queued for the next tick;
      // that path ends in "Scan complete" instead.
      if scan_cancel_idle.load(Ordering::Relaxed) {
        busy_ui_idle.stopped();
      }
      if scan_busy_c3.get() {
        scan_busy_c3.set(false);
        set_busy_c3(false);
        let in_initial = *is_initial_mode_c.read();
        if !in_initial {
          // Post-initial state: the advanced controls stay locked forever.
          scan_v_type_c.set_sensitive(false);
          align_spin_c4.set_sensitive(false);
          compress_cb_c4.set_sensitive(false);
          prot_w_c4.cb.set_sensitive(false);
          prot_x_c4.cb.set_sensitive(false);
          prot_cow_c4.cb.set_sensitive(false);
          endian_dd_c4.set_sensitive(false);
          range_btn_c4.set_sensitive(true);
          // (rescan button is handled by rescan_sens via set_busy(false); with
          // scan data present it becomes enabled once a process is attached.)
        } else {
          // Initial scan aborted (error / no process) — rescan still has no data.
          // rescan_sens (invoked by set_busy(false)) disables it accordingly.
        }
        // Restore the dynamic value-entry state (visibility+sensitivity follow
        // the current VType / scan type, mirroring the dropdown handlers).
        sync_operand_fields(&scan_t_type_c3, &scan_v_type_c, &input_c3, &input_2_c3);
      }
    }
    // A scan/rescan worker reported a real failure (a cancelled run reports
    // nothing). Drained last in the tick so neither the progress/count feed
    // nor the done-path entry-state restore can overwrite what the user is
    // meant to read — the panel simply had no other way to say why the list
    // and the count did not move.
    if let Ok(err) = scan_err_r_c.try_recv() {
      // Everything the failed run already queued is now stale: drop it so a
      // late count/progress tick cannot bury the message it failed to deliver.
      while progress_r.try_recv().is_ok() {}
      while count_r.try_recv().is_ok() {}
      progress_c.set_fraction(0.0);
      progress_c.set_text(Some(&err));
      busy_ui_idle.failed(&err);
    }
    gtk::glib::ControlFlow::Continue
  });
  sources.borrow_mut().push(idle);

  // ── row activated (double-click) ─────────────────────────
  if let Some(ref entry_s) = entry_s {
    let entry_s = entry_s.clone();
    let scan_vt_c = scan_vt.clone();
    let model_r = vlist.model.clone();
    let scan_name_c = scan_name.clone();
    let scan_busy_ra = scan_busy.clone();
    let add_n: Rc<Cell<u64>> = Rc::new(Cell::new(1));
    vlist.listbox.set_activate_on_single_click(false);
    vlist.listbox.connect_row_activated(move |_lb, row| {
      // The rows on screen still belong to the previous run while one is in
      // flight, so nothing is taken from them until it lands: only Stop is
      // live then.
      if scan_busy_ra.get() {
        return;
      }
      let idx = row.index() as usize;
      let Some(item) = model_r.item(idx as u32) else { return };
      let Some(obj) = item.downcast_ref::<ScanRowObject>() else { return };
      if obj.addr() == 0 {
        return;
      }
      let n = add_n.get();
      add_n.set(n + 1);
      let scroll_entry = ScrollEntry {
        id: 0,
        name: format!("{} {}", scan_name_c.borrow(), n),
        typ: *scan_vt_c.read(),
        address: Some(obj.address()),
        value: None,
        ..Default::default()
      };
      let _ = entry_s.send(scroll_entry);
    });
  }

  // ── right-click context menu ──
  {
    let right_click_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let right_click_str: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    // The three values are captured at click time, exactly like the address:
    // the live refresh keeps rewriting the row while the menu is open.
    let right_click_values: Rc<RefCell<Option<(String, String, String)>>> = Rc::new(RefCell::new(None));

    // Copy Address
    let copy_action = gtk::gio::SimpleAction::new("copy-addr", None);
    let str_rc = right_click_str.clone();
    copy_action.connect_activate(move |_, _| {
      if let Some(s) = str_rc.borrow().clone() {
        kutility::gtk::GTKutility::copy_text(&s);
      }
    });

    // Copy Value ▸ Current / Previous / Initial
    let make_copy_value_action = |name: &'static str, pick: fn(&(String, String, String)) -> &String| {
      let act = gtk::gio::SimpleAction::new(name, None);
      let vals = right_click_values.clone();
      act.connect_activate(move |_, _| {
        if let Some(v) = vals.borrow().as_ref() {
          kutility::gtk::GTKutility::copy_text(pick(v));
        }
      });
      act
    };
    let copy_cur = make_copy_value_action("copy-val-cur", |v| &v.0);
    let copy_prev = make_copy_value_action("copy-val-prev", |v| &v.1);
    let copy_init = make_copy_value_action("copy-val-init", |v| &v.2);

    // Show in Hex Dump
    let hex_action = gtk::gio::SimpleAction::new("show-hex", None);
    let addr_rc = right_click_addr.clone();
    hex_action.connect_activate(move |_, _| {
      if let Some(addr) = *addr_rc.borrow() {
        if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
          let _ = sender.send((addr, "hex".to_string()));
        }
      }
    });

    // Show in Disasm
    let disasm_action = gtk::gio::SimpleAction::new("show-disasm", None);
    let addr_rc = right_click_addr.clone();
    disasm_action.connect_activate(move |_, _| {
      if let Some(addr) = *addr_rc.borrow() {
        if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
          let _ = sender.send((addr, "disasm".to_string()));
        }
      }
    });

    let set_wp_action = {
      let act = gtk::gio::SimpleAction::new("set-watchpoint", None);
      let addr_r = right_click_addr.clone();
      let mw = mwin.clone();
      let aps_t = aps.clone();
      act.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) if a != 0 => a,
          _ => return,
        };
        let spec = crate::ui::gtk::dbg::watchpoint::WatchpointSpec { address: addr, size: 4, condition: black_box::HwCondition::Write };
        crate::ui::gtk::dbg::watchpoint::prompt(&mw, &aps_t, spec, None);
      });
      act
    };

    let action_group = gtk::gio::SimpleActionGroup::new();
    action_group.add_action(&copy_action);
    action_group.add_action(&copy_cur);
    action_group.add_action(&copy_prev);
    action_group.add_action(&copy_init);
    action_group.add_action(&hex_action);
    action_group.add_action(&disasm_action);
    action_group.add_action(&set_wp_action);
    vlist.container.insert_action_group("scan", Some(&action_group));

    let menu_model = gtk::gio::Menu::new();
    menu_model.append(Some("Copy Address"), Some("scan.copy-addr"));
    let copy_val_sub = gtk::gio::Menu::new();
    copy_val_sub.append(Some("Current"), Some("scan.copy-val-cur"));
    copy_val_sub.append(Some("Previous"), Some("scan.copy-val-prev"));
    copy_val_sub.append(Some("Initial"), Some("scan.copy-val-init"));
    menu_model.append_submenu(Some("Copy Value"), &copy_val_sub);
    menu_model.append(Some("Show in Hex Dump"), Some("scan.show-hex"));
    menu_model.append(Some("Show in Disasm"), Some("scan.show-disasm"));
    menu_model.append(Some(&Strings::DbgCtxSetWatchpoint.get()), Some("scan.set-watchpoint"));

    let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
    popover.set_parent(&vlist.container);

    let lb_c = vlist.listbox.clone();
    let model = vlist.model.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    let addr_click = right_click_addr.clone();
    let str_click = right_click_str.clone();
    let vals_click = right_click_values.clone();
    let container_pop = vlist.container.clone();
    let lb_gest = lb_c.clone();
    let scan_busy_g = scan_busy.clone();
    gesture.connect_released(move |_g, _n_press, x, y| {
      // Same gate as a row activation: while a run is in flight the rows are
      // the previous run's, so the menu over them (which can act on the
      // target, e.g. placing a watchpoint) does not open at all.
      if scan_busy_g.get() {
        return;
      }
      *addr_click.borrow_mut() = None;
      *str_click.borrow_mut() = None;
      *vals_click.borrow_mut() = None;
      if let Some(row) = lb_gest.row_at_y(y as i32) {
        if let Some(item) = model.item(row.index() as u32) {
          if let Some(obj) = item.downcast_ref::<ScanRowObject>() {
            *addr_click.borrow_mut() = if obj.addr() != 0 { Some(obj.addr()) } else { None };
            *str_click.borrow_mut() = Some(obj.address());
            *vals_click.borrow_mut() = Some(obj.copy_values());
          }
        }
      }
      if let Some(p) = lb_gest.compute_point(&container_pop, &gtk::graphene::Point::new(x as f32, y as f32)) {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
      }
      popover.popup();
    });
    lb_c.add_controller(gesture);
  }

  // Live value refresh
  {
    let aps_c = aps.clone();
    let model = vlist.model.clone();
    let current_scan_c = current_scan.clone();
    let vlist_r = vlist.clone();
    let worker = crate::ui::gtk::live::spawn_worker("scan-refresh");
    let refresh_busy: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let refresh_results: Arc<Mutex<Vec<(usize, u64, Option<Vec<u8>>)>>> = Arc::new(Mutex::new(Vec::new()));
    let last_refresh: Arc<Mutex<std::time::Instant>> = Arc::new(Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1)));
    // Keep the attach gate fresh: greys the scan controls the moment the
    // process is gone, re-arms them on attach (transitions only — no-op when
    // the attach state is unchanged, so rescan/reset state is untouched).
    let refresh_attach_live = refresh_attach_c.clone();
    let hex_cb_live = hex_cb.clone();
    let pause_cb_live = pause_cb.clone();
    let scan_busy_live = scan_busy.clone();
    let apply_sens_live = apply_sens.clone();
    let last_scan_mode: Rc<Cell<Option<black_box::OperationMode>>> =
      Rc::new(Cell::new(Some(aps_c.read().set.operation_mode)));
    let live = gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
      refresh_attach_live();
      // The mode can be changed in the settings window without notifying the
      // scanner panel; track it here so the pause checkbox state (and the
      // reason tooltip) always matches the active backend.
      let mode = aps_c.read().set.operation_mode;
      if last_scan_mode.get() != Some(mode) {
        last_scan_mode.set(Some(mode));
        if mode == black_box::OperationMode::Internal {
          pause_cb_live.set_active(false);
          pause_cb_live.set_sensitive(false);
          pause_cb_live.set_tooltip_text(Some(&Strings::ScnTipPauseInternal.get()));
        } else {
          pause_cb_live.set_tooltip_text(Some(&Strings::ScnTipPause.get()));
          pause_cb_live.set_active(aps_c.read().set.pause_by_default);
          let sens = !scan_busy_live.get() && aps_c.read().process_status.load(Ordering::Relaxed) != crate::PS_DEAD;
          apply_sens_live(sens);
        }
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

      {
        let results = refresh_results.lock().unwrap().drain(..).collect::<Vec<_>>();
        let hex_on = hex_cb_live.is_active();
        let apply_vt = current_scan_c.read().as_ref().map(|s| s.vt);
        if let Some(vt) = apply_vt {
          for (i, addr, rbytes) in results {
            let Some(item) = model.item(i as u32) else { continue };
            let Some(obj) = item.downcast_ref::<ScanRowObject>() else { continue };
            if obj.addr() != addr {
              continue;
            }
            match rbytes {
              Some(b) => obj.apply_live(vt, &b, hex_on),
              None => obj.apply_read_error(),
            }
          }
        }
      }

      let pid = {
        let aps = aps_c.read();
        aps.proc_info.as_ref().map(|p| p.id).filter(|&p| p > 0)
      };
      let vt = current_scan_c.read().as_ref().map(|s| s.vt);
      let (Some(pid), Some(vt)) = (pid, vt) else {
        if let Some(vt) = vt {
          let size = vt.size();
          if size > 0 {
            let len = model.len();
            let pixel_vadj = vlist_r.scrolled.vadjustment();
            let (r0, r1) = crate::ui::gtk::live::visible_model_range(len, &vlist_r.listbox, &pixel_vadj);
            for i in r0..r1 {
              if let Some(item) = model.item(i as u32)
                && let Some(obj) = item.downcast_ref::<ScanRowObject>()
                && obj.addr() != 0
              {
                obj.apply_read_error();
              }
            }
          }
        }
        return gtk::glib::ControlFlow::Continue;
      };
      let size = vt.size();
      if size == 0 {
        return gtk::glib::ControlFlow::Continue;
      }

      let len = model.len();
      let pixel_vadj = vlist_r.scrolled.vadjustment();
      let (r0, r1) = crate::ui::gtk::live::visible_model_range(len, &vlist_r.listbox, &pixel_vadj);
      let mut ops: Vec<(usize, usize)> = Vec::new();
      for i in r0..r1 {
        if let Some(item) = model.item(i as u32)
          && let Some(obj) = item.downcast_ref::<ScanRowObject>()
        {
          let obj_addr = obj.addr();
          if obj_addr != 0 {
            ops.push((i, obj_addr as usize));
          }
        }
      }
      if ops.is_empty() {
        return gtk::glib::ControlFlow::Continue;
      }

      let results_arc = refresh_results.clone();
      let busy_arc = refresh_busy.clone();
      let wt = worker.clone();
      wt.send(Box::new(move || {
        let _guard = crate::ui::gtk::live::BusyGuard::set(&busy_arc);
        let proc = black_box::Process::Unix(pid);
        let ranges: Vec<(usize, usize)> = ops.iter().map(|&(_, addr)| (addr, size)).collect();
        let bytes = black_box::read_multi(&proc, &ranges);
        let mut results = Vec::with_capacity(ops.len());
        for (k, (i, addr)) in ops.into_iter().enumerate() {
          let raw = match bytes.get(k) {
            Some(Ok(b)) => Some(b.clone()),
            _ => None,
          };
          results.push((i, addr as u64, raw));
        }
        *results_arc.lock().unwrap() = results;
      }))
      .ok();
      gtk::glib::ControlFlow::Continue
    });
    sources.borrow_mut().push(live);
  }

  // ── panel toggle ──
  let toggle_panel = make_panel_toggle(&pane, ctrl_box.upcast_ref::<gtk::Widget>());
  let scroll = gtk::ScrolledWindow::new();
  scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
  scroll.set_child(Some(&ctrl_box));
  scroll.set_hexpand(true);
  scroll.set_vexpand(true);
  let right_side = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  right_side.append(&toggle_panel);
  right_side.append(&scroll);
  pane.set_end_child(Some(&right_side));
  pane.set_position(9999);

  // ── Name overlay: blocks the scanner until a name is given ──
  let overlay = gtk::Overlay::new();
  overlay.set_child(Some(&pane));

  let dim_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
  dim_box.set_halign(gtk::Align::Fill);
  dim_box.set_valign(gtk::Align::Fill);
  dim_box.set_hexpand(true);
  dim_box.set_vexpand(true);
  dim_box.add_css_class("scan-name-overlay");
  overlay.add_overlay(&dim_box);

  let name_card = gtk::Box::new(gtk::Orientation::Vertical, consts.upad as i32);
  name_card.set_halign(gtk::Align::Center);
  name_card.set_valign(gtk::Align::Center);

  let name_hint = gtk::Label::new(Some(&Strings::ScnNameReason.get()));
  name_hint.set_wrap(true);
  name_hint.set_xalign(0.5);
  name_hint.set_halign(gtk::Align::Center);
  name_hint.set_max_width_chars(48);
  name_hint.add_css_class("heading");
  name_card.append(&name_hint);

  let name_entry = gtk::Entry::new();
  name_entry.set_text(&default_name);
  name_entry.set_placeholder_text(Some(&Strings::ScnPhName.get()));
  name_entry.set_tooltip_text(Some(&Strings::ScnTipName.get()));
  name_entry.set_width_chars(24);
  name_entry.set_halign(gtk::Align::Center);
  name_card.append(&name_entry);

  let name_btn = gtk::Button::with_label(&Strings::ScnNameBtnStart.get());
  name_btn.add_css_class("suggested-action");
  name_btn.set_halign(gtk::Align::Center);
  name_card.append(&name_btn);

  let name_err = gtk::Label::new(None);
  name_err.add_css_class("scan-name-error");
  name_err.set_wrap(true);
  name_err.set_xalign(0.5);
  name_err.set_halign(gtk::Align::Center);
  name_err.set_max_width_chars(48);
  name_err.set_visible(false);
  name_card.append(&name_err);

  overlay.add_overlay(&name_card);

  {
    let scan_name_c = scan_name.clone();
    let tab_label_c = tab_label_rc.clone();
    let dim_c = dim_box.clone();
    let card_c = name_card.clone();
    let entry_c = name_entry.clone();
    let err_c = name_err.clone();
    let path_c = path.clone();
    let names_c = names.clone();
    let confirm: Rc<dyn Fn()> = Rc::new(move || {
      let name = entry_c.text().trim().to_string();
      if name.is_empty() {
        return;
      }
      let mut names_g = names_c.borrow_mut();
      if names_g.contains(&name.to_lowercase()) {
        err_c.set_label(&Strings::ScnNameTaken.get());
        err_c.set_visible(true);
        return;
      }
      names_g.insert(name.to_lowercase());
      drop(names_g);
      err_c.set_visible(false);
      let file_name = format!("{}_{}.bin", kutility::misc::sanitize_filename(&name, 50, "scan"), unique_suffix());
      *path_c.borrow_mut() = scans_dir().join(&file_name);
      *scan_name_c.borrow_mut() = name.clone();
      tab_label_c.borrow().set_label(&name);
      dim_c.set_visible(false);
      card_c.set_visible(false);
    });
    let confirm_btn = confirm.clone();
    let confirm_act = confirm.clone();
    name_btn.connect_clicked(move |_| confirm_btn());
    name_entry.connect_activate(move |_| confirm_act());
    let btn_c = name_btn.clone();
    let err_c2 = name_err.clone();
    name_entry.connect_changed(move |e| {
      btn_c.set_sensitive(!e.text().trim().is_empty());
      err_c2.set_visible(false);
    });
  }

  // ── Restore a previously-open scan tab (app restart with restore on) ──
  if let Some(meta) = restore {
    *scan_name.borrow_mut() = meta.name.clone();
    names.borrow_mut().insert(meta.name.to_lowercase());
    tab_label_rc.borrow().set_label(&meta.name);
    dim_box.set_visible(false);
    name_card.set_visible(false);
    input.set_text(&meta.value);
    input_2.set_text(&meta.value2);
    // A restored tab is a tab whose initial scan is behind it, so it enters the
    // rescan phase before any of its saved state is applied: that installs the
    // rescan model and clears the phase flag in one step, which is what lets
    // the saved comparison be looked up as a row of the model actually on
    // screen instead of being decoded against the initial list.
    enter_rescan_phase();
    let vt = VType::from_repr(meta.vt as usize).unwrap_or_default();
    if (vt as u32) < VType::list_scanable().len() as u32 {
      scan_v_type.set_selected(vt as u32);
    }
    let st = ScanType::from_u32(meta.st);
    let is_aob = vt.is_byte_like();
    pick_scan_model(&scan_t_type, vt, false, &models);
    if let Some(row) = model_row(st, is_aob, false) {
      scan_t_type.set_selected(row);
    }
    sync_operand_fields(&scan_t_type, &scan_v_type, &input, &input_2);
    cmp_initial.set_active(CompareMode::from_u32(meta.cmp_mode) == CompareMode::Initial);
    if let Some(av) = meta.alignment {
      align_spin.set_value(av as f64);
    }
    hex_cb.set_active(meta.hex);
    utf16_cb.set_active(meta.utf16);
    case_cb.set_active(meta.case_sen);
    compress_cb.set_active(meta.compress);
    endian_dd.set_selected(if meta.endianness == Endian::Big { 1 } else { 0 });
    prot_w.set_state(tri_state_from_bits(meta.protection, meta.prot_not, Protection::WRITABLE));
    prot_x.set_state(tri_state_from_bits(meta.protection, meta.prot_not, Protection::EXECUTABLE));
    prot_cow.set_state(tri_state_from_bits(meta.protection, meta.prot_not, Protection::COPY_ON_WRITE));
    // The filter lives in the scan file itself, so the fields come back exactly
    // as the scan that wrote them had them.
    let restored_filter = black_box::read_scan_filter(&path.borrow()).unwrap_or_default();
    float_dd.set_selected(restored_filter.class.to_u32());
    tol_abs.set_text(&format_field_number(restored_filter.tol_abs));
    tol_rel.set_text(&format_field_number(restored_filter.tol_rel * 100.0));
    finite_cb.set_active(restored_filter.finite_only);
    mag_min.set_text(&format_field_bound(restored_filter.min_abs));
    mag_max.set_text(&format_field_bound(restored_filter.max_abs));
    refresh_float();
    let restored_selection = meta.selection.clone();
    let resolved = aps.read().proc_info.as_ref().and_then(|p| black_box::resolve_selection(&p.proc, &restored_selection).ok()).unwrap_or_default();
    *selection.borrow_mut() = restored_selection.clone();
    *ranges.borrow_mut() = resolved;
    update_range_label(&range_btn, &ranges.borrow());
    let scan = build_initial_scan(&meta.name, &meta.value, &meta.value2, vt, st, CompareMode::from_u32(meta.cmp_mode), meta.alignment, meta.hex, meta.utf16, meta.case_sen, meta.compress, Protection::from_bits_truncate(meta.protection), Protection::from_bits_truncate(meta.prot_not), ranges.borrow().clone(), restored_selection, &path.borrow(), progress_s.clone(), count_s.clone(), meta.endianness, restored_filter);
    *current_scan.write() = Some(scan.clone());
    refresh_float();
    send_results("restore", scan, result_s.clone());
    // A restored tab has scan data: make Rescan available (once attached).
    rescan_sens_c();
  }

  // ── tab close handler ──
  let close_logic: Rc<dyn Fn()> = {
    let nb = notebook.clone();
    let page_widget = overlay.upcast_ref::<gtk::Widget>().clone();
    let sources_c = sources.clone();
    let path_c = path.clone();
    let names_c = names.clone();
    let scan_name_c = scan_name.clone();
    let worker_c = worker.clone();
    let aps_c = aps.clone();
    let entry_s_c = entry_s.clone();
    let mwin_c = mwin.clone();
    let counter_c = counter.clone();
    let names2_c = names.clone();
    let tabs_c = tabs.clone();
    Rc::new(move || {
      clear_scan_ctl(panel_idx);
      if let Some(idx) = nb.page_num(&page_widget) {
        nb.remove_page(Some(idx));
      }
      if nb.n_pages() == 0 {
        add_scan_panel(&nb, aps_c.clone(), entry_s_c.clone(), &mwin_c, &counter_c, &names2_c, &tabs_c);
      }
      for s in std::mem::take(&mut *sources_c.borrow_mut()) {
        s.remove();
      }
      if !scan_name_c.borrow().is_empty() {
        names_c.borrow_mut().remove(&scan_name_c.borrow().to_lowercase());
      }
      let path_l = path_c.borrow().clone();
      remove_scan_files(&path_l);
      if let Some(handle) = worker_c.borrow_mut().take() {
        std::thread::spawn(move || {
          let _ = handle.join();
          remove_scan_files(&path_l);
        });
      }
    })
  };
  close_btn.connect_clicked({
    let c = close_logic.clone();
    move |_| c()
  });
  tabs.borrow_mut().push(close_logic);

  (overlay.upcast::<gtk::Widget>(), tab_box.upcast::<gtk::Widget>())
}

// Function to create vertical buttons
fn add_scan_panel(notebook: &gtk::Notebook, aps: Arc<RwLock<AppState>>, entry_s: Option<crossbeam::channel::Sender<ScrollEntry>>, mwin: &gtk::ApplicationWindow, counter: &Rc<RefCell<u64>>, names: &Rc<RefCell<HashSet<String>>>, tabs: &Rc<RefCell<Vec<Rc<dyn Fn()>>>>) {
  let idx = {
    let mut c = counter.borrow_mut();
    *c += 1;
    *c
  };
  let path: Rc<RefCell<std::path::PathBuf>> = Rc::new(RefCell::new(scans_dir().join(format!("scan_{}.bin", idx))));
  let (page, tab) = build_scan_panel(notebook, aps, entry_s, mwin, path, names.clone(), counter, idx, tabs.clone(), None);
  notebook.append_page(&page, Some(&tab));
  if notebook.n_pages() > 0 {
    notebook.set_current_page(Some(notebook.n_pages() - 1));
  }
}

// Re-open a previously open scan tab (app restart with "restore tabs" enabled).
fn add_scan_panel_restored(notebook: &gtk::Notebook, aps: Arc<RwLock<AppState>>, entry_s: Option<crossbeam::channel::Sender<ScrollEntry>>, mwin: &gtk::ApplicationWindow, counter: &Rc<RefCell<u64>>, names: &Rc<RefCell<HashSet<String>>>, tabs: &Rc<RefCell<Vec<Rc<dyn Fn()>>>>, path: PathBuf, meta: ScanMeta) {
  let idx = {
    let mut c = counter.borrow_mut();
    *c += 1;
    *c
  };
  let path: Rc<RefCell<std::path::PathBuf>> = Rc::new(RefCell::new(path));
  let (page, tab) = build_scan_panel(notebook, aps, entry_s, mwin, path, names.clone(), counter, idx, tabs.clone(), Some(meta));
  notebook.append_page(&page, Some(&tab));
  if notebook.n_pages() > 0 {
    notebook.set_current_page(Some(notebook.n_pages() - 1));
  }
}

pub fn scanner_ui(aps: Arc<RwLock<AppState>>, entry_s: Option<crossbeam::channel::Sender<ScrollEntry>>, mwin: &gtk::ApplicationWindow) -> gtk::Widget {
  let notebook = gtk::Notebook::new();
  notebook.set_scrollable(true);
  notebook.set_show_tabs(true);
  notebook.add_css_class("scanner-tabs");

  // The scan-name overlay dims the scanner area until a name is given; the
  // tab bar itself uses the shared theme's notebook styling.
  let css = gtk::CssProvider::new();
  css.load_from_string(
    ".scan-name-overlay { background-color: alpha(var(--bg-main), 0.88); } \
     .scan-busy-overlay { background-color: alpha(var(--bg-main), 0.45); } \
     .scan-busy-card { background-color: alpha(var(--bg-secondary), 0.96); border-radius: 8px; padding: 14px 22px; box-shadow: 0 2px 12px alpha(#000, 0.35); } \
     .scan-busy-label { color: var(--fg-main); font-weight: 600; } \
     .scan-name-error { color: var(--danger); } \
     .scan-tab-add { min-width: 24px; min-height: 24px; margin-right: 10px; color: var(--fg-main); } \
     .scan-tab-add label { font-size: 16px; font-weight: 600; }",
  );
  if let Some(display) = gtk::gdk::Display::default() {
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
  }

  let counter: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
  let names: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
  // Registry of per-tab close handlers, used by "Close all".
  let tabs: Rc<RefCell<Vec<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(Vec::new()));

  let plus = gtk::Button::new();
  plus.set_child(Some(&gtk::Label::new(Some("+"))));
  plus.add_css_class("flat");
  plus.add_css_class("circular");
  plus.add_css_class("scan-tab-add");
  plus.set_valign(gtk::Align::Center);
  plus.set_tooltip_text(Some(&Strings::ScnTabAddTip.get()));
  let nb = notebook.clone();
  let aps_p = aps.clone();
  let entry_p = entry_s.clone();
  let mw = mwin.clone();
  let cnt = counter.clone();
  let nms = names.clone();
  let tbs = tabs.clone();
  plus.connect_clicked(move |_| {
    add_scan_panel(&nb, aps_p.clone(), entry_p.clone(), &mw, &cnt, &nms, &tbs);
  });

  // Close-all: closes every open tab (deleting its scan files) and opens one
  // fresh blank tab.
  let close_all = gtk::Button::new();
  close_all.set_child(Some(&gtk::Label::new(Some(&Strings::ScnBtnCloseAll.get()))));
  close_all.add_css_class("flat");
  close_all.add_css_class("scan-tab-add");
  close_all.set_valign(gtk::Align::Center);
  close_all.set_tooltip_text(Some(&Strings::ScnTipCloseAll.get()));
  let nb2 = notebook.clone();
  let aps2 = aps.clone();
  let entry2 = entry_s.clone();
  let mw2 = mwin.clone();
  let cnt2 = counter.clone();
  let nms2 = names.clone();
  let tbs2 = tabs.clone();
  close_all.connect_clicked(move |_| {
    let all = std::mem::take(&mut *tbs2.borrow_mut());
    if all.is_empty() {
      add_scan_panel(&nb2, aps2.clone(), entry2.clone(), &mw2, &cnt2, &nms2, &tbs2);
      return;
    }
    for c in all {
      c();
    }
  });
  notebook.set_action_widget(&close_all, gtk::PackType::End);
  notebook.set_action_widget(&plus, gtk::PackType::End);

  // A notebook with no pages hides its own tab bar -- including the "+" action
  // widget -- so an empty notebook could never get a tab again.  Open one blank
  // tab first; a successful restore replaces it below.
  add_scan_panel(&notebook, aps.clone(), entry_s.clone(), mwin, &counter, &names, &tabs);
  let placeholder = tabs.borrow().last().cloned();

  // Re-open the tabs that were open last time (setting "restore scanner tabs
  // on restart"). Because closing a tab deletes its scan files, the files that
  // exist are exactly the previously-open tabs.  The candidates are found and
  // validated off the UI thread and delivered through the bridge, so no scan
  // file can delay the window.
  if aps.read().set.restore_scanner_tabs {
    let (plan_s, plan_rx) = crossbeam::channel::unbounded::<(PathBuf, Vec<(PathBuf, ScanMeta)>)>();
    spawn(move || {
      let dir = scans_dir();
      let plan = restore_plan(&dir);
      let _ = plan_s.send((dir, plan));
    });
    let nb = notebook.clone();
    let aps_r = aps.clone();
    let entry_r = entry_s.clone();
    let mw = mwin.clone();
    let cnt = counter.clone();
    let nms = names.clone();
    let tbs = tabs.clone();
    kutility::gtk::bridge_channel(plan_rx, std::time::Duration::from_millis(50), move |chmsg| {
      let (dir, plan) = match chmsg {
        ChMsg::Data(msg) => msg,
        ChMsg::Closed => (scans_dir(), Vec::new()),
        ChMsg::Tick => return gtk::glib::ControlFlow::Continue,
      };
      let restored = plan.len();
      for (f, meta) in plan {
        add_scan_panel_restored(&nb, aps_r.clone(), entry_r.clone(), &mw, &cnt, &nms, &tbs, f, meta);
      }
      crate::log!("[restore] reopened {} scan tab(s) from {}", restored, dir.display());
      // The blank tab only kept the tab bar reachable while the plan was being
      // prepared.  Once the session is back it is a duplicate, so it goes away;
      // closing it cannot empty the notebook because a restored tab is present.
      if restored > 0 {
        if let Some(close) = placeholder.as_ref() {
          close();
        }
      }
      gtk::glib::ControlFlow::Break
    });
  }

  notebook.upcast::<gtk::Widget>()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rescan_gating_predicate() {
    let e = rescan_should_enable;
    // No process attached → never enabled, regardless of scan data.
    assert!(!e(false, false, false, false));
    assert!(!e(false, false, true, false));
    assert!(!e(false, true, true, false));
    assert!(!e(false, true, false, true));
    // Attached, but scan busy → disabled.
    assert!(!e(true, true, true, false));
    assert!(!e(true, true, false, true));
    // Attached, idle, no data and still in initial mode → disabled.
    assert!(!e(true, false, false, true));
    // Attached, idle, past the initial scan → enabled.
    assert!(e(true, false, false, false));
    // Attached, idle, restored tab (data present even though initial-mode) → enabled.
    assert!(e(true, false, true, true));
    assert!(e(true, false, true, false));
  }

  /// A notebook with no pages hides its whole tab bar, including the action
  /// widget that carries the "+" button, so a zero-page scanner cannot be
  /// recovered from the UI.  Building the scanner must therefore always leave
  /// at least one tab, even before any restore plan arrives.
  #[test]
  fn the_scanner_always_opens_with_a_tab() {
    use crate::ui::gtk::test_support::run_gtk;
    run_gtk(|| {
      let aps = Arc::new(RwLock::new(AppState::default()));
      aps.write().set.restore_scanner_tabs = false;
      let app = gtk::Application::new(None::<&str>, gtk::gio::ApplicationFlags::empty());
      let win = gtk::ApplicationWindow::new(&app);
      let ui = scanner_ui(aps, None, &win);
      let notebook = ui.downcast::<gtk::Notebook>().unwrap();
      assert_eq!(notebook.n_pages(), 1, "the tab bar must stay reachable");
    });
  }

  /// A throwaway directory for tests that touch scan files. It must never be
  /// the real [`scans_dir`]: that directory holds the user's live scan tabs, and
  /// a test that writes or deletes there takes their tabs away on the next
  /// restart.
  fn sandbox(tag: &str) -> PathBuf {
    let dir = scans_dir().join("tests").join(format!("{tag}_{}", unique_suffix()));
    std::fs::create_dir_all(&dir).expect("create scan test sandbox");
    dir
  }

  #[test]
  fn delete_all_scan_files_keeps_scroll_snapshot() {
    // Regression: `delete_all_scan_files` runs on every app quit (when scanner
    // tab restore is off) and must NOT delete the scroll snapshot, even though
    // scrolls.bin lives next to the scanner's scan files in the same dir.
    let dir = sandbox("delete_all");
    let write = |name: &str| {
      let p = dir.join(name);
      std::fs::write(&p, b"x").expect("write scan fixture");
      p
    };
    write("scrolls.bin");
    write("scrolls.bbl");
    write("scan_1.bin");
    write("scan_1.ron");
    // The shape a real saved tab has: named after the scan, not "scan_N".
    write("coordinates_6ae2fe7c1ddab.bin");
    write("coordinates_6ae2fe7c1ddab.ron");
    write("old_tab_6ae2fe7c1ddab.bin.bad");
    write("old_tab_6ae2fe7c1ddab.ron.bad");

    delete_all_scan_files_in(&dir);

    let leftovers: Vec<String> = std::fs::read_dir(&dir).map(|rd| rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default();
    // Scan files, named or not, are removed...
    assert!(!leftovers.iter().any(|n| n.starts_with("scan_1.") || n.starts_with("coordinates_")));
    // ...and so are quarantined leftovers...
    assert!(!leftovers.iter().any(|n| n.starts_with("old_tab_")));
    // ...but the scroll snapshot survives.
    assert!(leftovers.iter().any(|n| n == "scrolls.bin"));
    assert!(leftovers.iter().any(|n| n == "scrolls.bbl"));

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn scan_files_in_owns_what_counts_as_a_tab() {
    let dir = sandbox("scan_files");
    let write = |name: &str| {
      let p = dir.join(name);
      std::fs::write(&p, b"x").expect("write scan fixture");
      p
    };
    let a = write("coordinates_6ae2fe7c1ddab.bin");
    let b = write("health_6ae2fe7c1ddab.bin");
    write("coordinates_6ae2fe7c1ddab.ron");
    write("scrolls.bin");
    write("quarantined.bin.bad");
    std::fs::create_dir_all(dir.join("nested.bin")).expect("create nested dir");

    let found = scan_files_in(&dir);
    assert_eq!(found, vec![a, b], "only top-level scan .bin files are tabs");

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn quarantine_keeps_the_data_out_of_restore() {
    let dir = sandbox("quarantine");
    let bin = dir.join("coordinates_6ae2fe7c1ddab.bin");
    let ron = dir.join("coordinates_6ae2fe7c1ddab.ron");
    std::fs::write(&bin, b"scan data").expect("write scan fixture");
    std::fs::write(&ron, b"meta").expect("write meta fixture");

    let bad = quarantine_scan_files(&bin);

    assert_eq!(bad, dir.join("coordinates_6ae2fe7c1ddab.bin.bad"));
    assert!(bad.exists(), "the rejected data is kept, not deleted");
    assert!(!bin.exists());
    assert!(!ron.exists(), "the stale meta must not resurrect the tab");
    assert!(dir.join("coordinates_6ae2fe7c1ddab.ron.bad").exists());
    assert!(scan_files_in(&dir).is_empty(), "a quarantined file is not restored again");

    let _ = std::fs::remove_dir_all(&dir);
  }

  /// A scan hotkey names a comparison, so the name has to be translated into the
  /// dropdown row the scan handler reads — and the translation has to be a
  /// bijection onto the model's own rows, or a hotkey would silently run a
  /// different comparison than the one the user bound.
  ///
  /// Checked over all four models, because they number their rows independently
  /// and a row number means nothing without saying which model it belongs to.
  #[test]
  fn model_row_is_the_inverse_of_the_decoder() {
    for is_aob in [false, true] {
      for is_initial in [false, true] {
        let labels = model_labels(is_aob, is_initial);
        let rows = (0..labels.len() as u32).collect::<Vec<u32>>();
        for &row in &rows {
          let st = scan_type_from_label(labels[row as usize]);
          assert_eq!(scan_type_label(st), labels[row as usize], "a label must decode to a comparison that encodes back to it");
          assert_eq!(model_row(st, is_aob, is_initial), Some(row), "{st} round-trips through aob={is_aob} initial={is_initial}");
        }
        // Every row the model has is reachable, so nothing in the dropdown is
        // left unreachable by a hotkey, and no two comparisons collide.
        let back = rows.iter().map(|&r| model_row(scan_type_from_label(labels[r as usize]), is_aob, is_initial).unwrap()).collect::<Vec<_>>();
        let mut sorted = back.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, rows, "rows must be a permutation of the model's own on aob={is_aob} initial={is_initial}");
      }
    }
    // The models do not overlap where they must not: an unknown-initial-value
    // scan is a fresh scan only, and a byte-array panel's two comparisons are not
    // the numeric panel's first two.
    assert_eq!(model_row(ScanType::Unknown, false, false), None);
    assert_eq!(model_row(ScanType::Unknown, true, false), None);
    assert_eq!(model_row(ScanType::Unknown, false, true), Some(0));
    assert_eq!(model_row(ScanType::Changed, true, false), Some(0));
    assert_eq!(model_row(ScanType::Unchanged, true, false), Some(1));
  }

  /// A byte-array or string panel has no ordering, so a rescan offers only two
  /// comparisons, and a fresh scan only one.  Those refusals are what stop a
  /// hotkey from quietly running a different comparison than the one the user
  /// bound — on a numeric panel row 8 is `Increased`, and on a byte-array panel
  /// the same request has no row at all.
  #[test]
  fn aob_panels_reject_the_ordering_comparisons() {
    use strum::IntoEnumIterator;
    for st in ScanType::iter() {
      if st == ScanType::Unknown {
        // Initial-only, so it belongs to the fresh-scan model and not this one.
        assert_eq!(model_row(st, false, false), None);
        assert_eq!(model_row(st, true, false), None);
        assert_eq!(model_row(st, false, true), Some(0), "unknown initial value is a fresh scan");
        // ...but a byte-array panel cannot do it: there is no "unknown" to speak
        // of when the thing being looked for is a pattern, so a `new scan:
        // unknown initial value` hotkey is refused there rather than quietly
        // running the panel's one real comparison instead.
        assert_eq!(model_row(st, true, true), None, "a byte-array fresh scan is always an exact pattern");
        continue;
      }
      assert!(model_row(st, false, false).is_some(), "every numeric rescan comparison stays reachable: {st}");
      assert_eq!(model_row(st, true, false).is_some(), matches!(st, ScanType::Changed | ScanType::Unchanged), "{st} on a byte-array rescan");
    }
    // `Changed` and `Unchanged` are rows 0 and 1 here, not 8 and 9.
    assert_eq!(model_row(ScanType::Changed, true, false), Some(0));
    assert_eq!(model_row(ScanType::Unchanged, true, false), Some(1));
  }

  /// The overlay's pickers are built from these masks, so they have to say
  /// exactly what the panel's own dropdowns and comparisons say.  Pinned against
  /// the owners themselves -- `model_labels`, `ScanType::needs_value*`,
  /// `VType::SCANABLE` and the label/Display tables -- so a new comparison or
  /// value type cannot reach the panel and miss the overlay.
  #[test]
  fn the_overlay_masks_and_names_are_the_panels_own_tables() {
    use strum::IntoEnumIterator;

    let (needs_value, needs_value2) = operand_masks();
    for st in ScanType::iter() {
      let bit = id_bit(st.to_u32());
      assert_eq!(needs_value & bit != 0, st.needs_value(), "{st} operand requirement");
      assert_eq!(needs_value2 & bit != 0, st.needs_value2(), "{st} second operand requirement");
      assert!(st.to_u32() < OVERLAY_SCAN_ENUM_LEN as u32, "{st} has no name slot in the ABI");
    }

    for is_aob in [false, true] {
      for is_initial in [false, true] {
        let mask = comparison_mask(model_labels(is_aob, is_initial));
        for st in ScanType::iter() {
          let offered = model_row(st, is_aob, is_initial).is_some();
          assert_eq!(mask & id_bit(st.to_u32()) != 0, offered, "{st} on aob={is_aob} initial={is_initial}");
        }
      }
    }

    let (all, bytes) = vtype_masks();
    for &vt in VType::SCANABLE {
      let bit = id_bit(vt as u32);
      assert!(all & bit != 0, "{vt} is scanable but missing from the picker");
      assert_eq!(bytes & bit != 0, vt.is_byte_like(), "{vt} byte-like classification");
      assert!((vt as u32) < OVERLAY_SCAN_ENUM_LEN as u32, "{vt} has no name slot in the ABI");
    }
    assert_eq!(VType::SCANABLE.iter().map(ToString::to_string).collect::<Vec<_>>(), VType::list_scanable(), "the dropdown and the capability mask share one list");

    let (types, vtypes) = scan_names();
    assert_eq!(types.len(), OVERLAY_SCAN_ENUM_LEN);
    assert_eq!(vtypes.len(), OVERLAY_SCAN_ENUM_LEN);
    for id in 0..OVERLAY_SCAN_ENUM_LEN {
      assert_eq!(types[id], scan_type_label(ScanType::from_u32(id as u32)), "comparison name {id}");
      assert_eq!(vtypes[id], VType::from_repr(id).map(|vt| vt.to_string()).unwrap_or_default(), "value-type name {id}");
    }
  }

  /// A fresh scan may pick any scanable type; a rescan may only confirm the
  /// type its results already have, and `Script`/`None` are never scan types.
  #[test]
  fn a_hotkey_value_type_is_applied_only_where_the_scan_can_use_it() {
    assert_eq!(hotkey_vtype(true, None, VType::Bit32), Some(VType::Bit32), "no choice keeps the panel's");
    assert_eq!(hotkey_vtype(true, Some(VType::Float64), VType::Bit32), Some(VType::Float64));
    assert_eq!(hotkey_vtype(true, Some(VType::Script), VType::Bit32), None);
    assert_eq!(hotkey_vtype(true, Some(VType::None), VType::Bit32), None);
    assert_eq!(hotkey_vtype(false, None, VType::Bit32), Some(VType::Bit32));
    assert_eq!(hotkey_vtype(false, Some(VType::Bit32), VType::Bit32), Some(VType::Bit32));
    assert_eq!(hotkey_vtype(false, Some(VType::Bit64), VType::Bit32), None, "a rescan cannot reinterpret its results");
  }

  /// Reset belongs between scans: it needs results to return from, and it must
  /// never cancel a run that is already in flight.
  #[test]
  fn reset_runs_only_between_scans_and_only_with_results() {
    assert!(reset_allowed(false, false));
    assert!(!reset_allowed(true, false), "a running scan owns the button");
    assert!(!reset_allowed(false, true), "an initial panel has nothing to reset");
    assert!(!reset_allowed(true, true));
  }

  /// The float filter is shown for exactly the float types.  Every control the
  /// current settings do not consult is inert as well: the whole block for the
  /// one first scan that only snapshots, and the tolerance alone when the scan
  /// is decided by a class with no value to compare against.
  #[test]
  fn float_controls_state_table() {
    let shown = |class: bool, tolerance: bool, noise: bool| FloatControls { visible: true, class, tolerance, noise };
    let hidden = FloatControls { visible: false, class: false, tolerance: false, noise: false };
    let cases = [
      (VType::Bit8, true, ScanType::Equal, false, hidden),
      (VType::Bit32, true, ScanType::Equal, false, hidden),
      (VType::Str, true, ScanType::Equal, false, hidden),
      (VType::ByteArray, false, ScanType::Changed, false, hidden),
      (VType::Float32, true, ScanType::Equal, false, shown(true, true, true)),
      (VType::Float64, true, ScanType::Greater, false, shown(true, true, true)),
      (VType::Float32, true, ScanType::Unknown, false, shown(false, false, false)),
      (VType::Float64, true, ScanType::Unknown, false, shown(false, false, false)),
      (VType::Float32, false, ScanType::Unknown, false, shown(true, true, true)),
      (VType::Float32, false, ScanType::Changed, false, shown(true, true, true)),
      (VType::Float32, true, ScanType::Equal, true, shown(true, false, true)),
      (VType::Float64, false, ScanType::Equal, true, shown(true, false, true)),
    ];
    for (vt, is_initial, st, class_only, want) in cases {
      assert_eq!(float_controls_state(vt, is_initial, st, class_only), want, "{vt:?} initial={is_initial} {st:?} class_only={class_only}");
    }
  }

  #[test]
  fn a_tolerance_field_is_an_expression_and_empty_is_exact() {
    assert_eq!(parse_tolerance(""), Ok(0.0));
    assert_eq!(parse_tolerance("   "), Ok(0.0));
    assert_eq!(parse_tolerance(" 0.5 "), Ok(0.5));
    assert_eq!(parse_tolerance("1e-5"), Ok(1e-5));
    assert_eq!(parse_tolerance("5/1000"), Ok(0.005));
    assert_eq!(parse_tolerance("0.0025*2"), Ok(0.005));
    // A negative or non-finite tolerance is a mistake, not "exact".
    assert!(parse_tolerance("-1").is_err());
    assert!(parse_tolerance("NaN").is_err());
    assert!(parse_tolerance("inf").is_err());
    assert!(parse_tolerance("two").is_err());
  }

  #[test]
  fn the_filter_is_the_controls_and_nothing_else() {
    let f = value_filter_from_inputs(VType::Float32, ValueClass::Integral, "0.5", "1", "", "", false).unwrap();
    assert_eq!(f, ValueFilter::new(ValueClass::Integral, 0.5, 0.01));
    let f = value_filter_from_inputs(VType::Float64, ValueClass::Fractional, "", "", "", "", false).unwrap();
    assert_eq!(f, ValueFilter::new(ValueClass::Fractional, 0.0, 0.0));
    // The percentage field is a percentage: 5 means 5%, not 500%.
    let f = value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "5", "", "", false).unwrap();
    assert_eq!(f.tol_rel, 0.05);
    // A non-float scan ignores the controls entirely, even unparsable ones.
    assert_eq!(value_filter_from_inputs(VType::Bit32, ValueClass::Integral, "junk", "junk", "junk", "junk", true), Ok(ValueFilter::ANY));
    // ...but on a float the same text is an error rather than a silent zero.
    assert!(value_filter_from_inputs(VType::Float32, ValueClass::Any, "junk", "", "", "", false).is_err());
  }

  /// The noise gate is two optional bounds plus a flag, and an empty field is
  /// unbounded — the same "empty means off" contract the tolerance has, so an
  /// untouched row leaves the scan byte-identical to one without a filter.  A
  /// bound is a magnitude, so it has no sign: a negative entry is a typo, not a
  /// hidden way to switch the bound off.
  #[test]
  fn the_noise_window_is_optional_and_ordered() {
    let f = value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "1e-3", "2048", true).unwrap();
    assert_eq!(f.min_abs, 1e-3);
    assert_eq!(f.max_abs, 2048.0);
    assert!(f.finite_only);
    assert!(!f.has_tolerance(), "the window is not a tolerance");
    assert_eq!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "5/1000", "", false).unwrap().min_abs, 0.005);

    assert_eq!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "", "", false), Ok(ValueFilter::ANY));

    // A magnitude is a size, so a minus there is rejected rather than read as
    // "no bound".
    assert_eq!(parse_magnitude("1e12"), Ok(1e12));
    assert!(parse_magnitude("-1e9").is_err());
    assert!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "-1e9", "1e12", false).is_err());
    // A floor above the ceiling is a mistake, not an empty scan.
    assert!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "10", "1", false).is_err());
    // Non-finite text is not a bound.
    assert!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "", "inf", false).is_err());
    assert!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "NaN", "", false).is_err());
    // A non-float scan ignores the noise controls too.
    assert_eq!(value_filter_from_inputs(VType::Bit32, ValueClass::Any, "", "", "junk", "junk", true), Ok(ValueFilter::ANY));
  }

  /// A fresh float scan starts with the controls at rest: no tolerance, no
  /// window, only the finite gate.  Every default is an empty field, so what
  /// the user sees is exactly what the scan uses, and an `Increased` rescan
  /// shrinks on its own instead of keeping every value that stood still.
  #[test]
  fn the_float_fields_start_empty_and_gate_nothing() {
    for d in [DEFAULT_TOL_ABS, DEFAULT_TOL_REL, DEFAULT_MAG_MIN, DEFAULT_MAG_MAX] {
      assert_eq!(d, "", "every float default is an empty field");
    }
    let f = value_filter_from_inputs(VType::Float64, ValueClass::Any, DEFAULT_TOL_ABS, DEFAULT_TOL_REL, DEFAULT_MAG_MIN, DEFAULT_MAG_MAX, DEFAULT_FINITE).unwrap();
    assert_eq!(f, ValueFilter::new(ValueClass::Any, 0.0, 0.0).with_noise(0.0, 0.0, true));
    assert!(!f.has_tolerance(), "an untouched float scan is exact about movement");
    assert!(!f.is_exact(), "the finite flag still drops NaN and the infinities");
    assert_eq!((f.min_abs, f.max_abs), (0.0, 0.0), "no window is armed");
    assert!(f.finite_only);
    assert_eq!(parse_tolerance(DEFAULT_TOL_ABS), Ok(0.0));
    assert_eq!(parse_magnitude(DEFAULT_MAG_MAX), Ok(0.0));
    assert_eq!(value_filter_from_inputs(VType::Float64, ValueClass::Any, "", "", "", "", false), Ok(ValueFilter::ANY));
  }

  /// A copied float has to paste back as the same bits, so it keeps the exact
  /// round-trip text; every other type copies exactly what the row shows.
  #[test]
  fn copy_text_keeps_float_bits_and_matches_the_row_elsewhere() {
    let bits = 3.1e-44f32.to_ne_bytes();
    assert_eq!(format_value_hex_switch(VType::Float32, &bits, false), "3.100000e-44");
    assert_eq!(format_value_for_copy(VType::Float32, &bits, false), "3.1e-44");
    assert_eq!(format_value_for_copy(VType::Float32, &bits, false).parse::<f32>().unwrap(), 3.1e-44f32);
    assert_eq!(format_value_for_copy(VType::Float32, &bits, true), format_value_hex_switch(VType::Float32, &bits, true));
    let bits = 1234u32.to_ne_bytes();
    assert_eq!(format_value_for_copy(VType::Bit32, &bits, false), "1234");
    assert_eq!(format_value_for_copy(VType::Bit32, &bits, true), format_value_hex_switch(VType::Bit32, &bits, true));
  }

  #[test]
  fn a_tolerance_round_trips_through_its_field() {
    assert_eq!(format_field_number(0.0), "");
    for v in [0.5, 0.005, 1e-5, 1e6, 0.00125] {
      assert_eq!(parse_tolerance(&format_field_number(v)), Ok(v), "tolerance {v}");
    }
    // A restored field is text a user could have typed, not a raw float dump.
    assert_eq!(format_field_number(0.005), "0.005");
  }

  /// A bound reads back as a field the user can retype.  A stored bound at or
  /// below zero meant no bound, so it comes back as the empty field that spells
  /// the same thing now, and no restored scan carries a value the parser would
  /// reject.
  #[test]
  fn a_bound_round_trips_through_its_field() {
    assert_eq!(format_field_bound(0.0), "");
    assert_eq!(format_field_bound(-1e12), "", "an old signed bound meant no bound");
    assert_eq!(format_field_bound(-0.0), "");
    for v in [1e-4, 0.005, 2048.0, 1e10] {
      assert_eq!(parse_magnitude(&format_field_bound(v)), Ok(v), "bound {v}");
    }
    assert_eq!(format_field_bound(0.005), "0.005");
  }

  /// Following an unknown-value scan, the dropdown has no `Unknown` row to keep:
  /// the next pass is a change comparison.  Landing on `Equal` instead would ask
  /// for a value the snapshot scan never had.
  #[test]
  fn unknown_scan_defaults_the_next_comparison_to_changed() {
    use crate::ui::gtk::test_support::run_gtk;
    run_gtk(|| {
      let models = Models {
        init: gtk::StringList::new(INIT_LABELS),
        rescan: gtk::StringList::new(RESCAN_LABELS),
        aob_init: gtk::StringList::new(AOB_INIT_LABELS),
        aob_rescan: gtk::StringList::new(AOB_RESCAN_LABELS),
      };
      let dd = gtk::DropDown::builder().model(&models.init).selected(0).build();
      assert_eq!(scan_type_of(&dd), ScanType::Unknown);
      pick_scan_model(&dd, VType::Float32, false, &models);
      assert_eq!(scan_type_of(&dd), ScanType::Changed);
    });
  }

  /// The comparison is read from the row the dropdown is on, so `Increased`
  /// asks for one operand and only `Between` asks for a second.  The regression
  /// this pins: a restored tab installs the rescan model while the phase flag
  /// still says "initial", and decoding rescan row 4 (`Increased`) against the
  /// initial list turns it into `Between` -- the phantom second box.
  #[test]
  fn only_between_asks_for_a_second_operand() {
    use crate::ui::gtk::test_support::run_gtk;
    run_gtk(|| {
      let models = Models {
        init: gtk::StringList::new(INIT_LABELS),
        rescan: gtk::StringList::new(RESCAN_LABELS),
        aob_init: gtk::StringList::new(AOB_INIT_LABELS),
        aob_rescan: gtk::StringList::new(AOB_RESCAN_LABELS),
      };
      let type_dd = gtk::DropDown::builder().model(&models.rescan).selected(0).build();
      let vtype_dd = gtk::DropDown::builder().model(&gtk::StringList::new(&VType::list_scanable().iter().map(|s| s.as_str()).collect::<Vec<&str>>())).selected(VType::Bit32 as u32).build();
      let value = gtk::Entry::new();
      let value2 = gtk::Entry::new();

      type_dd.set_selected(model_row(ScanType::Increased, false, false).unwrap());
      sync_operand_fields(&type_dd, &vtype_dd, &value, &value2);
      assert!(!gtk::prelude::WidgetExt::is_visible(&value), "Increased compares against itself, not a value");
      assert!(!gtk::prelude::WidgetExt::is_visible(&value2), "Increased must not show a second operand");

      type_dd.set_selected(model_row(ScanType::IncreasedBy, false, false).unwrap());
      sync_operand_fields(&type_dd, &vtype_dd, &value, &value2);
      assert!(gtk::prelude::WidgetExt::is_visible(&value), "IncreasedBy takes the step to increase by");
      assert!(!gtk::prelude::WidgetExt::is_visible(&value2));

      type_dd.set_selected(model_row(ScanType::Between, false, false).unwrap());
      sync_operand_fields(&type_dd, &vtype_dd, &value, &value2);
      assert!(gtk::prelude::WidgetExt::is_visible(&value));
      assert!(gtk::prelude::WidgetExt::is_visible(&value2), "Between is the one comparison that takes two operands");
    });
  }

  #[test]
  fn a_fresh_scan_carries_the_filter() {
    let (prog, _) = crossbeam::channel::unbounded::<f64>();
    let (count, _) = crossbeam::channel::unbounded::<u64>();
    let filter = ValueFilter::new(ValueClass::Integral, 0.25, 0.01).with_noise(0.0, 1000.0, true);
    let scan = build_initial_scan(
      "t", "100", "", VType::Float32, ScanType::Equal, CompareMode::Default, None,
      false, false, false, false, Protection::empty(), Protection::empty(),
      Vec::new(), RangeSelection::default(), std::path::Path::new("/tmp/ms_scanner_filter.bin"),
      prog, count, Endian::Little, filter,
    );
    assert_eq!(scan.filter, filter);
    assert_eq!(scan.vt, VType::Float32);
    assert_eq!(scan.st, ScanType::Equal);
  }
}

#[cfg(test)]
mod busy_overlay_tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  fn overlay() -> (ScanBusyOverlay, gtk::ListBox) {
    let listbox = gtk::ListBox::new();
    let scale: Arc<RwLock<Option<gtk::Scrollbar>>> = Arc::new(RwLock::new(None));
    (ScanBusyOverlay::new(&listbox, scale), listbox)
  }

  /// The list belongs to the run while the overlay is up, and comes back with
  /// the overlay gone. Nothing else in the panel can restore it.
  #[test]
  fn the_overlay_owns_the_list_until_it_is_hidden() {
    run_gtk(|| {
      let (ui, listbox) = overlay();
      assert!(!ui.root.is_visible());

      ui.begin(false);
      assert!(ui.root.is_visible());
      assert!(!listbox.is_sensitive(), "the list is still interactive during a scan");
      assert_eq!(ui.label.text().as_str(), "Scanning memory · 0%");
      assert!(ui.bar.is_visible(), "a scan reports a percentage");
      assert!(!ui.spinner.is_visible());

      ui.progress(0.42);
      assert_eq!(ui.label.text().as_str(), "Scanning memory · 42%");
      assert_eq!(ui.bar.fraction(), 0.42);

      ui.hide();
      assert!(!ui.root.is_visible());
      assert!(listbox.is_sensitive(), "the list stayed locked after the overlay went away");
    });
  }

  /// A rescan says so, and a late progress tick cannot drag the overlay back
  /// from "loading results" — the run already left the comparing phase.
  #[test]
  fn loading_is_terminal_for_progress_ticks() {
    run_gtk(|| {
      let (ui, listbox) = overlay();
      ui.begin(true);
      assert_eq!(ui.label.text().as_str(), "Rescanning memory · 0%");

      ui.loading();
      assert_eq!(ui.label.text().as_str(), "Loading results…");
      assert!(ui.spinner.is_visible());
      assert!(!ui.bar.is_visible(), "loading has no known percentage");

      ui.progress(0.99);
      assert_eq!(ui.label.text().as_str(), "Loading results…");
      assert!(!listbox.is_sensitive());

      ui.done(1234);
      assert_eq!(ui.label.text().as_str(), "Scan complete · 1,234");
    });
  }

  /// Stop has to be acknowledged on the press itself, because the unwind is
  /// what used to look like a button that did nothing.
  #[test]
  fn stopping_and_stopped_are_distinguishable() {
    run_gtk(|| {
      let (ui, listbox) = overlay();
      ui.begin(true);
      ui.stopping();
      assert_eq!(ui.label.text().as_str(), "Stopping…");
      assert!(ui.spinner.is_visible());

      ui.stopped();
      assert_eq!(ui.label.text().as_str(), "Scan stopped");
      assert!(!listbox.is_sensitive(), "the list is still owned until the overlay hides");
    });
  }

  /// A result set that no run of this panel produced — a restored tab, or a
  /// re-attach — still gets its spinner while the rows are built, but must not
  /// be announced as a finished scan.
  #[test]
  fn a_loading_overlay_no_run_owns_releases_the_list_instead_of_announcing() {
    run_gtk(|| {
      let (ui, listbox) = overlay();
      ui.loading();
      assert!(ui.root.is_visible());
      assert!(!listbox.is_sensitive());

      ui.done(0x1_0000);
      assert!(!ui.root.is_visible(), "a restored tab reported a completed scan");
      assert!(listbox.is_sensitive(), "the list stayed locked after the restore");
    });
  }

  /// A failure keeps its reason on screen instead of hiding behind the list.
  #[test]
  fn failure_shows_the_reason() {
    run_gtk(|| {
      let (ui, _listbox) = overlay();
      ui.begin(false);
      ui.failed("Rescan error: scan file corrupt");
      assert_eq!(ui.label.text().as_str(), "Rescan error: scan file corrupt");
      assert!(ui.root.is_visible());
    });
  }
}

#[cfg(test)]
mod scan_row_tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  fn row(addr: u64, cur: u32) -> ScanRowObject {
    ScanRowObject::from_raw("0x1000", addr, false, VType::Bit32, false, cur.to_ne_bytes().to_vec(), cur.to_ne_bytes().to_vec(), cur.to_ne_bytes().to_vec(), true)
  }

  /// The glow compares the live bytes against *this row's* scan-time baseline.
  /// Rows are materialised per scroll window, so a baseline kept anywhere but on
  /// the row describes whichever row happened to sit at that index.
  #[test]
  fn a_row_glows_only_when_its_own_bytes_change() {
    run_gtk(|| {
      let a = row(0x1000, 1);
      let b = row(0x2000, 2);
      assert!(!a.changed());

      a.apply_live(VType::Bit32, &1u32.to_ne_bytes(), false);
      b.apply_live(VType::Bit32, &9u32.to_ne_bytes(), false);
      assert!(!a.changed(), "an unchanged row glowed");
      assert!(b.changed(), "a changed row did not glow");

      a.apply_live(VType::Bit32, &9u32.to_ne_bytes(), false);
      b.apply_live(VType::Bit32, &2u32.to_ne_bytes(), false);
      assert!(a.changed());
      assert!(!b.changed(), "the glow survived the value returning to its baseline");
    });
  }

  /// Hex is a rendering choice over the same bytes, so it re-renders without
  /// re-baselining: the glow and the value a row reports both stay put.
  #[test]
  fn reformat_renders_the_own_bytes_in_either_base() {
    run_gtk(|| {
      let r = row(0x1000, 0xDEAD_BEEF);
      assert_eq!(r.value().as_str(), 0xDEAD_BEEFu32.to_string());
      assert!(!r.changed());

      r.reformat(VType::Bit32, true);
      assert_eq!(r.value().as_str(), "0xDEADBEEF");
      assert_eq!(r.pre_value().as_str(), "0xDEADBEEF");
      assert_eq!(r.init_value().as_str(), "0xDEADBEEF");

      r.apply_live(VType::Bit32, &7u32.to_ne_bytes(), true);
      assert_eq!(r.value().as_str(), "0x00000007");
      assert!(r.changed());

      r.reformat(VType::Bit32, false);
      assert_eq!(r.value().as_str(), "7", "the live value was lost on a base switch");
      assert!(r.changed(), "a base switch reset the glow");
    });
  }

  /// A read that keeps failing says so; one that comes back restores the value
  /// and the comparison against the baseline.
  #[test]
  fn repeated_read_errors_settle_into_the_error_shown() {
    run_gtk(|| {
      let r = row(0x1000, 5);
      r.apply_read_error();
      assert_eq!(r.value().as_str(), "5", "a single miss blanked the row");

      r.apply_read_error();
      assert_eq!(r.value().as_str(), Strings::ErrRead.get());

      r.apply_live(VType::Bit32, &6u32.to_ne_bytes(), false);
      assert_eq!(r.value().as_str(), "6");
      assert!(r.changed());
    });
  }
}
