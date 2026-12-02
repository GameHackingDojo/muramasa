use black_box::{SavedLocation, Accessor, HostApi, ModuleInfo};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::ui::gtk::{toolkit::{self, Tool, TooltipStyle}, wins::set::{syntax_colors_if_changed, AddrDisplay, SyntaxColors}};

thread_local! {
  /// Buttons whose tooltip says Show/Hide to match the window's visibility.
  static TOOLTIP_BUTTONS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Button>, TooltipStyle)>> = const { RefCell::new(Vec::new()) };
}

fn window_shown() -> bool { toolkit::singleton_window_handle(Tool::SavedLocations).is_some_and(|win| win.is_visible()) }

fn notify_visible(shown: bool) {
  TOOLTIP_BUTTONS.with(|slot| {
    slot.borrow_mut().retain(|(weak, style)| match weak.upgrade() {
      Some(btn) => {
        toolkit::set_toggle_tooltip(&btn, Tool::SavedLocations, shown, *style);
        true
      }
      None => false,
    });
  });
}

/// Point a button's tooltip at the window's current state and keep it in step
/// from then on, including a close from the window manager.
pub fn register_saved_locations_tooltip(btn: &gtk::Button) {
  register(btn, TooltipStyle::Simple);
}

pub fn register_saved_locations_tile_tooltip(btn: &gtk::Button) {
  register(btn, TooltipStyle::Described);
}

fn register(btn: &gtk::Button, style: TooltipStyle) {
  toolkit::set_toggle_tooltip(btn, Tool::SavedLocations, window_shown(), style);
  TOOLTIP_BUTTONS.with(|slot| slot.borrow_mut().push((btn.downgrade(), style)));
}

fn pango_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

fn color_span(text: &str, color: &str) -> String { format!("<span foreground=\"{}\">{}</span>", color, pango_escape(text)) }

fn parse_addr(expr: &str) -> Option<u64> {
  let s = expr.trim();
  if s.is_empty() { return None; }
  if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
    return u64::from_str_radix(hex, 16).ok();
  }
  if let Ok(v) = s.parse::<u64>() { return Some(v); }
  None
}

fn resolve_addr(entry: &SavedLocation, aps: &crate::AppState) -> u64 {
  if let Some(a) = parse_addr(&entry.address_string) { return a; }
  crate::ui::gtk::scroll::eval_addr(aps, &entry.address_string)
}

fn fmt_addr_display(entry: &SavedLocation, mode: AddrDisplay, aps: &crate::AppState, fallback: AddrDisplay) -> String {
  let addr = resolve_addr(entry, aps);
  if addr == 0 { return entry.address_string.clone(); }
  match mode {
    AddrDisplay::Raw => format!("{:#X}", addr),
    AddrDisplay::Module => {
      if let Some(pi) = aps.proc_info.as_ref() {
        if let Ok(m) = ModuleInfo::module_at(pi.proc, addr as usize) {
          return format!("{}+{:#X}", m.name, addr.saturating_sub(m.address as u64));
        }
      }
      fmt_addr_fallback(addr, fallback, aps)
    }
    AddrDisplay::Symbol => {
      let host = aps.script_host.read().clone();
      let syms = host.as_ref().map(|h| h.symbols()).unwrap_or_default();
      let mods: Vec<(String, u64, usize)> = aps.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
      let s = black_box::fmt_addr(addr, &syms, &syms, &mods);
      if s != format!("{:#X}", addr) {
        return s;
      }
      fmt_addr_fallback(addr, fallback, aps)
    }
  }
}

fn fmt_addr_fallback(addr: u64, fallback: AddrDisplay, aps: &crate::AppState) -> String {
  match fallback {
    AddrDisplay::Raw => format!("{:#X}", addr),
    AddrDisplay::Module => {
      if let Some(pi) = aps.proc_info.as_ref() {
        if let Ok(m) = ModuleInfo::module_at(pi.proc, addr as usize) {
          return format!("{}+{:#X}", m.name, addr.saturating_sub(m.address as u64));
        }
      }
      format!("{:#X}", addr)
    }
    AddrDisplay::Symbol => {
      let host = aps.script_host.read().clone();
      let syms = host.as_ref().map(|h| h.symbols()).unwrap_or_default();
      let mods: Vec<(String, u64, usize)> = aps.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
      black_box::fmt_addr(addr, &syms, &syms, &mods)
    }
  }
}

fn is_register(tok: &str) -> bool {
  let n = tok.len();
  if n == 0 {
    return false;
  }
  if matches!(tok, "al" | "ah" | "ax" | "eax" | "rax" | "bl" | "bh" | "bx" | "ebx" | "rbx" | "cl" | "ch" | "cx" | "ecx" | "rcx" | "dl" | "dh" | "dx" | "edx" | "rdx" | "si" | "esi" | "rsi" | "di" | "edi" | "rdi" | "spl" | "bpl" | "sil" | "dil" | "sp" | "esp" | "rsp" | "bp" | "ebp" | "rbp" | "ip" | "eip" | "rip" | "cs" | "ds" | "es" | "fs" | "gs" | "ss" | "cr0" | "cr2" | "cr3" | "cr4" | "cr8" | "dr0" | "dr1" | "dr2" | "dr3" | "dr6" | "dr7") {
    return true;
  }
  if (tok.starts_with('r') || tok.starts_with('e')) && n <= 3 && tok[1..].parse::<u32>().ok().map_or(false, |v| v <= 15) {
    return true;
  }
  if let Some(rest) = tok.strip_prefix('r').or_else(|| tok.strip_prefix('e')) {
    let num_len = rest.trim_end_matches(|c: char| matches!(c, 'd' | 'w' | 'b')).len();
    if num_len > 0 && num_len <= 2 && rest[num_len..].len() <= 1 {
      return rest[..num_len].parse::<u32>().ok().map_or(false, |v| v <= 31);
    }
  }
  for pfx in &["xmm", "ymm", "zmm"] {
    if let Some(sfx) = tok.strip_prefix(pfx) {
      return sfx.parse::<u32>().ok().map_or(false, |v| v <= 31);
    }
  }
  for pfx in &["st", "mm"] {
    if let Some(sfx) = tok.strip_prefix(pfx) {
      return sfx.parse::<u32>().ok().map_or(false, |v| v <= 7);
    }
  }
  false
}

fn is_number(tok: &str) -> bool { if tok.len() > 2 && (tok.starts_with("0x") || tok.starts_with("0X")) { tok[2..].chars().all(|c| c.is_ascii_hexdigit()) } else { tok.chars().all(|c| c.is_ascii_digit()) } }

fn highlight_instr(instr: &str, cols: &SyntaxColors) -> String {
  let mut tokens: Vec<String> = Vec::new();
  let mut cur = String::new();
  let mut last_was_ws = false;
  for ch in instr.chars() {
    if ch.is_whitespace() {
      if !cur.is_empty() {
        tokens.push(std::mem::take(&mut cur));
      }
      last_was_ws = true;
    } else if matches!(ch, ',' | '[' | ']' | '*' | '+' | '-' | ':' | ';') {
      if !cur.is_empty() {
        tokens.push(std::mem::take(&mut cur));
      }
      tokens.push(ch.to_string());
      last_was_ws = false;
    } else {
      if last_was_ws && !cur.is_empty() {
        cur.push(' ');
      } else if last_was_ws {
        cur.push(' ');
      }
      cur.push(ch);
      last_was_ws = false;
    }
  }
  if !cur.is_empty() {
    tokens.push(cur);
  }

  let mut out = String::new();
  for (i, tok) in tokens.iter().enumerate() {
    let trimmed = tok.trim();
    if trimmed.is_empty() {
      continue;
    }
    if i == 0 {
      out.push_str(&color_span(trimmed, &cols.mnemonic));
    } else if is_register(trimmed) {
      out.push_str(&color_span(tok, &cols.register));
    } else if is_number(trimmed) || trimmed.starts_with("0x") || trimmed.starts_with("0X") {
      out.push_str(&color_span(tok, &cols.number));
    } else if trimmed.len() == 1 && matches!(trimmed.as_bytes()[0], b',' | b'[' | b']' | b'*' | b'+' | b'-' | b':' | b';') {
      out.push_str(&color_span(trimmed, &cols.default_text));
    } else {
      out.push_str(&color_span(tok, &cols.default_text));
    }
  }
  out
}

/// Format a CE code-list line for display.
/// Shows only the assembly instruction (e.g. `mov [ebp-04],eax`).
/// If there is no instruction (bytes-only line like `90:`), shows the bytes.
fn format_opcode_display(line: &str, cols: &SyntaxColors) -> String {
  if let Some(colon_pos) = line.find(':') {
    let bytes_part = line[..colon_pos].trim();
    let instr_part = line[colon_pos + 1..].trim();
    if instr_part.is_empty() {
      return pango_escape(bytes_part);
    }
    instr_part.split(';').map(|s| highlight_instr(s.trim(), cols)).collect::<Vec<_>>().join(&color_span("; ", &cols.default_text))
  } else {
    let trimmed = line.trim();
    if trimmed.is_empty() {
      return String::new();
    }
    if trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == ' ') { pango_escape(trimmed) } else { highlight_instr(trimmed, cols) }
  }
}

fn opcode_plain(entry: &SavedLocation) -> String {
  entry
    .actual
    .first()
    .map(|s| {
      if let Some(pos) = s.find(':') {
        let instr = s[pos + 1..].trim();
        if !instr.is_empty() { instr.to_string() } else { s.trim().to_string() }
      } else {
        s.trim().to_string()
      }
    })
    .unwrap_or_default()
}

fn matches(entry: &SavedLocation, filter: &str) -> bool {
  if filter.is_empty() {
    return true;
  }
  let lower = filter.to_lowercase();
  entry.description.to_lowercase().contains(&lower) || entry.address_string.to_lowercase().contains(&lower) || opcode_plain(entry).to_lowercase().contains(&lower)
}

// ── Edit dialog ─────────────────────────────────────────────
fn show_edit_dialog(mw: &gtk::ApplicationWindow, entry: &SavedLocation, entry_index: usize, locations: Rc<RefCell<Vec<SavedLocation>>>, listbox: &gtk::ListBox, search_entry: &gtk::Entry, cols: SyntaxColors, aps: Arc<RwLock<crate::AppState>>, mode: AddrDisplay, fallback: AddrDisplay) {
  let consts = crate::CONSTS.clone();
  let win = gtk::Window::builder().title("Edit Saved Location").transient_for(mw).modal(true).default_width(500).default_height(320).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  grid.set_margin_all(consts.margin);
  win.set_child(Some(&grid));

  let lbl_desc = gtk::Label::new(Some("Description:"));
  lbl_desc.set_xalign(0.0);
  grid.attach(&lbl_desc, 0, 0, 1, 1);
  let desc_entry = gtk::Entry::new();
  desc_entry.set_hexpand(true);
  desc_entry.set_text(&entry.description);
  grid.attach(&desc_entry, 1, 0, 1, 1);

  let lbl_addr = gtk::Label::new(Some("Address:"));
  lbl_addr.set_xalign(0.0);
  grid.attach(&lbl_addr, 0, 1, 1, 1);
  let addr_entry = gtk::Entry::new();
  addr_entry.set_hexpand(true);
  addr_entry.set_text(&fmt_addr_display(entry, mode, &aps.read(), fallback));
  addr_entry.add_css_class("dbg-mono");
  grid.attach(&addr_entry, 1, 1, 1, 1);

  let lbl_op = gtk::Label::new(Some("Opcode:"));
  lbl_op.set_xalign(0.0);
  lbl_op.set_valign(gtk::Align::Start);
  grid.attach(&lbl_op, 0, 2, 1, 1);
  let op_view = gtk::TextView::new();
  op_view.set_wrap_mode(gtk::WrapMode::WordChar);
  op_view.set_monospace(true);
  op_view.set_accepts_tab(false);
  let buf = op_view.buffer();
  let opcode_text: String = entry
    .actual
    .iter()
    .map(|line| {
      if let Some(pos) = line.find(':') {
        let instr = line[pos + 1..].trim();
        if !instr.is_empty() { instr.to_string() } else { line.trim().to_string() }
      } else {
        line.trim().to_string()
      }
    })
    .collect::<Vec<_>>()
    .join("\n");
  buf.set_text(&opcode_text);
  let scroll = gtk::ScrolledWindow::new();
  scroll.set_child(Some(&op_view));
  scroll.set_vexpand(true);
  scroll.set_min_content_height(80);
  grid.attach(&scroll, 1, 2, 1, 1);

  if !entry.signature.is_empty() {
    let lbl_sig = gtk::Label::new(Some("Signature:"));
    lbl_sig.set_xalign(0.0);
    grid.attach(&lbl_sig, 0, 3, 1, 1);
    let sig_lbl = gtk::Label::new(Some(&entry.signature));
    sig_lbl.set_xalign(0.0);
    sig_lbl.set_selectable(true);
    sig_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    sig_lbl.add_css_class("dbg-mono");
    grid.attach(&sig_lbl, 1, 3, 1, 1);
  }

  let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  btn_box.set_halign(gtk::Align::End);
  let row_offset = if entry.signature.is_empty() { 3 } else { 4 };
  grid.attach(&btn_box, 0, row_offset, 2, 1);

  let cancel_btn = gtk::Button::with_label("Cancel");
  let win_c = win.clone();
  cancel_btn.connect_clicked(move |_| win_c.close());
  btn_box.append(&cancel_btn);

  let ok_btn = gtk::Button::with_label("OK");
  {
    let win_c = win.clone();
    let locations_c = locations.clone();
    let listbox_c = listbox.clone();
    let search_entry_c = search_entry.clone();
    let desc_entry_c = desc_entry.clone();
    let addr_entry_c = addr_entry.clone();
    let buf_c = buf.clone();
    let cols_c = cols.clone();
    let aps_c = aps.clone();
    let mode_c = mode;
    let fallback_c = fallback;
    ok_btn.connect_clicked(move |_| {
      let new_desc = desc_entry_c.text().to_string();
      let new_addr = addr_entry_c.text().to_string();
      let new_opcode = buf_c.text(&buf_c.start_iter(), &buf_c.end_iter(), false).to_string();
      let new_actual: Vec<String> = new_opcode.lines().filter(|l| !l.is_empty()).map(String::from).collect();
      {
        let mut guard = locations_c.borrow_mut();
        if let Some(e) = guard.get_mut(entry_index) {
          e.description = new_desc;
          e.address_string = new_addr;
          e.actual = if new_actual.is_empty() { vec![String::new()] } else { new_actual };
          e.version += 1;
          e.last_modified = crate::ui::gtk::scroll::now_ts();
        }
      }
      let guard = aps_c.read();
      rebuild_list(&listbox_c, &locations_c.borrow(), &search_entry_c.text(), &cols_c, &guard, mode_c, fallback_c);
      drop(guard);
      crate::ui::gtk::scroll::save_locations(&locations_c.borrow());
      win_c.close();
    });
  }
  btn_box.append(&ok_btn);

  win.present();
}

// ── List rebuild ────────────────────────────────────────────
fn rebuild_list(listbox: &gtk::ListBox, locations: &[SavedLocation], filter: &str, cols: &SyntaxColors, aps: &crate::AppState, mode: AddrDisplay, fallback: AddrDisplay) {
  while let Some(row) = listbox.row_at_index(0) {
    listbox.remove(&row);
  }
  // An empty *result* is normal -- a scroll may carry saved locations without a CT
  // file, and a search can filter every row out -- so the window still says so
  // rather than presenting a blank pane that reads as a load failure. A row rather
  // than a bare label because only rows can be removed by the loop above, and the
  // row is left unselectable so the context menu has nothing to open on.
  if !locations.iter().any(|e| matches(e, filter)) {
    let empty = gtk::Label::new(Some("No saved locations."));
    empty.set_xalign(0.0);
    empty.set_opacity(0.5);
    empty.add_css_class("dim-label");
    let row = gtk::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_child(Some(&empty));
    listbox.append(&row);
    return;
  }
  for (idx, entry) in locations.iter().enumerate().filter(|(_, e)| matches(e, filter)) {
    let grid = gtk::Grid::new();
    grid.set_column_spacing(8);
    grid.set_halign(gtk::Align::Fill);
    grid.set_hexpand(true);
    grid.set_widget_name(&idx.to_string());

    let desc_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    desc_box.set_hexpand(true);
    desc_box.set_halign(gtk::Align::Fill);
    let desc_lbl = gtk::Label::new(Some(&entry.description));
    desc_lbl.set_xalign(0.0);
    desc_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    desc_box.append(&desc_lbl);

    let mut meta_parts = Vec::new();
    if entry.version > 0 {
      meta_parts.push(format!("v{}", entry.version));
    }
    if !entry.last_modified.is_empty() {
      if let Ok(secs) = entry.last_modified.parse::<u64>() {
        let dt = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        if let Ok(dur) = dt.duration_since(std::time::UNIX_EPOCH) {
          let secs = dur.as_secs();
          let days = secs / 86400;
          let hours = (secs % 86400) / 3600;
          let mins = (secs % 3600) / 60;
          meta_parts.push(format!("{}d {}h {:02}m ago", days, hours, mins));
        }
      }
    }
    if !meta_parts.is_empty() {
      let meta_lbl = gtk::Label::new(Some(&meta_parts.join(" \u{2022} ")));
      meta_lbl.set_xalign(0.0);
      meta_lbl.set_opacity(0.5);
      meta_lbl.add_css_class("dim-label");
      desc_box.append(&meta_lbl);
    }
    grid.attach(&desc_box, 0, 0, 1, 1);

    let addr_str = fmt_addr_display(entry, mode, aps, fallback);
    let addr_lbl = gtk::Label::new(None);
    addr_lbl.set_xalign(0.0);
    addr_lbl.set_hexpand(false);
    addr_lbl.set_width_request(180);
    addr_lbl.set_markup(&color_span(&addr_str, &cols.address));
    addr_lbl.add_css_class("dbg-mono");
    grid.attach(&addr_lbl, 1, 0, 1, 1);

    let op_lbl = gtk::Label::new(None);
    op_lbl.set_xalign(0.0);
    op_lbl.set_hexpand(false);
    op_lbl.set_width_request(250);
    op_lbl.set_max_width_chars(50);
    op_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    op_lbl.add_css_class("dbg-mono");
    if let Some(line) = entry.actual.first() {
      op_lbl.set_markup(&format_opcode_display(line, cols));
    }
    grid.attach(&op_lbl, 2, 0, 1, 1);

    listbox.append(&grid);
  }
}

// ── Window ──────────────────────────────────────────────────
pub fn toggle_saved_locations_window(locations: Rc<RefCell<Vec<SavedLocation>>>, _dbg: &Arc<RwLock<Accessor>>, mw: &gtk::ApplicationWindow, cols: SyntaxColors, aps: Arc<RwLock<crate::AppState>>) {
  if let Some(win) = toolkit::singleton_window_handle(Tool::SavedLocations) {
    if win.is_visible() {
      win.close();
    } else {
      win.present();
    }
    return;
  }

  let mode = aps.read().set.addr_display;
  let fallback = aps.read().set.addr_display_fallback;

  let win = gtk::ApplicationWindow::builder().transient_for(mw).modal(false).default_width(800).default_height(500).build();

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some("Saved Locations")));
  win.set_titlebar(Some(&header));

  let consts = crate::CONSTS.clone();

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  let search_entry = gtk::Entry::new();
  search_entry.set_placeholder_text(Some("Search description, address, or opcode\u{2026}"));
  vbox.append(&search_entry);

  let header_grid = gtk::Grid::new();
  header_grid.set_column_spacing(8);
  header_grid.set_halign(gtk::Align::Fill);
  header_grid.set_hexpand(true);
  header_grid.add_css_class("dbg-mono");
  let desc_hdr = gtk::Label::new(Some("Description"));
  desc_hdr.set_hexpand(true);
  desc_hdr.set_xalign(0.0);
  header_grid.attach(&desc_hdr, 0, 0, 1, 1);
  let addr_hdr = gtk::Label::new(Some("Address"));
  addr_hdr.set_width_request(180);
  addr_hdr.set_hexpand(false);
  addr_hdr.set_xalign(0.0);
  header_grid.attach(&addr_hdr, 1, 0, 1, 1);
  let op_hdr = gtk::Label::new(Some("Opcode"));
  op_hdr.set_hexpand(false);
  op_hdr.set_width_request(250);
  op_hdr.set_max_width_chars(50);
  op_hdr.set_xalign(0.0);
  header_grid.attach(&op_hdr, 2, 0, 1, 1);
  vbox.append(&header_grid);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_vexpand(true);
  vbox.append(&scrolled);

  let listbox = gtk::ListBox::new();
  listbox.set_selection_mode(gtk::SelectionMode::Single);
  scrolled.set_child(Some(&listbox));

  let cols: Rc<RefCell<SyntaxColors>> = Rc::new(RefCell::new(cols));

  {
    let guard = aps.read();
    rebuild_list(&listbox, &locations.borrow(), "", &cols.borrow(), &guard, mode, fallback);
  }

  let locations_c = locations.clone();
  let listbox_c = listbox.clone();
  let cols_c = cols.clone();
  let aps_c = aps.clone();
  search_entry.connect_changed(move |entry| {
    let guard = aps_c.read();
    rebuild_list(&listbox_c, &locations_c.borrow(), &entry.text(), &cols_c.borrow(), &guard, mode, fallback);
  });

  // ── Refresh button ──
  let locations_c = locations.clone();
  let listbox_c = listbox.clone();
  let search_entry_c = search_entry.clone();
  let cols_c = cols.clone();
  let aps_c = aps.clone();
  let refresh_btn = gtk::Button::with_label("Refresh");
  refresh_btn.connect_clicked(move |_| {
    let guard = aps_c.read();
    rebuild_list(&listbox_c, &locations_c.borrow(), &search_entry_c.text(), &cols_c.borrow(), &guard, mode, fallback);
  });
  header.pack_end(&refresh_btn);

  // ── Right-click context menu ──
  {
    let gesture = gtk::GestureClick::new();
    gesture.set_button(3);
    let win_gesture = win.clone();
    let locations_gesture = locations.clone();
    let listbox_gesture = listbox.clone();
    let search_entry_gesture = search_entry.clone();
    let cols_gesture = cols.clone();
    let aps_gesture = aps.clone();
    let container = scrolled.clone();
    gesture.connect_pressed(move |gesture, _, gx, gy| {
      let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return,
      };
      let row = lb.row_at_y(gy as i32);
      let entry_index = row.as_ref().and_then(|r| r.child().and_then(|c| c.downcast::<gtk::Grid>().ok()).and_then(|g| g.widget_name().to_string().parse::<usize>().ok()));
      let entry_index = match entry_index {
        Some(i) => i,
        None => return,
      };

      let ctx_menu = gtk::gio::Menu::new();
      ctx_menu.append(Some("Edit"), Some("loc.edit"));
      ctx_menu.append(Some("Remove"), Some("loc.remove"));
      ctx_menu.append(Some("Copy Address"), Some("loc.copy-addr"));
      ctx_menu.append(Some("Copy Opcode"), Some("loc.copy-opcode"));

      let action_group = gtk::gio::SimpleActionGroup::new();

      {
        let codes_a = locations_gesture.clone();
        let listbox_a = listbox_gesture.clone();
        let search_a = search_entry_gesture.clone();
        let mw_a = win_gesture.clone();
        let cols_a = cols_gesture.clone();
        let aps_a = aps_gesture.clone();
        let idx = entry_index;
        let edit_action = gtk::gio::SimpleAction::new("edit", None);
        edit_action.connect_activate(move |_, _| {
          let entry = codes_a.borrow().get(idx).cloned();
          if let Some(e) = entry {
            show_edit_dialog(&mw_a, &e, idx, codes_a.clone(), &listbox_a, &search_a, cols_a.borrow().clone(), aps_a.clone(), mode, fallback);
          }
        });
        action_group.add_action(&edit_action);
      }
      {
        let codes_a = locations_gesture.clone();
        let listbox_a = listbox_gesture.clone();
        let search_a = search_entry_gesture.clone();
        let cols_a = cols_gesture.clone();
        let aps_a = aps_gesture.clone();
        let idx = entry_index;
        let remove_action = gtk::gio::SimpleAction::new("remove", None);
        remove_action.connect_activate(move |_, _| {
          let mut guard = codes_a.borrow_mut();
          if idx < guard.len() {
            guard.remove(idx);
          }
          drop(guard);
          let guard = aps_a.read();
          rebuild_list(&listbox_a, &codes_a.borrow(), &search_a.text(), &cols_a.borrow(), &guard, mode, fallback);
          drop(guard);
          crate::ui::gtk::scroll::save_locations(&codes_a.borrow());
        });
        action_group.add_action(&remove_action);
      }
      {
        let codes_a = locations_gesture.clone();
        let copy_action = gtk::gio::SimpleAction::new("copy-addr", None);
        copy_action.connect_activate(move |_, _| {
          let guard = codes_a.borrow();
          if let Some(e) = guard.get(entry_index) {
            kutility::gtk::GTKutility::copy_text(&e.address_string);
          }
        });
        action_group.add_action(&copy_action);
      }
      {
        let codes_a = locations_gesture.clone();
        let copy_action = gtk::gio::SimpleAction::new("copy-opcode", None);
        copy_action.connect_activate(move |_, _| {
          let guard = codes_a.borrow();
          if let Some(e) = guard.get(entry_index) {
            let plain = opcode_plain(e);
            kutility::gtk::GTKutility::copy_text(&plain);
          }
        });
        action_group.add_action(&copy_action);
      }

      let popover = gtk::PopoverMenu::from_model(Some(&ctx_menu));
      popover.insert_action_group("loc", Some(&action_group));
      popover.set_parent(&container);
      if let Some(p) = listbox_gesture.compute_point(&container, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
      }
      popover.popup();
    });
    listbox.add_controller(gesture);
  }

  let sync: Rc<dyn Fn(&[SavedLocation])> = {
    let locations = locations.clone();
    let listbox = listbox.clone();
    let search_entry = search_entry.clone();
    let cols = cols.clone();
    let aps = aps.clone();
    Rc::new(move |fresh: &[SavedLocation]| {
      *locations.borrow_mut() = fresh.to_vec();
      let guard = aps.read();
      rebuild_list(&listbox, &locations.borrow(), &search_entry.text(), &cols.borrow(), &guard, guard.set.addr_display, guard.set.addr_display_fallback);
    })
  };

  {
    let aps_t = aps.clone();
    let cols_t = cols.clone();
    let sync_t = sync.clone();
    let locations_t = locations.clone();
    let mut seen = cols_t.borrow().clone();
    let _theme_timer = gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
      let palette_change = syntax_colors_if_changed(&aps_t, &seen);
      if let Some(fresh) = palette_change {
        seen = fresh;
        *cols_t.borrow_mut() = seen.clone();
        let fresh_locations = locations_t.borrow().clone();
        sync_t(&fresh_locations);
      }
      gtk::glib::ControlFlow::Continue
    });
    std::mem::forget(_theme_timer);
  }

  let on_show = {
    let sync = sync.clone();
    Rc::new(move || {
      let fresh = crate::ui::gtk::scroll::SAVED_LOCATIONS.lock().unwrap().clone();
      sync(&fresh);
      notify_visible(true);
    })
  };
  toolkit::register_singleton_window_with(Tool::SavedLocations, &win, on_show, Rc::new(|| notify_visible(false)));
  win.present();
}
