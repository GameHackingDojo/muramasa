//! Pointer scanning: build a pointer map, search it for chains to a value,
//! rescan the chains against the live target, and trace chains directly with
//! hardware watchpoints.
//!
//! The window owns presentation only.  Every decision about what a chain means
//! lives in `black_box::ptr`, and every added row goes through the scroll
//! list's own [`crate::ui::gtk::scroll::add_entry`] so the id, the snapshot and
//! the redraw stay in one place.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::AppState;
use crate::ui::gtk::notify;
use crate::ui::gtk::strings::Strings;
use black_box::ptr::{
  self, BuildOptions, BuildProgress, ChainSighting, DiscoverOptions, DiscoverReport, PointerMap, PointerPath, RegionFilter, RescanOptions, RescanReport, SearchOptions, SearchReport, SearchResult,
};
use black_box::{AddrDisplay, HostApi, ModuleInfo};
use gtk4::{self as gtk, prelude::*};
use kutility::gtk::ChMsg;
use kutility::MarginAll;
use parking_lot::RwLock;

/// Thousands separator for the counters this window reports.
fn thousands(n: u64) -> String {
  let digits = n.to_string();
  let mut out = String::with_capacity(digits.len() + digits.len() / 3);
  for (i, ch) in digits.chars().enumerate() {
    if i > 0 && (digits.len() - i) % 3 == 0 {
      out.push(',');
    }
    out.push(ch);
  }
  out
}

/// `0x…` or decimal, as the user typed it.
fn parse_u64(text: &str) -> Option<u64> {
  let t = text.trim();
  if t.is_empty() {
    return None;
  }
  if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
    u64::from_str_radix(h.trim(), 16).ok()
  } else {
    t.parse::<u64>().ok()
  }
}

/// An address as typed in a range box: `0x`-prefixed, decimal, or bare hex.
fn parse_addr(text: &str) -> Option<u64> {
  let t = text.trim();
  if t.is_empty() {
    return None;
  }
  parse_u64(t).or_else(|| u64::from_str_radix(t.trim_start_matches("0x").trim_start_matches("0X"), 16).ok())
}

/// The optional address window the build is restricted to.
///
/// Both ends are empty for "the whole target", and a half-filled pair is an
/// error rather than a silent unbounded build: a typo in one box would otherwise
/// cost a minute of walking the wrong thing.
fn range_window(from: &str, to: &str) -> Result<Option<(u64, u64)>, String> {
  let lo = parse_addr(from);
  let hi = parse_addr(to);
  match (lo, hi, from.trim().is_empty(), to.trim().is_empty()) {
    (None, None, true, true) => Ok(None),
    (Some(a), Some(b), _, _) if a < b => Ok(Some((a, b))),
    (Some(a), Some(b), _, _) => Err(format!("The range is empty: {a:#X} is not below {b:#X}.")),
    _ => Err("Give both ends of the range, or leave both boxes empty.".into()),
  }
}

/// A signed offset.  Hex needs its `0x` prefix, exactly as the engine's own
/// display spells it, so `10` is ten and `0x10` is sixteen.
fn parse_i32(text: &str) -> Option<i32> {
  let t = text.trim();
  if t.is_empty() {
    return None;
  }
  let (neg, rest) = match t.strip_prefix('-') {
    Some(r) => (true, r.trim()),
    None => (false, t),
  };
  let rest = rest.strip_prefix('+').unwrap_or(rest);
  let value = parse_u64(rest)?;
  let signed = if neg { -(value as i64) } else { value as i64 };
  i32::try_from(signed).ok()
}

/// What a job's answer looks like on the GTK side.
enum PtrMsg {
  Progress(BuildProgress),
  Built(Box<PointerMap>),
  Searched(Box<SearchReport>, u64),
  Rescanned(Box<RescanReport>, Vec<SearchResult>),
  Discovered(Box<DiscoverReport>, u64, black_box::HwCondition),
  MapSaved(String),
  MapLoaded(Box<PointerMap>),
  Failed(String),
}

/// The window's share of the session: what it has built and what it found.
#[derive(Default)]
struct Panel {
  map: Option<Arc<PointerMap>>,
  results: Vec<SearchResult>,
  discover: Option<DiscoverReport>,
  cancel: Option<Arc<AtomicBool>>,
}

/// The buttons whose availability follows whether a job is in flight.
#[derive(Clone)]
struct Buttons {
  build: gtk::Button,
  search: gtk::Button,
  rescan: gtk::Button,
  discover: gtk::Button,
  save: gtk::Button,
  load: gtk::Button,
  cancel: gtk::Button,
}

impl Buttons {
  fn running(&self, cancellable: bool) {
    for b in [&self.build, &self.search, &self.rescan, &self.discover, &self.save, &self.load] {
      b.set_sensitive(false);
    }
    self.cancel.set_sensitive(cancellable);
  }

  fn idle(&self) {
    for b in [&self.build, &self.search, &self.rescan, &self.discover, &self.save, &self.load] {
      b.set_sensitive(true);
    }
    self.cancel.set_sensitive(false);
  }
}

fn clear_children(listbox: &gtk::ListBox) {
  while let Some(child) = listbox.first_child() {
    listbox.remove(&child);
  }
}

/// The address spelling the disassembler uses, read once per render so the
/// module table is not re-enumerated for every sighting.
struct AddrView {
  fallback: AddrDisplay,
  mods: Vec<(String, u64, usize)>,
  syms: Vec<(String, u64)>,
}

impl AddrView {
  fn new(aps: &Arc<RwLock<AppState>>) -> Self {
    let a = aps.read();
    let fallback = a.set.addr_display_fallback;
    let syms = a.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
    let mods: Vec<(String, u64, usize)> = a
      .proc_info
      .as_ref()
      .and_then(|pi| ModuleInfo::modules(pi.proc).ok())
      .map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect())
      .unwrap_or_default();
    Self { fallback, mods, syms }
  }

  fn fmt(&self, addr: u64) -> String {
    black_box::resolve_addr_display(addr, AddrDisplay::Module, &self.mods, &self.syms, &self.syms, self.fallback)
  }
}

fn sighting_proof_line(s: &ChainSighting, view: &AddrView, culprit: u64) -> String {
  if culprit == s.rip {
    format!("culprit {} ({culprit:#X}) watched {:#X} (trap RIP unchanged)", view.fmt(culprit), s.watched)
  } else {
    format!("culprit {} ({culprit:#X}) watched {:#X}; trap RIP {} ({:#X})", view.fmt(culprit), s.watched, view.fmt(s.rip), s.rip)
  }
}

fn show_sighting_in_disasm(addr: u64, win: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  match crate::ui::gtk::scroll::JUMP_CHANNEL.lock().unwrap().as_ref() {
    Some(sender) => {
      let _ = sender.send((addr, "disasm".to_string()));
    }
    None => notify::notify(win, aps, kutility::UIMessage::new("Pointer Scan", "The disassembler is not open.")),
  }
}

fn discover_detail(report: &DiscoverReport, target: u64, culprits: &[u64], view: &AddrView, index: usize) -> String {
  let mut out = String::new();
  out.push_str(&format!("watching {} ({target:#X})\n\n", view.fmt(target)));
  if let Some(s) = report.sightings.get(index) {
    let culprit = culprits.get(index).copied().unwrap_or_else(|| s.instruction.unwrap_or(s.rip));
    out.push_str(&format!("{}\n  {}\n\n", sighting_proof_line(s, view, culprit), s.outcome));
  }
  for (i, step) in report.steps.iter().enumerate() {
    out.push_str(&format!(
      "#{} slot {:#X} holds {:#X}, +{:#X} reaches the next level down (access at {:#X})\n",
      i + 1,
      step.slot,
      step.value,
      step.offset,
      step.access_at
    ));
  }
  for note in &report.notes {
    out.push_str(&format!("note: {note}\n"));
  }
  if let Some(path) = &report.path {
    out.push_str(&format!("\nchain: {}\n", path.display()));
  }
  out
}

fn route_summary(s: &ChainSighting, culprit: u64, view: &AddrView, target: u64) -> String {
  format!("watching {} ({target:#X}) — {}\n  {}", view.fmt(target), sighting_proof_line(s, view, culprit), s.outcome)
}

fn fill_routes(
  listbox: &gtk::ListBox,
  addrs: &Rc<RefCell<Vec<u64>>>,
  selected: &Rc<RefCell<Option<u64>>>,
  lbl: &gtk::Label,
  report: &DiscoverReport,
  view: &AddrView,
  culprits: &[u64],
  target: u64,
) {
  *selected.borrow_mut() = None;
  lbl.set_text(if report.sightings.is_empty() {
    "No routes found yet."
  } else {
    "Routes — click the arrow to expand, double-click a row to add its chain to the scroll list"
  });
  clear_children(listbox);
  *addrs.borrow_mut() = culprits.to_vec();
  for (i, s) in report.sightings.iter().enumerate() {
    let culprit = culprits.get(i).copied().unwrap_or_else(|| s.instruction.unwrap_or(s.rip));
    let row = gtk::ListBoxRow::new();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 3);
    body.set_margin_all(4);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let toggle = gtk::Button::with_label("▶");
    toggle.set_can_focus(false);
    toggle.set_tooltip_text(Some("Show route details"));
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
    let head = gtk::Label::new(Some(&route_summary(s, culprit, view, target)));
    head.set_xalign(0.0);
    head.set_wrap(true);
    head.set_selectable(false);
    head.set_can_focus(false);
    head.add_css_class("ed-mono");
    texts.append(&head);
    header.append(&toggle);
    header.append(&texts);
    let detail = gtk::Label::new(Some(&discover_detail(report, target, culprits, view, i)));
    detail.set_xalign(0.0);
    detail.set_wrap(true);
    detail.set_selectable(false);
    detail.set_can_focus(false);
    detail.add_css_class("ed-mono");
    detail.add_css_class("dim-label");
    detail.set_visible(false);
    body.append(&header);
    body.append(&detail);
    row.set_child(Some(&body));
    {
      let detail_c = detail.clone();
      let toggle_c = toggle.clone();
      toggle.connect_clicked(move |_| {
        let shown = !detail_c.is_visible();
        detail_c.set_visible(shown);
        toggle_c.set_label(if shown { "▼" } else { "▶" });
        toggle_c.set_tooltip_text(Some(if shown { "Hide route details" } else { "Show route details" }));
      });
    }
    listbox.append(&row);
  }
}

fn fill_results(listbox: &gtk::ListBox, results: &[SearchResult]) {
  clear_children(listbox);
  for r in results {
    let row = gtk::ListBoxRow::new();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.set_margin_all(4);
    let chain = gtk::Label::new(Some(&r.path.display()));
    chain.set_xalign(0.0);
    chain.set_hexpand(true);
    chain.set_selectable(true);
    chain.add_css_class("ed-mono");
    let meta = gtk::Label::new(Some(&format!(
      "{} hop{} · {} · points at {:#X}",
      r.path.depth(),
      if r.path.depth() == 1 { "" } else { "s" },
      if r.path.is_stable() { "static" } else { "this session" },
      r.target
    )));
    meta.add_css_class("dim-label");
    line.append(&chain);
    line.append(&meta);
    row.set_child(Some(&line));
    listbox.append(&row);
  }
}

/// The chain in the one form the scroll list evaluates.
fn path_address(path: &PointerPath) -> Option<String> {
  match &path.base {
    ptr::PathBase::Module { name, offset } => Some(format!("{name}+{offset:#X}")),
    ptr::PathBase::Absolute(addr) => Some(format!("{addr:#X}")),
  }
}

/// Turn a chain into a scroll-list row, or say why it cannot be one.
///
/// The list stores offsets as unsigned, so a negative hop is refused here with
/// the reason rather than being wrapped into a chain that points at a different
/// place.  A path with no offsets is the slot itself, which the list has no
/// spelling for: a pointer row with an empty offset list reads the base.
fn path_to_draft(path: &PointerPath, bitness: u32) -> Result<crate::ui::gtk::scroll::EntryDraft, String> {
  if path.offsets.is_empty() {
    return Err("this chain has no offsets; the value is the root slot itself".into());
  }
  if let Some(off) = path.offsets.iter().find(|o| **o < 0) {
    return Err(format!(
      "the chain uses a negative offset ({off:#X}); the scroll list stores offsets unsigned and cannot express it"
    ));
  }
  let address = path_address(path).ok_or_else(|| "this chain has no address".to_string())?;
  let offsets = path.offsets.iter().map(|o| *o as u64).collect();
  Ok(crate::ui::gtk::scroll::EntryDraft {
    name: path.display(),
    typ: if bitness == 32 { black_box::VType::Bit32 } else { black_box::VType::Bit64 },
    address: Some(address),
    value: None,
    pointer: true,
    offsets,
  })
}

fn add_to_scroll_list(mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, path: &PointerPath, bitness: u32) {
  match path_to_draft(path, bitness) {
    Ok(draft) => {
      let name = draft.name.clone();
      match crate::ui::gtk::scroll::add_entry(draft) {
        Ok(()) => notify::notify(mwin, aps, kutility::UIMessage::new("Pointer Scan", format!("Added {name} to the scroll list."))),
        Err(e) => notify::notify(mwin, aps, kutility::UIMessage::new("Pointer Scan", e)),
      }
    }
    Err(e) => notify::notify(mwin, aps, kutility::UIMessage::new("Pointer Scan", format!("Not added: {e}"))),
  }
}

fn add_discovered_path(mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, panel: &Rc<RefCell<Panel>>) {
  let path = panel.borrow().discover.as_ref().and_then(|r| r.path.clone());
  match path {
    Some(path) => {
      let bitness = aps.read().bitness;
      add_to_scroll_list(mwin, aps, &path, bitness);
    }
    None => notify::notify(mwin, aps, kutility::UIMessage::new("Pointer Scan", "Discovery has not found a chain yet.")),
  }
}

/// The attachment facts one action needs, read once on the GTK thread.
struct Session {
  proc: black_box::Process,
  bitness: u32,
  handle: Option<black_box::DbgHandle>,
  paused: bool,
}

fn session(aps: &Arc<RwLock<AppState>>) -> Option<Session> {
  let a = aps.read();
  let proc = a.proc_info.as_ref().map(|p| p.proc)?;
  Some(Session { proc, bitness: a.bitness, handle: a.dbg_handle.clone(), paused: a.process_status.load(Ordering::Relaxed) == crate::PS_PAUSED })
}

fn no_process(mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  notify::notify(mwin, aps, kutility::UIMessage::new("Pointer Scan", "No process attached."));
}

/// Pause for a build when asked, reporting whether *we* paused it.
fn pause_for_build(aps: &Arc<RwLock<AppState>>) -> bool {
  if aps.read().process_status.load(Ordering::Relaxed) == crate::PS_PAUSED {
    crate::log!("[ptr] pause requested but the process is already paused; not resuming afterwards");
    return false;
  }
  let Some(h) = aps.read().dbg_handle.clone() else {
    crate::log!("[ptr] pause requested but no debugger handle attached");
    return false;
  };
  match h.pause() {
    Ok(()) => {
      crate::log!("[ptr] process paused for the pointer-map build");
      aps.read().process_status.store(crate::PS_PAUSED, Ordering::Relaxed);
      true
    }
    Err(e) => {
      crate::log!("[ptr] pause failed: {e}");
      false
    }
  }
}

fn resume_after_build(aps: &Arc<RwLock<AppState>>) {
  let Some(h) = aps.read().dbg_handle.clone() else {
    crate::log!("[ptr] the debugger handle is gone; the target was not resumed by the build");
    return;
  };
  match h.resume() {
    Ok(()) => {
      crate::log!("[ptr] process resumed after the pointer-map build");
      aps.read().process_status.store(crate::PS_RUNNING, Ordering::Relaxed);
    }
    Err(e) => crate::log!("[ptr] resume after build failed: {e}"),
  }
}

fn label(text: &str) -> gtk::Label {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l
}

fn frame(title: &str) -> (gtk::Frame, gtk::Box) {
  let f = gtk::Frame::new(Some(title));
  let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
  b.set_margin_all(8);
  f.set_child(Some(&b));
  (f, b)
}

fn check(text: &str, active: bool) -> gtk::CheckButton {
  let c = gtk::CheckButton::with_label(text);
  c.set_active(active);
  c
}

fn spin(min: f64, max: f64, step: f64, value: f64) -> gtk::SpinButton {
  gtk::SpinButton::with_range(min, max, step).tap(|s| s.set_value(value))
}

trait Tap: Sized {
  fn tap(self, f: impl FnOnce(&Self)) -> Self {
    f(&self);
    self
  }
}
impl<T> Tap for T {}

pub fn open_ptrscan_for_address(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>, addr: u64) {
  ptrscan_window(mwin, aps, Some(addr));
}

pub fn ptrscan_window(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>, prefill: Option<u64>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::PointerScan) { return; }

  let consts = crate::CONSTS.clone();
  let prefilled = prefill.map(|addr| AddrView::new(&aps).fmt(addr));

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mwin)
    .modal(false)
    .resizable(true)
    .title("Pointer Scan")
    .default_width(1170)
    .default_height(820)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::PointerScan, &win);
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let (tx, rx) = crossbeam::channel::unbounded::<PtrMsg>();
  let panel = Rc::new(RefCell::new(Panel::default()));
  let status_text = match &prefilled {
    Some(s) => format!("Watching {s} — press Discover to trace accesses."),
    None => "Build a pointer map, then search it for chains to an address.".to_string(),
  };
  let status = label(&status_text);
  let progress = gtk::ProgressBar::new();
  progress.set_show_text(false);

  // ── Pointer map ─────────────────────────────────────────
  let (map_frame, map_box) = frame("Pointer map");
  let map_grid = gtk::Grid::new();
  map_grid.set_column_spacing(12);
  map_grid.set_row_spacing(6);
  map_box.append(&map_grid);

  let pause_cb = check("Pause the target during the build", false);
  let writable_cb = check("Writable regions only", false);
  let images_cb = check("Include image regions", true);
  let system_cb = check("Include system images", false);
  let resident_cb = check("Resident pages only", true);
  let align_lbl = label("Slot alignment (0 = pointer size)");
  let align_spin = spin(0.0, 64.0, 1.0, 0.0);
  align_spin.set_tooltip_text(Some("1 scans every byte offset; the pointer width is the natural alignment"));
  let edges_lbl = label("Edge ceiling (millions, 0 = none)");
  let edges_spin = spin(0.0, 500.0, 1.0, 20.0);
  let range_from = gtk::Entry::new();
  range_from.set_placeholder_text(Some("start"));
  range_from.set_width_chars(14);
  let range_to = gtk::Entry::new();
  range_to.set_placeholder_text(Some("end"));
  range_to.set_width_chars(14);

  let build_btn = gtk::Button::with_label("Build Map");
  let save_btn = gtk::Button::with_label("Save Map…");
  let load_btn = gtk::Button::with_label("Load Map…");
  let cancel_btn = gtk::Button::with_label("Cancel");
  cancel_btn.set_sensitive(false);

  map_grid.attach(&pause_cb, 0, 0, 2, 1);
  map_grid.attach(&writable_cb, 2, 0, 1, 1);
  map_grid.attach(&images_cb, 3, 0, 1, 1);
  map_grid.attach(&system_cb, 0, 1, 1, 1);
  map_grid.attach(&resident_cb, 1, 1, 1, 1);
  map_grid.attach(&align_lbl, 2, 1, 1, 1);
  map_grid.attach(&align_spin, 3, 1, 1, 1);
  map_grid.attach(&edges_lbl, 0, 2, 2, 1);
  map_grid.attach(&edges_spin, 2, 2, 1, 1);
  map_grid.attach(&label("Range (hex, empty = all)"), 0, 3, 1, 1);
  map_grid.attach(&range_from, 1, 3, 1, 1);
  map_grid.attach(&range_to, 2, 3, 1, 1);
  let map_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  map_actions.append(&build_btn);
  map_actions.append(&save_btn);
  map_actions.append(&load_btn);
  map_actions.append(&cancel_btn);
  map_grid.attach(&map_actions, 0, 4, 4, 1);
  map_box.append(&progress);
  map_box.append(&status);

  // ── Search ──────────────────────────────────────────────
  let (search_frame, search_box) = frame("Search for chains");
  let search_grid = gtk::Grid::new();
  search_grid.set_column_spacing(12);
  search_grid.set_row_spacing(6);
  search_box.append(&search_grid);

  let target_entry = gtk::Entry::new();
  target_entry.set_placeholder_text(Some("address or expression, e.g. game.exe+0x1234 or [[game.exe+0x1234]+0x10]"));
  target_entry.set_hexpand(true);
  let search_btn = gtk::Button::with_label("Search");
  search_grid.attach(&label("Address"), 0, 0, 1, 1);
  search_grid.attach(&target_entry, 1, 0, 6, 1);
  search_grid.attach(&search_btn, 7, 0, 1, 1);

  let depth_lbl = label("Max depth");
  let depth_spin = spin(1.0, 64.0, 1.0, 7.0);
  let offset_lbl = label("Max offset");
  let offset_entry = gtk::Entry::new();
  offset_entry.set_text("0x1000");
  offset_entry.set_width_chars(10);
  let negative_cb = check("Allow negative offsets", false);
  let static_cb = check("Static paths only", false);
  let stacks_cb = check("Treat stacks as static", false);
  let loops_cb = check("Never revisit a slot", true);
  let end_lbl = label("Must end with offset");
  let end_entry = gtk::Entry::new();
  end_entry.set_width_chars(10);
  end_entry.set_placeholder_text(Some("optional"));
  let dev_lbl = label("± deviation");
  let dev_entry = gtk::Entry::new();
  dev_entry.set_width_chars(8);
  dev_entry.set_placeholder_text(Some("optional"));
  let maxres_lbl = label("Max results");
  let maxres_spin = spin(100.0, 1_000_000.0, 100.0, 10_000.0);

  search_grid.attach(&depth_lbl, 0, 1, 1, 1);
  search_grid.attach(&depth_spin, 1, 1, 1, 1);
  search_grid.attach(&offset_lbl, 2, 1, 1, 1);
  search_grid.attach(&offset_entry, 3, 1, 1, 1);
  search_grid.attach(&maxres_lbl, 4, 1, 1, 1);
  search_grid.attach(&maxres_spin, 5, 1, 1, 1);
  search_grid.attach(&negative_cb, 6, 1, 1, 1);
  search_grid.attach(&static_cb, 0, 2, 1, 1);
  search_grid.attach(&stacks_cb, 1, 2, 1, 1);
  search_grid.attach(&loops_cb, 2, 2, 1, 1);
  search_grid.attach(&end_lbl, 4, 2, 1, 1);
  search_grid.attach(&end_entry, 5, 2, 1, 1);
  search_grid.attach(&dev_lbl, 6, 2, 1, 1);
  search_grid.attach(&dev_entry, 7, 2, 1, 1);

  // ── Results ─────────────────────────────────────────────
  let (results_frame, results_box) = frame("Chains");
  let results_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let count_lbl = label("No chains yet.");
  count_lbl.set_hexpand(true);
  let copy_btn = gtk::Button::with_label("Copy");
  let add_btn = gtk::Button::with_label("Add to Scroll List");
  let rescan_btn = gtk::Button::with_label("Rescan");
  let clear_btn = gtk::Button::with_label("Clear");
  results_header.append(&count_lbl);
  results_header.append(&copy_btn);
  results_header.append(&add_btn);
  results_header.append(&rescan_btn);
  results_header.append(&clear_btn);
  results_box.append(&results_header);
  let results_list = gtk::ListBox::new();
  results_list.set_selection_mode(gtk::SelectionMode::Single);
  let results_scroll = gtk::ScrolledWindow::new();
  results_scroll.set_child(Some(&results_list));
  results_scroll.set_vexpand(true);
  results_scroll.set_min_content_height(180);
  results_box.append(&results_scroll);

  let scan_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  scan_page.set_margin_all(consts.margin);
  scan_page.append(&map_frame);
  scan_page.append(&search_frame);
  scan_page.append(&results_frame);
  let scan_scroll = gtk::ScrolledWindow::new();
  scan_scroll.set_child(Some(&scan_page));
  scan_scroll.set_vexpand(true);

  // ── Discover (watchpoint-driven) ────────────────────────
  let (disc_frame, disc_box) = frame("Trace a value with hardware watchpoints");
  let disc_grid = gtk::Grid::new();
  disc_grid.set_column_spacing(12);
  disc_grid.set_row_spacing(6);
  disc_box.append(&disc_grid);

  let disc_entry = gtk::Entry::new();
  if let Some(s) = &prefilled {
    disc_entry.set_text(s);
  }
  disc_entry.set_placeholder_text(Some("address the target accesses, e.g. game.exe+0x5678"));
  disc_entry.set_hexpand(true);
  let disc_btn = gtk::Button::with_label("Discover");
  disc_grid.attach(&label("Address"), 0, 0, 1, 1);
  disc_grid.attach(&disc_entry, 1, 0, 6, 1);
  disc_grid.attach(&disc_btn, 7, 0, 1, 1);

  let ddepth_spin = spin(1.0, 64.0, 1.0, 7.0);
  let branch_spin = spin(1.0, 64.0, 1.0, 8.0);
  let doffset_entry = gtk::Entry::new();
  doffset_entry.set_text("0x1000");
  doffset_entry.set_width_chars(10);
  let dalign_spin = spin(0.0, 64.0, 1.0, 0.0);
  dalign_spin.set_tooltip_text(Some("0 scans at the pointer width; 1 tries every byte"));
  let timeout_spin = spin(1.0, 120.0, 1.0, 5.0);
  let dstacks_cb = check("Treat stacks as static", false);
  let cond_labels = [Strings::DbgBPTypeHWRd.get(), Strings::DbgBPTypeHWWr.get()];
  let cond_dd = gtk::DropDown::builder()
    .model(&gtk::StringList::new(&[cond_labels[0].as_str(), cond_labels[1].as_str()]))
    .selected(0)
    .build();
  cond_dd.set_tooltip_text(Some(&format!("{} is a single x86 access trap: ordinary reads fire immediately. {} waits for a store, which may never happen inside the timeout.", cond_labels[0], cond_labels[1])));
  disc_grid.attach(&label("Max depth"), 0, 1, 1, 1);
  disc_grid.attach(&ddepth_spin, 1, 1, 1, 1);
  disc_grid.attach(&label("Branches/hop"), 2, 1, 1, 1);
  disc_grid.attach(&branch_spin, 3, 1, 1, 1);
  disc_grid.attach(&label("Max offset"), 4, 1, 1, 1);
  disc_grid.attach(&doffset_entry, 5, 1, 1, 1);
  disc_grid.attach(&label("Alignment (0 = pointer size)"), 6, 1, 1, 1);
  disc_grid.attach(&dalign_spin, 7, 1, 1, 1);
  disc_grid.attach(&label("Hit timeout (s)"), 0, 2, 1, 1);
  disc_grid.attach(&timeout_spin, 1, 2, 1, 1);
  disc_grid.attach(&label("Watch"), 2, 2, 1, 1);
  disc_grid.attach(&cond_dd, 3, 2, 2, 1);
  disc_grid.attach(&dstacks_cb, 5, 2, 2, 1);

  let (steps_frame, steps_box) = frame("Discovered routes");
  let sighting_lbl = label("No routes found yet.");
  let sighting_list = gtk::ListBox::new();
  sighting_list.set_selection_mode(gtk::SelectionMode::Single);
  sighting_list.set_activate_on_single_click(false);
  let sighting_scroll = gtk::ScrolledWindow::new();
  sighting_scroll.set_child(Some(&sighting_list));
  sighting_scroll.set_vexpand(true);
  sighting_scroll.set_min_content_height(220);
  steps_box.append(&sighting_lbl);
  steps_box.append(&sighting_scroll);
  let sighting_addrs: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
  let selected_sighting: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));

  let disc_action_group = gtk::gio::SimpleActionGroup::new();
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let act = gtk::gio::SimpleAction::new("copy-path", None);
    act.connect_activate(move |_, _| {
      let text = panel_c.borrow().discover.as_ref().and_then(|r| r.path.as_ref()).map(|p| p.display());
      match text {
        Some(text) => {
          kutility::GTKutility::copy_text(text.clone());
          notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Copied", notify::copy_preview(&text)));
        }
        None => notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Discovery has not found a chain yet.")),
      }
    });
    disc_action_group.add_action(&act);
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let act = gtk::gio::SimpleAction::new("add-path", None);
    act.connect_activate(move |_, _| {
      add_discovered_path(&win_c, &aps_c, &panel_c);
    });
    disc_action_group.add_action(&act);
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let selected_c = selected_sighting.clone();
    let act = gtk::gio::SimpleAction::new("show-disasm", None);
    act.connect_activate(move |_, _| {
      let Some(addr) = *selected_c.borrow() else {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Select a watchpoint sighting first."));
        return;
      };
      show_sighting_in_disasm(addr, &win_c, &aps_c);
    });
    disc_action_group.add_action(&act);
  }
  sighting_list.insert_action_group("disc", Some(&disc_action_group));

  let disc_menu = gtk::gio::Menu::new();
  disc_menu.append(Some("Copy Path"), Some("disc.copy-path"));
  disc_menu.append(Some("Add to Scroll List"), Some("disc.add-path"));
  disc_menu.append(Some("Show in Disasm"), Some("disc.show-disasm"));
  let disc_popover = gtk::PopoverMenu::from_model(Some(&disc_menu));
  disc_popover.set_parent(&sighting_list);

  {
    let addrs_c = sighting_addrs.clone();
    let sel_c = selected_sighting.clone();
    let list_c = sighting_list.clone();
    let popover_c = disc_popover.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    gesture.connect_released(move |_, _, x, y| {
      let Some(row) = list_c.row_at_y(y as i32) else { return };
      list_c.select_row(Some(&row));
      *sel_c.borrow_mut() = addrs_c.borrow().get(row.index() as usize).copied();
      popover_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
      popover_c.popup();
    });
    sighting_list.add_controller(gesture);
  }

  {
    let addrs_c = sighting_addrs.clone();
    let sel_c = selected_sighting.clone();
    sighting_list.connect_selected_rows_changed(move |list| {
      let addr = list.selected_row().and_then(|r| addrs_c.borrow().get(r.index() as usize).copied());
      *sel_c.borrow_mut() = addr;
    });
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    sighting_list.connect_row_activated(move |_, _| {
      add_discovered_path(&win_c, &aps_c, &panel_c);
    });
  }

  let disc_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  disc_page.set_margin_all(consts.margin);
  disc_page.append(&disc_frame);
  disc_page.append(&steps_frame);
  let disc_scroll = gtk::ScrolledWindow::new();
  disc_scroll.set_child(Some(&disc_page));
  disc_scroll.set_vexpand(true);

  let notebook = gtk::Notebook::new();
  notebook.set_vexpand(true);
  notebook.append_page(&disc_scroll, Some(&label("Discover")));
  notebook.append_page(&scan_scroll, Some(&label("Scan")));
  if prefill.is_some() {
    notebook.set_current_page(Some(0));
  }
  win.set_child(Some(&notebook));

  let buttons = Buttons {
    build: build_btn.clone(),
    search: search_btn.clone(),
    rescan: rescan_btn.clone(),
    discover: disc_btn.clone(),
    save: save_btn.clone(),
    load: load_btn.clone(),
    cancel: cancel_btn.clone(),
  };

  // ── Build ───────────────────────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let progress_c = progress.clone();
    let buttons_c = buttons.clone();
    let pause_c = pause_cb.clone();
    let writable_c = writable_cb.clone();
    let images_c = images_cb.clone();
    let system_c = system_cb.clone();
    let resident_c = resident_cb.clone();
    let align_c = align_spin.clone();
    let edges_c = edges_spin.clone();
    let range_from_c = range_from.clone();
    let range_to_c = range_to.clone();
    build_btn.connect_clicked(move |_| {
      let Some(sess) = session(&aps_c) else {
        no_process(&win_c, &aps_c);
        return;
      };
      let window = match range_window(&range_from_c.text(), &range_to_c.text()) {
        Ok(w) => w,
        Err(e) => {
          notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", e));
          return;
        }
      };
      let mut opts = BuildOptions::for_bitness(sess.bitness);
      if align_c.value() >= 1.0 {
        opts.alignment = align_c.value() as u64;
      }
      let millions = edges_c.value() as u64;
      opts.max_edges = if millions == 0 { 0 } else { millions.saturating_mul(1_000_000) };
      opts.filter = RegionFilter {
        writable_only: writable_c.is_active(),
        include_images: images_c.is_active(),
        include_system_images: system_c.is_active(),
        window,
        resident_only: resident_c.is_active(),
      };
      opts.paused = pause_c.is_active();
      opts.threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

      let cancel = Arc::new(AtomicBool::new(false));
      panel_c.borrow_mut().cancel = Some(cancel.clone());
      buttons_c.running(true);
      status_c.set_text("Building the pointer map…");
      progress_c.set_fraction(0.0);

      let proc = sess.proc;
      let pause_wanted = opts.paused;
      let aps_t = aps_c.clone();
      let tx_t = tx_c.clone();
      std::thread::spawn(move || {
        let paused_by_us = if pause_wanted { pause_for_build(&aps_t) } else { false };
        let progress_tx = tx_t.clone();
        let result = ptr::build(&proc, &opts, &cancel, &move |p| {
          let _ = progress_tx.send(PtrMsg::Progress(p));
        });
        if paused_by_us {
          resume_after_build(&aps_t);
        }
        match result {
          Ok(map) => {
            let _ = tx_t.send(PtrMsg::Built(Box::new(map)));
          }
          Err(e) => {
            let _ = tx_t.send(PtrMsg::Failed(e));
          }
        }
      });
    });
  }

  // ── Cancel ──────────────────────────────────────────────
  {
    let panel_c = panel.clone();
    let status_c = status.clone();
    cancel_btn.connect_clicked(move |_| {
      if let Some(cancel) = panel_c.borrow().cancel.clone() {
        cancel.store(true, Ordering::Relaxed);
        status_c.set_text("Cancelling…");
      }
    });
  }

  // ── Save / Load ─────────────────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let buttons_c = buttons.clone();
    save_btn.connect_clicked(move |_| {
      let Some(map) = panel_c.borrow().map.clone() else {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Build or load a pointer map first."));
        return;
      };
      let dialog = gtk::FileDialog::builder().title("Save Pointer Map").initial_name("pointer-map.mptr").build();
      let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
      let filter = gtk::FileFilter::new();
      filter.add_pattern("*.mptr");
      filter.set_name(Some("Muramasa pointer map (*.mptr)"));
      let _ = filters.append(&filter);
      let all = gtk::FileFilter::new();
      all.add_pattern("*");
      all.set_name(Some("All files"));
      let _ = filters.append(&all);
      dialog.set_filters(Some(&filters));
      dialog.set_default_filter(Some(&filter));
      let win_d = win_c.clone();
      let aps_d = aps_c.clone();
      let tx_d = tx_c.clone();
      let status_d = status_c.clone();
      let buttons_d = buttons_c.clone();
      dialog.save(Some(&win_c), None::<&gtk::gio::Cancellable>, move |result| {
        let Ok(file) = result else { return };
        let Some(mut path) = file.path() else { return };
        if path.extension().and_then(|e| e.to_str()) != Some("mptr") {
          path.set_extension("mptr");
        }
        let path_text = path.display().to_string();
        buttons_d.running(false);
        status_d.set_text("Saving the pointer map…");
        let tx_t = tx_d.clone();
        let map_c = map.clone();
        std::thread::spawn(move || match ptr::file::save(&map_c, &path) {
          Ok(()) => {
            let _ = tx_t.send(PtrMsg::MapSaved(path_text));
          }
          Err(e) => {
            let _ = tx_t.send(PtrMsg::Failed(e));
          }
        });
        let _ = (&win_d, &aps_d);
      });
    });
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let buttons_c = buttons.clone();
    load_btn.connect_clicked(move |_| {
      let dialog = gtk::FileDialog::builder().title("Load Pointer Map").build();
      let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
      let filter = gtk::FileFilter::new();
      filter.add_pattern("*.mptr");
      filter.set_name(Some("Muramasa pointer map (*.mptr)"));
      let _ = filters.append(&filter);
      let all = gtk::FileFilter::new();
      all.add_pattern("*");
      all.set_name(Some("All files"));
      let _ = filters.append(&all);
      dialog.set_filters(Some(&filters));
      dialog.set_default_filter(Some(&filter));
      let tx_d = tx_c.clone();
      let status_d = status_c.clone();
      let buttons_d = buttons_c.clone();
      let proc = session(&aps_c).map(|s| s.proc);
      let win_d = win_c.clone();
      let aps_d = aps_c.clone();
      dialog.open(Some(&win_c), None::<&gtk::gio::Cancellable>, move |result| {
        let Ok(file) = result else { return };
        let Some(path) = file.path() else { return };
        buttons_d.running(false);
        status_d.set_text("Loading the pointer map…");
        let tx_t = tx_d.clone();
        std::thread::spawn(move || match ptr::file::load(&path) {
          Ok(mut map) => {
            if let Some(proc) = proc {
              match ptr::region::maps_of(&proc) {
                Ok(maps) => {
                  let matched = map.set.rebase(&maps);
                  crate::log!("[ptr] map re-anchored against the live target: {matched} image region(s) matched");
                }
                Err(e) => crate::log!("[ptr] cannot re-anchor the loaded map: {e}"),
              }
            } else {
              crate::log!("[ptr] no process is attached; the loaded map keeps its saved region table");
            }
            let _ = tx_t.send(PtrMsg::MapLoaded(Box::new(map)));
          }
          Err(e) => {
            let _ = tx_t.send(PtrMsg::Failed(e));
          }
        });
        let _ = (&win_d, &aps_d);
      });
    });
  }

  // ── Search ──────────────────────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let buttons_c = buttons.clone();
    let target_c = target_entry.clone();
    let depth_c = depth_spin.clone();
    let offset_c = offset_entry.clone();
    let negative_c = negative_cb.clone();
    let static_only_c = static_cb.clone();
    let stacks_c = stacks_cb.clone();
    let loops_c = loops_cb.clone();
    let end_c = end_entry.clone();
    let dev_c = dev_entry.clone();
    let maxres_c = maxres_spin.clone();
    search_btn.connect_clicked(move |_| {
      let Some(sess) = session(&aps_c) else {
        no_process(&win_c, &aps_c);
        return;
      };
      let Some(map) = panel_c.borrow().map.clone() else {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Build or load a pointer map first."));
        return;
      };
      let text = target_c.text().to_string();
      let target = crate::ui::gtk::scroll::resolve_entry_address(&aps_c.read(), &text);
      if target == 0 {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", format!("Could not resolve {text}: no such address.")));
        return;
      }
      let max_offset = match parse_u64(&offset_c.text()) {
        Some(v) if v > 0 && v <= u32::MAX as u64 => v as u32,
        _ => {
          notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Max offset must be a positive number that fits in 32 bits."));
          return;
        }
      };
      let must_end_with = {
        let t = end_c.text();
        if t.trim().is_empty() {
          None
        } else {
          match parse_i32(&t) {
            Some(v) => Some(v),
            None => {
              notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "The final offset is not a number."));
              return;
            }
          }
        }
      };
      let deviation = if dev_c.text().trim().is_empty() { None } else { parse_i32(&dev_c.text()) };
      let opts = SearchOptions {
        max_depth: depth_c.value() as usize,
        max_offset,
        allow_negative: negative_c.is_active(),
        must_end_with,
        deviation,
        static_only: static_only_c.is_active(),
        stacks_as_static: stacks_c.is_active(),
        no_loops: loops_c.is_active(),
        max_results: maxres_c.value() as usize,
        ..SearchOptions::default()
      };

      panel_c.borrow_mut().cancel = Some(Arc::new(AtomicBool::new(false)));
      buttons_c.running(false);
      status_c.set_text(&format!("Searching for chains to {target:#X}…"));
      let proc = sess.proc;
      let tx_t = tx_c.clone();
      std::thread::spawn(move || {
        let report = ptr::search(&proc, &map.set, &map.index, target, &opts);
        let _ = tx_t.send(PtrMsg::Searched(Box::new(report), target));
      });
    });
  }

  // ── Rescan / results actions ────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let buttons_c = buttons.clone();
    rescan_btn.connect_clicked(move |_| {
      let Some(sess) = session(&aps_c) else {
        no_process(&win_c, &aps_c);
        return;
      };
      let (map, paths) = {
        let p = panel_c.borrow();
        let Some(map) = p.map.clone() else {
          notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "There is nothing to rescan."));
          return;
        };
        (map, p.results.iter().map(|r| r.path.clone()).collect::<Vec<_>>())
      };
      if paths.is_empty() {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "There are no chains to rescan."));
        return;
      }
      panel_c.borrow_mut().cancel = Some(Arc::new(AtomicBool::new(false)));
      buttons_c.running(false);
      status_c.set_text(&format!("Rescanning {} chain(s)…", paths.len()));
      let proc = sess.proc;
      let tx_t = tx_c.clone();
      std::thread::spawn(move || {
        let report = ptr::rescan(&proc, &map.set, &paths, &RescanOptions::default());
        let kept = report
          .kept
          .iter()
          .map(|path| SearchResult {
            path: path.clone(),
            root_slot: path.base.absolute(&map.set).unwrap_or(0),
            target: path.resolve(&proc, &map.set).unwrap_or(0),
          })
          .collect();
        let _ = tx_t.send(PtrMsg::Rescanned(Box::new(report), kept));
      });
    });
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let list_c = results_list.clone();
    copy_btn.connect_clicked(move |_| {
      let index = list_c.selected_row().map(|r| r.index() as usize);
      let text = match index {
        Some(i) => panel_c.borrow().results.get(i).map(|r| r.path.display()),
        None => {
          let p = panel_c.borrow();
          if p.results.is_empty() {
            None
          } else {
            Some(p.results.iter().map(|r| r.path.display()).collect::<Vec<_>>().join("\n"))
          }
        }
      };
      match text {
        Some(text) if !text.is_empty() => {
          kutility::GTKutility::copy_text(text.clone());
          notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Copied", notify::copy_preview(&text)));
        }
        _ => notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "There are no chains to copy.")),
      }
    });
  }
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let list_c = results_list.clone();
    add_btn.connect_clicked(move |_| {
      let index = list_c.selected_row().map(|r| r.index() as usize);
      let path = index.and_then(|i| panel_c.borrow().results.get(i).map(|r| r.path.clone()));
      match path {
        Some(path) => {
          let bitness = aps_c.read().bitness;
          add_to_scroll_list(&win_c, &aps_c, &path, bitness);
        }
        None => notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Select a chain first.")),
      }
    });
  }
  {
    let panel_c = panel.clone();
    let list_c = results_list.clone();
    let count_c = count_lbl.clone();
    clear_btn.connect_clicked(move |_| {
      panel_c.borrow_mut().results.clear();
      fill_results(&list_c, &[]);
      count_c.set_text("No chains yet.");
    });
  }

  // ── Discover ────────────────────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let status_c = status.clone();
    let buttons_c = buttons.clone();
    let entry_c = disc_entry.clone();
    let depth_c = ddepth_spin.clone();
    let branch_c = branch_spin.clone();
    let offset_c = doffset_entry.clone();
    let align_c = dalign_spin.clone();
    let timeout_c = timeout_spin.clone();
    let stacks_c = dstacks_cb.clone();
    let cond_c = cond_dd.clone();
    disc_btn.connect_clicked(move |_| {
      let Some(sess) = session(&aps_c) else {
        no_process(&win_c, &aps_c);
        return;
      };
      let Some(handle) = sess.handle.clone() else {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Watchpoint discovery needs an attached debugger."));
        return;
      };
      if sess.paused {
        notify::notify(
          &win_c,
          &aps_c,
          kutility::UIMessage::new("Pointer Scan", "The target is paused. Resume it first: discovery waits for the target itself to access the address."),
        );
        return;
      }
      let text = entry_c.text().to_string();
      let target = crate::ui::gtk::scroll::resolve_entry_address(&aps_c.read(), &text);
      if target == 0 {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", format!("Could not resolve {text}: no such address.")));
        return;
      }
      let Some(max_offset) = parse_u64(&offset_c.text()).filter(|v| *v > 0 && *v <= u32::MAX as u64).map(|v| v as u32) else {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", "Max offset must be a positive number that fits in 32 bits."));
        return;
      };
      let condition = if cond_c.selected() == 0 { black_box::HwCondition::Read } else { black_box::HwCondition::Write };
      let opts = DiscoverOptions {
        max_depth: depth_c.value() as usize,
        max_branches: branch_c.value() as usize,
        max_offset,
        condition,
        alignment: if align_c.value() >= 1.0 { align_c.value() as u64 } else { black_box::pointer_size(sess.bitness) as u64 },
        timeout: Duration::from_secs_f64(timeout_c.value()),
        stacks_as_static: stacks_c.is_active(),
        ..DiscoverOptions::default()
      };
      crate::log!(
        "[ptr] discover start target={target:#X} condition={condition:?} depth={} branches={} max_offset={:#X} timeout={:?}",
        opts.max_depth,
        opts.max_branches,
        opts.max_offset,
        opts.timeout
      );
      let map = panel_c.borrow().map.clone();
      panel_c.borrow_mut().cancel = Some(Arc::new(AtomicBool::new(false)));
      buttons_c.running(false);
      let where_ = AddrView::new(&aps_c).fmt(target);
      status_c.set_text(&format!("Watching {where_} ({target:#X}) for an access ({condition})…"));
      let proc = sess.proc;
      let bitness = sess.bitness;
      let tx_t = tx_c.clone();
      std::thread::spawn(move || {
        let set = match map.as_ref() {
          Some(m) => m.set.clone(),
          None => {
            let self_ranges: Vec<(u64, u64)> = black_box::internal_self_ranges().into_iter().map(|(a, b)| (a as u64, b as u64)).collect();
            match ptr::region::maps_of(&proc).and_then(|maps| ptr::RegionSet::from_maps(&maps, &RegionFilter::default(), &self_ranges, bitness)) {
              Ok(set) => set,
              Err(e) => {
                let _ = tx_t.send(PtrMsg::Failed(format!("cannot enumerate the target's regions: {e}")));
                return;
              }
            }
          }
        };
        let index = map.as_ref().map(|m| &m.index);
        match ptr::discover(&handle, &proc, &set, index, target, &opts) {
          Ok(report) => {
            let _ = tx_t.send(PtrMsg::Discovered(Box::new(report), target, condition));
          }
          Err(e) => {
            let _ = tx_t.send(PtrMsg::Failed(e));
          }
        }
      });
    });
  }
  // ── Answers from the workers ────────────────────────────
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let status_c = status.clone();
    let progress_c = progress.clone();
    let buttons_c = buttons.clone();
    let count_c = count_lbl.clone();
    let list_c = results_list.clone();
    let sighting_list_c = sighting_list.clone();
    let sighting_addrs_c = sighting_addrs.clone();
    let selected_c = selected_sighting.clone();
    let sighting_lbl_c = sighting_lbl.clone();
    kutility::gtk::bridge_channel(rx, Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(msg) => {
        match msg {
          PtrMsg::Progress(p) => {
            let frac = if p.bytes_total > 0 { (p.bytes_done as f64 / p.bytes_total as f64).clamp(0.0, 1.0) } else { 0.0 };
            progress_c.set_fraction(frac);
            status_c.set_text(&format!(
              "Building… {:.0}% · {} of {} MiB · {} edges",
              frac * 100.0,
              p.bytes_done / (1024 * 1024),
              p.bytes_total / (1024 * 1024),
              thousands(p.edges)
            ));
          }
          PtrMsg::Built(map) => {
            let report = &map.report;
            status_c.set_text(&format!(
              "Map: {} regions, {} edges, {} MiB walked in {} ms",
              report.regions,
              thousands(report.edges),
              report.bytes_walked / (1024 * 1024),
              report.elapsed_ms
            ));
            progress_c.set_fraction(1.0);
            let mut body = format!(
              "Pointer map built: {} regions, {} edges, {} MiB walked in {} ms.",
              report.regions,
              thousands(report.edges),
              report.bytes_walked / (1024 * 1024),
              report.elapsed_ms
            );
            if report.truncated {
              body.push_str(" The edge ceiling was reached, so the map is incomplete.");
            }
            if !report.skipped.is_empty() {
              body.push_str(&format!(" {} region(s) could not be read; see the log.", report.skipped.len()));
              for s in &report.skipped {
                crate::log!("[ptr] skipped region {:#X}..{:#X}: {}", s.base, s.base + s.size, s.reason);
              }
            }
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", body));
            {
              let mut p = panel_c.borrow_mut();
              p.map = Some(Arc::new(*map));
              p.results.clear();
              p.discover = None;
              p.cancel = None;
            }
            fill_results(&list_c, &[]);
            count_c.set_text("No chains yet.");
            fill_routes(&sighting_list_c, &sighting_addrs_c, &selected_c, &sighting_lbl_c, &DiscoverReport::default(), &AddrView::new(&aps_c), &[], 0);
            buttons_c.idle();
          }
          PtrMsg::Searched(report, target) => {
            let count = report.results.len();
            {
              let mut p = panel_c.borrow_mut();
              p.results = report.results.clone();
              p.cancel = None;
              fill_results(&list_c, &p.results);
            }
            count_c.set_text(&format!("{} chain(s) for {target:#X}.", count));
            status_c.set_text(&format!("Search finished in {} ms ({} nodes).", report.elapsed_ms, thousands(report.nodes_visited)));
            let body = if count == 0 {
              format!("No chain reached {target:#X}. Try a deeper search, a larger offset, or a different map.")
            } else {
              format!("{count} chain(s) reach {target:#X}{}.", if report.truncated { "; the result list was cut at the ceiling" } else { "" })
            };
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", body));
            buttons_c.idle();
          }
          PtrMsg::Rescanned(report, kept) => {
            {
              let mut p = panel_c.borrow_mut();
              p.results = kept;
              p.cancel = None;
            }
            let kept = panel_c.borrow().results.clone();
            fill_results(&list_c, &kept);
            count_c.set_text(&format!("{} chain(s) still resolve.", kept.len()));
            status_c.set_text(&format!("Rescan finished in {} ms.", report.elapsed_ms));
            for (path, why) in &report.dropped {
              crate::log!("[ptr] dropped {}: {why}", path.display());
            }
            notify::notify(
              &win_c,
              &aps_c,
              kutility::UIMessage::new("Pointer Scan", format!("{} chain(s) still resolve, {} dropped.", kept.len(), report.dropped.len())),
            );
            buttons_c.idle();
          }
          PtrMsg::Discovered(report, target, condition) => {
            let view = AddrView::new(&aps_c);
            let culprits: Vec<u64> = report
              .sightings
              .iter()
              .map(|s| match s.instruction {
                Some(instr) => instr,
                None => {
                  crate::log!("[ptr] sighting at trap {:#X} has no decoded instruction; using trap RIP", s.rip);
                  s.rip
                }
              })
              .collect();
            for (i, s) in report.sightings.iter().enumerate() {
              crate::log!("[ptr] sighting target={target:#X} {} :: {}", sighting_proof_line(s, &view, culprits[i]), s.outcome);
            }
            crate::log!(
              "[ptr] discover done target={target:#X} condition={condition:?} path={} steps={} sightings={} notes={}",
              report.path.as_ref().map(|p| p.display()).unwrap_or_else(|| "none".into()),
              report.steps.len(),
              report.sightings.len(),
              report.notes.join(" | ")
            );
            fill_routes(&sighting_list_c, &sighting_addrs_c, &selected_c, &sighting_lbl_c, &report, &view, &culprits, target);
            let mut p = panel_c.borrow_mut();
            p.discover = Some(*report);
            p.cancel = None;
            drop(p);
            let summary = panel_c.borrow().discover.as_ref().map(|r| r.describe()).unwrap_or_default();
            status_c.set_text(&format!("Discovery for {target:#X}: {summary}"));
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", summary));
            buttons_c.idle();
          }
          PtrMsg::MapSaved(path) => {
            status_c.set_text(&format!("Saved {path}"));
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", format!("Pointer map saved to {path}.")));
            buttons_c.idle();
          }
          PtrMsg::MapLoaded(map) => {
            let report = &map.report;
            let text = format!(
              "Loaded map: {} regions, {} edges, built from a {}-bit target.",
              report.regions,
              thousands(report.edges),
              map.set.bitness
            );
            status_c.set_text(&text);
            progress_c.set_fraction(1.0);
            let mut n = panel_c.borrow_mut();
            n.map = Some(Arc::new(*map));
            n.results.clear();
            n.discover = None;
            n.cancel = None;
            drop(n);
            fill_results(&list_c, &[]);
            count_c.set_text("No chains yet.");
            fill_routes(&sighting_list_c, &sighting_addrs_c, &selected_c, &sighting_lbl_c, &DiscoverReport::default(), &AddrView::new(&aps_c), &[], 0);
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", text));
            buttons_c.idle();
          }
          PtrMsg::Failed(e) => {
            status_c.set_text(&format!("Stopped: {e}"));
            progress_c.set_fraction(0.0);
            panel_c.borrow_mut().cancel = None;
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Pointer Scan", e));
            buttons_c.idle();
          }
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  buttons.idle();
  win.present();
}

#[cfg(test)]
mod tests {
  use super::*;
  use black_box::ptr::PathBase;

  #[test]
  fn counters_get_separators() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(1_000), "1,000");
    assert_eq!(thousands(1_234_567), "1,234,567");
  }

  #[test]
  fn unsigned_parsing_accepts_hex_and_decimal() {
    assert_eq!(parse_u64("0x1000"), Some(0x1000));
    assert_eq!(parse_u64("4096"), Some(4096));
    assert_eq!(parse_u64(""), None);
    assert_eq!(parse_u64("0x"), None);
  }

  #[test]
  fn signed_parsing_keeps_the_sign() {
    assert_eq!(parse_i32("0x10"), Some(0x10));
    assert_eq!(parse_i32("-0x10"), Some(-0x10));
    assert_eq!(parse_i32("10"), Some(10));
    assert_eq!(parse_i32("-10"), Some(-10));
    assert_eq!(parse_i32("nope"), None);
  }

  #[test]
  fn range_boxes_accept_hex_decimal_and_blank() {
    assert_eq!(parse_addr("7ff6a000"), Some(0x7ff6a000));
    assert_eq!(parse_addr("0x7FF6A000"), Some(0x7FF6A000));
    assert_eq!(parse_addr("4096"), Some(4096));
    assert_eq!(range_window("", ""), Ok(None));
    assert_eq!(range_window("0x1000", "0x2000"), Ok(Some((0x1000, 0x2000))));
    assert!(range_window("0x2000", "0x1000").is_err());
    assert!(range_window("0x1000", "").is_err());
  }

  #[test]
  fn a_static_path_becomes_an_evaluable_entry() {
    let path = PointerPath::new(PathBase::Module { name: "game.exe".into(), offset: 0x1234 }, vec![0x10, 0x20]);
    let draft = path_to_draft(&path, 64).expect("draft");
    assert_eq!(draft.address.as_deref(), Some("game.exe+0x1234"));
    assert_eq!(draft.offsets, vec![0x10, 0x20]);
    assert!(draft.pointer);
    assert_eq!(draft.typ, black_box::VType::Bit64);
  }

  #[test]
  fn a_negative_hop_is_refused_with_a_reason() {
    let path = PointerPath::new(PathBase::Module { name: "game.exe".into(), offset: 0x10 }, vec![-0x8]);
    let err = path_to_draft(&path, 64).expect_err("negative offset");
    assert!(err.contains("negative offset"));
  }

  #[test]
  fn an_empty_chain_is_refused() {
    let path = PointerPath::new(PathBase::Absolute(0x1000), Vec::new());
    assert!(path_to_draft(&path, 64).is_err());
  }

  #[test]
  fn an_expanded_route_shows_the_whole_proof() {
    let report = DiscoverReport {
      path: Some(PointerPath::new(PathBase::Module { name: "generals.exe".into(), offset: 0x62B600 }, vec![0xC, 0x38])),
      steps: vec![
        black_box::ptr::ChainStep { slot: 0xA2B600, value: 0x3A5860C, offset: 0xC, access_at: 0x50AC36 },
        black_box::ptr::ChainStep { slot: 0x3A58618, value: 0x7569A8C, offset: 0x38, access_at: 0x50AC3D },
      ],
      sightings: vec![ChainSighting {
        rip: 0x50AC40,
        watched: 0x7569AC4,
        instruction: Some(0x50AC3D),
        base: Some(0x3A5860C),
        offset: Some(0xC),
        outcome: "register route reached a static root in 2 hop(s)".into(),
      }],
      notes: vec!["[ptr] route starts at 0x50ac3d; no recursive watchpoint is needed for the next hop".into()],
      watchpoints: vec![],
      elapsed_ms: 0,
    };
    let view = AddrView { fallback: AddrDisplay::Raw, mods: vec![], syms: vec![] };
    let text = discover_detail(&report, 0x7569AC4, &[0x50AC3D], &view, 0);
    assert!(text.starts_with("watching 0x7569AC4 (0x7569AC4)\n\n"));
    assert!(text.contains("culprit 0x50AC3D (0x50AC3D) watched 0x7569AC4; trap RIP 0x50AC40 (0x50AC40)"));
    assert!(text.contains("register route reached a static root in 2 hop(s)"));
    assert!(text.contains("#1 slot 0xA2B600 holds 0x3A5860C, +0xC reaches the next level down (access at 0x50AC36)"));
    assert!(text.contains("#2 slot 0x3A58618 holds 0x7569A8C, +0x38 reaches the next level down (access at 0x50AC3D)"));
    assert!(text.contains("note: [ptr] route starts at 0x50ac3d"));
    assert!(text.contains("chain: generals.exe+62B600 -> C -> 38"));
  }

  #[test]
  fn a_collapsed_route_names_the_target_and_outcome() {
    let sighting = ChainSighting {
      rip: 0x50AC40,
      watched: 0x7569AC4,
      instruction: Some(0x50AC3D),
      base: Some(0x3A5860C),
      offset: Some(0xC),
      outcome: "register route reached a static root in 2 hop(s)".into(),
    };
    let view = AddrView { fallback: AddrDisplay::Raw, mods: vec![], syms: vec![] };
    let summary = route_summary(&sighting, 0x50AC3D, &view, 0x7569AC4);
    assert!(summary.starts_with("watching 0x7569AC4 (0x7569AC4) — culprit 0x50AC3D"));
    assert!(summary.ends_with("register route reached a static root in 2 hop(s)"));
  }
}
