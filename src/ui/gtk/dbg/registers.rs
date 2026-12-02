use crate::{AppState, ui::gtk::{dbg::utils::pango_escape, script::engine::{highlight_ce, setup_ce_tags}, strings::Strings, widgets::lb::model::Model, wins::set::{syntax_colors_if_changed, SyntaxColors}}};
use black_box::{Accessor, FpuState, HostApi, Registers, detect_cpu_features};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, rc::Rc, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegFmt {
  Int(u16),
  F64,
  F32,
  Binary,
  Utf8,
  Utf16,
  Ascii,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegValueView {
  pub fmt: RegFmt,
  pub hex: bool,
}

const REG_INT_BITS: [u16; 7] = [8, 16, 32, 64, 128, 256, 512];
const DASH: &str = "\u{2014}";
const REG_NAME_WIDTH: usize = 8;
const REG_VALUE_COL: usize = REG_NAME_WIDTH + 2;
pub const EFLAGS_REG: usize = 17;
const EFLAGS_FLAGS: [(&str, u32, &str); 9] = [
  ("CF", 0, "Carry flag"),
  ("PF", 2, "Parity flag"),
  ("AF", 4, "Auxiliary carry flag"),
  ("ZF", 6, "Zero flag"),
  ("SF", 7, "Sign flag"),
  ("TF", 8, "Trap flag"),
  ("IF", 9, "Interrupt enable flag"),
  ("DF", 10, "Direction flag"),
  ("OF", 11, "Overflow flag"),
];

impl RegFmt {
  pub fn bits(self) -> Option<usize> {
    match self {
      Self::Int(bits) => Some(bits as usize),
      _ => None,
    }
  }

  pub fn is_int(self) -> bool {
    matches!(self, Self::Int(_))
  }
}

fn fmt_label(fmt: RegFmt) -> String {
  match fmt {
    RegFmt::Int(8) => Strings::DbgHexSizeInt8.get(),
    RegFmt::Int(16) => Strings::DbgHexSizeInt16.get(),
    RegFmt::Int(32) => Strings::DbgHexSizeInt32.get(),
    RegFmt::Int(64) => Strings::DbgHexSizeInt64.get(),
    RegFmt::Int(128) => Strings::DbgHexSizeInt128.get(),
    RegFmt::Int(256) => Strings::DbgHexSizeInt256.get(),
    RegFmt::Int(512) => Strings::DbgHexSizeInt512.get(),
    RegFmt::Int(_) => DASH.into(),
    RegFmt::F64 => Strings::DbgRegFmtFloat64.get(),
    RegFmt::F32 => Strings::DbgRegFmtFloat32.get(),
    RegFmt::Binary => Strings::DbgRegFmtBinary.get(),
    RegFmt::Utf8 => Strings::DbgRegFmtUtf8.get(),
    RegFmt::Utf16 => Strings::DbgRegFmtUtf16.get(),
    RegFmt::Ascii => Strings::DbgRegFmtAscii.get(),
  }
}

fn fmt_string_list(formats: &[RegFmt]) -> gtk::StringList {
  let labels: Vec<String> = formats.iter().map(|&f| fmt_label(f)).collect();
  let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
  gtk::StringList::new(&refs)
}

pub fn reg_formats_for_len(len: usize) -> Vec<RegFmt> {
  let bits = len * 8;
  let mut formats: Vec<RegFmt> = REG_INT_BITS.iter().filter(|&&b| b as usize <= bits).map(|&b| RegFmt::Int(b)).collect();
  if len >= 8 {
    formats.push(RegFmt::F64);
  }
  if len >= 4 {
    formats.push(RegFmt::F32);
  }
  formats.extend([RegFmt::Binary, RegFmt::Utf8, RegFmt::Utf16, RegFmt::Ascii]);
  formats
}

fn largest_int_bits(len: usize) -> u16 {
  let bits = len * 8;
  REG_INT_BITS.iter().rev().find(|&&b| b as usize <= bits).copied().unwrap_or(REG_INT_BITS[0])
}

pub fn clamp_view_for_len(view: RegValueView, len: usize) -> RegValueView {
  let formats = reg_formats_for_len(len);
  let fmt = if formats.contains(&view.fmt) { view.fmt } else { RegFmt::Int(largest_int_bits(len)) };
  RegValueView { fmt, hex: view.hex && fmt.is_int() }
}

fn native_to_le(bytes: &[u8]) -> Vec<u8> {
  if cfg!(target_endian = "little") { bytes.to_vec() } else { bytes.iter().rev().copied().collect() }
}

fn le_to_native(bytes: &[u8]) -> Vec<u8> {
  if cfg!(target_endian = "little") { bytes.to_vec() } else { bytes.iter().rev().copied().collect() }
}

fn low_bytes(bytes: &[u8], width: usize) -> Vec<u8> {
  if cfg!(target_endian = "little") { bytes[..width].to_vec() } else { bytes[bytes.len() - width..].to_vec() }
}

fn resize_numeric(mut bytes: Vec<u8>, len: usize) -> Vec<u8> {
  if cfg!(target_endian = "little") {
    bytes.resize(len, 0);
    bytes.truncate(len);
  } else if bytes.len() >= len {
    bytes.drain(..bytes.len() - len);
  } else {
    let mut padded = vec![0u8; len - bytes.len()];
    padded.extend_from_slice(&bytes);
    bytes = padded;
  }
  bytes
}

fn resize_bytes(mut bytes: Vec<u8>, len: usize) -> Vec<u8> {
  bytes.resize(len, 0);
  bytes.truncate(len);
  bytes
}

fn unsigned_decimal(bytes: &[u8]) -> String {
  let mut limbs = native_to_le(bytes);
  let mut digits = Vec::new();
  loop {
    let mut remainder = 0u32;
    for limb in limbs.iter_mut().rev() {
      let current = (remainder << 8) | *limb as u32;
      *limb = (current / 10) as u8;
      remainder = current % 10;
    }
    digits.push((b'0' + remainder as u8) as char);
    if limbs.iter().all(|&b| b == 0) {
      break;
    }
  }
  digits.iter().rev().collect()
}

fn unsigned_hex(bytes: &[u8]) -> String {
  let limbs = native_to_le(bytes);
  let mut out = String::from("0x");
  for byte in limbs.iter().rev() {
    out.push_str(&format!("{byte:02X}"));
  }
  out
}

fn format_uint(bytes: &[u8], hex: bool) -> String {
  if hex {
    unsigned_hex(bytes)
  } else {
    unsigned_decimal(bytes)
  }
}

pub fn format_reg_value(bytes: &[u8], view: RegValueView) -> String {
  match view.fmt {
    RegFmt::Int(bits) => {
      let width = bits as usize / 8;
      if bytes.len() < width { DASH.into() } else { format_uint(&low_bytes(bytes, width), view.hex) }
    }
    RegFmt::F64 => {
      if bytes.len() >= 8 { black_box::shorten_float(&f64::from_ne_bytes(bytes[..8].try_into().unwrap_or([0; 8])).to_string()) } else { DASH.into() }
    }
    RegFmt::F32 => {
      if bytes.len() >= 4 { black_box::shorten_float(&f32::from_ne_bytes(bytes[..4].try_into().unwrap_or([0; 4])).to_string()) } else { DASH.into() }
    }
    RegFmt::Binary => bytes.iter().map(|b| format!("{b:08b}")).collect::<Vec<_>>().join(" "),
    RegFmt::Utf8 => String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| format!("{DASH} invalid utf-8 {DASH}")),
    RegFmt::Utf16 => {
      let values: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
      String::from_utf16(&values).map(|s| s.replace('\0', "\u{2400}")).unwrap_or_else(|_| format!("{DASH} invalid utf-16 {DASH}"))
    }
    RegFmt::Ascii => bytes.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { (b as char).to_string() } else { format!("\\x{b:02x}") }).collect::<String>(),
  }
}

pub fn format_all_slices(bytes: &[u8], view: RegValueView) -> String {
  let elem_size = match view.fmt {
    RegFmt::Int(bits) => bits as usize / 8,
    RegFmt::F64 => 8,
    RegFmt::F32 => 4,
    _ => return format_reg_value(bytes, view),
  };
  if bytes.len() <= elem_size {
    return format_reg_value(bytes, view);
  }
  let count = bytes.len() / elem_size;
  (0..count)
    .map(|i| {
      let off = if cfg!(target_endian = "little") { i * elem_size } else { bytes.len() - (i + 1) * elem_size };
      format_reg_value(&bytes[off..off + elem_size], view)
    })
    .collect::<Vec<_>>()
    .join("\n")
}

fn parse_uint_digits(digits: &str, radix: u32, width: usize) -> Option<Vec<u8>> {
  let mut limbs = vec![0u8; width];
  for c in digits.chars() {
    let digit = c.to_digit(radix)?;
    let mut carry = digit;
    for limb in limbs.iter_mut() {
      let current = *limb as u32 * radix + carry;
      *limb = current as u8;
      carry = current >> 8;
    }
    if carry != 0 {
      return None;
    }
  }
  Some(le_to_native(&limbs))
}

pub fn parse_reg_value(text: &str, view: RegValueView, len: usize) -> Result<Vec<u8>, String> {
  let text = text.trim();
  if text.is_empty() {
    return Err("empty value".into());
  }
  match view.fmt {
    RegFmt::Int(bits) => {
      let width = (bits as usize / 8).min(len);
      let error = || format!("{text} does not fit {bits}-bit unsigned");
      let (radix, digits) = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        (16, hex.trim())
      } else {
        (10, text)
      };
      if digits.is_empty() {
        return Err(error());
      }
      parse_uint_digits(digits, radix, width).map(|bytes| resize_numeric(bytes, len)).ok_or_else(error)
    }
    RegFmt::F64 => {
      if len < 8 {
        return Err("f64 needs 8 bytes".into());
      }
      text.parse::<f64>().map(|v| resize_numeric(v.to_ne_bytes().to_vec(), len)).map_err(|e| e.to_string())
    }
    RegFmt::F32 => {
      if len < 4 {
        return Err("f32 needs 4 bytes".into());
      }
      text.parse::<f32>().map(|v| resize_numeric(v.to_ne_bytes().to_vec(), len)).map_err(|e| e.to_string())
    }
    RegFmt::Binary => {
      let digits: String = text.strip_prefix("0b").unwrap_or(text).chars().filter(|c| *c == '0' || *c == '1').collect();
      let bits = len * 8;
      if digits.len() != bits {
        return Err(format!("expected exactly {bits} bits"));
      }
      let bytes: Option<Vec<u8>> = digits.as_bytes().chunks(8).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 2).ok()).collect();
      bytes.ok_or_else(|| "invalid binary value".into())
    }
    RegFmt::Utf8 | RegFmt::Ascii => Ok(resize_bytes(text.as_bytes().to_vec(), len)),
    RegFmt::Utf16 => Ok(resize_bytes(text.encode_utf16().flat_map(u16::to_ne_bytes).collect(), len)),
  }
}

pub const REG_NAMES_64: [&str; 26] = ["RAX", "RBX", "RCX", "RDX", "RSI", "RDI", "RBP", "RSP", "R8", "R9", "R10", "R11", "R12", "R13", "R14", "R15", "RIP", "EFLAGS", "CS", "SS", "DS", "ES", "FS", "GS", "FS_BASE", "GS_BASE"];
pub const REG_NAMES_32: [&str; 18] = ["EAX", "EBX", "ECX", "EDX", "ESI", "EDI", "EBP", "ESP", "EIP", "EFLAGS", "CS", "SS", "DS", "ES", "FS", "GS", "FS_BASE", "GS_BASE"];
pub const REG_NAMES: [&str; 26] = REG_NAMES_64;

pub fn reg_names(bitness: u32) -> &'static [&'static str] { if bitness == 32 { &REG_NAMES_32 } else { &REG_NAMES_64 } }

pub fn reg_value(regs: &Registers, i: usize) -> u64 {
  match i {
    0 => regs.rax,
    1 => regs.rbx,
    2 => regs.rcx,
    3 => regs.rdx,
    4 => regs.rsi,
    5 => regs.rdi,
    6 => regs.rbp,
    7 => regs.rsp,
    8 => regs.r8,
    9 => regs.r9,
    10 => regs.r10,
    11 => regs.r11,
    12 => regs.r12,
    13 => regs.r13,
    14 => regs.r14,
    15 => regs.r15,
    16 => regs.rip,
    17 => regs.eflags,
    18 => regs.cs,
    19 => regs.ss,
    20 => regs.ds,
    21 => regs.es,
    22 => regs.fs,
    23 => regs.gs,
    24 => regs.fs_base,
    25 => regs.gs_base,
    _ => 0,
  }
}

pub const REG_MXCSR: usize = 26;
pub const REG_ST_BASE: usize = 27;
pub const REG_ST_COUNT: usize = 8;
pub const REG_XMM_BASE: usize = 35;
pub const REG_XMM_COUNT: usize = 16;
pub const REG_YMM_BASE: usize = 51;
pub const REG_YMM_COUNT: usize = 16;
pub const REG_ZMM_BASE: usize = 67;
pub const REG_ZMM_COUNT: usize = 32;
pub const REG_OPMASK_BASE: usize = 99;
pub const REG_OPMASK_COUNT: usize = 8;

pub fn reg_name(idx: usize) -> Option<String> {
  if idx < REG_NAMES.len() {
    return Some(REG_NAMES[idx].to_string());
  }
  match idx {
    REG_MXCSR => Some("MXCSR".into()),
    i if i >= REG_ST_BASE && i < REG_ST_BASE + REG_ST_COUNT => Some(format!("ST{}", i - REG_ST_BASE)),
    i if i >= REG_XMM_BASE && i < REG_XMM_BASE + REG_XMM_COUNT => Some(format!("XMM{}", i - REG_XMM_BASE)),
    i if i >= REG_YMM_BASE && i < REG_YMM_BASE + REG_YMM_COUNT => Some(format!("YMM{}", i - REG_YMM_BASE)),
    i if i >= REG_ZMM_BASE && i < REG_ZMM_BASE + REG_ZMM_COUNT => Some(format!("ZMM{}", i - REG_ZMM_BASE)),
    i if i >= REG_OPMASK_BASE && i < REG_OPMASK_BASE + REG_OPMASK_COUNT => Some(format!("k{}", i - REG_OPMASK_BASE)),
    _ => None,
  }
}

pub fn reg_raw_bytes(regs: &Registers, fpu: &FpuState, idx: usize, bitness: u32) -> Option<Vec<u8>> {
  if idx < REG_NAMES.len() {
    let bytes = reg_value(regs, idx).to_ne_bytes().to_vec();
    return Some(if bitness == 32 { bytes[..4].to_vec() } else { bytes });
  }
  match idx {
    REG_MXCSR => Some(fpu.mxcsr.to_ne_bytes().to_vec()),
    i if i >= REG_ST_BASE && i < REG_ST_BASE + REG_ST_COUNT => fpu.st.get(i - REG_ST_BASE).map(|v| v.to_vec()),
    i if i >= REG_XMM_BASE && i < REG_XMM_BASE + REG_XMM_COUNT => fpu.xmm.get(i - REG_XMM_BASE).map(|v| v.to_vec()),
    i if i >= REG_YMM_BASE && i < REG_YMM_BASE + REG_YMM_COUNT => fpu.ymm.get(i - REG_YMM_BASE).map(|v| v.to_vec()),
    i if i >= REG_ZMM_BASE && i < REG_ZMM_BASE + REG_ZMM_COUNT => fpu.zmm.get(i - REG_ZMM_BASE).map(|v| v.to_vec()),
    i if i >= REG_OPMASK_BASE && i < REG_OPMASK_BASE + REG_OPMASK_COUNT => fpu.opmask.get(i - REG_OPMASK_BASE).map(|v| v.to_ne_bytes().to_vec()),
    _ => None,
  }
}

pub fn fmt_eflags(val: u64) -> String {
  let render = |range: &[(&str, u32, &str)]| {
    range.iter().map(|(n, b, _)| format!("{}={}", n, (val >> b) & 1)).collect::<Vec<_>>().join(" ")
  };
  format!("{}\n{}{}", render(&EFLAGS_FLAGS[..5]), " ".repeat(REG_VALUE_COL), render(&EFLAGS_FLAGS[5..]))
}

fn gp_width(bitness: u32) -> usize {
  if bitness == 32 { 4 } else { 8 }
}

fn gp_bytes_from_value(value: u64, bitness: u32) -> Vec<u8> {
  let width = gp_width(bitness);
  resize_numeric(le_to_native(&value.to_le_bytes()[..width]), width)
}

fn gp_value_from_bytes(bytes: &[u8], bitness: u32) -> u64 {
  let width = gp_width(bitness).min(bytes.len());
  u64::from_ne_bytes(resize_numeric(low_bytes(bytes, width), 8).try_into().unwrap_or([0; 8]))
}

fn apply_gp_register(fi: usize, bytes: &[u8], bitness: u32, dbg: &Arc<RwLock<Accessor>>, handle: &Option<black_box::DbgHandle>, win: &gtk::Window, aps: &Arc<RwLock<AppState>>) -> bool {
  let mut regs = if let Some(h) = handle {
    match h.registers() {
      Ok(r) => r,
      Err(e) => {
        crate::ui::gtk::notify::notify(win, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e.to_string()));
        return false;
      }
    }
  } else {
    match dbg.read().registers() {
      Ok(r) => r,
      Err(e) => {
        crate::ui::gtk::notify::notify(win, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e.to_string()));
        return false;
      }
    }
  };
  let value = gp_value_from_bytes(bytes, bitness);
  match fi {
    0 => regs.rax = value,
    1 => regs.rbx = value,
    2 => regs.rcx = value,
    3 => regs.rdx = value,
    4 => regs.rsi = value,
    5 => regs.rdi = value,
    6 => regs.rbp = value,
    7 => regs.rsp = value,
    8 => regs.r8 = value,
    9 => regs.r9 = value,
    10 => regs.r10 = value,
    11 => regs.r11 = value,
    12 => regs.r12 = value,
    13 => regs.r13 = value,
    14 => regs.r14 = value,
    15 => regs.r15 = value,
    16 => regs.rip = value,
    17 => regs.eflags = value,
    18 => regs.cs = value,
    19 => regs.ss = value,
    20 => regs.ds = value,
    21 => regs.es = value,
    22 => regs.fs = value,
    23 => regs.gs = value,
    24 => regs.fs_base = value,
    25 => regs.gs_base = value,
    _ => {
      crate::ui::gtk::notify::notify(win, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), "unknown general-purpose register"));
      return false;
    }
  }
  let result = if let Some(h) = handle { h.set_registers(&regs) } else { dbg.write().set_registers(&regs) };
  match result {
    Ok(_) => {
      win.close();
      let _ = aps.read().refresh.ch.0.send(());
      true
    }
    Err(e) => {
      crate::ui::gtk::notify::notify(win, aps, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e.to_string()));
      false
    }
  }
}

#[derive(Clone)]
pub struct RegInspectorControls {
  pub type_dd: gtk::DropDown,
  pub hex_cb: gtk::CheckButton,
  pub formats: Rc<RefCell<Vec<RegFmt>>>,
  pub syncing: Rc<Cell<bool>>,
}

impl RegInspectorControls {
  fn new(len: usize, type_dd: gtk::DropDown, hex_cb: gtk::CheckButton) -> Self {
    let formats = reg_formats_for_len(len);
    let initial = formats.iter().rposition(|f| f.is_int()).unwrap_or(0);
    type_dd.set_model(Some(&fmt_string_list(&formats)));
    type_dd.set_selected(initial as u32);
    hex_cb.set_active(true);
    hex_cb.set_sensitive(true);
    Self { type_dd, hex_cb, formats: Rc::new(RefCell::new(formats)), syncing: Rc::new(Cell::new(false)) }
  }

  pub fn current(&self) -> RegValueView {
    let index = self.type_dd.selected() as usize;
    let fmt = self.formats.borrow().get(index).copied().unwrap_or(RegFmt::F64);
    RegValueView { fmt, hex: fmt.is_int() && self.hex_cb.is_active() }
  }

  fn sync(&self, len: usize) {
    let formats = reg_formats_for_len(len);
    let current = self.current();
    let needs_rebuild = self.formats.borrow().as_slice() != formats.as_slice();
    let index = formats.iter().position(|&f| f == current.fmt).unwrap_or(0);
    self.syncing.set(true);
    if needs_rebuild {
      self.type_dd.set_model(Some(&fmt_string_list(&formats)));
      *self.formats.borrow_mut() = formats;
    }
    if self.type_dd.selected() as usize != index {
      self.type_dd.set_selected(index as u32);
    }
    self.syncing.set(false);
    self.hex_cb.set_sensitive(self.current().fmt.is_int());
  }
}

pub fn connect_inspector_controls(controls: &RegInspectorControls, refresh: Rc<dyn Fn()>) {
  let type_c = controls.clone();
  let type_refresh = refresh.clone();
  controls.type_dd.connect_selected_notify(move |_| {
    if !type_c.syncing.get() {
      type_refresh();
    }
  });
  let hex_c = controls.clone();
  controls.hex_cb.connect_toggled(move |_| {
    if !hex_c.syncing.get() {
      refresh();
    }
  });
}

pub struct RegisterWidgets {
  pub gp_model: Model,
  pub gp_cache: Rc<RefCell<Vec<String>>>,
  pub gp_lb: gtk::ListBox,
  pub more_model: Model,
  pub more_cache: Rc<RefCell<Vec<String>>>,
  pub more_lb: gtk::ListBox,
  pub sel_reg: Rc<RefCell<Option<usize>>>,
  pub sel_tab: Rc<RefCell<bool>>, // false = GP, true = More
  pub ins_frame: gtk::Frame,
  pub ins_name_lbl: gtk::Label,
  pub ins_val_lbl: gtk::Label,
  pub ins_interp_lbl: gtk::Label,
  pub ins_controls: RegInspectorControls,
}

pub(super) fn mk_reg_listbox(model: &Model) -> gtk::ListBox {
  let lb = gtk::ListBox::new();
  lb.set_activate_on_single_click(false);
  lb.set_selection_mode(gtk::SelectionMode::Multiple);
  lb.set_focusable(false);
  lb.bind_model(Some(model), |item| {
    let s = item.downcast_ref::<gtk::StringObject>().unwrap().string();
    let lbl = gtk::Label::new(None);
    lbl.set_xalign(0.0);
    lbl.set_yalign(0.5);
    lbl.add_css_class("dbg-mono");
    lbl.set_markup(&s);
    lbl.set_selectable(false);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&lbl));
    row.upcast::<gtk::Widget>()
  });
  lb
}

/// Shared widget handles for the registers panel (GP + More tabs + inspector).
/// Created by `build_regs_panel_core`; consumed by both the debugger and trace window.
pub struct RegsPanelWidgets {
  pub gp_model: Model,
  pub gp_cache: Rc<RefCell<Vec<String>>>,
  pub gp_lb: gtk::ListBox,
  pub more_model: Model,
  pub more_cache: Rc<RefCell<Vec<String>>>,
  pub more_lb: gtk::ListBox,
  pub regs_paned: gtk::Paned,
  pub ins_frame: gtk::Frame,
  pub ins_name_lbl: gtk::Label,
  pub ins_val_lbl: gtk::Label,
  pub ins_interp_lbl: gtk::Label,
  pub ins_controls: RegInspectorControls,
  pub sel_reg: Rc<RefCell<Option<usize>>>,
  pub sel_tab: Rc<RefCell<bool>>,
}

/// Build the complete registers panel widget tree: GP+More notebook, inspector frame
/// with toggle/copy/dropdown/value-scroll/interp, and vertical paned.
/// Does NOT wire selection handlers or context menus — callers do that themselves.
pub fn build_regs_panel_core() -> RegsPanelWidgets {
  let consts = crate::CONSTS.clone();

  // ── GP tab ──
  let gp_model = Model::new();
  let gp_cache: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
  let gp_lb = mk_reg_listbox(&gp_model);
  let gp_sw = gtk::ScrolledWindow::new();
  gp_sw.set_overlay_scrolling(false);
  gp_sw.set_child(Some(&gp_lb));
  gp_sw.set_vexpand(true);

  // ── More tab ──
  let more_model = Model::new();
  let more_cache: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
  let more_lb = mk_reg_listbox(&more_model);
  let more_sw = gtk::ScrolledWindow::new();
  more_sw.set_overlay_scrolling(false);
  more_sw.set_child(Some(&more_lb));
  more_sw.set_vexpand(true);

  // ── Notebook ──
  let notebook = gtk::Notebook::new();
  notebook.append_page(&gp_sw, Some(&gtk::Label::new(Some("GP"))));
  notebook.append_page(&more_sw, Some(&gtk::Label::new(Some("More"))));
  notebook.set_vexpand(true);

  // ── Inspector frame ──
  let ins_frame = gtk::Frame::new(None);
  let ins_box = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  ins_box.set_margin_top(consts.margin / 2);
  ins_box.set_margin_bottom(consts.margin / 2);
  ins_box.set_margin_start(consts.margin);
  ins_box.set_margin_end(consts.margin);

  // Toggle row: register name + collapse/expand button
  let ins_tog_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  ins_box.append(&ins_tog_box);

  let ins_name_lbl = gtk::Label::new(None);
  ins_name_lbl.add_css_class("heading");
  ins_tog_box.append(&ins_name_lbl);

  let ins_toggle = gtk::ToggleButton::new();
  ins_toggle.set_hexpand(true);
  ins_toggle.add_css_class("flat");
  ins_toggle.add_css_class("toggle-narrow");
  let arrow_lbl = gtk::Label::new(Some("\u{25B2}"));
  arrow_lbl.add_css_class("arrow-sm");
  ins_toggle.set_child(Some(&arrow_lbl));
  ins_tog_box.append(&ins_toggle);

  // Grid: type dropdown, copy button, value, interpretations
  let ins_grid = gtk::Grid::new();
  ins_grid.set_column_spacing(consts.upad);
  ins_grid.set_row_spacing(consts.upad / 2);
  let mut ir = 0i32;

  // Row 0: Type label + dropdown + hex toggle + copy button
  let ins_type_lbl = gtk::Label::new(Some("Type:"));
  ins_type_lbl.set_xalign(0.0);
  ins_grid.attach(&ins_type_lbl, 0, ir, 1, 1);

  let ins_type_dd = gtk::DropDown::from_strings(&["8-bit"]);
  ins_type_dd.set_hexpand(true);
  ins_grid.attach(&ins_type_dd, 1, ir, 1, 1);

  let ins_hex_cb = gtk::CheckButton::with_label(&Strings::DbgRegFmtHex.get());
  ins_hex_cb.set_tooltip_text(Some("Show integer values in hexadecimal"));
  ins_grid.attach(&ins_hex_cb, 2, ir, 1, 1);

  let ins_copy_btn = gtk::Button::new();
  ins_copy_btn.set_icon_name("edit-copy-symbolic");
  ins_copy_btn.set_tooltip_text(Some("Copy value to clipboard"));
  ins_grid.attach(&ins_copy_btn, 3, ir, 1, 1);
  ir += 1;

  // Row 1: value in a scrolled window
  let ins_val_lbl = gtk::Label::new(None);
  ins_val_lbl.set_xalign(0.0);
  ins_val_lbl.set_yalign(0.0);
  ins_val_lbl.set_selectable(true);
  let ins_sw = gtk::ScrolledWindow::new();
  ins_sw.set_min_content_height(60);
  ins_sw.set_child(Some(&ins_val_lbl));
  ins_sw.set_vexpand(true);
  ins_sw.set_hexpand(true);
  ins_grid.attach(&ins_sw, 0, ir, 4, 1);
  ir += 1;

  // Row 2: interpretations
  let ins_interp_lbl = gtk::Label::new(None);
  ins_interp_lbl.set_xalign(0.0);
  ins_interp_lbl.set_yalign(0.0);
  ins_interp_lbl.set_selectable(true);
  ins_interp_lbl.add_css_class("dim-label");
  ins_interp_lbl.set_visible(false);
  ins_grid.attach(&ins_interp_lbl, 0, ir, 4, 1);

  ins_box.append(&ins_grid);
  ins_frame.set_child(Some(&ins_box));
  ins_grid.set_visible(false);
  ins_frame.set_visible(false);

  // ── Vertical paned ──
  let regs_paned = gtk::Paned::new(gtk::Orientation::Vertical);
  regs_paned.set_start_child(Some(&notebook));
  regs_paned.set_end_child(Some(&ins_frame));
  regs_paned.set_position(i32::MAX);
  regs_paned.set_shrink_end_child(false);

  // ── Toggle button: show/hide ins_grid ──
  {
    let pane = regs_paned.clone();
    let grid = ins_grid.clone();
    ins_toggle.connect_toggled(move |btn| {
      let visible = !grid.is_visible();
      grid.set_visible(visible);
      if !visible {
        pane.set_position(pane.height());
      } else {
        pane.set_position((pane.height() as f32 * 0.7) as i32);
      }
      if let Some(child) = btn.child() {
        if let Ok(lbl) = child.downcast::<gtk::Label>() {
          lbl.set_label(if visible { "\u{25BC}" } else { "\u{25B2}" });
        }
      }
    });
  }

  // ── Copy button: copy value to clipboard ──
  {
    let ins_val = ins_val_lbl.clone();
    ins_copy_btn.connect_clicked(move |_| {
      kutility::gtk::GTKutility::copy_text(&ins_val.label());
    });
  }

  let ins_controls = RegInspectorControls::new(8, ins_type_dd, ins_hex_cb);
  let sel_reg: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
  let sel_tab: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

  RegsPanelWidgets {
    gp_model,
    gp_cache,
    gp_lb,
    more_model,
    more_cache,
    more_lb,
    regs_paned,
    ins_frame,
    ins_name_lbl,
    ins_val_lbl,
    ins_interp_lbl,
    ins_controls,
    sel_reg,
    sel_tab,
  }
}

fn empty_fpu() -> FpuState {
  FpuState { mxcsr: 0, st: [[0; 10]; 8], xmm: [[0; 16]; 16], ymm: [[0; 32]; 16], zmm: [[0; 64]; 32], opmask: [0; 8] }
}

#[derive(Clone)]
struct RegisterContext {
  fi: usize,
  name: String,
  bytes: Vec<u8>,
  bitness: u32,
  line: String,
  value: String,
}

struct RegisterContextSet {
  rows: Vec<RegisterContext>,
  primary: usize,
}

fn row_label_text(row: &gtk::ListBoxRow) -> String {
  row.child().and_then(|w| w.downcast::<gtk::Label>().ok()).map(|l| l.label().to_string()).unwrap_or_default()
}

fn eflags_raw_text(bytes: &[u8], bitness: u32) -> String {
  let digits = gp_width(bitness) * 2;
  format!("0x{:0digits$X}", gp_value_from_bytes(bytes, bitness), digits = digits)
}

fn build_register_contexts(lb: &gtk::ListBox, primary_row: &gtk::ListBoxRow, is_more: bool, bitness: u32, regs: &Registers, fpu: &FpuState, view: RegValueView, has_avx: bool, has_avx512: bool) -> Option<RegisterContextSet> {
  let mut rows = lb.selected_rows();
  let primary_index = primary_row.index();
  if !rows.iter().any(|r| r.index() == primary_index) {
    rows.push(primary_row.clone());
  }
  let mut primary = 0usize;
  let mut contexts = Vec::with_capacity(rows.len());
  for (pos, row) in rows.iter().enumerate() {
    if row.index() == primary_index {
      primary = pos;
    }
    let idx = row.index() as usize;
    let fi = if is_more { more_field_index(idx, has_avx, has_avx512) } else { gp_field_index(idx, bitness) };
    let name = if is_more { reg_name(fi).unwrap_or_default() } else { reg_names(bitness).get(idx).copied().unwrap_or("?").to_string() };
    let Some(bytes) = reg_raw_bytes(regs, fpu, fi, bitness) else { continue };
    let value = format_all_slices(&bytes, view);
    contexts.push(RegisterContext { fi, name, bytes, bitness, line: row_label_text(row), value });
  }
  if contexts.is_empty() { None } else { Some(RegisterContextSet { rows: contexts, primary }) }
}

fn copy_displayed_text(set: &RegisterContextSet) -> String {
  set.rows.iter().map(|r| r.line.clone()).collect::<Vec<_>>().join("\n")
}

fn copy_value_text(set: &RegisterContextSet) -> String {
  set.rows.iter().map(|r| r.value.clone()).collect::<Vec<_>>().join("\n")
}

fn copy_raw_text(set: &RegisterContextSet) -> Option<String> {
  let values = set.rows.iter().filter(|r| r.fi == EFLAGS_REG).map(|r| eflags_raw_text(&r.bytes, r.bitness)).collect::<Vec<_>>();
  if values.is_empty() { None } else { Some(values.join("\n")) }
}

fn connect_register_selection(lb: &gtk::ListBox, is_more: bool, sel_tab: Rc<RefCell<bool>>, sel_reg: Rc<RefCell<Option<usize>>>, ins_frame: gtk::Frame, ins_name_lbl: gtk::Label, ins_val_lbl: gtk::Label, ins_interp_lbl: gtk::Label, ins_controls: RegInspectorControls, aps: Arc<RwLock<AppState>>, dbg: Arc<RwLock<Accessor>>, cols: Rc<RefCell<SyntaxColors>>, has_avx: bool, has_avx512: bool) {
  let last: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));
  let lb_last = lb.clone();
  let last_row_selected = last.clone();
  lb_last.connect_row_selected(move |_lb, row| {
    last_row_selected.set(row.map(|r| r.index()));
  });
  let lb_changed = lb.clone();
  lb_changed.connect_selected_rows_changed(move |lb| {
    let rows = lb.selected_rows();
    let chosen = if rows.is_empty() {
      None
    } else {
      last.get().and_then(|last| rows.iter().find(|r| r.index() == last).cloned()).or_else(|| rows.last().cloned())
    };
    let idx = chosen.map(|r| r.index() as usize);
    last.set(idx.map(|i| i as i32));
    *sel_tab.borrow_mut() = is_more;
    *sel_reg.borrow_mut() = idx;
    let Some(idx) = idx else {
      ins_frame.set_visible(false);
      return;
    };
    let d_r = dbg.read();
    let bitness = d_r.bitness().unwrap_or(64);
    let aps_r = aps.read();
    let regs = aps_r.reg_cache.read().clone();
    let fpu = aps_r.fpu_cache.read().clone();
    let modules: Vec<(String, u64, usize)> = aps_r.proc_info.as_ref().and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok()).map(|ms| ms.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
    let (symbols, anchor_symbols): (Vec<(String, u64)>, Vec<(String, u64)>) = aps_r.script_host.read().as_ref().map(|h| {
      crate::ui::gtk::dbg::disasm::symbol_lists(h)
    }).unwrap_or_default();
    drop(aps_r);
    update_inspector(idx, is_more, bitness, has_avx, has_avx512, &regs, &fpu, &ins_name_lbl, &ins_val_lbl, &ins_interp_lbl, &ins_frame, &ins_controls, &modules, &symbols, &anchor_symbols, Some(&*d_r), &cols.borrow());
  });
}

pub fn register_ui(aps: Arc<RwLock<AppState>>, _consts: &crate::AppConsts, dbg: &Arc<RwLock<Accessor>>, mwin: &gtk::ApplicationWindow, right_vpaned: &gtk::Paned) -> RegisterWidgets {
  let cpu = detect_cpu_features();
  let has_avx = cpu.avx;
  let has_avx512 = cpu.avx512f;
  let cols: Rc<RefCell<SyntaxColors>> = Rc::new(RefCell::new(aps.read().set.syntax_colors.clone()));

  let RegsPanelWidgets {
    gp_model,
    gp_cache,
    gp_lb,
    more_model,
    more_cache,
    more_lb,
    regs_paned,
    ins_frame,
    ins_name_lbl,
    ins_val_lbl,
    ins_interp_lbl,
    ins_controls,
    sel_reg,
    sel_tab,
  } = build_regs_panel_core();

  {
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_c = aps.clone();
    let ins_t = ins_controls.clone();
    gp_lb.connect_row_activated(move |_lb, row| {
      let idx = row.index() as usize;
      let bitness = d.read().bitness().unwrap_or(64);
      let fi = gp_field_index(idx, bitness);
      let names = reg_names(bitness);
      let name = names.get(idx).copied().unwrap_or("?");
      let aps_re = aps_c.clone();
      let (handle, regs, fpu) = {
        let r = aps_re.read();
        (r.dbg_handle.clone(), r.reg_cache.read().clone(), r.fpu_cache.read().clone())
      };
      let Some(regs) = regs else { return };
      let fpu = fpu.unwrap_or(empty_fpu());
      if let Some(bytes) = reg_raw_bytes(&regs, &fpu, fi, bitness) {
        open_register_editor(RegEditorKind::Auto, fi, name, &bytes, bitness, ins_t.current(), &d, &handle, &mw, &aps_c);
      }
    });
  }
  {
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_c = aps.clone();
    let ins_t = ins_controls.clone();
    more_lb.connect_row_activated(move |_lb, row| {
      let idx = row.index() as usize;
      let fi = more_field_index(idx, has_avx, has_avx512);
      let name = reg_name(fi).unwrap_or_default();
      let aps_re = aps_c.clone();
      let (handle, regs, fpu) = {
        let r = aps_re.read();
        (r.dbg_handle.clone(), r.reg_cache.read().clone(), r.fpu_cache.read().clone())
      };
      let Some(regs) = regs else { return };
      let fpu = fpu.unwrap_or(empty_fpu());
      if let Some(bytes) = reg_raw_bytes(&regs, &fpu, fi, 64) {
        open_register_editor(RegEditorKind::Auto, fi, &name, &bytes, 64, ins_t.current(), &d, &handle, &mw, &aps_c);
      }
    });
  }

  // ── Right-click context menus ──
  let ctx_fi: Rc<RefCell<Option<RegisterContextSet>>> = Rc::new(RefCell::new(None));
  let mk_ctx_menu = |container: &gtk::Widget, action_prefix: &str| {
    let action_group = gtk::gio::SimpleActionGroup::new();

    let copy_action = gtk::gio::SimpleAction::new(&format!("{}-copy", action_prefix), None);
    let ctx = ctx_fi.clone();
    copy_action.connect_activate(move |_, _| {
      if let Some(set) = ctx.borrow().as_ref() {
        kutility::gtk::GTKutility::copy_text(&copy_displayed_text(set));
      }
    });
    action_group.add_action(&copy_action);

    let copy_raw_action = gtk::gio::SimpleAction::new(&format!("{}-copy-raw", action_prefix), None);
    let ctx = ctx_fi.clone();
    copy_raw_action.connect_activate(move |_, _| {
      if let Some(text) = ctx.borrow().as_ref().and_then(copy_raw_text) {
        kutility::gtk::GTKutility::copy_text(&text);
      }
    });
    action_group.add_action(&copy_raw_action);

    let copy_value_action = gtk::gio::SimpleAction::new(&format!("{}-copy-value", action_prefix), None);
    let ctx = ctx_fi.clone();
    copy_value_action.connect_activate(move |_, _| {
      if let Some(set) = ctx.borrow().as_ref() {
        kutility::gtk::GTKutility::copy_text(&copy_value_text(set));
      }
    });
    action_group.add_action(&copy_value_action);

    let edit_action = gtk::gio::SimpleAction::new(&format!("{}-edit", action_prefix), None);
    let ctx = ctx_fi.clone();
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_c = aps.clone();
    let ins_t = ins_controls.clone();
    edit_action.connect_activate(move |_, _| {
      let set = ctx.borrow();
      let Some(set) = set.as_ref() else { return };
      let Some(row) = set.rows.get(set.primary) else { return };
      let h = aps_c.read().dbg_handle.clone();
      open_register_editor(RegEditorKind::Auto, row.fi, &row.name, &row.bytes, row.bitness, ins_t.current(), &d, &h, &mw, &aps_c);
    });
    action_group.add_action(&edit_action);
    container.insert_action_group(action_prefix, Some(&action_group));

    let popover = gtk::PopoverMenu::from_model(None::<&gtk::gio::Menu>);
    popover.set_parent(container);
    let popover_menu = popover.clone();
    let prefix = action_prefix.to_string();
    let set_menu: Rc<dyn Fn(bool)> = Rc::new(move |has_eflags: bool| {
      let menu = gtk::gio::Menu::new();
      menu.append(Some(&Strings::DbgRegCtxCopy.get()), Some(&format!("{prefix}.{prefix}-copy")));
      if has_eflags {
        menu.append(Some(&Strings::DbgRegCtxCopyRaw.get()), Some(&format!("{prefix}.{prefix}-copy-raw")));
      }
      menu.append(Some(&Strings::DbgRegCtxCopyValue.get()), Some(&format!("{prefix}.{prefix}-copy-value")));
      menu.append(Some(&Strings::DbgRegCtxEdit.get()), Some(&format!("{prefix}.{prefix}-edit")));
      popover_menu.set_menu_model(Some(&menu));
    });
    (popover, set_menu)
  };

  {
    let (popover, set_menu) = mk_ctx_menu(&gp_lb.clone().upcast(), "reg-gp");
    let ctx = ctx_fi.clone();
    let d_gp = dbg.clone();
    let aps_gp = aps.clone();
    let ins_gp = ins_controls.clone();
    let gp_lb_gest = gp_lb.clone();
    let popover_gp = popover.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    gesture.connect_pressed(move |_g, _n, _gx, gy| {
      let Some(row) = gp_lb_gest.row_at_y(gy as i32) else { return };
      let bitness = d_gp.read().bitness().unwrap_or(64);
      let aps_r = aps_gp.read();
      let regs = aps_r.reg_cache.read().clone();
      let fpu = aps_r.fpu_cache.read().clone();
      drop(aps_r);
      let fpu = fpu.unwrap_or_else(empty_fpu);
      let set = regs.as_ref().and_then(|regs| build_register_contexts(&gp_lb_gest, &row, false, bitness, regs, &fpu, ins_gp.current(), has_avx, has_avx512));
      let has_eflags = set.as_ref().is_some_and(|set| set.rows.iter().any(|r| r.fi == EFLAGS_REG));
      *ctx.borrow_mut() = set;
      set_menu(has_eflags);
      popover_gp.set_pointing_to(Some(&gtk::gdk::Rectangle::new(_gx as i32, gy as i32, 1, 1)));
      popover_gp.popup();
    });
    gp_lb.add_controller(gesture);
  }
  {
    let (popover, set_menu) = mk_ctx_menu(&more_lb.clone().upcast(), "reg-more");
    let ctx = ctx_fi.clone();
    let aps_more = aps.clone();
    let ins_more = ins_controls.clone();
    let more_lb_gest = more_lb.clone();
    let popover_more = popover.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    gesture.connect_pressed(move |_g, _n, _gx, gy| {
      let Some(row) = more_lb_gest.row_at_y(gy as i32) else { return };
      let aps_r = aps_more.read();
      let regs = aps_r.reg_cache.read().clone();
      let fpu = aps_r.fpu_cache.read().clone();
      drop(aps_r);
      let fpu = fpu.unwrap_or_else(empty_fpu);
      let set = regs.as_ref().and_then(|regs| build_register_contexts(&more_lb_gest, &row, true, 64, regs, &fpu, ins_more.current(), has_avx, has_avx512));
      *ctx.borrow_mut() = set;
      set_menu(false);
      popover_more.set_pointing_to(Some(&gtk::gdk::Rectangle::new(_gx as i32, gy as i32, 1, 1)));
      popover_more.popup();
    });
    more_lb.add_controller(gesture);
  }

  // ── Selection handlers (GP + More) — data source: live AppState ──
  connect_register_selection(&gp_lb, false, sel_tab.clone(), sel_reg.clone(), ins_frame.clone(), ins_name_lbl.clone(), ins_val_lbl.clone(), ins_interp_lbl.clone(), ins_controls.clone(), aps.clone(), dbg.clone(), cols.clone(), has_avx, has_avx512);
  connect_register_selection(&more_lb, true, sel_tab.clone(), sel_reg.clone(), ins_frame.clone(), ins_name_lbl.clone(), ins_val_lbl.clone(), ins_interp_lbl.clone(), ins_controls.clone(), aps.clone(), dbg.clone(), cols.clone(), has_avx, has_avx512);

  // ── Type dropdown changed → re-call update_inspector ──
  let refresh_inspector: Rc<dyn Fn()> = Rc::new({
    let sel_reg = sel_reg.clone();
    let sel_tab = sel_tab.clone();
    let ins_val_lbl = ins_val_lbl.clone();
    let ins_interp_lbl = ins_interp_lbl.clone();
    let ins_frame = ins_frame.clone();
    let ins_name_lbl = ins_name_lbl.clone();
    let ins_c = ins_controls.clone();
    let aps_i = aps.clone();
    let d_i = dbg.clone();
    let cols_c = cols.clone();
    move || {
      let (idx, is_more) = match (*sel_reg.borrow(), *sel_tab.borrow()) {
        (Some(i), m) => (i, m),
        _ => return,
      };
      let d_r = d_i.read();
      let bitness = d_r.bitness().unwrap_or(64);
      let aps_r = aps_i.read();
      let regs = aps_r.reg_cache.read().clone();
      let fpu = aps_r.fpu_cache.read().clone();
      let modules: Vec<(String, u64, usize)> = aps_r.proc_info.as_ref().and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok()).map(|ms| ms.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
      let (symbols, anchor_symbols): (Vec<(String, u64)>, Vec<(String, u64)>) = aps_r.script_host.read().as_ref().map(|h| {
        crate::ui::gtk::dbg::disasm::symbol_lists(h)
      }).unwrap_or_default();
      drop(aps_r);
      update_inspector(idx, is_more, bitness, has_avx, has_avx512, &regs, &fpu, &ins_name_lbl, &ins_val_lbl, &ins_interp_lbl, &ins_frame, &ins_c, &modules, &symbols, &anchor_symbols, Some(&*d_r), &cols_c.borrow());
    }
  });
  connect_inspector_controls(&ins_controls, refresh_inspector.clone());

  {
    let aps_t = aps.clone();
    let cols_t = cols.clone();
    let refresh_t = refresh_inspector.clone();
    let mut seen = cols_t.borrow().clone();
    let _theme_timer = gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
      let palette_change = syntax_colors_if_changed(&aps_t, &seen);
      if let Some(fresh) = palette_change {
        seen = fresh;
        *cols_t.borrow_mut() = seen.clone();
        refresh_t();
      }
      gtk::glib::ControlFlow::Continue
    });
    std::mem::forget(_theme_timer);
  }

  let reg_frame = gtk::Frame::new(Some(&Strings::DbgFrameRegisters.get()));
  reg_frame.set_child(Some(&regs_paned));
  right_vpaned.set_start_child(Some(&reg_frame));

  RegisterWidgets {
    gp_model,
    gp_cache,
    gp_lb,
    more_model,
    more_cache,
    more_lb,
    sel_reg,
    sel_tab,
    ins_frame,
    ins_name_lbl,
    ins_val_lbl,
    ins_interp_lbl,
    ins_controls,
  }
}

/// Automatically interpret a register value: address resolution, string pointer, floats.
/// Returns pango markup, or None if nothing interesting found.
pub fn interpret_value(val: u64, bitness: u32, modules: &[(String, u64, usize)], symbols: &[(String, u64)], anchor_symbols: &[(String, u64)], handle: Option<&black_box::Accessor>, cols: &SyntaxColors) -> Option<String> {
  if val == 0 {
    return None;
  }
  let mut lines: Vec<String> = Vec::new();
  let label_color = &cols.label;
  let hex_color = &cols.hex_cell;

  // ── Address resolution (always show both module+offset and symbol+offset) ──
  let in_module = modules.iter().find(|(_, base, size)| val >= *base && val < *base + *size as u64);
  // Only anchor to a symbol when it is close; a distant user/script variable
  // must not rebrand every higher address as `var+0x7ff...`.
  let near_symbol = anchor_symbols
    .iter()
    .filter(|(_, a)| *a <= val && val - *a <= black_box::SYMBOL_ANCHOR_SPAN)
    .max_by_key(|(_, a)| *a);
  if in_module.is_some() || near_symbol.is_some() {
    let mut parts = Vec::new();
    if let Some((name, base, _)) = in_module {
      parts.push(format!("<span foreground=\"{}\">{}+{:#X}</span>", hex_color, name, val - base));
    }
    if let Some((sym_name, sym_addr)) = near_symbol {
      let offset = val - sym_addr;
      if offset == 0 {
        parts.push(format!("<span foreground=\"{}\">{}</span>", hex_color, sym_name));
      } else {
        parts.push(format!("<span foreground=\"{}\">{}+{:#X}</span>", hex_color, sym_name, offset));
      }
    }
    lines.push(format!("<span foreground=\"{}\">Address:</span>  {}", label_color, parts.join("  ")));
  }

  // ── Pointer → String (only if we have a live process handle) ──
  if let Some(h) = handle {
    let ptr_size = if bitness == 64 { 8 } else { 4 };
    let plausible = val > ptr_size as u64 * 4 && val < if bitness == 64 { 0x7FFFFFFFFFFF } else { 0x7FFFFFFF };
    if plausible {
      let read_len = 128usize;
      if let Ok(bytes) = h.read_memory(val as usize, read_len) {
        // Check if it looks like a valid null-terminated ASCII/UTF-8 string
        let nul_pos = bytes.iter().position(|&b| b == 0);
        let str_bytes = &bytes[..nul_pos.unwrap_or(bytes.len())];
        if !str_bytes.is_empty() && str_bytes.len() <= 120 && str_bytes.iter().all(|&b| b >= 0x20 && b < 0x7F) {
          let s = String::from_utf8_lossy(str_bytes);
          let truncated = if s.len() > 80 { format!("{}…", &s[..80]) } else { s.to_string() };
          lines.push(format!("<span foreground=\"{}\">String:</span>  \"{}\"", label_color, gtk::glib::markup_escape_text(&truncated)));
        } else if !str_bytes.is_empty() && str_bytes.len() >= 4 {
          // Try UTF-16LE detection: check for alternating printable/0x00 patterns
          let utf16_chars: Vec<u16> = str_bytes.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
          let printable_count = utf16_chars.iter().filter(|&&c| c >= 0x20 && c < 0x7F).count();
          if printable_count > utf16_chars.len() / 3 {
            let s: String = utf16_chars.iter().take(60).map(|&c| char::from_u32(c as u32).unwrap_or('?')).collect();
            let truncated = if utf16_chars.len() > 60 { format!("{}…", s) } else { s };
            lines.push(format!("<span foreground=\"{}\">UTF-16:</span>  \"{}\"", label_color, gtk::glib::markup_escape_text(&truncated)));
          }
        }
      }
    }
  }

  // ── Float interpretations ──
  if val.count_ones() > 0 && val.count_ones() < 63 {
    let f64_val = f64::from_ne_bytes(val.to_ne_bytes());
    if f64_val.is_finite() && f64_val.abs() > 1e-300 && f64_val.abs() < 1e300 {
      lines.push(format!("<span foreground=\"{}\">Float64:</span>  {}", label_color, black_box::shorten_float(&f64_val.to_string())));
    }
    if val <= u32::MAX as u64 {
      let f32_val = f32::from_ne_bytes((val as u32).to_ne_bytes());
      if f32_val.is_finite() && f32_val.abs() > 1e-30 && f32_val.abs() < 1e30 {
        lines.push(format!("<span foreground=\"{}\">Float32:</span>  {}", label_color, black_box::shorten_float(&f32_val.to_string())));
      }
    }
  }

  if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

pub fn update_inspector(idx: usize, is_more: bool, bitness: u32, has_avx: bool, has_avx512: bool, regs: &Option<Registers>, fpu: &Option<FpuState>, ins_name_lbl: &gtk::Label, ins_val_lbl: &gtk::Label, ins_interp_lbl: &gtk::Label, ins_frame: &gtk::Frame, controls: &RegInspectorControls, modules: &[(String, u64, usize)], symbols: &[(String, u64)], anchor_symbols: &[(String, u64)], handle: Option<&black_box::Accessor>, cols: &SyntaxColors) {
  let r = match regs {
    Some(r) => r,
    _ => {
      ins_frame.set_visible(false);
      return;
    }
  };
  let fi = if is_more {
    more_field_index(idx, has_avx, has_avx512)
  } else if bitness == 32 {
    if idx < 8 { idx } else { idx + 8 }
  } else {
    idx
  };
  let name = if is_more {
    reg_name(fi).unwrap_or_default()
  } else if idx < reg_names(bitness).len() {
    reg_names(bitness)[idx].to_string()
  } else {
    ins_frame.set_visible(false);
    return;
  };
  let bytes = if fi < REG_NAMES.len() {
    Some(reg_value(r, fi).to_ne_bytes().to_vec())
  } else if let Some(ref f) = *fpu {
    reg_raw_bytes(r, f, fi, bitness)
  } else {
    None
  };
  let Some(bytes) = bytes else {
    ins_frame.set_visible(false);
    return;
  };
  controls.sync(bytes.len());
  let val = format_all_slices(&bytes, controls.current());
  ins_name_lbl.set_label(&name);
  ins_val_lbl.set_label(&val);
  // Populate interpretations for GP registers (fi < REG_NAMES.len())
  if fi < REG_NAMES.len() {
    let raw_val = reg_value(r, fi);
    if let Some(interp) = interpret_value(raw_val, bitness, modules, symbols, anchor_symbols, handle, cols) {
      ins_interp_lbl.set_markup(&interp);
      ins_interp_lbl.set_visible(true);
    } else {
      ins_interp_lbl.set_visible(false);
    }
  } else {
    ins_interp_lbl.set_visible(false);
  }
  ins_frame.set_visible(true);
}

pub fn gp_field_index(idx: usize, bitness: u32) -> usize {
  if bitness == 32 { if idx < 8 { idx } else { idx + 8 } } else { idx }
}

pub fn more_field_index(idx: usize, has_avx: bool, has_avx512: bool) -> usize {
  let mut off = 0usize;
  // MXCSR (1)
  if off == idx {
    return 26;
  }
  off += 1;
  // ST0-ST7 (8)
  if idx < off + 8 {
    return 27 + (idx - off);
  }
  off += 8;
  // XMM0-XMM15 (16)
  if idx < off + 16 {
    return 35 + (idx - off);
  }
  off += 16;
  // YMM0-YMM15 (16) — conditional
  if has_avx {
    if idx < off + 16 {
      return 51 + (idx - off);
    }
    off += 16;
  }
  // ZMM0-ZMM31 (32) — conditional
  if has_avx512 {
    if idx < off + 32 {
      return 67 + (idx - off);
    }
    off += 32;
    // k0-k7 (8)
    if idx < off + 8 {
      return 99 + (idx - off);
    }
    off += 8;
  }
  0
}

pub fn format_value_for_display(bytes: &[u8], view: RegValueView) -> String {
  format_reg_value(bytes, view)
}

fn parse_edit_value(text: &str, view: RegValueView, len: usize) -> Result<Vec<u8>, String> {
  parse_reg_value(text, view, len).or_else(|e| {
    if !view.fmt.is_int() {
      return Err(e);
    }
    let value = black_box::eval_maths::<u64>(text.trim()).map_err(|_| e)?;
    let width = (view.fmt.bits().unwrap_or(64) / 8).min(len).min(8);
    if width < 8 && value >= (1u64 << (width * 8)) {
      return Err(format!("{value} does not fit {} bits", width * 8));
    }
    let mut bytes = resize_numeric(le_to_native(&value.to_le_bytes()[..width]), len);
    Ok(bytes)
  })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegEditorKind {
  Auto,
  Flags,
  Raw,
}

fn open_register_editor(kind: RegEditorKind, fi: usize, name: &str, bytes: &[u8], bitness: u32, view: RegValueView, dbg: &Arc<RwLock<Accessor>>, handle: &Option<black_box::DbgHandle>, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  let use_flags = match kind {
    RegEditorKind::Flags => true,
    RegEditorKind::Raw => false,
    RegEditorKind::Auto => fi == EFLAGS_REG,
  };
  if use_flags {
    edit_eflags_dialog(dbg, handle, fi, name, bytes, bitness, mw, aps, view);
  } else {
    edit_reg_dialog(dbg, handle, fi, name, bytes, bitness, mw, aps, view);
  }
}

pub fn edit_reg_dialog(dbg: &Arc<RwLock<Accessor>>, handle: &Option<black_box::DbgHandle>, fi: usize, name: &str, bytes: &[u8], bitness: u32, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial_view: RegValueView) {
  let title = format!("Edit {}", name);
  let win = gtk::Window::builder().title(&title).transient_for(mw).modal(true).default_width(430).default_height(-1).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  let consts = crate::CONSTS.clone();

  let css = gtk::CssProvider::new();
  css.load_from_string(r#".write-asm-entry { border-radius: 6px; padding: 6px 8px; min-height: 20px; } "#);
  gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

  let buffer = gtk::TextBuffer::new(None);
  let table = buffer.tag_table();
  let colors = aps.read().set.editor_syntax_colors.clone();
  setup_ce_tags(&table, &colors);

  let result_lbl = gtk::Label::new(None);
  result_lbl.set_halign(gtk::Align::Start);
  result_lbl.set_wrap(true);
  result_lbl.set_hexpand(true);
  result_lbl.set_selectable(true);

  let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
  warn_icon.set_tooltip_text(Some("Value does not fit the register size"));
  warn_icon.set_visible(false);

  let set_btn = gtk::Button::with_label("Set");
  set_btn.set_sensitive(true);

  let bytes_len = bytes.len();
  let formats = reg_formats_for_len(bytes_len);
  let initial_view = clamp_view_for_len(initial_view, bytes_len);
  let view_state = Rc::new(RefCell::new(initial_view));
  let hex_pref = Rc::new(Cell::new(initial_view.hex));
  let updating = Rc::new(Cell::new(false));

  let fmt_dd = gtk::DropDown::new(Some(fmt_string_list(&formats)), None::<&gtk::Expression>);
  fmt_dd.set_hexpand(true);
  fmt_dd.set_selected(formats.iter().position(|&f| f == initial_view.fmt).unwrap_or(0) as u32);

  let hex_cb = gtk::CheckButton::with_label(&Strings::DbgRegFmtHex.get());
  hex_cb.set_tooltip_text(Some("Edit integer values in hexadecimal"));
  hex_cb.set_active(initial_view.hex);
  hex_cb.set_sensitive(initial_view.fmt.is_int());

  let guard = Cell::new(false);
  let guard_fmt = guard.clone();
  let guard_hex = guard.clone();
  let guard_init = guard.clone();
  let view_c = view_state.clone();
  let bytes_c = bytes.to_vec();
  let result_c = result_lbl.clone();
  let btn_c = set_btn.clone();
  let warn_c = warn_icon.clone();
  buffer.connect_changed(move |buf| {
    if guard.replace(true) {
      return;
    }
    highlight_ce(buf);
    let text = buf.text(&buf.start_iter(), &buf.end_iter(), false).trim().to_string();
    let view = *view_c.borrow();
    if text.is_empty() {
      result_c.set_markup(&format!("<span foreground='#26A269'>current: {}</span>", pango_escape(&format_value_for_display(&bytes_c, view))));
      warn_c.set_visible(false);
      btn_c.set_sensitive(true);
    } else {
      match parse_edit_value(&text, view, bytes_c.len()) {
        Ok(parsed) => {
          let shown = format_value_for_display(&parsed, view);
          result_c.set_markup(&format!("<span foreground='#26A269'>{} ({} byte{})</span>", pango_escape(&shown), bytes_c.len(), if bytes_c.len() == 1 { "" } else { "s" }));
          warn_c.set_visible(false);
          btn_c.set_sensitive(true);
        }
        Err(e) => {
          warn_c.set_visible(true);
          result_c.set_markup(&format!("<span foreground='#E66100'>{}</span>", pango_escape(&e)));
          btn_c.set_sensitive(false);
        }
      }
    }
    guard.set(false);
  });

  guard_init.set(true);
  buffer.set_text(&format_value_for_display(bytes, initial_view));
  guard_init.set(false);

  let view = gtk::TextView::with_buffer(&buffer);
  view.set_monospace(true);
  view.add_css_class("ed-mono");
  view.add_css_class("write-asm-entry");
  view.set_wrap_mode(gtk::WrapMode::None);
  view.set_height_request(36);
  view.set_accepts_tab(false);
  {
    let btn = set_btn.clone();
    let kc = gtk::EventControllerKey::new();
    kc.connect_key_pressed(move |_, key, _code, _state| {
      if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
        btn.activate();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    view.add_controller(kc);
  }

  let buffer_fmt = buffer.clone();
  let bytes_fmt = bytes.to_vec();
  let formats_fmt = formats.clone();
  let state_fmt = view_state.clone();
  let hex_fmt = hex_cb.clone();
  let pref_fmt = hex_pref.clone();
  let updating_fmt = updating.clone();
  fmt_dd.connect_selected_notify(move |dd| {
    let fmt = formats_fmt.get(dd.selected() as usize).copied().unwrap_or(RegFmt::Int(8));
    let want_hex = pref_fmt.get();
    let next = RegValueView { fmt, hex: fmt.is_int() && want_hex };
    *state_fmt.borrow_mut() = next;
    updating_fmt.set(true);
    hex_fmt.set_sensitive(fmt.is_int());
    hex_fmt.set_active(want_hex);
    updating_fmt.set(false);
    guard_fmt.set(true);
    buffer_fmt.set_text(&format_value_for_display(&bytes_fmt, next));
    guard_fmt.set(false);
  });

  let buffer_hex = buffer.clone();
  let bytes_hex = bytes.to_vec();
  let formats_hex = formats.clone();
  let dd_hex = fmt_dd.clone();
  let state_hex = view_state.clone();
  let pref_hex = hex_pref.clone();
  let updating_hex = updating.clone();
  hex_cb.connect_toggled(move |cb| {
    if updating_hex.get() {
      return;
    }
    pref_hex.set(cb.is_active());
    let fmt = formats_hex.get(dd_hex.selected() as usize).copied().unwrap_or(RegFmt::Int(8));
    let next = RegValueView { fmt, hex: fmt.is_int() && cb.is_active() };
    *state_hex.borrow_mut() = next;
    guard_hex.set(true);
    buffer_hex.set_text(&format_value_for_display(&bytes_hex, next));
    guard_hex.set(false);
  });

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  vbox.append(&view);

  let info_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  info_box.append(&warn_icon);
  info_box.append(&result_lbl);
  vbox.append(&info_box);

  let fmt_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  fmt_box.append(&gtk::Label::new(Some("Format:")));
  fmt_box.append(&fmt_dd);
  fmt_box.append(&hex_cb);
  vbox.append(&fmt_box);

  let bottom_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  bottom_box.append(&set_btn);
  if fi == EFLAGS_REG {
    let flags_btn = gtk::Button::with_label(&Strings::DbgBtnFlags.get());
    flags_btn.set_tooltip_text(Some("Edit individual CPU flags"));
    let buffer_flags = buffer.clone();
    let state_flags = view_state.clone();
    let dbg_flags = dbg.clone();
    let h_flags = handle.clone();
    let win_flags = win.clone();
    let mw_flags = mw.clone();
    let aps_flags = aps.clone();
    let name_flags = name.to_string();
    flags_btn.connect_clicked(move |_| {
      let text = buffer_flags.text(&buffer_flags.start_iter(), &buffer_flags.end_iter(), false).trim().to_string();
      let view = *state_flags.borrow();
      let bytes = match parse_edit_value(&text, view, bytes_len) {
        Ok(bytes) => bytes,
        Err(e) => {
          crate::ui::gtk::notify::notify(&win_flags, &aps_flags, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e));
          return;
        }
      };
      win_flags.close();
      open_register_editor(RegEditorKind::Flags, EFLAGS_REG, &name_flags, &bytes, bitness, view, &dbg_flags, &h_flags, &mw_flags, &aps_flags);
    });
    bottom_box.append(&flags_btn);
  }
  bottom_box.append(&close_btn);
  bottom_box.set_homogeneous(false);
  vbox.append(&bottom_box);
  win.set_child(Some(&vbox));

  let buffer_set = buffer.clone();
  let view_set = view_state.clone();
  let dbg_set = dbg.clone();
  let h_set = handle.clone();
  let win_set = win.clone();
  let aps_set = aps.clone();
  set_btn.connect_clicked(move |_| {
    let text = buffer_set.text(&buffer_set.start_iter(), &buffer_set.end_iter(), false).trim().to_string();
    if text.is_empty() {
      return;
    }
    let view = *view_set.borrow();
    let new_bytes = match parse_edit_value(&text, view, bytes_len) {
      Ok(bytes) => bytes,
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_set, &aps_set, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e));
        return;
      }
    };

    if fi < REG_NAMES.len() {
      apply_gp_register(fi, &new_bytes, bitness, &dbg_set, &h_set, &win_set, &aps_set);
    } else {
      if h_set.is_some() {
        crate::ui::gtk::notify::notify(&win_set, &aps_set, kutility::UIMessage::new(Strings::MsgTitleError.get(), "Editing FPU registers not supported with remote debugger handle"));
        return;
      }
      let mut fpu = match dbg_set.read().fpu_state() {
        Ok(f) => f,
        Err(e) => {
          crate::ui::gtk::notify::notify(&win_set, &aps_set, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e.to_string()));
          return;
        }
      };
      match fi {
        REG_MXCSR => fpu.mxcsr = u32::from_ne_bytes(new_bytes[..4.min(new_bytes.len())].try_into().unwrap_or([0; 4])),
        i if i >= REG_ST_BASE && i < REG_ST_BASE + REG_ST_COUNT => {
          let mut slice = [0u8; 10];
          let n = new_bytes.len().min(10);
          slice[..n].copy_from_slice(&new_bytes[..n]);
          fpu.st[i - REG_ST_BASE] = slice;
        }
        i if i >= REG_XMM_BASE && i < REG_XMM_BASE + REG_XMM_COUNT => {
          let mut slice = [0u8; 16];
          let n = new_bytes.len().min(16);
          slice[..n].copy_from_slice(&new_bytes[..n]);
          fpu.xmm[i - REG_XMM_BASE] = slice;
        }
        i if i >= REG_YMM_BASE && i < REG_YMM_BASE + REG_YMM_COUNT => {
          let mut slice = [0u8; 32];
          let n = new_bytes.len().min(32);
          slice[..n].copy_from_slice(&new_bytes[..n]);
          fpu.ymm[i - REG_YMM_BASE] = slice;
        }
        i if i >= REG_ZMM_BASE && i < REG_ZMM_BASE + REG_ZMM_COUNT => {
          let mut slice = [0u8; 64];
          let n = new_bytes.len().min(64);
          slice[..n].copy_from_slice(&new_bytes[..n]);
          fpu.zmm[i - REG_ZMM_BASE] = slice;
        }
        i if i >= REG_OPMASK_BASE && i < REG_OPMASK_BASE + REG_OPMASK_COUNT => {
          fpu.opmask[i - REG_OPMASK_BASE] = u64::from_ne_bytes(new_bytes[..8.min(new_bytes.len())].try_into().unwrap_or([0; 8]));
        }
        _ => {}
      }
      match dbg_set.write().set_fpu_state(&fpu) {
        Ok(_) => {
          win_set.close();
          let _ = aps_set.read().refresh.ch.0.send(());
        }
        Err(e) => {
          crate::ui::gtk::notify::notify(&win_set, &aps_set, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e.to_string()));
        }
      }
    }
  });

  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });

  win.present();
}

fn edit_eflags_dialog(dbg: &Arc<RwLock<Accessor>>, handle: &Option<black_box::DbgHandle>, fi: usize, name: &str, bytes: &[u8], bitness: u32, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial_view: RegValueView) {
  let title = format!("Edit {}", name);
  let win = gtk::Window::builder().title(&title).transient_for(mw).modal(true).default_width(430).default_height(-1).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  let consts = crate::CONSTS.clone();
  let width = gp_width(bitness);
  let view = RegValueView { fmt: RegFmt::Int((width * 8) as u16), hex: initial_view.hex };
  let value = Rc::new(RefCell::new(gp_value_from_bytes(bytes, bitness)));
  let guard = Rc::new(Cell::new(false));

  let set_btn = gtk::Button::with_label("Set");
  let result_lbl = gtk::Label::new(None);
  result_lbl.set_halign(gtk::Align::Start);
  result_lbl.set_wrap(true);
  result_lbl.set_hexpand(true);
  result_lbl.set_selectable(true);
  let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
  warn_icon.set_tooltip_text(Some("Value does not fit the register size"));
  warn_icon.set_visible(false);

  let entry = gtk::Entry::new();
  entry.set_hexpand(true);
  entry.set_text(&format_reg_value(&gp_bytes_from_value(*value.borrow(), bitness), view));

  let grid = gtk::Grid::new();
  grid.set_column_spacing(consts.upad);
  grid.set_row_spacing(consts.upad);
  let mut checks: Vec<gtk::CheckButton> = Vec::with_capacity(EFLAGS_FLAGS.len());
  for (i, (flag, bit, desc)) in EFLAGS_FLAGS.iter().enumerate() {
    let cb = gtk::CheckButton::with_label(*flag);
    cb.set_tooltip_text(Some(*desc));
    cb.set_active((*value.borrow() >> bit) & 1 != 0);
    checks.push(cb.clone());
    let value_c = value.clone();
    let guard_c = guard.clone();
    let entry_c = entry.clone();
    let result_c = result_lbl.clone();
    let warn_c = warn_icon.clone();
    let btn_c = set_btn.clone();
    let bit = *bit;
    cb.connect_toggled(move |cb| {
      if guard_c.get() {
        return;
      }
      let mask = 1u64 << bit;
      let mut current = value_c.borrow_mut();
      *current = if cb.is_active() { *current | mask } else { *current & !mask };
      guard_c.set(true);
      entry_c.set_text(&format_reg_value(&gp_bytes_from_value(*current, bitness), view));
      guard_c.set(false);
      let shown = format_reg_value(&gp_bytes_from_value(*current, bitness), view);
      result_c.set_markup(&format!("<span foreground='#26A269'>{} ({} bytes)</span>", pango_escape(&shown), width));
      warn_c.set_visible(false);
      btn_c.set_sensitive(true);
    });
    grid.attach(&cb, (i % 5) as i32, (i / 5) as i32, 1, 1);
  }

  let guard_entry = guard.clone();
  let value_entry = value.clone();
  let checks_entry = checks.clone();
  let result_entry = result_lbl.clone();
  let warn_entry = warn_icon.clone();
  let btn_entry = set_btn.clone();
  entry.connect_changed(move |e| {
    if guard_entry.replace(true) {
      return;
    }
    let text = e.text().trim().to_string();
    let parsed = if text.is_empty() {
      Err("empty value".to_string())
    } else {
      parse_edit_value(&text, view, width)
    };
    match parsed {
      Ok(bytes) => {
        let parsed_value = gp_value_from_bytes(&bytes, bitness);
        *value_entry.borrow_mut() = parsed_value;
        guard_entry.set(true);
        for (cb, (_flag, bit, _desc)) in checks_entry.iter().zip(EFLAGS_FLAGS.iter()) {
          cb.set_active((parsed_value >> bit) & 1 != 0);
        }
        guard_entry.set(false);
        result_entry.set_markup(&format!("<span foreground='#26A269'>{} ({} bytes)</span>", pango_escape(&format_reg_value(&bytes, view)), width));
        warn_entry.set_visible(false);
        btn_entry.set_sensitive(true);
      }
      Err(e) => {
        result_entry.set_markup(&format!("<span foreground='#E66100'>{}</span>", pango_escape(&e)));
        warn_entry.set_visible(true);
        btn_entry.set_sensitive(false);
      }
    }
    guard_entry.set(false);
  });
  {
    let btn = set_btn.clone();
    let kc = gtk::EventControllerKey::new();
    kc.connect_key_pressed(move |_, key, _code, _state| {
      if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
        btn.activate();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    entry.add_controller(kc);
  }

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  vbox.append(&grid);
  let value_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  value_box.append(&gtk::Label::new(Some(&Strings::DlgLblValue.get())));
  value_box.append(&entry);
  vbox.append(&value_box);
  let info_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  info_box.append(&warn_icon);
  info_box.append(&result_lbl);
  vbox.append(&info_box);

  let bottom_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  let generic_btn = gtk::Button::with_label(&Strings::DbgBtnGenericEditor.get());
  generic_btn.set_tooltip_text(Some("Edit the raw register value"));
  let entry_generic = entry.clone();
  let win_generic = win.clone();
  let mw_generic = mw.clone();
  let dbg_generic = dbg.clone();
  let h_generic = handle.clone();
  let aps_generic = aps.clone();
  let name_generic = name.to_string();
  generic_btn.connect_clicked(move |_| {
    let text = entry_generic.text().trim().to_string();
    let bytes = match parse_edit_value(&text, view, width) {
      Ok(bytes) => bytes,
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_generic, &aps_generic, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e));
        return;
      }
    };
    win_generic.close();
    open_register_editor(RegEditorKind::Raw, EFLAGS_REG, &name_generic, &bytes, bitness, view, &dbg_generic, &h_generic, &mw_generic, &aps_generic);
  });
  bottom_box.append(&set_btn);
  bottom_box.append(&generic_btn);
  bottom_box.append(&close_btn);
  bottom_box.set_homogeneous(false);
  vbox.append(&bottom_box);
  win.set_child(Some(&vbox));

  let entry_set = entry.clone();
  let win_set = win.clone();
  let dbg_set = dbg.clone();
  let h_set = handle.clone();
  let aps_set = aps.clone();
  set_btn.connect_clicked(move |_| {
    let text = entry_set.text().trim().to_string();
    let bytes = match parse_edit_value(&text, view, width) {
      Ok(bytes) => bytes,
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_set, &aps_set, kutility::UIMessage::new(Strings::MsgTitleError.get(), &e));
        return;
      }
    };
    apply_gp_register(fi, &bytes, bitness, &dbg_set, &h_set, &win_set, &aps_set);
  });

  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });

  win.present();
}

pub fn reg_gp_color<'b>(name: &str, cols: &'b SyntaxColors) -> &'b String {
  match name {
    "RIP" | "EIP" => &cols.reg_rip,
    "RSP" | "RBP" | "ESP" | "EBP" => &cols.reg_rsp_rbp,
    "EFLAGS" => &cols.reg_eflags,
    _ if name.starts_with('F') || name.starts_with('G') => &cols.reg_fs_gs,
    _ => &cols.reg_other,
  }
}

fn refresh_register_rows(lb: &gtk::ListBox, model: &Model, cache: &RefCell<Vec<String>>, new_items: Vec<String>) {
  let old = cache.borrow().clone();
  if old == new_items {
    return;
  }
  if old.len() == new_items.len() {
    for (i, s) in new_items.iter().enumerate() {
      model.set_item_silent(i, gtk::StringObject::new(s));
      if let Some(row) = lb.row_at_index(i as i32) {
        if let Some(lbl) = row.child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
          lbl.set_markup(s);
        }
      }
    }
  } else {
    let objs: Vec<gtk::StringObject> = new_items.iter().map(|s| gtk::StringObject::new(s)).collect();
    model.replace_all(&objs);
  }
  *cache.borrow_mut() = new_items;
}

pub fn populate_gp(reg_lb: &gtk::ListBox, reg_cache: &RefCell<Vec<String>>, reg_m: &Model, cols: &SyntaxColors, regs: &Registers, bitness: u32) {
  let names = reg_names(bitness);
  let gp_color = |name: &str| -> &String { reg_gp_color(name, cols) };
  let span = |color: &str, name: &str, val: &str| -> String { format!("<span foreground=\"{}\">{:<width$}  {}</span>", color, name, val, width = REG_NAME_WIDTH) };
  let mut new_items: Vec<String> = Vec::with_capacity(names.len());
  let reg_idx32 = |i: usize| -> usize { if i < 8 { i } else { i + 8 } };
  for (i, &n) in names.iter().enumerate() {
    let fi = if bitness == 32 { reg_idx32(i) } else { i };
    let val = reg_value(regs, fi);
    if n == "EFLAGS" {
      new_items.push(span(gp_color(n), n, &fmt_eflags(val)));
    } else if bitness == 32 {
      new_items.push(span(gp_color(n), n, &format!("{:#010X}", val & 0xFFFF_FFFF)));
    } else {
      new_items.push(span(gp_color(n), n, &format!("{:#018X}", val)));
    }
  }
  refresh_register_rows(reg_lb, reg_m, reg_cache, new_items);
}

pub fn populate_more(reg_lb: &gtk::ListBox, reg_cache: &RefCell<Vec<String>>, reg_m: &Model, cols: &SyntaxColors, regs: &Registers, fpu: Option<&FpuState>, has_avx: bool, has_avx512: bool) {
  let fpu_color = &cols.reg_other;
  let span = |color: &str, name: &str, val: &str| -> String { format!("<span foreground=\"{}\">{:<width$}  {}</span>", color, name, val, width = REG_NAME_WIDTH) };
  let mut new_items: Vec<String> = Vec::new();
  if let Some(fpu) = fpu {
    new_items.push(span(fpu_color, "MXCSR", &format!("{:#010X}", fpu.mxcsr)));
    for i in 0..REG_ST_COUNT {
      let hex: String = fpu.st[i].iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ");
      new_items.push(span(fpu_color, &format!("ST{}", i), &hex));
    }
    for i in 0..REG_XMM_COUNT {
      let parts: Vec<String> = (0..4)
        .map(|j| {
          let off = j * 4;
          format!("{:08X}", u32::from_ne_bytes(fpu.xmm[i][off..off + 4].try_into().unwrap()))
        })
        .collect();
      new_items.push(span(fpu_color, &format!("XMM{}", i), &parts.join(" ")));
    }
    if has_avx {
      for i in 0..REG_YMM_COUNT {
        let parts: Vec<String> = (0..8)
          .map(|j| {
            let off = j * 4;
            format!("{:08X}", u32::from_ne_bytes(fpu.ymm[i][off..off + 4].try_into().unwrap()))
          })
          .collect();
        new_items.push(span(fpu_color, &format!("YMM{}", i), &parts.join(" ")));
      }
    }
    if has_avx512 {
      for i in 0..REG_ZMM_COUNT {
        let parts: Vec<String> = (0..16)
          .map(|j| {
            let off = j * 4;
            format!("{:08X}", u32::from_ne_bytes(fpu.zmm[i][off..off + 4].try_into().unwrap()))
          })
          .collect();
        new_items.push(span(fpu_color, &format!("ZMM{}", i), &parts.join(" ")));
      }
      for i in 0..REG_OPMASK_COUNT {
        new_items.push(span(fpu_color, &format!("k{}", i), &format!("{:#018X}", fpu.opmask[i])));
      }
    }
  }
  refresh_register_rows(reg_lb, reg_m, reg_cache, new_items);
}

pub fn populate_registers(reg_gp_lb: &gtk::ListBox, reg_gp_cache: &RefCell<Vec<String>>, reg_gp_m: &Model, reg_more_lb: &gtk::ListBox, reg_more_cache: &RefCell<Vec<String>>, reg_more_m: &Model, cols: &SyntaxColors, regs: &Registers, fpu: Option<&FpuState>, bitness: u32, has_avx: bool, has_avx512: bool) {
  populate_gp(reg_gp_lb, reg_gp_cache, reg_gp_m, cols, regs, bitness);
  populate_more(reg_more_lb, reg_more_cache, reg_more_m, cols, regs, fpu, has_avx, has_avx512);
}

#[cfg(test)]
mod tests {
  use super::*;

  fn view(fmt: RegFmt, hex: bool) -> RegValueView {
    RegValueView { fmt, hex }
  }

  #[test]
  fn register_lists_never_take_focus() {
    use crate::ui::gtk::test_support::run_gtk;
    run_gtk(|| {
      let model = Model::new();
      assert!(!mk_reg_listbox(&model).is_focusable());
    });
  }

  fn fpu_state() -> FpuState {
    FpuState { mxcsr: 0, st: [[0; 10]; 8], xmm: [[0; 16]; 16], ymm: [[0; 32]; 16], zmm: [[0; 64]; 32], opmask: [0; 8] }
  }

  #[test]
  fn gp_byte_width_follows_bitness() {
    let regs = Registers::default();
    assert_eq!(reg_raw_bytes(&regs, &fpu_state(), 0, 64).unwrap().len(), 8);
    assert_eq!(reg_raw_bytes(&regs, &fpu_state(), 0, 32).unwrap().len(), 4);
  }

  #[test]
  fn eflags_display_uses_two_lines() {
    assert_eq!(fmt_eflags(0), "CF=0 PF=0 AF=0 ZF=0 SF=0\n          TF=0 IF=0 DF=0 OF=0");
    assert_eq!(fmt_eflags((1 << 0) | (1 << 9)), "CF=1 PF=0 AF=0 ZF=0 SF=0\n          TF=0 IF=1 DF=0 OF=0");
  }

  #[test]
  fn gp_value_round_trips_with_bitness() {
    assert_eq!(gp_value_from_bytes(&gp_bytes_from_value(0x1234_5678_9abc_def0, 64), 64), 0x1234_5678_9abc_def0);
    assert_eq!(gp_value_from_bytes(&gp_bytes_from_value(0xffff_ffff_1234_5678, 32), 32), 0x1234_5678);
    assert_eq!(gp_bytes_from_value(0x1234_5678, 32).len(), 4);
  }

  #[test]
  fn gp_field_index_follows_list_layout() {
    assert_eq!(gp_field_index(8, 32), 16);
    assert_eq!(gp_field_index(9, 32), 17);
    assert_eq!(gp_field_index(9, 64), 9);
  }

  #[test]
  fn eflags_raw_text_uses_register_width() {
    assert_eq!(eflags_raw_text(&gp_bytes_from_value(0x246, 32), 32), "0x00000246");
    assert_eq!(eflags_raw_text(&gp_bytes_from_value(0x246, 64), 64), "0x0000000000000246");
  }

  #[test]
  fn copy_actions_join_selected_rows() {
    let set = RegisterContextSet {
      rows: vec![
        RegisterContext { fi: 0, name: "RAX".into(), bytes: Vec::new(), bitness: 64, line: "RAX      0x1".into(), value: "0x1".into() },
        RegisterContext { fi: EFLAGS_REG, name: "EFLAGS".into(), bytes: gp_bytes_from_value(0x246, 64), bitness: 64, line: "EFLAGS   CF=1 PF=0".into(), value: "0x246".into() },
      ],
      primary: 1,
    };
    assert_eq!(copy_displayed_text(&set), "RAX      0x1\nEFLAGS   CF=1 PF=0");
    assert_eq!(copy_value_text(&set), "0x1\n0x246");
    assert_eq!(copy_raw_text(&set).as_deref(), Some("0x0000000000000246"));
  }

  #[test]
  fn copy_raw_is_only_available_for_eflags() {
    let set = RegisterContextSet {
      rows: vec![RegisterContext { fi: 0, name: "RAX".into(), bytes: gp_bytes_from_value(1, 64), bitness: 64, line: "RAX 0x1".into(), value: "0x1".into() }],
      primary: 0,
    };
    assert_eq!(copy_raw_text(&set), None);
  }

  #[test]
  fn formats_are_gated_by_register_width() {
    assert_eq!(reg_formats_for_len(1), vec![RegFmt::Int(8), RegFmt::Binary, RegFmt::Utf8, RegFmt::Utf16, RegFmt::Ascii]);
    assert!(!reg_formats_for_len(8).contains(&RegFmt::Int(128)));
    assert!(reg_formats_for_len(16).contains(&RegFmt::Int(128)));
    assert!(!reg_formats_for_len(16).contains(&RegFmt::Int(256)));
    assert!(reg_formats_for_len(32).contains(&RegFmt::Int(256)));
    assert!(reg_formats_for_len(64).contains(&RegFmt::Int(512)));
    assert!(!reg_formats_for_len(64 - 1).contains(&RegFmt::Int(512)));
  }

  #[test]
  fn clamp_view_drops_unavailable_widths() {
    let clamped = clamp_view_for_len(view(RegFmt::Int(512), true), 8);
    assert_eq!(clamped, view(RegFmt::Int(64), true));
    assert_eq!(clamp_view_for_len(view(RegFmt::F64, true), 8), view(RegFmt::F64, false));
  }

  #[test]
  fn integer_hex_formats_cover_every_width() {
    for bits in REG_INT_BITS {
      let len = bits as usize / 8;
      let bytes = vec![0xffu8; len];
      assert_eq!(format_reg_value(&bytes, view(RegFmt::Int(bits), true)), format!("0x{}", "FF".repeat(len)));
    }
  }

  #[test]
  fn wide_integer_decimal_formats() {
    assert_eq!(format_reg_value(&vec![0xffu8; 16], view(RegFmt::Int(128), false)), "340282366920938463463374607431768211455");
    assert_eq!(format_reg_value(&vec![0xffu8; 32], view(RegFmt::Int(256), false)), "115792089237316195423570985008687907853269984665640564039457584007913129639935");
    assert_eq!(format_reg_value(&vec![0xffu8; 64], view(RegFmt::Int(512), false)), "13407807929942597099574024998205846127479365820592393377723561443721764030073546976801874298166903427690031858186486050853753882811946569946433649006084095");
  }

  #[test]
  fn integer_slices_follow_selected_width() {
    assert_eq!(format_all_slices(&[0x34, 0x12, 0x78, 0x56], view(RegFmt::Int(16), true)), "0x1234\n0x5678");
  }

  #[test]
  fn integer_parse_accepts_decimal_and_hex_at_every_width() {
    assert_eq!(parse_reg_value("0x1234", view(RegFmt::Int(64), true), 8).unwrap(), 0x1234u64.to_ne_bytes().to_vec());
    assert_eq!(&parse_reg_value("4660", view(RegFmt::Int(16), false), 8).unwrap()[..2], &[0x34, 0x12]);
    assert_eq!(parse_reg_value("340282366920938463463374607431768211455", view(RegFmt::Int(128), false), 16).unwrap(), vec![0xffu8; 16]);
    assert_eq!(parse_reg_value("115792089237316195423570985008687907853269984665640564039457584007913129639935", view(RegFmt::Int(256), false), 32).unwrap(), vec![0xffu8; 32]);
    assert_eq!(parse_reg_value("0xffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", view(RegFmt::Int(256), true), 32).unwrap(), vec![0xffu8; 32]);
    assert_eq!(parse_reg_value("13407807929942597099574024998205846127479365820592393377723561443721764030073546976801874298166903427690031858186486050853753882811946569946433649006084095", view(RegFmt::Int(512), false), 64).unwrap(), vec![0xffu8; 64]);
  }

  #[test]
  fn integer_parse_rejects_overflow() {
    assert!(parse_reg_value("65536", view(RegFmt::Int(16), false), 8).is_err());
    assert!(parse_reg_value("0x10000000000000000", view(RegFmt::Int(64), true), 8).is_err());
  }

  #[test]
  fn non_integer_parse_formats() {
    assert_eq!(&parse_reg_value("1.5", view(RegFmt::F64, false), 16).unwrap()[..8], &1.5f64.to_ne_bytes());
    assert_eq!(&parse_reg_value("1.5", view(RegFmt::F32, false), 16).unwrap()[..4], &1.5f32.to_ne_bytes());
    assert_eq!(parse_reg_value("0011010000010010", view(RegFmt::Binary, false), 2).unwrap(), vec![0x34, 0x12]);
    assert_eq!(parse_reg_value("hi", view(RegFmt::Utf8, false), 4).unwrap(), b"hi\0\0");
  }
}
