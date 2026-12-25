use crate::AppState;
use crate::ui::gtk::dbg::bp_toggle::BpToggle;
use crate::ui::gtk::dbg::disasm::{ADDR_MIN_WIDTH, display_tokens_markup, fmt_disasm};
use crate::ui::gtk::dbg::registers::{reg_gp_color, reg_names, reg_value};
use crate::ui::gtk::dbg::utils::addr_color;
use crate::ui::gtk::notify::notify;
use crate::ui::gtk::scroll::JUMP_CHANNEL;
use crate::ui::gtk::strings::{Strings, hw_condition_label};
use crate::ui::gtk::wins::set::{syntax_colors_if_changed, SyntaxColors};
use black_box::Accessor;
use gtk4::{self as gtk, prelude::*};
use kutility::{MarginAll, gtk::{ChMsg, bridge_channel}};
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, rc::Rc, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug)]
pub(crate) struct WatchpointSpec {
  pub(crate) address: u64,
  pub(crate) size: u8,
  pub(crate) condition: black_box::HwCondition,
}

pub(crate) struct WatchpointTargets {
  pub(crate) base: u64,
  pub(crate) destination: u64,
}

const WP_CONDITIONS: [black_box::HwCondition; 3] = [black_box::HwCondition::Execute, black_box::HwCondition::Write, black_box::HwCondition::Read];
const WP_SIZES: [u8; 4] = [1, 2, 4, 8];

fn condition_index(c: black_box::HwCondition) -> u32 {
  match c {
    black_box::HwCondition::Execute | black_box::HwCondition::ExecuteCount => 0,
    black_box::HwCondition::Read | black_box::HwCondition::ReadCount => 2,
    _ => 1,
  }
}

pub(crate) fn place_with<F>(spec: WatchpointSpec, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow, on_placed: F)
where
  F: Fn(u64) + 'static,
{
  if spec.size == 0 || spec.size > 8 {
    notify(mw, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), Strings::WpErrPlace.get()));
    return;
  }
  let tsk = aps.read().tsk.ch.0.clone();
  let (done_tx, done_rx) = crossbeam::channel::bounded::<u64>(1);
  if tsk.send(crate::WorkerTask::PlaceHwWp(spec.address as usize, spec.size, spec.condition, Some(done_tx))).is_err() {
    notify(mw, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), Strings::WpErrPlace.get()));
    return;
  }
  bridge_channel(done_rx, Duration::from_millis(100), move |chmsg| match chmsg {
    ChMsg::Data(bp_id) => {
      on_placed(bp_id);
      gtk::glib::ControlFlow::Break
    }
    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
    ChMsg::Closed => gtk::glib::ControlFlow::Break,
  });
}

pub(crate) fn place(spec: WatchpointSpec, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  let d = aps.read().d.clone().unwrap_or_else(|| Arc::new(RwLock::new(black_box::Accessor::default())));
  let aps_t = aps.clone();
  let mw_t = mw.clone();
  place_with(spec, aps, mw, move |bp_id| show_watchpoints_window(bp_id, &d, &aps_t, &mw_t));
}

pub(crate) fn prompt(mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial: WatchpointSpec, targets: Option<WatchpointTargets>) {
  let win = gtk::ApplicationWindow::builder().transient_for(mw).modal(true).default_width(440).title(Strings::WpDlgTitle.get()).build();
  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::WpDlgTitle.get())));
  win.set_titlebar(Some(&header));
  let consts = crate::CONSTS.clone();
  let root = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  root.set_margin_all(consts.margin);
  win.set_child(Some(&root));

  let labeled = |label: &str, widget: &gtk::Widget| {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
    let lbl = gtk::Label::new(Some(label));
    lbl.set_xalign(0.0);
    lbl.set_size_request(90, -1);
    row.append(&lbl);
    widget.set_hexpand(true);
    row.append(widget);
    row
  };

  let addr_entry = gtk::Entry::builder().placeholder_text("0x1234 or module+offset").hexpand(true).build();
  if initial.address != 0 {
    addr_entry.set_text(&format!("{:#X}", initial.address));
  }
  root.append(&labeled(&Strings::WpDlgAddress.get(), &addr_entry.clone().upcast::<gtk::Widget>()));

  let cond_model = gtk::StringList::new(&[&Strings::BpHwCondExecute.get(), &Strings::BpHwCondWrite.get(), &Strings::BpHwCondRead.get()]);
  let cond_drop = gtk::DropDown::new(Some(cond_model), None::<&gtk::Expression>);
  let cond_idx = condition_index(initial.condition);
  cond_drop.set_selected(cond_idx);
  root.append(&labeled(&Strings::WpDlgCondition.get(), &cond_drop.clone().upcast::<gtk::Widget>()));

  let size_model = gtk::StringList::new(&["1", "2", "4", "8"]);
  let size_drop = gtk::DropDown::new(Some(size_model), None::<&gtk::Expression>);
  size_drop.set_selected(WP_SIZES.iter().position(|s| *s == initial.size).unwrap_or(2) as u32);
  let exec = matches!(WP_CONDITIONS[cond_idx as usize], black_box::HwCondition::Execute);
  size_drop.set_sensitive(!exec);
  if exec {
    size_drop.set_selected(0);
  }
  let size_for_cond = size_drop.clone();
  cond_drop.connect_selected_notify(move |dd| {
    let is_exec = matches!(WP_CONDITIONS[dd.selected() as usize], black_box::HwCondition::Execute);
    size_for_cond.set_sensitive(!is_exec);
    if is_exec {
      size_for_cond.set_selected(0);
    }
  });
  root.append(&labeled(&Strings::WpDlgSize.get(), &size_drop.clone().upcast::<gtk::Widget>()));

  if let Some(t) = targets {
    let labels = [format!("{}  {:#X}", Strings::WpDlgBase.get(), t.base), format!("{}  {:#X}", Strings::WpDlgDestination.get(), t.destination)];
    let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    let target_drop = gtk::DropDown::new(Some(gtk::StringList::new(&refs)), None::<&gtk::Expression>);
    let addr_for_target = addr_entry.clone();
    target_drop.connect_selected_notify(move |dd| {
      let addr = if dd.selected() == 0 { t.base } else { t.destination };
      addr_for_target.set_text(&format!("{:#X}", addr));
    });
    root.append(&labeled(&Strings::WpDlgTarget.get(), &target_drop.upcast::<gtk::Widget>()));
  }

  let set_btn = gtk::Button::with_label(&Strings::WpBtnSet.get());
  set_btn.add_css_class("suggested-action");
  header.pack_end(&set_btn);
  win.set_default_widget(Some(&set_btn));

  let win_s = win.clone();
  let aps_s = aps.clone();
  let mw_s = mw.clone();
  let addr_s = addr_entry.clone();
  let cond_s = cond_drop.clone();
  let size_s = size_drop.clone();
  set_btn.connect_clicked(move |_| {
    let guard = aps_s.read();
    let address = crate::ui::gtk::scroll::eval_addr(&guard, &addr_s.text());
    drop(guard);
    if address == 0 {
      notify(&win_s, &aps_s, kutility::UIMessage::new(Strings::MsgTitleError.get(), Strings::WpErrAddress.get()));
      return;
    }
    let condition = WP_CONDITIONS[cond_s.selected() as usize];
    let size = if matches!(condition, black_box::HwCondition::Execute) { 1 } else { WP_SIZES[size_s.selected() as usize] };
    place(WatchpointSpec { address, size, condition }, &aps_s, &mw_s);
    win_s.close();
  });

  win.present();
}

mod tp_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::WatchpointRowObject)]
  pub struct WatchpointRowObject {
    #[property(get, set)]
    pub rip: RefCell<String>,
    #[property(get, set)]
    pub hit_idx: RefCell<u64>,
    #[property(get, set)]
    pub code_bytes: RefCell<String>,
    #[property(get, set)]
    pub time_ago: RefCell<String>,
    #[property(get, set)]
    pub raw_rip: RefCell<String>,
    #[property(get, set)]
    pub culprit: RefCell<u64>,
    #[property(get, set)]
    pub is_exec: RefCell<bool>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for WatchpointRowObject {
    const NAME: &str = "DbgWatchpointRowObject";
    type Type = super::WatchpointRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for WatchpointRowObject {}
}

gtk::glib::wrapper! {
  pub struct WatchpointRowObject(ObjectSubclass<tp_row_obj::WatchpointRowObject>);
}

impl WatchpointRowObject {
  fn new(rip_addr: &str, hit_idx: u64, opcode: &str, time_ago: &str, raw_rip: &str, culprit: u64, is_exec: bool) -> Self {
    gtk::glib::Object::builder()
      .property("rip", rip_addr)
      .property("hit_idx", hit_idx)
      .property("code_bytes", opcode)
      .property("time_ago", time_ago)
      .property("raw_rip", raw_rip)
      .property("culprit", culprit)
      .property("is_exec", is_exec)
      .build()
  }

  }

use std::collections::{HashMap, HashSet};

/// Decode a culprit by re-reading code around the trap RIP.  This is the
/// fallback for execution watchpoints and for captures that carry no in-target
/// bytes; `culprit_instr_for_hit` is the owner for hits with captured code.
pub(crate) fn culprit_instr(d: &Arc<RwLock<Accessor>>, rip: u64, is_exec: bool) -> Option<black_box::DisassembledInstr> {
  let around = d.read().disassemble_around(rip, if is_exec { 0 } else { 1 }, 0).ok()?;
  around.into_iter().next()
}

fn culprit_from_captured(code: &[u8], rip: u64, watched: u64, size: u8, regs: &black_box::Registers, bitness: u32, syntax: black_box::DisasmSyntax) -> Option<black_box::DisassembledInstr> {
  let (_, addr) = black_box::insn::access_before(code, rip, watched, size as u64, regs, bitness)?;
  let read_start = rip.checked_sub(code.len() as u64)?;
  let off = usize::try_from(addr.checked_sub(read_start)?).ok()?;
  let instr = black_box::disassemble_forward(&code.get(off..)?, addr, bitness, syntax).into_iter().next()?;
  (instr.address == addr).then_some(instr)
}

/// Decode the culprit from the bytes captured inside the target at the trap.
/// Data watchpoints trap after the access, so the captured window ends at RIP
/// and the last instruction that covers the watched address is the culprit.
/// Execution watchpoints already trap on the instruction itself and keep the
/// existing decode path.
pub(crate) fn culprit_instr_for_hit(d: &Arc<RwLock<Accessor>>, hit: &black_box::WatchpointHit, watched: u64, size: u8, is_exec: bool) -> Option<black_box::DisassembledInstr> {
  if !is_exec && !hit.code_before.is_empty() {
    let r = d.read();
    let bitness = r.resolved_bitness_for(r.pid().unwrap_or(0), hit.rip).unwrap_or_else(|_| r.bitness().unwrap_or(64));
    let syntax = r.syntax();
    drop(r);
    if let Some(instr) = culprit_from_captured(&hit.code_before, hit.rip, watched, size, &hit.registers, bitness, syntax) {
      return Some(instr);
    }
  }
  culprit_instr(d, hit.rip, is_exec)
}

/// Plain-text rendering of the watchpoint window's disassembly snapshot
/// (culprit + ±4 context), reproduced as simple `→/  addr  bytes  mnemonic`
/// lines so it can be logged and compared against the real instruction stream.
pub(crate) fn snapshot_plain_lines(d: &Arc<RwLock<Accessor>>, hit: &black_box::WatchpointHit, watched: u64, size: u8, is_exec: bool) -> Vec<String> {
  let culprit_addr = culprit_instr_for_hit(d, hit, watched, size, is_exec).map(|c| c.address).unwrap_or(hit.rip);
  let around = d.read().disassemble_around(culprit_addr, 4, 4).ok();
  let Some(instrs) = around else { return Vec::new() };
  let culprit_pos = instrs.iter().position(|i| i.address == culprit_addr).unwrap_or(0);
  let (start, end) = (culprit_pos.saturating_sub(4), (culprit_pos + 1 + 4).min(instrs.len()));
  let mut out = Vec::new();
  for (rel_i, instr) in instrs[start..end].iter().enumerate() {
    let abs_i = start + rel_i;
    let marker = if culprit_pos == abs_i { '→' } else { ' ' };
    out.push(crate::watchpoint_log::asm_line(marker, instr.address, &instr.bytes, &instr.formatted()));
  }
  out
}

#[derive(Clone)]
struct HitRow {
  raw: u64,
  obj: WatchpointRowObject,
}

fn parse_raw_rip(raw: &str) -> Option<u64> {
  let clean = raw.trim_start_matches("0x").trim_start_matches("0X");
  u64::from_str_radix(clean, 16).ok()
}

fn hit_row_widget(obj: &WatchpointRowObject, cols: &SyntaxColors) -> gtk::Widget {
  let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);

  let lbl = gtk::Label::new(None);
  lbl.set_widget_name("hit-count");
  lbl.set_size_request(60, -1);
  lbl.set_xalign(0.0);
  lbl.set_hexpand(true);
  obj.bind_property("hit_idx", &lbl, "label")
    .sync_create()
    .transform_to(|_, count: u64| Some(count.to_string()))
    .build();
  box_.append(&lbl);

  let rip_lbl = gtk::Label::new(None);
  rip_lbl.set_markup(&addr_color(&obj.rip(), cols));
  rip_lbl.set_size_request(190, -1);
  rip_lbl.set_xalign(0.0);
  rip_lbl.set_hexpand(true);
  rip_lbl.add_css_class("dbg-mono");
  box_.append(&rip_lbl);

  let code_lbl = gtk::Label::new(None);
  code_lbl.set_markup(&obj.code_bytes());
  code_lbl.set_size_request(250, -1);
  code_lbl.set_xalign(0.0);
  code_lbl.set_hexpand(true);
  code_lbl.add_css_class("dbg-mono");
  box_.append(&code_lbl);

  box_.upcast::<gtk::Widget>()
}

/// Capture tally by raw trap RIP, in first-appearance order.  `bp.hits` holds a
/// register snapshot per trap, so this is used for row ordering and as a
/// fallback when the backend's authoritative `hit_tallies` are not present.
fn tally_hits(hits: &[black_box::WatchpointHit]) -> Vec<(u64, u64)> {
  let mut counts: HashMap<u64, u64> = HashMap::new();
  let mut first: HashMap<u64, usize> = HashMap::new();
  for (idx, hit) in hits.iter().enumerate() {
    first.entry(hit.rip).or_insert(idx);
    *counts.entry(hit.rip).or_insert(0) += 1;
  }
  let mut v: Vec<(u64, u64)> = counts.into_iter().collect();
  v.sort_by_key(|(r, _)| first[r]);
  v
}

/// True per-location hit total: prefers the backend's authoritative tally
/// (bumped on EVERY trap), falls back to the capture count for data synced
/// from a backend without tallies.
fn site_count(hit_tallies: &HashMap<u64, u64>, raw: u64, fallback_capture_count: u64) -> u64 {
  hit_tallies.get(&raw).copied().unwrap_or(fallback_capture_count)
}

fn hit_row_for(d: &Arc<RwLock<Accessor>>, bp: &black_box::Breakpoint, raw: u64, count: u64, cols: &SyntaxColors, display: &black_box::DisasmDisplay, is_exec: bool) -> HitRow {
  let now = std::time::Instant::now();
  let latest = bp.hits.iter().rev().find(|h| h.rip == raw).expect("raw comes from tally_hits");
  let elapsed = now.duration_since(latest.timestamp);
  let time_str = if elapsed.as_secs() > 0 {
    if elapsed.as_secs() > 120 { format!("{}m ago", elapsed.as_secs() / 60) } else { format!("{}s ago", elapsed.as_secs()) }
  } else {
    format!("{}ms ago", elapsed.as_millis())
  };
  let raw_str = format!("{:#X}", raw);
  let (rip_addr, opcode, culprit) = match culprit_instr_for_hit(d, latest, bp.address as u64, bp.size, is_exec) {
    Some(c) => (
      display.resolve(c.address),
      display_tokens_markup(&display.format_tokens(&c.tokens), cols),
      c.address,
    ),
    None => (
      format!("unk @ {}", display.resolve(raw)),
      format!("unk @ {}", display.resolve(raw)),
      raw,
    ),
  };
  let obj = WatchpointRowObject::new(&rip_addr, count, &opcode, &time_str, &raw_str, culprit, is_exec);
  HitRow { raw, obj }
}

fn build_hit_rows(d: &Arc<RwLock<Accessor>>, bp: &black_box::Breakpoint, cols: &SyntaxColors, display: &black_box::DisasmDisplay, is_exec: bool) -> Vec<HitRow> {
  tally_hits(&bp.hits)
    .into_iter()
    .map(|(raw, cc)| hit_row_for(d, bp, raw, site_count(&bp.hit_tallies, raw, cc), cols, display, is_exec))
    .collect()
}

/// Update hit counts on the existing row objects + their bound labels, append
/// rows for newly seen RIPs.  If a RIP disappeared from `bp.hits` (a breakpoint
/// replaced on reattach), the stale row would otherwise linger and duplicate
/// itself later, so rebuild the list once in that rare case.
///
/// Lock discipline: the registry mutex is NEVER held while mutating the model,
/// because `replace_all`/`append_capped` emit `items_changed` synchronously.
fn refresh_tp_model(
  registry: &Arc<std::sync::Mutex<HashMap<u64, HitRow>>>,
  model: &crate::ui::gtk::widgets::lb::model::Model,
  d: &Arc<RwLock<Accessor>>,
  bp_id: u64,
  cols: &SyntaxColors,
  display: &black_box::DisasmDisplay,
  is_exec: bool,
) {
  let bps = d.read().breakpoints().to_vec();
  let Some(bp) = bps.iter().find(|b| b.id == bp_id) else { return };

  let tally = tally_hits(&bp.hits);
  let live: std::collections::HashSet<u64> = tally.iter().map(|(r, _)| *r).collect();

  // A RIP left bp.hits entirely (breakpoint replaced): rebuild the whole list.
  let orphaned = {
    let reg = registry.lock().unwrap();
    reg.keys().filter(|k| !live.contains(k)).count()
  };
  if orphaned > 0 {
    let rows = build_hit_rows(d, bp, cols, display, is_exec);
    {
      let mut reg = registry.lock().unwrap();
      reg.clear();
      for row in &rows {
        reg.insert(row.raw, row.clone());
      }
    }
    let objs: Vec<gtk::glib::Object> = rows.iter().map(|r| r.obj.clone().upcast::<gtk::glib::Object>()).collect();
    model.replace_all(&objs);
    return;
  }

  // Update existing rows in-place and collect raws that need a fresh row.
  let mut pending: Vec<(u64, u64)> = Vec::new();
  {
    let mut reg = registry.lock().unwrap();
    for &(raw, cc) in &tally {
      if let Some(row) = reg.get(&raw) {
        let count = site_count(&bp.hit_tallies, raw, cc);
        if row.obj.hit_idx() != count {
          row.obj.set_hit_idx(count);
        }
      } else {
        pending.push((raw, site_count(&bp.hit_tallies, raw, cc)));
      }
    }
  }

  if !pending.is_empty() {
    // Build rows without any lock (only needs `d`); insert under a brief lock,
    // then ask the model to materialize them with no lock held so the bind
    // closure can take the registry mutex itself.
    let rows: Vec<HitRow> = pending.iter().map(|&(raw, count)| hit_row_for(d, bp, raw, count, cols, display, is_exec)).collect();
    {
      let mut reg = registry.lock().unwrap();
      for row in &rows {
        reg.insert(row.raw, row.clone());
      }
    }
    let objs: Vec<gtk::glib::Object> = rows.iter().map(|r| r.obj.clone().upcast::<gtk::glib::Object>()).collect();
    model.append_capped(&objs, usize::MAX);
  }
}

/// Cheap fingerprint of a captured register set, used to skip redrawing the
/// registers tab when nothing about the selected hit changed.
fn regs_fingerprint(regs: &black_box::Registers, fpu: Option<&black_box::FpuState>) -> Vec<u8> {
  let mut v = Vec::new();
  for i in 0..reg_names(64).len() {
    v.extend_from_slice(&reg_value(regs, i).to_le_bytes());
  }
  if let Some(fpu) = fpu {
    v.extend_from_slice(&fpu.mxcsr.to_le_bytes());
    for slot in fpu.st.iter() {
      v.extend_from_slice(slot);
    }
    for slot in fpu.xmm.iter() {
      v.extend_from_slice(slot);
    }
    for slot in fpu.ymm.iter() {
      v.extend_from_slice(slot);
    }
    for slot in fpu.zmm.iter() {
      v.extend_from_slice(slot);
    }
    for slot in fpu.opmask.iter() {
      v.extend_from_slice(&slot.to_le_bytes());
    }
  }
  v
}

/// Format a register value for display based on bitness.
fn fmt_reg_line(name: &str, val: u64, bitness: u32) -> String {
  if bitness == 32 {
    format!("{:8}  {:#010X}", name, val as u32)
  } else {
    format!("{:8}  {:#018X}", name, val)
  }
}

/// Canonicalize a register token from a disassembly into the uppercase row
/// name used by the registers tab (width variants, AT&T `%` prefix, FPU stack
/// slots).
fn norm_reg_token(text: &str) -> Option<String> {
  let s = text.trim_start_matches('%').to_ascii_lowercase();
  if s.is_empty() {
    return None;
  }
  match s.as_str() {
    "rax" | "eax" | "ax" | "al" | "ah" => return Some("RAX".into()),
    "rbx" | "ebx" | "bx" | "bl" | "bh" => return Some("RBX".into()),
    "rcx" | "ecx" | "cx" | "cl" | "ch" => return Some("RCX".into()),
    "rdx" | "edx" | "dx" | "dl" | "dh" => return Some("RDX".into()),
    "rsi" | "esi" | "si" | "sil" => return Some("RSI".into()),
    "rdi" | "edi" | "di" | "dil" => return Some("RDI".into()),
    "rbp" | "ebp" | "bp" | "bpl" => return Some("RBP".into()),
    "rsp" | "esp" | "sp" | "spl" => return Some("RSP".into()),
    "rip" | "eip" => return Some("RIP".into()),
    "rflags" | "eflags" => return Some("EFLAGS".into()),
    "cs" | "ss" | "ds" | "es" | "fs" | "gs" | "fs_base" | "gs_base" => return Some(s.to_ascii_uppercase()),
    "mxcsr" => return Some("MXCSR".into()),
    _ => {}
  }
  let (head, tail) = match s.find('(') {
    Some(i) if s.ends_with(')') => (s[..i].to_string(), Some(s[i + 1..s.len() - 1].to_string())),
    _ => {
      let n = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
      let h = &s[..n];
      if h.is_empty() {
        return None;
      }
      let t = &s[n..];
      (h.to_string(), if t.is_empty() { None } else { Some(t.to_string()) })
    }
  };
  if head == "r" {
    let t = tail.as_deref().unwrap_or("");
    let num_end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (num, width) = t.split_at(num_end);
    let idx: u32 = num.parse().ok()?;
    if !(8..=15).contains(&idx) {
      return None;
    }
    return match width {
      "" | "d" | "w" | "b" => Some(format!("R{}", idx)),
      _ => None,
    };
  }
  match head.as_str() {
    "st" => tail.as_deref().and_then(|t| t.parse::<u32>().ok()).map(|i| format!("ST{}", i)),
    "xmm" => tail.as_deref().and_then(|t| t.parse::<u32>().ok()).map(|i| format!("XMM{}", i)),
    "ymm" => tail.as_deref().and_then(|t| t.parse::<u32>().ok()).map(|i| format!("YMM{}", i)),
    "zmm" => tail.as_deref().and_then(|t| t.parse::<u32>().ok()).map(|i| format!("ZMM{}", i)),
    "k" | "opmask" => tail.as_deref().and_then(|t| t.parse::<u32>().ok()).map(|i| format!("k{}", i)),
    _ => None,
  }
}

/// Map a canonical 64-bit register row name onto the 32-bit row set (the
/// compiled `reg_names(32)` list uses EAX/EBX/…/ESP/EIP).
fn display_name_for_bitness(name: &str, bitness: u32) -> String {
  if bitness != 32 {
    return name.to_string();
  }
  match name {
    "RAX" => "EAX",
    "RBX" => "EBX",
    "RCX" => "ECX",
    "RDX" => "EDX",
    "RSI" => "ESI",
    "RDI" => "EDI",
    "RBP" => "EBP",
    "RSP" => "ESP",
    "RIP" => "EIP",
    _ => name,
  }
  .to_string()
}

/// Registers referenced by the culprit instruction's operands, canonicalized
/// to the registers-tab row names.
fn involved_regs(culprit: &black_box::DisassembledInstr, bitness: u32) -> HashSet<String> {
  culprit
    .tokens
    .iter()
    .filter(|t| t.kind == black_box::FormatterTextKind::Register)
    .filter_map(|t| norm_reg_token(&t.text))
    .map(|n| display_name_for_bitness(&n, bitness))
    .collect()
}

/// Render 128-bit-granular register bytes as space-joined dwords.
fn reg_vec_line(bytes: &[u8]) -> String {
  bytes
    .chunks(4)
    .map(|c| format!("{:08X}", u32::from_ne_bytes([c[0], c[1], c[2], c[3]])))
    .collect::<Vec<_>>()
    .join(" ")
}

type RegRow = (String, String, String, bool); // (row name, copy text, display line, involved)

/// The register-table content for a captured hit, split into the two tabs
/// mirroring the debugger's registers panel: GPRs (bitness-aware) in the
/// "GP" set; MXCSR/ST/XMM always and CPU-gated YMM/ZMM/opmask in "More".
/// Each `(Vec<RegRow>, Vec<RegRow>)` is (gp_rows, more_rows).
fn build_reg_rows(regs: &black_box::Registers, fpu: Option<&black_box::FpuState>, bitness: u32, involved: &HashSet<String>, has_avx: bool, has_avx512: bool) -> (Vec<RegRow>, Vec<RegRow>) {
  let mut gp_rows: Vec<RegRow> = Vec::new();
  let mut more_rows: Vec<RegRow> = Vec::new();
  let mk = |name: &str, copy: String, line: String, inv: &HashSet<String>| -> RegRow {
    (name.to_string(), copy, line, inv.contains(name))
  };
  for (i, &name) in reg_names(bitness).iter().enumerate() {
    let val = reg_value(regs, i);
    let copy_val = if bitness == 32 { format!("{:#010X}", val as u32) } else { format!("{:#018X}", val) };
    gp_rows.push(mk(name, copy_val, fmt_reg_line(name, val, bitness), involved));
  }
  if let Some(fpu) = fpu {
    more_rows.push(mk("MXCSR", format!("{:#010X}", fpu.mxcsr), fmt_reg_line("MXCSR", fpu.mxcsr as u64, 64), involved));
    for i in 0..8 {
      let st_val: String = fpu.st[i].iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ");
      more_rows.push(mk(&format!("ST{}", i), st_val.clone(), format!("ST{}      {}", i, st_val), involved));
    }
    for i in 0..16 {
      let line = format!("XMM{:<2}    {}", i, reg_vec_line(&fpu.xmm[i]));
      more_rows.push(mk(&format!("XMM{}", i), line.clone(), line, involved));
    }
    if has_avx {
      for i in 0..16 {
        let line = format!("YMM{:<2}    {}", i, reg_vec_line(&fpu.ymm[i]));
        more_rows.push(mk(&format!("YMM{}", i), line.clone(), line, involved));
      }
    }
    if has_avx512 {
      for i in 0..32 {
        let line = format!("ZMM{:<2}    {}", i, reg_vec_line(&fpu.zmm[i]));
        more_rows.push(mk(&format!("ZMM{}", i), line.clone(), line, involved));
      }
      for i in 0..8 {
        let line = format!("k{:<3}     {:#018X}", i, fpu.opmask[i]);
        more_rows.push(mk(&format!("k{}", i), format!("{:#018X}", fpu.opmask[i]), line, involved));
      }
    }
  }
  (gp_rows, more_rows)
}

/// Append a Vec of rows to a listbox.
fn append_reg_rows(list: &gtk::ListBox, rows: Vec<RegRow>, cols: &SyntaxColors) {
  for (name, copy_val, line, is_inv) in rows {
    append_reg_row(list, &line, copy_val, &name, cols, is_inv);
  }
}

fn populate_registers(gp: &gtk::ListBox, more: &gtk::ListBox, hit: &black_box::WatchpointHit, culprit: Option<&black_box::DisassembledInstr>, bitness: u32, cols: &SyntaxColors) {
  while let Some(child) = gp.first_child() {
    gp.remove(&child);
  }
  while let Some(child) = more.first_child() {
    more.remove(&child);
  }
  let involved = culprit.map(|c| involved_regs(c, bitness)).unwrap_or_default();
  let cpu = black_box::detect_cpu_features();
  let (gp_rows, more_rows) = build_reg_rows(&hit.registers, hit.fpu.as_ref(), bitness, &involved, cpu.avx, cpu.avx512f);
  append_reg_rows(gp, gp_rows, cols);
  append_reg_rows(more, more_rows, cols);
}

/// Append one register row with the accent highlight when `involved`; the
/// name is colored like the debugger registers tab. Double-click copies the
/// value.
fn append_reg_row(list: &gtk::ListBox, line: &str, copy_val: String, name: &str, cols: &SyntaxColors, involved: bool) {
  let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  let lbl = gtk::Label::new(None);
  lbl.set_xalign(0.0);
  lbl.set_margin_start(8);
  lbl.set_margin_end(8);
  lbl.add_css_class("dbg-mono");
  if involved {
    lbl.add_css_class("involved-reg");
  }
  let color = reg_gp_color(name, cols);
  lbl.set_markup(&format!("<span foreground=\"{}\">{}</span>", color, line));
  row_box.append(&lbl);
  let gesture = gtk::GestureClick::new();
  gesture.set_button(1);
  gesture.connect_pressed(move |_, n_press, _, _| {
    if n_press >= 2 {
      kutility::gtk::GTKutility::copy_text(&copy_val);
    }
  });
  row_box.add_controller(gesture);
  list.append(&row_box);
}

thread_local! {
  static WP_WINDOWS: RefCell<HashMap<u64, gtk::glib::WeakRef<gtk::ApplicationWindow>>> = RefCell::new(HashMap::new());
}

pub(crate) fn close_watchpoints_window(bp_id: u64) {
  let Some(win) = WP_WINDOWS.with(|m| m.borrow().get(&bp_id).and_then(|w| w.upgrade())) else { return };
  WP_WINDOWS.with(|m| { m.borrow_mut().remove(&bp_id); });
  win.close();
}

pub(crate) fn bridge_orphan_watchpoints(
  rx: crossbeam::channel::Receiver<u64>,
  d: Arc<RwLock<Accessor>>,
  aps: Arc<RwLock<AppState>>,
  mw: gtk::ApplicationWindow,
) {
  bridge_channel(rx, Duration::from_millis(100), move |chmsg| match chmsg {
    ChMsg::Data(0) => {
      WP_WINDOWS.with(|m| m.borrow_mut().clear());
      gtk::glib::ControlFlow::Continue
    }
    ChMsg::Data(bp_id) => {
      show_watchpoints_window(bp_id, &d, &aps, &mw);
      gtk::glib::ControlFlow::Continue
    }
    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
    ChMsg::Closed => gtk::glib::ControlFlow::Break,
  });
}

/// Open a window showing unique-RIP watchpoint hits for the given BP ID.
/// The window refreshes itself via an internal timer (updating hit counts in-place).
pub fn show_watchpoints_window(bp_id: u64, d: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  if let Some(win) = WP_WINDOWS.with(|m| m.borrow().get(&bp_id).and_then(|w| w.upgrade())) {
    win.present();
    return;
  }
  crate::sync_breakpoint_cache(aps);
  let bps = d.read().breakpoints().to_vec();
  let Some(bp) = bps.iter().find(|b| b.id == bp_id) else { return };
  let addr_str = format!("{:#X}", bp.address);
  let cond_str = bp.hw_condition.map(hw_condition_label).unwrap_or_default();
  let bp_enabled = bp.enabled;
  let is_exec = matches!(bp.hw_condition, Some(black_box::HwCondition::Execute) | Some(black_box::HwCondition::ExecuteCount));

  let win = gtk::ApplicationWindow::builder().transient_for(mw).modal(false).default_width(700).default_height(400).title(format!("Watchpoints — BP {} @ {} ({})", bp_id, addr_str, cond_str)).build();
  WP_WINDOWS.with(|m| { m.borrow_mut().insert(bp_id, win.downgrade()); });

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let title_lbl = gtk::Label::new(Some(&format!("Watchpoints — BP {} @ {}", bp_id, addr_str)));
  header.set_title_widget(Some(&title_lbl));

  let consts = crate::CONSTS.clone();

  let bp_toggle = BpToggle::new();
  let toggle_btn = gtk::ToggleButton::new();
  toggle_btn.set_active(bp_enabled);
  BpToggle::style(&toggle_btn, bp_enabled);
  header.pack_start(&toggle_btn);

  let update_ctx = Rc::new(Cell::new(false));
  let last_update_ctx = Rc::new(Cell::new(false));
  let ctx_switch = gtk::Switch::new();
  ctx_switch.set_valign(gtk::Align::Center);
  let ctx_tip = Strings::WpTipUpdateContext.get();
  ctx_switch.set_tooltip_text(Some(&ctx_tip));
  ctx_switch.update_property(&[gtk::accessible::Property::Label(&ctx_tip)]);
  header.pack_start(&ctx_switch);
  let ctx_state = update_ctx.clone();
  ctx_switch.connect_state_notify(move |s| ctx_state.set(s.is_active()));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  hdr.add_css_class("dbg-mono");
  let mk_hdr = |text: &str, w: i32| {
    let l = gtk::Label::new(Some(text));
    l.set_size_request(w, -1);
    l.set_xalign(0.0);
    l.set_hexpand(true);
    l
  };
  hdr.append(&mk_hdr("Hit", 60));
  hdr.append(&mk_hdr("Address", 190));
  hdr.append(&mk_hdr("Opcode", 250));

  use crate::ui::gtk::widgets::lb::model::Model;
  let ctx_pane = gtk::Paned::new(gtk::Orientation::Vertical);
  ctx_pane.set_wide_handle(true);
  vbox.append(&ctx_pane);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_overlay_scrolling(false);
  scrolled.set_vexpand(true);
  scrolled.set_hscrollbar_policy(gtk::PolicyType::Automatic);
  ctx_pane.set_start_child(Some(&scrolled));

  let cols: Rc<RefCell<SyntaxColors>> = Rc::new(RefCell::new(aps.read().set.syntax_colors.clone()));
  let display = {
    let r = aps.read();
    black_box::DisasmDisplay {
      mode: r.set.addr_display,
      fallback: r.set.addr_display_fallback,
      modules: r.proc_info.as_ref()
        .and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok())
        .map(|ms| black_box::ModuleInfo::display_triples(&ms))
        .unwrap_or_default(),
      symbols: r.script_host.read().as_ref()
        .map(|h| {
          crate::ui::gtk::dbg::disasm::symbol_lists(h).0
        }).unwrap_or_default(),
      anchor_symbols: r.script_host.read().as_ref()
        .map(|h| {
          crate::ui::gtk::dbg::disasm::symbol_lists(h).1
        }).unwrap_or_default(),
    }
  };
  let model = Model::new();
  let registry: Arc<std::sync::Mutex<HashMap<u64, HitRow>>> = Arc::new(std::sync::Mutex::new(HashMap::new()));
  let listbox = gtk::ListBox::new();
  listbox.set_activate_on_single_click(false);
  let cols_row = cols.clone();
  listbox.bind_model(Some(&model), move |item| {
    let Some(obj) = item.downcast_ref::<WatchpointRowObject>() else {
      return gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast::<gtk::Widget>();
    };
    hit_row_widget(obj, &cols_row.borrow())
  });
  let hit_scroll_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
  hit_scroll_box.append(&hdr);
  hit_scroll_box.append(&listbox);
  scrolled.set_child(Some(&hit_scroll_box));

  let notebook = gtk::Notebook::new();
  ctx_pane.set_end_child(Some(&notebook));

  // Tab 0: Disasm context
  let ctx_list = gtk::ListBox::new();
  ctx_list.set_selection_mode(gtk::SelectionMode::None);
  ctx_list.set_hexpand(true);
  ctx_list.set_vexpand(false);
  let ctx_lbl = gtk::Label::new(Some("Select a watchpoint hit to see context"));
  ctx_lbl.set_margin_all(8);
  ctx_list.append(&ctx_lbl);
  let ctx_scroll = gtk::ScrolledWindow::new();
  ctx_scroll.set_overlay_scrolling(false);
  ctx_scroll.set_vexpand(true);
  ctx_scroll.set_hscrollbar_policy(gtk::PolicyType::Automatic);
  ctx_scroll.set_child(Some(&ctx_list));
  notebook.append_page(&ctx_scroll, Some(&gtk::Label::new(Some("Disasm"))));

  // Tab 1: Registers context — split into GP/More tabs like the debugger panel
  let reg_list = gtk::ListBox::new();
  reg_list.set_selection_mode(gtk::SelectionMode::None);
  reg_list.set_hexpand(true);
  reg_list.set_vexpand(false);
  let reg_lbl = gtk::Label::new(Some("Select a watchpoint hit to see registers"));
  reg_lbl.set_margin_all(8);
  reg_list.append(&reg_lbl);
  let reg_scroll = gtk::ScrolledWindow::new();
  reg_scroll.set_overlay_scrolling(false);
  reg_scroll.set_vexpand(true);
  reg_scroll.set_hscrollbar_policy(gtk::PolicyType::Automatic);
  reg_scroll.set_child(Some(&reg_list));

  let reg_list_more = gtk::ListBox::new();
  reg_list_more.set_selection_mode(gtk::SelectionMode::None);
  reg_list_more.set_hexpand(true);
  reg_list_more.set_vexpand(false);
  let reg_more_lbl = gtk::Label::new(Some("Select a watchpoint hit to see registers"));
  reg_more_lbl.set_margin_all(8);
  reg_list_more.append(&reg_more_lbl);
  let reg_more_scroll = gtk::ScrolledWindow::new();
  reg_more_scroll.set_overlay_scrolling(false);
  reg_more_scroll.set_vexpand(true);
  reg_more_scroll.set_hscrollbar_policy(gtk::PolicyType::Automatic);
  reg_more_scroll.set_child(Some(&reg_list_more));

  let reg_notebook = gtk::Notebook::new();
  reg_notebook.append_page(&reg_scroll, Some(&gtk::Label::new(Some("GP"))));
  reg_notebook.append_page(&reg_more_scroll, Some(&gtk::Label::new(Some("More"))));
  notebook.append_page(&reg_notebook, Some(&gtk::Label::new(Some("Registers"))));

  // Cache: disasm context per RIP (generated once, reused until window closes)
  type DisasmLine = (u64, bool, String);
  let disasm_cache: Arc<std::sync::Mutex<HashMap<u64, Vec<DisasmLine>>>> = Arc::new(std::sync::Mutex::new(HashMap::new()));

  // Track selected RIP for auto-refresh of registers tab
  let selected_rip: Arc<RwLock<Option<u64>>> = Arc::new(RwLock::new(None));
  let reg_list_t = reg_list.clone();
  let reg_list_more_t = reg_list_more.clone();

  // Register-snapshot fingerprint of the selected RIP — the timer skips
  // redrawing the registers tab while this is unchanged.
  let reg_fp_cache: Arc<parking_lot::Mutex<Option<(u64, Vec<u8>)>>> = Arc::new(parking_lot::Mutex::new(None));

  let cols_build = cols.clone();
  let cols_sel = cols_build.clone();
  let d_c = d.clone();
  let display_c = display.clone();
  let model_sel = model.clone();
  let bp_id_c = bp_id;
  let disasm_cache_c = disasm_cache.clone();
  let selected_rip_sel = selected_rip.clone();
  let reg_fp_cache_sel = reg_fp_cache.clone();
  listbox.connect_row_selected(move |_lb, row| {
    while let Some(child) = ctx_list.first_child() {
      ctx_list.remove(&child);
    }
    while let Some(child) = reg_list.first_child() {
      reg_list.remove(&child);
    }
    while let Some(child) = reg_list_more.first_child() {
      reg_list_more.remove(&child);
    }
    let Some(row) = row else { return };
    let idx = row.index();
    if idx < 0 {
      return;
    }
    let Some(item) = model_sel.item(idx as u32) else { return };
    let Some(obj) = item.downcast_ref::<WatchpointRowObject>() else { return };
    let Some(rip) = parse_raw_rip(&obj.raw_rip()) else { return };
    *selected_rip_sel.write() = Some(rip);

    // Disasm tab — populate from cache if available
    let is_exec = obj.is_exec();
    let captured = d_c.try_read().and_then(|dr| {
      let bp = dr.breakpoints().iter().find(|b| b.id == bp_id)?;
      let hit = bp.hits.iter().rev().find(|h| h.rip == rip)?;
      Some((hit.clone(), bp.address as u64, bp.size))
    });
    // The culprit is the instruction that actually triggered the hit.  Cache
    // by culprit address so the arrow lands on the same instruction shown in
    // the hit list.
    let culprit = captured.as_ref().and_then(|(hit, watched, size)| culprit_instr_for_hit(&d_c, hit, *watched, *size, is_exec));
    let culprit_addr = culprit.as_ref().map(|c| c.address).unwrap_or(obj.culprit());
    let disasm_lines = {
      let mut cache = disasm_cache_c.lock().unwrap();
      if let Some(lines) = cache.get(&culprit_addr) {
        Some(lines.clone())
      } else {
        let around = d_c.try_read().and_then(|d| d.disassemble_around(culprit_addr, 4, 4).ok());
        if let Some(instrs) = around {
          let culprit_pos = instrs.iter().position(|i| i.address == culprit_addr);
          let center = culprit_pos.unwrap_or(0);
          let ctx_before = 4usize;
          let ctx_after = 4usize;
          let (start, end) = (center.saturating_sub(ctx_before), (center + 1 + ctx_after).min(instrs.len()));
          // Live bytes for the changed-byte highlight, mirroring the main
          // disasm view (fresh read so diffs vs the captured instr show red).
          let first_addr = instrs.first().map(|i| i.address as usize);
          let last = instrs.last().map(|i| i.address);
          let current_bytes = first_addr.zip(last).and_then(|(fa, la)| {
            let len = (la as usize) - fa + (instrs.last().map(|i| i.bytes.len()).unwrap_or(0));
            d_c.try_read().and_then(|dr| dr.read_memory(fa, len).ok())
          });
          let mut lines = Vec::new();
          for (rel_i, instr) in instrs[start..end].iter().enumerate() {
            let abs_i = start + rel_i;
            let is_culprit = culprit_pos.map_or(false, |cp| abs_i == cp);
            let marker = if is_culprit { "→" } else { "  " };
            let curr = first_addr.and_then(|fa| current_bytes.as_ref().and_then(|cb| {
              let offset = instr.address as usize - fa;
              cb.get(offset..offset + instr.bytes.len())
            })).unwrap_or(&instr.bytes);
            // A single row has no neighbours to line up against, so the minimum
            // width is the only sensible choice here.
            let markup = format!("{} {}", marker, fmt_disasm(instr, curr, &cols.borrow(), &display_c, ADDR_MIN_WIDTH, ""));
            lines.push((instr.address, is_culprit, markup));
          }
          cache.insert(culprit_addr, lines.clone());
          Some(lines)
        } else {
          None
        }
      }
    };

    match disasm_lines {
      Some(lines) => {
        for line in &lines {
          let (addr, is_culprit, markup) = line;
          let lbl = gtk::Label::new(None);
          lbl.set_xalign(0.0);
          lbl.set_margin_start(8);
          lbl.set_margin_end(8);
          lbl.add_css_class("dbg-mono");
          if *is_culprit {
            lbl.add_css_class("current-instr");
          }
          lbl.set_markup(markup);
          let jump_addr = *addr;
          let gesture = gtk::GestureClick::new();
          gesture.set_button(1);
          gesture.connect_pressed(move |_, n_press, _, _| {
            if n_press >= 2 {
              if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
                let _ = sender.send((jump_addr, "disasm".to_string()));
              }
            }
          });
          lbl.add_controller(gesture);
          ctx_list.append(&lbl);
        }
      }
      None => {
        let lbl = gtk::Label::new(Some("Failed to disassemble context"));
        lbl.set_margin_all(8);
        ctx_list.append(&lbl);
      }
    }
    ctx_list.set_visible(true);

    // Registers tab — bitness-aware, individual rows with double-click to copy
    let bitness = d_c.try_read().and_then(|d| d.bitness()).unwrap_or(64);
    let regs_hit = d_c.try_read().and_then(|d| {
      let bps = d.breakpoints().to_vec();
      let bp = bps.iter().find(|b| b.id == bp_id_c)?;
      bp.hits.iter().rev().find(|h| h.rip == rip).cloned()
    });
    if let Some(hit) = regs_hit {
      *reg_fp_cache_sel.lock() = Some((rip, regs_fingerprint(&hit.registers, hit.fpu.as_ref())));
      populate_registers(&reg_list, &reg_list_more, &hit, culprit.as_ref(), bitness, &cols_sel.borrow());
    } else {
      let lbl = gtk::Label::new(Some("No register data available"));
      lbl.set_margin_all(8);
      reg_list.append(&lbl);
      let lbl_more = gtk::Label::new(Some("No register data available"));
      lbl_more.set_margin_all(8);
      reg_list_more.append(&lbl_more);
    }
    reg_list.set_visible(true);
    reg_list_more.set_visible(true);
  });

  let model_act = model.clone();
  listbox.connect_row_activated(move |_lb, row| {
    let idx = row.index();
    if idx < 0 {
      return;
    }
    if let Some(item) = model_act.item(idx as u32) {
      if let Some(obj) = item.downcast_ref::<WatchpointRowObject>() {
        // Jump to the displayed culprit instruction (the instruction the row
        // actually shows), not the raw saved RIP.
        if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
          let _ = sender.send((obj.culprit(), "disasm".to_string()));
        }
      }
    }
  });

  // Initial population
  let cols_init = cols_build.clone();
  let init_rows: Vec<HitRow> = build_hit_rows(&d, bp, &cols_init.borrow(), &display, is_exec);
  {
    let mut reg = registry.lock().unwrap();
    for row in &init_rows {
      reg.insert(row.raw, row.clone());
    }
  }
  let gos: Vec<gtk::glib::Object> = init_rows.iter().map(|r| r.obj.clone().upcast::<gtk::glib::Object>()).collect();
  model.replace_all(&gos);

  // A target exit lowers the breakpoint's enabled flag in the shared Accessor.
  // Reflect that in the toggle without issuing a DisableBp against a dead target.
  let bp_t_state = bp_toggle.clone();

  // Auto-refresh timer — updates hit counts + auto-refreshes registers for selected row
  let d_t = d.clone();
  let aps_t = aps.clone();
  let listbox_t = listbox.clone();
  let model_t = model.clone();
  let cols_t = cols_build.clone();
  let display_t = display.clone();
  let disasm_cache_t = disasm_cache.clone();
  let bp_id_t = bp_id;
  let selected_rip_t = selected_rip.clone();
  let registry_t = registry.clone();
  let reg_fp_cache_t = reg_fp_cache.clone();
  let toggle_t = toggle_btn.clone();
  let toggle_state_t = bp_t_state.clone();
  let update_ctx_t = update_ctx.clone();
  let last_update_ctx_t = last_update_ctx.clone();
  let last_hit_count_t = Rc::new(Cell::new(bp.hit_count));
  let _timer = gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
    let palette_change = syntax_colors_if_changed(&aps_t, &cols_t.borrow());
    if let Some(fresh) = palette_change {
      *cols_t.borrow_mut() = fresh.clone();
      disasm_cache_t.lock().unwrap().clear();
      reg_fp_cache_t.lock().take();
      let bp = d_t.read().breakpoints().iter().find(|b| b.id == bp_id_t).cloned();
      let rows = bp.as_ref().map(|bp| build_hit_rows(&d_t, bp, &fresh, &display_t, is_exec)).unwrap_or_default();
      {
        let mut reg = registry_t.lock().unwrap();
        reg.clear();
        for row in &rows {
          reg.insert(row.raw, row.clone());
        }
      }
      let objs: Vec<gtk::glib::Object> = rows.iter().map(|r| r.obj.clone().upcast::<gtk::glib::Object>()).collect();
      model_t.replace_all(&objs);
      if let Some(sel) = listbox_t.selected_row() {
        let idx = sel.index();
        listbox_t.unselect_all();
        if idx >= 0 {
          if let Some(row) = listbox_t.row_at_index(idx) {
            listbox_t.select_row(Some(&row));
          }
        }
      }
    }
    match crate::cached_bp_state(&aps_t, bp_id_t) {
      crate::CachedBpState::Enabled => {}
      crate::CachedBpState::Unreadable => {
        crate::log!("[bp] toggle bp={} cache unreadable; keeping toggle as-is", bp_id_t);
      }
      state => {
        if toggle_state_t.pending() {
          crate::log!("[bp] toggle bp={} pending; skipping cache-driven reset", bp_id_t);
        } else if toggle_t.is_active() {
          crate::log!("[bp] toggle bp={} cache {:?}; syncing toggle off", bp_id_t, state);
          toggle_state_t.set_active(&toggle_t, false);
        }
        return gtk::glib::ControlFlow::Continue;
      }
    }
    refresh_tp_model(&registry_t, &model_t, &d_t, bp_id_t, &cols_t.borrow(), &display_t, is_exec);
    let update_ctx_now = update_ctx_t.get();
    if update_ctx_now != last_update_ctx_t.get() {
      last_update_ctx_t.set(update_ctx_now);
      reg_fp_cache_t.lock().take();
    }
    let bp_snapshot = d_t.read().breakpoints().iter().find(|b| b.id == bp_id_t).cloned();
    if let Some(bp_s) = bp_snapshot {
      let bitness = d_t.try_read().and_then(|d| d.bitness()).unwrap_or(64);
      if update_ctx_now {
        if bp_s.hit_count != last_hit_count_t.get() {
          last_hit_count_t.set(bp_s.hit_count);
          if let Some(hit) = bp_s.hits.last() {
            let culprit = culprit_instr_for_hit(&d_t, hit, bp_s.address as u64, bp_s.size, is_exec);
            populate_registers(&reg_list_t, &reg_list_more_t, hit, culprit.as_ref(), bitness, &cols_t.borrow());
          }
        }
      } else if let Some(rip) = *selected_rip_t.read() {
        let regs_hit = bp_s.hits.iter().rev().find(|h| h.rip == rip).cloned();
        if let Some(hit) = regs_hit {
          let fp = regs_fingerprint(&hit.registers, hit.fpu.as_ref());
          let same = {
            let cache = reg_fp_cache_t.lock();
            match cache.as_ref() {
              Some((r, f)) => *r == rip && f == &fp,
              None => false,
            }
          };
          if same {
            return gtk::glib::ControlFlow::Continue;
          }
          *reg_fp_cache_t.lock() = Some((rip, fp));
          let culprit = culprit_instr_for_hit(&d_t, &hit, bp_s.address as u64, bp_s.size, is_exec);
          populate_registers(&reg_list_t, &reg_list_more_t, &hit, culprit.as_ref(), bitness, &cols_t.borrow());
        }
      }
    }
    gtk::glib::ControlFlow::Continue
  });
  std::mem::forget(_timer);

  // Enable/disable watchpoint
  let tsk_s = aps.read().tsk.ch.0.clone();
  bp_toggle.connect(&toggle_btn, tsk_s.clone(), bp_id);

  // Window closed → remove watchpoint (timer cancelled automatically)
  let close_tsk = tsk_s.clone();
  win.connect_close_request(move |_| {
    if WP_WINDOWS.with(|m| m.borrow_mut().remove(&bp_id).is_some()) {
      let _ = close_tsk.send(crate::WorkerTask::RemoveBp(bp_id, None));
    }
    gtk::glib::Propagation::Proceed
  });

  win.present();
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::time::{Duration, Instant};

  fn hit(rip: u64, age_ns: u64) -> black_box::WatchpointHit {
    black_box::WatchpointHit {
      rip,
      registers: black_box::Registers::default(),
      fpu: None,
      code_bytes: Vec::new(),
      code_before: Vec::new(),
      timestamp: Instant::now() - Duration::from_nanos(age_ns),
    }
  }

  #[test]
  fn tally_hits_empty() {
    assert_eq!(tally_hits(&[]), Vec::<(u64, u64)>::new());
  }

  #[test]
  fn tally_hits_counts_by_raw_in_first_appearance_order() {
    let v = tally_hits(&[hit(0xA, 3), hit(0xB, 2), hit(0xA, 1), hit(0xB, 0), hit(0xA, 4)]);
    assert_eq!(v, vec![(0xA, 3), (0xB, 2)]);
  }

  #[test]
  fn tally_hits_grows_single_location() {
    let v = tally_hits(&[hit(0x1000, 1), hit(0x1000, 0)]);
    assert_eq!(v, vec![(0x1000, 2)]);
  }

  #[test]
  fn site_count_prefers_backend_tallies() {
    // The backend's tally is authoritative on every trap; the capture count
    // is only a fallback for data synced from an older backend.
    let mut tallies = HashMap::new();
    tallies.insert(0x42u64, 5u64);
    assert_eq!(site_count(&tallies, 0x42, 3), 5);
    // Unknown site (or a backend without tallies) falls back to captures.
    assert_eq!(site_count(&tallies, 0x99, 7), 7);
    assert_eq!(site_count(&HashMap::new(), 0x42, 3), 3);
  }

  #[test]
  fn captured_bytes_decode_the_culprit_without_a_host_read() {
    let code = [0xA1, 0x00, 0xB6, 0xA2, 0x00, 0x8B, 0x40, 0x0C, 0x85, 0xC0, 0x74, 0x78, 0x8B, 0x58, 0x38];
    let mut regs = black_box::Registers::default();
    regs.rax = 0x7569b94;
    let instr = culprit_from_captured(&code, 0x50ac40, 0x7569bcc, 4, &regs, 32, black_box::DisasmSyntax::GHD)
      .expect("captured window must decode the access");
    assert_eq!(instr.address, 0x50ac3d);
    assert_eq!(instr.bytes, vec![0x8B, 0x58, 0x38]);
  }

  #[test]
  fn parse_raw_rip_variants() {
    assert_eq!(parse_raw_rip("0x6FFFF8F87507"), Some(0x6FFFF8F87507u64));
    assert_eq!(parse_raw_rip("0XAB"), Some(0xABu64));
    assert_eq!(parse_raw_rip("ABC"), Some(0xABCu64));
    assert_eq!(parse_raw_rip("z"), None);
  }

  #[test]
  fn norm_gpr_width_variants() {
    assert_eq!(norm_reg_token("rax"), Some("RAX".into()));
    assert_eq!(norm_reg_token("%eax"), Some("RAX".into()));
    assert_eq!(norm_reg_token("ax"), Some("RAX".into()));
    assert_eq!(norm_reg_token("al"), Some("RAX".into()));
    assert_eq!(norm_reg_token("ah"), Some("RAX".into()));
    assert_eq!(norm_reg_token("dl"), Some("RDX".into()));
    assert_eq!(norm_reg_token("r8d"), Some("R8".into()));
    assert_eq!(norm_reg_token("%r15w"), Some("R15".into()));
    assert_eq!(norm_reg_token("r8b"), Some("R8".into()));
    assert_eq!(norm_reg_token("r8"), Some("R8".into()));
    assert_eq!(norm_reg_token("rip"), Some("RIP".into()));
    assert_eq!(norm_reg_token("eflags"), Some("EFLAGS".into()));
    assert_eq!(norm_reg_token("rflags"), Some("EFLAGS".into()));
    assert_eq!(norm_reg_token("fs"), Some("FS".into()));
  }

  #[test]
  fn norm_fpu_vec_regs() {
    assert_eq!(norm_reg_token("st0"), Some("ST0".into()));
    assert_eq!(norm_reg_token("st(3)"), Some("ST3".into()));
    assert_eq!(norm_reg_token("xmm9"), Some("XMM9".into()));
    assert_eq!(norm_reg_token("ymm15"), Some("YMM15".into()));
    assert_eq!(norm_reg_token("zmm31"), Some("ZMM31".into()));
    assert_eq!(norm_reg_token("k7"), Some("k7".into()));
    assert_eq!(norm_reg_token("mxcsr"), Some("MXCSR".into()));
    assert_eq!(norm_reg_token("RAX"), Some("RAX".into()));
    assert_eq!(norm_reg_token("foo"), None);
    assert_eq!(norm_reg_token("r16"), None);
    assert_eq!(norm_reg_token("xmm"), None);
  }

  #[test]
  fn bitness_maps_to_32bit_row_set() {
    assert_eq!(display_name_for_bitness("RAX", 32), "EAX");
    assert_eq!(display_name_for_bitness("RSP", 32), "ESP");
    assert_eq!(display_name_for_bitness("RIP", 32), "EIP");
    assert_eq!(display_name_for_bitness("XMM3", 32), "XMM3");
    assert_eq!(display_name_for_bitness("RAX", 64), "RAX");
  }
}
