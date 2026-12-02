use crate::AppState;
use crate::ui::gtk::widgets::lb::model::Model;
use crate::ui::gtk::wins::set::SyntaxColors;
use black_box::{DisassembledInstr, HostApi};
use gtk4::{self as gtk, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use parking_lot::RwLock;

use super::utils::{addr_color, color_span, ranges_contains, strip_markup, token_color};

mod disasm_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::{Cell, RefCell};

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::DisasmRowObject)]
  pub struct DisasmRowObject {
    #[property(get, set)]
    address: Cell<u64>,
    #[property(get, set)]
    text: RefCell<String>,
    #[property(get, set)]
    selected: Cell<bool>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for DisasmRowObject {
    const NAME: &str = "DbgDisasmRowObject";
    type Type = super::DisasmRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for DisasmRowObject {}
}

gtk::glib::wrapper! {
  pub struct DisasmRowObject(ObjectSubclass<disasm_row_obj::DisasmRowObject>);
}

impl DisasmRowObject {
  pub(crate) fn new(address: u64, text: &str, selected: bool) -> Self { gtk::glib::Object::builder().property("address", address).property("text", text).property("selected", selected).build() }
}

impl crate::ui::gtk::widgets::lb::virtual_scroll::ListRow for DisasmRowObject {
  fn from_bytes(_data: &[u8], _entry_size: usize) -> VecDeque<Self> { VecDeque::new() }

  fn to_row(&self) -> gtk::Widget {
    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let lbl = gtk::Label::new(None);
    lbl.set_xalign(0.0);
    lbl.set_yalign(0.5);
    lbl.set_hexpand(true);
    lbl.add_css_class("dbg-mono");
    lbl.set_markup(&self.text());
    lbl.set_selectable(false);
    lbl.set_can_focus(false);
    box_.append(&lbl);
    box_.upcast::<gtk::Widget>()
  }
}

/// Narrowest address cell the disassembly rows use.  Wide enough for a bare
/// 64-bit address in the usual `7FF6B46D0671` form.
pub(super) const ADDR_MIN_WIDTH: usize = 20;

/// Width the address cell needs so every row in `addrs` lines up on the same
/// column.
///
/// The column used to be a flat 20 characters, which only fits a bare address.
/// As soon as an address renders as `module+0xOFFSET` -- and that is exactly
/// what happens once a script is enabled and its symbols resolve to module
/// offsets -- the cell overflowed and pushed the byte and mnemonic columns
/// right by however much it overflowed by, so rows stopped lining up with each
/// other.  Measuring the batch beats guessing a width, and keeps the columns
/// aligned whatever the view happens to be showing.
pub(super) fn addr_cell_width(addrs: impl Iterator<Item = u64>, display: &black_box::DisasmDisplay) -> usize {
  addrs.map(|a| display.resolve(a).chars().count()).max().unwrap_or(0).max(ADDR_MIN_WIDTH)
}

/// Build the combined symbol table used by disassembly views: native symbols
/// (loaded from modules), user symbols (set by scripts via `set_user_symbol`),
/// and script symbols (alloc/aobscan/label/registerSymbol). Script symbols at
/// address 0 are placeholders and are dropped so they never shadow real
/// addresses in nearest-symbol resolution.
pub(super) fn all_symbols(h: &black_box::Host) -> Vec<(String, u64)> {
  black_box::combined_symbols(h.native_symbols(), h.user_symbols(), h.symbols())
}

/// The two symbol pools address resolution needs:
/// * `(String, u64)` -- exact-name pool (all symbols, including user variables);
/// * `(String, u64)` -- anchor pool (`name+0xOFFSET`): native debug symbols only.
///   User variables (`set_user_symbol`) and script variables (alloc / label /
///   registerSymbol / aobscan) are addresses chosen by the user, so they are
///   shown only as their exact name and never anchor every following address
///   as `var+0xNNN`.
pub(super) fn symbol_lists(h: &black_box::Host) -> (Vec<(String, u64)>, Vec<(String, u64)>) {
  let all = all_symbols(h);
  let anchor = h.native_symbols();
  (all, anchor)
}

pub(super) fn display_from(aps: &AppState) -> black_box::DisasmDisplay {
  let modules: Vec<(String, u64, usize)> = aps
    .proc_info
    .as_ref()
    .and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok())
    .map(|ms| black_box::ModuleInfo::display_triples(&ms))
    .unwrap_or_default();
  let (symbols, anchor_symbols) = aps
    .script_host
    .read()
    .as_ref()
    .map(|h| symbol_lists(h))
    .unwrap_or_default();
  black_box::DisasmDisplay {
    mode: aps.set.addr_display,
    fallback: aps.set.addr_display_fallback,
    modules,
    symbols,
    anchor_symbols,
  }
}

fn push_gutter_span(out: &mut String, text: &str, lit: bool, cols: &SyntaxColors) {
  let color = if lit { &cols.default_text } else { &cols.ascii_non_printable };
  out.push_str(&color_span(text, color));
}

fn gutter_markup(flow: &str, cols: &SyntaxColors) -> String {
  let mut gutter = flow.to_string();
  let pad = black_box::xref::GUTTER_WIDTH.saturating_sub(gutter.chars().count());
  gutter.push_str(&" ".repeat(pad));
  let mut out = String::new();
  push_gutter_span(&mut out, &gutter, false, cols);
  out
}

fn detailed_gutter_markup(cells: &[black_box::xref::FlowGutterCell], arrows: &[black_box::xref::FlowArrow], selected: &[(u64, u64)], cols: &SyntaxColors) -> String {
  let lit: HashSet<usize> = arrows
    .iter()
    .enumerate()
    .filter(|(_, arrow)| {
      arrow.from_address.is_some_and(|a| ranges_contains(selected, a)) || arrow.to_address.is_some_and(|a| ranges_contains(selected, a))
    })
    .map(|(id, _)| id)
    .collect();
  let cell_lit = |cell: &black_box::xref::FlowGutterCell| cell.arrows.iter().any(|id| lit.contains(id));
  let mut out = String::new();
  let mut run = String::new();
  let mut run_lit = cells.first().is_some_and(cell_lit);
  for cell in cells {
    let next_lit = cell_lit(cell);
    if next_lit != run_lit && !run.is_empty() {
      push_gutter_span(&mut out, &run, run_lit, cols);
      run.clear();
    }
    run_lit = next_lit;
    run.push(cell.glyph);
  }
  if !run.is_empty() {
    push_gutter_span(&mut out, &run, run_lit, cols);
  }
  let pad = black_box::xref::GUTTER_WIDTH.saturating_sub(cells.len());
  if pad > 0 {
    push_gutter_span(&mut out, &" ".repeat(pad), false, cols);
  }
  out
}

fn fmt_disasm_with_gutter(i: &DisassembledInstr, current_bytes: &[u8], cols: &SyntaxColors, display: &black_box::DisasmDisplay, addr_w: usize, gutter: String) -> String {
  let line = display.format(i);
  let mut s = addr_color(&format!("{:<addr_w$}", line.address), cols);

  let space = "  ";
  s.push_str(space);

  let changed = black_box::byte_changes(&i.bytes, current_bytes);
  for (j, cell) in line.bytes.iter().enumerate() {
    let style = if changed.get(j).copied().unwrap_or(false) {
      &cols.hex_cell_changed
    } else {
      &cols.hex_cell
    };
    s.push_str(&color_span(&format!("{} ", cell), style));
  }

  let mut s = s.trim().to_string();

  let spaces = 16 - i.bytes.len();
  s.push_str(&format!("{space} ").repeat(spaces));

  s.push_str(&gutter);
  s.push(' ');

  for tok in &line.tokens {
    s.push_str(&color_span(&tok.text, &token_color(tok.kind, cols)));
  }
  s
}

/// Format a full disassembly row as GTK markup text. The address/bytes/token
/// text comes from `display` (black_box); Muramasa only applies theme colours:
/// the address cell, per-byte change highlighting, and per-token kinds.
pub(super) fn fmt_disasm(i: &DisassembledInstr, current_bytes: &[u8], cols: &SyntaxColors, display: &black_box::DisasmDisplay, addr_w: usize, flow: &str) -> String {
  fmt_disasm_with_gutter(i, current_bytes, cols, display, addr_w, gutter_markup(flow, cols))
}

pub(super) fn fmt_disasm_detailed(
  i: &DisassembledInstr,
  current_bytes: &[u8],
  cols: &SyntaxColors,
  display: &black_box::DisasmDisplay,
  addr_w: usize,
  cells: &[black_box::xref::FlowGutterCell],
  arrows: &[black_box::xref::FlowArrow],
  selected: &[(u64, u64)],
) -> String {
  fmt_disasm_with_gutter(i, current_bytes, cols, display, addr_w, detailed_gutter_markup(cells, arrows, selected, cols))
}

pub(super) fn fmt_disasm_gated(
  i: &DisassembledInstr,
  current_bytes: &[u8],
  cols: &SyntaxColors,
  display: &black_box::DisasmDisplay,
  addr_w: usize,
  cells: &[black_box::xref::FlowGutterCell],
  arrows: &[black_box::xref::FlowArrow],
  selected: &[(u64, u64)],
) -> String {
  if xref_active() {
    fmt_disasm_detailed(i, current_bytes, cols, display, addr_w, cells, arrows, selected)
  } else {
    fmt_disasm(i, current_bytes, cols, display, addr_w, "")
  }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum CopyField {
  Address,
  Bytes,
  Opcode,
  AddressBytes,
  BytesOpcode,
  Line,
}

fn selected_instructions(d: &Arc<RwLock<black_box::Accessor>>, sel: &[(u64, u64)], fallback: u64) -> Vec<black_box::DisassembledInstr> {
  let read = |addr: u64| d.read().disassemble(addr, 1).ok().and_then(|v| v.into_iter().next());
  if sel.is_empty() {
    return read(fallback).into_iter().collect();
  }
  let mut out = Vec::new();
  for &(lo, hi) in sel {
    let mut addr = lo;
    while addr <= hi {
      let Some(instr) = read(addr) else { break };
      if instr.address > hi {
        break;
      }
      let next = instr.address + instr.bytes.len() as u64;
      if next <= addr {
        break;
      }
      out.push(instr);
      addr = next;
    }
  }
  out.sort_by_key(|i| i.address);
  out.dedup_by_key(|i| i.address);
  out
}

pub(super) fn copy_selection_text(
  aps: &Arc<RwLock<AppState>>,
  d: &Arc<RwLock<black_box::Accessor>>,
  sel: &[(u64, u64)],
  fallback: u64,
  field: CopyField,
) -> String {
  let instrs = selected_instructions(d, sel, fallback);
  if instrs.is_empty() {
    return String::new();
  }
  let (display, cols, route_limit) = {
    let guard = aps.read();
    (display_from(&guard), guard.set.syntax_colors.clone(), guard.set.xref_route_limit.max(1))
  };
  let gutters = if xref_active() {
    with_xref_refs(|refs| black_box::xref::flow_gutters_with_xrefs_limited(refs, &instrs, sel, route_limit))
  } else {
    Vec::new()
  };
  let addr_w = addr_cell_width(instrs.iter().map(|i| i.address), &display);
  instrs
    .iter()
    .enumerate()
    .map(|(row, i)| match field {
      CopyField::Address => display.resolve(i.address),
      CopyField::Bytes => i.bytes_text(),
      CopyField::Opcode => display.instr_text(i),
      CopyField::AddressBytes => format!("{}  {}", display.resolve(i.address), i.bytes_text()),
      CopyField::BytesOpcode => {
        let bytes = i.bytes_text();
        let pad = (16usize.saturating_sub(i.bytes.len())) * 3;
        format!("{}{}{}", bytes, " ".repeat(pad), display.instr_text(i))
      },
      CopyField::Line => {
        let flow = gutters.get(row).cloned().unwrap_or_default();
        let line = fmt_disasm(i, &i.bytes, &cols, &display, addr_w, &flow);
        strip_markup(&line)
      }
    })
    .collect::<Vec<_>>()
    .join("\n")
}

/// Colour pre-resolved display tokens (e.g. from `DisasmDisplay::format_tokens`).
pub(super) fn display_tokens_markup(tokens: &[black_box::DisplayToken], cols: &SyntaxColors) -> String {
  let mut s = String::new();
  for t in tokens {
    s.push_str(&color_span(&t.text, &token_color(t.kind, cols)));
  }
  s
}

pub(super) fn reference_row_markup(
  reference: &black_box::xref::CodeReference,
  cols: &SyntaxColors,
  display: &black_box::DisasmDisplay,
  syntax: black_box::DisasmSyntax,
) -> String {
  let mut s = color_span(reference.kind.label(), &cols.directive);
  s.push_str("  ");
  s.push_str(&addr_color(&format!("{:#018x}", reference.from), cols));
  s.push_str(" → ");
  s.push_str(&addr_color(&format!("{:#018x}", reference.to), cols));
  s.push_str("  ");
  let decoded = black_box::disassemble_forward(&reference.bytes, reference.from, reference.bitness, syntax).into_iter().next();
  if let Some(instr) = decoded {
    let tokens = display.format_tokens(&instr.tokens);
    s.push_str(&display_tokens_markup(&tokens, cols));
  } else {
    s.push_str(&color_span(&reference.text, &cols.default_text));
  }
  s
}

/// The page the debug listing has loaded, for the overlay to mirror, and where
/// the debugger is sitting on it.
///
/// The listing itself cannot be handed over: it is a GTK virtual model, so only
/// the rows around the viewport exist at any moment, they are GTK objects, and
/// what a row holds is Pango markup.  The overlay wants the opposite of all
/// three -- plain text, no GTK, and a snapshot a timer can take -- so the loader
/// deposits what it decoded here as it decodes it, rendered by the debugger's
/// own formatter as the instruction alone (no address or byte column: the
/// overlay's rows carry the address in a field of their own).  GTK thread only,
/// like everything else that touches the listing.
struct OverlayView {
  /// `(address, plain row text)`, in listing order.
  rows: Vec<(u64, String)>,
  /// The instruction the debugger is sitting on; `u64::MAX` until one is known,
  /// matching the sentinel the listing's own highlight starts from.
  current: u64,
}

thread_local! {
  static OVERLAY_VIEW: RefCell<OverlayView> = const { RefCell::new(OverlayView { rows: Vec::new(), current: u64::MAX }) };
  static XREF_REFS: RefCell<Vec<black_box::xref::CodeReference>> = const { RefCell::new(Vec::new()) };
  static XREF_RELOAD: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
  static XREF_GUTTER_LOGGED: Cell<bool> = const { Cell::new(false) };
  static XREF_VISIBLE: Cell<bool> = const { Cell::new(true) };
  static XREF_CONTROLS: RefCell<Option<Rc<dyn Fn(bool, bool)>>> = const { RefCell::new(None) };
}

pub(super) fn xref_visible() -> bool {
  XREF_VISIBLE.with(Cell::get)
}

pub(super) fn xref_active() -> bool {
  xref_visible() && with_xref_refs(|refs| !refs.is_empty())
}

pub(super) fn set_xref_controls(controls: Rc<dyn Fn(bool, bool)>) {
  XREF_CONTROLS.with(|slot| *slot.borrow_mut() = Some(controls));
}

pub(super) fn publish_xref_controls() {
  let visible = xref_visible();
  let has_refs = with_xref_refs(|refs| !refs.is_empty());
  XREF_CONTROLS.with(|slot| {
    if let Some(controls) = slot.borrow().as_ref() {
      controls(visible, has_refs);
    }
  });
}

pub(super) fn set_xref_visible(visible: bool) {
  XREF_VISIBLE.with(|flag| flag.set(visible));
  publish_xref_controls();
  reload_disasm();
  crate::log!("[disasm] xref display {}", if visible { "shown" } else { "hidden" });
}

pub(super) fn set_xref_reload(reload: Rc<dyn Fn()>) {
  XREF_RELOAD.with(|slot| *slot.borrow_mut() = Some(reload));
}

pub(super) fn reload_disasm() {
  XREF_RELOAD.with(|slot| {
    if let Some(reload) = slot.borrow().as_ref() {
      reload();
    }
  });
}

pub(super) fn set_xref_refs(refs: Vec<black_box::xref::CodeReference>) {
  let count = refs.len();
  XREF_REFS.with(|slot| *slot.borrow_mut() = refs);
  XREF_VISIBLE.with(|flag| flag.set(true));
  publish_xref_controls();
  reload_disasm();
  crate::log!("[disasm] installed {count} xref(s); reloaded current page");
}

pub(super) fn log_xref_gutter_once(xref_count: usize, instructions: usize, drawn: usize) {
  if xref_count == 0 || XREF_GUTTER_LOGGED.with(|flag| flag.replace(true)) {
    return;
  }
  crate::log!("[disasm][diag] first xref-bearing gutter pass: {xref_count} xref(s), {drawn} gutter(s) drawn across {instructions} instruction(s)");
}

pub(super) fn with_xref_refs<R>(f: impl FnOnce(&[black_box::xref::CodeReference]) -> R) -> R {
  XREF_REFS.with(|slot| f(&slot.borrow()))
}

pub(super) fn clear_xref_refs() {
  XREF_REFS.with(|slot| slot.borrow_mut().clear());
  XREF_GUTTER_LOGGED.with(|flag| flag.set(false));
  XREF_VISIBLE.with(|flag| flag.set(true));
  publish_xref_controls();
  reload_disasm();
}

/// Publish the decoded page the overlay mirrors.
///
/// The overlay wants the view the debugger is *on*, so this is called from the
/// loader on every page it decodes rather than from a fetch of the overlay's
/// own; a page the listing has scrolled back to is republished too, even though
/// its rows are cached, or the overlay would be left on the newer page.
pub(super) fn publish_overlay_view(rows: Vec<(u64, String)>) {
  OVERLAY_VIEW.with(|v| v.borrow_mut().rows = rows);
}

/// Record the instruction the debugger is sitting on, so the overlay can mark it
/// the way this listing does.  One caller, [`sync_disasm_current`], which is the
/// only place that already knows which address the highlight belongs on.
pub(super) fn set_overlay_view_current(addr: u64) {
  OVERLAY_VIEW.with(|v| v.borrow_mut().current = addr);
}

/// Drop the published page.
///
/// For when the listing itself has been blanked -- the target detached or died,
/// and `clear_view_handle` emptied the model -- because a copy of a listing that
/// no longer exists is a lie about a process that is gone.  The loader publishes
/// the page it decodes, so an empty model means the loader is not going to run
/// again until something is attached; this is the only place that says so.
pub(super) fn clear_overlay_view() {
  OVERLAY_VIEW.with(|v| v.borrow_mut().rows.clear());
}

/// The page as plain rows, for the overlay's telemetry.
///
/// Owned rather than borrowed: the caller outlives the `RefCell` borrow, and a
/// page is a few dozen short lines, so the copy is cheaper than the lifetime the
/// publisher would otherwise have to carry.
pub(super) fn overlay_view() -> Vec<black_box::overlay::DisasmLine> {
  OVERLAY_VIEW.with(|v| {
    let v = v.borrow();
    v.rows
      .iter()
      .map(|(addr, text)| black_box::overlay::DisasmLine { addr: *addr, current: *addr == v.current, text: text.clone() })
      .collect()
  })
}

pub(super) fn sync_disasm_current(lb: &gtk::ListBox, model: &Model, current_addr: u64) {
  // The overlay marks the same instruction this highlight does, and it has no
  // view of its own to work that out from.
  set_overlay_view_current(current_addr);
  for i in 0..model.len() {
    if let Some(item) = model.item(i as u32) {
      if let Ok(obj) = item.downcast::<DisasmRowObject>() {
        if let Some(row) = lb.row_at_index(i as i32) {
          if obj.address() == current_addr {
            row.add_css_class("current-instr");
          } else {
            row.remove_css_class("current-instr");
          }
        }
      }
    }
  }
}

pub(super) fn sync_disasm_sel(lb: &gtk::ListBox, model: &Model, sel: &[(u64, u64)]) {
  for i in 0..model.len() {
    if let Some(item) = model.item(i as u32) {
      if let Ok(obj) = item.downcast::<DisasmRowObject>() {
        if let Some(row) = lb.row_at_index(i as i32) {
          if ranges_contains(sel, obj.address()) {
            row.set_state_flags(gtk::StateFlags::SELECTED, false);
          } else {
            row.unset_state_flags(gtk::StateFlags::SELECTED);
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn gutter_markup_uses_the_dim_colour_and_keeps_the_arrow() {
    let cols = SyntaxColors::default();
    let markup = gutter_markup("└──────>", &cols);
    assert!(markup.contains(&format!("foreground=\"{}\"", cols.ascii_non_printable)));
    assert!(markup.contains("&gt;"));
    assert_eq!(strip_markup(&markup).trim_end(), "└──────>");
  }

  #[test]
  fn gutter_markup_pads_to_the_full_gutter_width() {
    let markup = gutter_markup(">", &SyntaxColors::default());
    assert_eq!(strip_markup(&markup).chars().count(), black_box::xref::GUTTER_WIDTH);
  }

  #[test]
  fn detailed_gutter_markup_lights_arrows_with_a_selected_endpoint() {
    use black_box::xref::{FlowArrow, FlowDirection, FlowGutterCell, XrefKind};

    let cols = SyntaxColors::default();
    let arrows = vec![
      FlowArrow { from_row: Some(0), to_row: Some(2), from_address: Some(0x1000), to_address: Some(0x1004), direction: FlowDirection::Down, kind: XrefKind::Jump },
      FlowArrow { from_row: Some(1), to_row: Some(2), from_address: Some(0x2000), to_address: Some(0x1004), direction: FlowDirection::Down, kind: XrefKind::Data },
    ];
    let cells = vec![
      FlowGutterCell { glyph: '┌', arrows: vec![0] },
      FlowGutterCell { glyph: '│', arrows: vec![1] },
      FlowGutterCell { glyph: '>', arrows: vec![0] },
    ];
    let markup = detailed_gutter_markup(&cells, &arrows, &[(0x1000, 0x1000)], &cols);
    assert!(markup.contains(&format!("foreground=\"{}\"", cols.default_text)));
    assert!(markup.contains(&format!("foreground=\"{}\"", cols.ascii_non_printable)));
    assert_eq!(strip_markup(&markup).trim_end(), "┌│>");
  }

  #[test]
  fn a_hidden_xref_gutter_has_no_glyphs_but_keeps_its_width() {
    set_xref_visible(false);
    let markup = gutter_markup("", &SyntaxColors::default());
    let plain = strip_markup(&markup);
    assert_eq!(plain.chars().count(), black_box::xref::GUTTER_WIDTH);
    assert!(plain.chars().all(|c| c.is_whitespace()));
  }

  #[test]
  fn xrefs_are_visible_by_default_but_inactive_without_refs() {
    assert!(xref_visible());
    assert!(!xref_active());
  }

  #[test]
  fn showing_xrefs_without_analysis_draws_no_arrows() {
    set_xref_visible(true);
    assert!(xref_visible());
    assert!(!xref_active());
  }

  #[test]
  fn toggling_xref_visibility_keeps_the_saved_references() {
    use black_box::xref::{CodeReference, XrefKind};

    let refs = vec![CodeReference { from: 0x1000, to: 0x2000, kind: XrefKind::Jump, text: "jmp".to_string(), bytes: vec![0xEB, 0xFE], bitness: 64 }];
    set_xref_refs(refs);
    assert!(xref_visible());
    assert!(xref_active());
    set_xref_visible(false);
    assert!(!xref_visible());
    assert!(!xref_active());
    with_xref_refs(|saved| assert_eq!(saved.len(), 1));
    set_xref_visible(true);
    assert!(xref_visible());
    assert!(xref_active());
    with_xref_refs(|saved| assert_eq!(saved.len(), 1));
    clear_xref_refs();
    assert!(xref_visible());
    assert!(!xref_active());
    with_xref_refs(|saved| assert!(saved.is_empty()));
  }
}
