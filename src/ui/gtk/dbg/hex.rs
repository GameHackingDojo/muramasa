use crate::ui::gtk::{strings::Strings, wins::set::SyntaxColors};
use black_box::HexViewType;
use gtk4::{self as gtk, prelude::*};
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, rc::Rc};

use super::utils::{addr_color, mk_mono, pango_escape};

/// Fixed display width (chars) for one cell in the given view/mode.
pub(super) fn hex_cell_width(view: HexViewType, mode: u32) -> usize {
  if mode == 0 {
    view.size() * 2
  } else if view.is_float() {
    match view {
      HexViewType::F32 => 14,
      _ => 22,
    }
  } else {
    match view {
      HexViewType::U8 => 3,
      HexViewType::I8 => 4,
      HexViewType::U16 => 5,
      HexViewType::I16 => 6,
      HexViewType::U32 => 10,
      HexViewType::I32 => 11,
      HexViewType::U64 => 20,
      HexViewType::I64 => 20,
      HexViewType::U128 => 39,
      HexViewType::I128 => 40,
      _ => 10,
    }
  }
}

/// Shorten a float value for display (scientific notation for very small/large numbers)
pub(super) fn shorten_display_val(val: &str, view: HexViewType) -> String {
  if !view.is_float() {
    return val.to_string();
  }
  black_box::shorten_float(val)
}

pub(super) type CellKey = (u64, usize);
pub(super) type Selection = Rc<RefCell<HashSet<CellKey>>>;

fn widget_ptr(w: &gtk::Widget) -> usize { w.as_ptr() as usize }

fn set_cell_sel(lbl: &gtk::Label, text: &str, fg: &str, selected: bool) {
  if selected {
    lbl.set_text(text);
    lbl.add_css_class("hex-cell-selected");
  } else {
    lbl.set_markup(&format!("<span foreground=\"{}\">{}</span>", fg, pango_escape(text)));
    lbl.remove_css_class("hex-cell-selected");
  }
}

/// Single owner of every hex cell: its label(s), its stable display text, its
/// copyable value, and the widget-to-cell lookup used by hit testing.
///
/// A value cell and the ASCII byte(s) it covers share one [`CellKey`], so
/// selecting either side highlights both.
#[derive(Clone)]
pub(super) struct HexCells {
  labels: Rc<RefCell<HashMap<CellKey, Vec<gtk::Label>>>>,
  texts: Rc<RefCell<HashMap<usize, String>>>,
  colours: Rc<RefCell<HashMap<usize, String>>>,
  values: Rc<RefCell<HashMap<CellKey, String>>>,
  widget_keys: Rc<RefCell<HashMap<usize, CellKey>>>,
  cells_per_row: Rc<Cell<usize>>,
}

impl HexCells {
  pub(super) fn new() -> Self {
    Self {
      labels: Rc::new(RefCell::new(HashMap::new())),
      texts: Rc::new(RefCell::new(HashMap::new())),
      colours: Rc::new(RefCell::new(HashMap::new())),
      values: Rc::new(RefCell::new(HashMap::new())),
      widget_keys: Rc::new(RefCell::new(HashMap::new())),
      cells_per_row: Rc::new(Cell::new(16)),
    }
  }

  pub(super) fn clear(&self) {
    self.labels.borrow_mut().clear();
    self.texts.borrow_mut().clear();
    self.colours.borrow_mut().clear();
    self.values.borrow_mut().clear();
    self.widget_keys.borrow_mut().clear();
  }

  pub(super) fn set_cells_per_row(&self, n: usize) { self.cells_per_row.set(n.max(1)); }

  fn register(&self, key: CellKey, label: &gtk::Label, display: &str, fg: &str, value: Option<&str>) {
    let ptr = widget_ptr(label.upcast_ref::<gtk::Widget>());
    self.labels.borrow_mut().entry(key).or_default().push(label.clone());
    self.texts.borrow_mut().insert(ptr, display.to_string());
    self.colours.borrow_mut().insert(ptr, fg.to_string());
    self.widget_keys.borrow_mut().insert(ptr, key);
    if let Some(v) = value {
      self.values.borrow_mut().insert(key, v.to_string());
    }
  }

  fn prune(&self) {
    let mut labels = self.labels.borrow_mut();
    labels.retain(|_, ls| {
      ls.retain(|l| l.parent().is_some());
      !ls.is_empty()
    });
    let live_widgets: HashSet<usize> = labels.values().flatten().map(|l| widget_ptr(l.upcast_ref::<gtk::Widget>())).collect();
    let live_keys: HashSet<CellKey> = labels.keys().copied().collect();
    self.texts.borrow_mut().retain(|p, _| live_widgets.contains(p));
    self.colours.borrow_mut().retain(|p, _| live_widgets.contains(p));
    self.widget_keys.borrow_mut().retain(|p, _| live_widgets.contains(p));
    self.values.borrow_mut().retain(|k, _| live_keys.contains(k));
  }

  fn key_for_widget(&self, w: &gtk::Widget) -> Option<CellKey> {
    self.widget_keys.borrow().get(&widget_ptr(w)).copied()
  }

  #[cfg(test)]
  fn labels_for(&self, key: CellKey) -> Vec<gtk::Label> {
    self.labels.borrow().get(&key).cloned().unwrap_or_default()
  }

  fn paint(&self, key: CellKey, selected: bool) {
    let labels = self.labels.borrow();
    let texts = self.texts.borrow();
    let colours = self.colours.borrow();
    if let Some(ls) = labels.get(&key) {
      for l in ls {
        let ptr = widget_ptr(l.upcast_ref::<gtk::Widget>());
        let text = texts.get(&ptr).map(String::as_str).unwrap_or("");
        let fg = colours.get(&ptr).map(String::as_str).unwrap_or("");
        set_cell_sel(l, text, fg, selected);
      }
    }
  }

  pub(super) fn set_selected(&self, sel: &Selection, key: CellKey, selected: bool) {
    let changed = {
      let mut s = sel.borrow_mut();
      if selected { s.insert(key) } else { s.remove(&key) }
    };
    if changed {
      self.paint(key, selected);
    }
  }

  pub(super) fn deselect_all(&self, sel: &Selection) {
    let old: Vec<_> = sel.borrow().iter().copied().collect();
    sel.borrow_mut().clear();
    for key in old {
      self.paint(key, false);
    }
  }

  pub(super) fn select_range(&self, sel: &Selection, from: CellKey, to: CellKey) {
    let cpr = self.cells_per_row.get().max(1) as u128;
    let linear = |k: CellKey| k.0 as u128 * cpr + (k.1 as u128).min(cpr - 1);
    let a = linear(from);
    let b = linear(to);
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let keys: Vec<CellKey> = self.labels.borrow().keys().copied().filter(|&k| {
      let v = linear(k);
      lo <= v && v <= hi
    }).collect();
    {
      let mut s = sel.borrow_mut();
      for &key in &keys {
        s.insert(key);
      }
    }
    for &key in &keys {
      self.paint(key, true);
    }
  }

  pub(super) fn values_for(&self, keys: &[CellKey]) -> Vec<String> {
    let values = self.values.borrow();
    keys.iter().map(|k| values.get(k).cloned().unwrap_or_default()).collect()
  }
}

fn colour_for_char(c: char, cols: &SyntaxColors) -> String {
  if c.is_ascii_graphic() || c == ' ' {
    cols.ascii_printable.clone()
  } else {
    cols.ascii_non_printable.clone()
  }
}

fn ascii_lbl(c: char, addr: u64, byte: usize, view: HexViewType, sel: &Selection, cells: &HexCells, cols: &SyntaxColors) -> gtk::Label {
  let shown = if c.is_ascii_graphic() || c == ' ' { c } else { '.' };
  let text = shown.to_string();
  let sz = view.size().max(1);
  let ci = (byte / sz).min(cells.cells_per_row.get().saturating_sub(1));
  let key = (addr, ci);
  let lbl = gtk::Label::new(None);
  lbl.add_css_class("dbg-mono");
  lbl.add_css_class("hex-cell");
  lbl.set_xalign(0.5);
  lbl.set_width_chars(1);
  lbl.set_max_width_chars(1);
  let fg = colour_for_char(c, cols);
  let selected = sel.borrow().contains(&key);
  set_cell_sel(&lbl, &text, &fg, selected);
  cells.register(key, &lbl, &text, &fg, None);
  lbl
}

fn ascii_box(addr: u64, text: Option<&str>, view: HexViewType, sel: &Selection, cells: &HexCells, cols: &SyntaxColors) -> gtk::Box {
  let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  for byte in 0..16 {
    let c = text.and_then(|t| t.chars().nth(byte)).unwrap_or('?');
    b.append(&ascii_lbl(c, addr, byte, view, sel, cells, cols));
  }
  b
}

fn hex_lbl(value: &str, padding: &str, addr: u64, ci: usize, sel: &Selection, cells: &HexCells, cols: &SyntaxColors) -> gtk::Box {
  let key = (addr, ci);
  let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  let lbl = gtk::Label::new(None);
  lbl.add_css_class("dbg-mono");
  lbl.add_css_class("hex-cell");
  lbl.set_xalign(0.0);
  let selected = sel.borrow().contains(&key);
  set_cell_sel(&lbl, value, &cols.hex_cell, selected);
  cells.register(key, &lbl, value, &cols.hex_cell, Some(value));
  box_.append(&lbl);
  if !padding.is_empty() {
    let pad = gtk::Label::new(Some(padding));
    pad.add_css_class("dbg-mono");
    box_.append(&pad);
  }
  box_
}

fn cell_padding(value: &str, cw: usize, gap: usize, has_next: bool, half_gap: bool) -> String {
  let width = cw + if has_next { gap + usize::from(half_gap) } else { 0 };
  " ".repeat(width.saturating_sub(value.chars().count()))
}

pub(super) fn build_hex_row(addr: u64, map: &HashMap<u64, black_box::HexLine>, view: HexViewType, mode: u32, sel: &Selection, cells: &HexCells, cols: &SyntaxColors) -> gtk::Box {
  let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  let albl = gtk::Label::new(None);
  albl.set_markup(&addr_color(&format!("{:<20}", format!("{:#X}", addr)), cols));
  albl.add_css_class("dbg-mono");
  albl.set_xalign(0.0);
  row.append(&albl);
  row.append(&mk_mono("  "));

  let cw = hex_cell_width(view, mode);
  let sz = view.size().max(1);
  let ncells = (16 / sz).max(1);
  let gap = if mode == 0 { 1 } else { 2 };
  cells.set_cells_per_row(ncells);

  if let Some(line) = map.get(&addr) {
    if mode == 0 {
      let shown = (line.cells.len() + sz - 1) / sz;
      for (ci, chunk) in line.cells.chunks(sz).enumerate().take(ncells.min(shown)) {
        let hex_s: String = chunk.iter().map(|c| format!("{:02X}", c.byte)).collect();
        let half_gap = ci + 1 == ncells / 2;
        let padding = cell_padding(&hex_s, cw, gap, ci + 1 < ncells, half_gap);
        row.append(&hex_lbl(&hex_s, &padding, addr, ci, sel, cells, cols));
      }
      if !line.text.is_empty() {
        row.append(&mk_mono("  |"));
        row.append(&ascii_box(addr, Some(&line.text), view, sel, cells, cols));
        row.append(&mk_mono("|"));
      }
    } else {
      for (ci, val) in line.values.iter().enumerate().take(ncells) {
        let display = shorten_display_val(val, view);
        let padding = cell_padding(&display, cw, gap, ci + 1 < ncells, false);
        row.append(&hex_lbl(&display, &padding, addr, ci, sel, cells, cols));
      }
      if !line.text.is_empty() {
        row.append(&mk_mono("  |"));
        row.append(&ascii_box(addr, Some(&line.text), view, sel, cells, cols));
        row.append(&mk_mono("|"));
      }
    }
  } else {
    for ci in 0..ncells {
      let err = Strings::ErrRead.get();
      let padding = cell_padding(&err, cw, gap, ci + 1 < ncells, ci + 1 == ncells / 2);
      row.append(&hex_lbl(&err, &padding, addr, ci, sel, cells, cols));
    }
    row.append(&mk_mono("  |"));
    row.append(&ascii_box(addr, None, view, sel, cells, cols));
    row.append(&mk_mono("|"));
  }
  row
}

fn collect_descendants(w: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
  out.push(w.clone());
  let mut child = w.first_child();
  while let Some(c) = child {
    collect_descendants(&c, out);
    child = c.next_sibling();
  }
}

fn picked_cell(cells: &HexCells, hex_lb: &gtk::ListBox, x: f64, y: f64) -> Option<CellKey> {
  cells.prune();
  let flags = gtk::PickFlags::DEFAULT | gtk::PickFlags::NON_TARGETABLE;
  let picked = hex_lb.pick(x, y, flags)?;
  let mut cur = Some(picked);
  while let Some(ref w) = cur {
    if let Some(key) = cells.key_for_widget(w) {
      return Some(key);
    }
    if w.as_ptr() == hex_lb.upcast_ref::<gtk::Widget>().as_ptr() {
      break;
    }
    cur = w.parent();
  }
  None
}

pub(super) fn cell_at_xy(cells: &HexCells, hex_lb: &gtk::ListBox, x: f64, y: f64) -> Option<CellKey> {
  if let Some(key) = picked_cell(cells, hex_lb, x, y) {
    return Some(key);
  }

  let row = hex_lb.row_at_y(y as i32)?;
  let mut widgets = Vec::new();
  if let Some(child) = row.child() {
    collect_descendants(&child, &mut widgets);
  }
  let mut best: Option<(f64, CellKey)> = None;
  for w in widgets {
    let Some(key) = cells.key_for_widget(&w) else { continue };
    let Some(b) = w.compute_bounds(hex_lb) else { continue };
    let bx = b.x() as f64;
    let bw = b.width() as f64;
    let by = b.y() as f64;
    let bh = b.height() as f64;
    let dx = if x < bx { bx - x } else if x > bx + bw { x - (bx + bw) } else { 0.0 };
    let dy = if y < by { by - y } else if y > by + bh { y - (by + bh) } else { 0.0 };
    let dist = dx + dy * 2.0;
    if best.map_or(true, |(d, _)| dist < d) {
      best = Some((dist, key));
    }
  }
  best.map(|(_, key)| key)
}

pub(super) fn cell_at_xy_exact(cells: &HexCells, hex_lb: &gtk::ListBox, x: f64, y: f64) -> Option<CellKey> {
  picked_cell(cells, hex_lb, x, y)
}

pub(super) fn hex_deselect_all(sel: &Selection, cells: &HexCells) {
  cells.deselect_all(sel);
}

pub(super) fn hex_set_cell(sel: &Selection, cells: &HexCells, key: CellKey, selected: bool) {
  cells.set_selected(sel, key, selected);
}

pub(super) fn hex_select_range(from: CellKey, to: CellKey, sel: &Selection, cells: &HexCells) {
  cells.select_range(sel, from, to);
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  fn line(addr: u64) -> black_box::HexLine {
    black_box::HexLine {
      address: addr,
      cells: (0..16).map(|i| black_box::HexCell { address: addr + i, byte: i as u8 }).collect(),
      text: "ABCDEFGHIJKLMNOP".into(),
      values: (0..16).map(|i| format!("{:02X}", i)).collect(),
    }
  }

  #[test]
  fn selecting_a_cell_selects_its_ascii_byte_too() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let sel: Selection = Rc::new(RefCell::new(HashSet::new()));
      let cells = HexCells::new();
      let mut map = HashMap::new();
      map.insert(0x1000, line(0x1000));
      let _row = build_hex_row(0x1000, &map, HexViewType::U8, 0, &sel, &cells, &cols);

      let labels = cells.labels_for((0x1000, 5));
      assert_eq!(labels.len(), 2, "byte 5 has one hex cell and one ASCII label");
      hex_set_cell(&sel, &cells, (0x1000, 5), true);
      assert!(labels.iter().all(|l| l.has_css_class("hex-cell-selected")));
      hex_set_cell(&sel, &cells, (0x1000, 5), false);
      assert!(labels.iter().all(|l| !l.has_css_class("hex-cell-selected")));
    });
  }

  #[test]
  fn hit_testing_covers_cell_padding_and_ascii_bytes() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let sel: Selection = Rc::new(RefCell::new(HashSet::new()));
      let cells = HexCells::new();
      let mut map = HashMap::new();
      map.insert(0x1000, line(0x1000));
      let row = build_hex_row(0x1000, &map, HexViewType::U8, 0, &sel, &cells, &cols);

      let lb = gtk::ListBox::new();
      lb.set_selection_mode(gtk::SelectionMode::None);
      lb.append(&row);
      let win = gtk::Window::new();
      win.set_child(Some(&lb));
      win.set_default_size(1400, 60);
      lb.set_size_request(1400, 60);
      win.show();
      win.present();
      let ctx = gtk::glib::MainContext::default();
      for _ in 0..20 {
        ctx.iteration(false);
      }

      let first = &cells.labels_for((0x1000, 0))[0];
      let b = first.compute_bounds(&lb).expect("cell must be realised");
      let cy = b.y() as f64 + b.height() as f64 / 2.0;
      assert_eq!(cell_at_xy(&cells, &lb, b.x() as f64 + b.width() as f64 / 2.0, cy), Some((0x1000, 0)));
      assert_eq!(cell_at_xy(&cells, &lb, b.x() as f64 + b.width() as f64 - 0.5, cy), Some((0x1000, 0)), "padding belongs to the cell");

      let ascii = cells.labels_for((0x1000, 7)).into_iter().find(|l| l.max_width_chars() == 1).expect("ASCII byte must be tagged");
      let ab = ascii.compute_bounds(&lb).expect("ASCII byte must be realised");
      assert_eq!(cell_at_xy(&cells, &lb, ab.x() as f64 + ab.width() as f64 / 2.0, ab.y() as f64 + ab.height() as f64 / 2.0), Some((0x1000, 7)));

      win.destroy();
    });
  }

  #[test]
  fn exact_hit_test_ignores_address_gutter() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let sel: Selection = Rc::new(RefCell::new(HashSet::new()));
      let cells = HexCells::new();
      let mut map = HashMap::new();
      map.insert(0x1000, line(0x1000));
      let row = build_hex_row(0x1000, &map, HexViewType::U8, 0, &sel, &cells, &cols);

      let lb = gtk::ListBox::new();
      lb.set_selection_mode(gtk::SelectionMode::None);
      lb.append(&row);
      let win = gtk::Window::new();
      win.set_child(Some(&lb));
      lb.set_size_request(1400, 60);
      win.show();
      win.present();
      let ctx = gtk::glib::MainContext::default();
      for _ in 0..20 {
        ctx.iteration(false);
      }

      let gutter = row.first_child().expect("address label");
      let gb = gutter.compute_bounds(&lb).expect("gutter must be realised");
      assert_eq!(cell_at_xy_exact(&cells, &lb, gb.x() as f64 + 2.0, gb.y() as f64 + gb.height() as f64 / 2.0), None);
      assert!(cell_at_xy(&cells, &lb, gb.x() as f64 + 2.0, gb.y() as f64 + gb.height() as f64 / 2.0).is_some());

      let first = &cells.labels_for((0x1000, 0))[0];
      let b = first.compute_bounds(&lb).expect("cell must be realised");
      assert_eq!(cell_at_xy_exact(&cells, &lb, b.x() as f64 + b.width() as f64 / 2.0, b.y() as f64 + b.height() as f64 / 2.0), Some((0x1000, 0)));

      win.destroy();
    });
  }

  #[test]
  fn selected_value_label_has_no_padding() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let sel: Selection = Rc::new(RefCell::new(HashSet::new()));
      let cells = HexCells::new();
      let mut map = HashMap::new();
      map.insert(0x1000, line(0x1000));
      let _row = build_hex_row(0x1000, &map, HexViewType::U8, 0, &sel, &cells, &cols);

      let value = &cells.labels_for((0x1000, 0))[0];
      hex_set_cell(&sel, &cells, (0x1000, 0), true);
      assert_eq!(value.text(), "00");
      assert!(value.has_css_class("hex-cell-selected"));
    });
  }

  #[test]
  fn range_selection_uses_linear_cells_and_ignores_stale_keys() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let sel: Selection = Rc::new(RefCell::new(HashSet::new()));
      let cells = HexCells::new();
      let mut map = HashMap::new();
      map.insert(0x1000, line(0x1000));
      let _row = build_hex_row(0x1000, &map, HexViewType::U8, 0, &sel, &cells, &cols);

      let stale = gtk::Label::new(Some("stale"));
      cells.register((0x9000, 0), &stale, "stale", "#FFFFFF", None);

      hex_select_range((0x1000, 2), (0x1000, 4), &sel, &cells);
      let s = sel.borrow();
      assert!(s.contains(&(0x1000, 2)));
      assert!(s.contains(&(0x1000, 3)));
      assert!(s.contains(&(0x1000, 4)));
      assert!(!s.contains(&(0x9000, 0)), "labels from old windows must not join the range");
      assert!(!s.contains(&(0x1000, 5)));
    });
  }
}
