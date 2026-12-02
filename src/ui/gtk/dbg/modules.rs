use crate::AppState;
use crate::ui::gtk::strings::Strings;
use black_box::{module_groups, HostApi};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

// ── Module row ──

mod mod_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::ModRowObject)]
  pub struct ModRowObject {
    #[property(get, set)]
    pub name: RefCell<String>,
    #[property(get, set)]
    pub address: RefCell<String>,
    #[property(get, set)]
    pub size: RefCell<String>,
    #[property(get, set)]
    pub path: RefCell<String>,
    #[property(get, set)]
    pub native: RefCell<bool>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ModRowObject {
    const NAME: &str = "DbgModRowObject";
    type Type = super::ModRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ModRowObject {}
}

gtk::glib::wrapper! {
  pub struct ModRowObject(ObjectSubclass<mod_row_obj::ModRowObject>);
}

impl ModRowObject {
  fn new(name: &str, address: &str, size: &str, path: &str, native: bool) -> Self {
    gtk::glib::Object::builder()
      .property("name", name)
      .property("address", address)
      .property("size", size)
      .property("path", path)
      .property("native", native)
      .build()
  }

  fn to_row(&self) -> gtk::Widget {
    let display_name = if self.native() {
      format!("\u{25B6} \u{2605} {}", self.name())
    } else {
      format!("\u{25B6} {}", self.name())
    };

    let name_lbl = gtk::Label::new(Some(&display_name));
    name_lbl.set_xalign(0.0);
    name_lbl.set_size_request(200, -1);
    name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let addr_lbl = gtk::Label::new(Some(&self.address()));
    addr_lbl.set_xalign(0.0);
    addr_lbl.set_size_request(170, -1);
    addr_lbl.add_css_class("dbg-mono");

    let size_lbl = gtk::Label::new(Some(&self.size()));
    size_lbl.set_xalign(0.0);
    size_lbl.set_size_request(90, -1);
    size_lbl.add_css_class("dbg-mono");

    let path_lbl = gtk::Label::new(Some(&self.path()));
    path_lbl.set_xalign(0.0);
    path_lbl.set_size_request(200, -1);
    path_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    path_lbl.set_opacity(0.6);

    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    box_.set_margin_start(8);
    box_.set_margin_end(8);
    box_.append(&name_lbl);
    box_.append(&addr_lbl);
    box_.append(&size_lbl);
    box_.append(&path_lbl);
    box_.upcast::<gtk::Widget>()
  }
}

// ── Symbol row ──

mod sym_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::SymRowObject)]
  pub struct SymRowObject {
    #[property(get, set)]
    pub name: RefCell<String>,
    #[property(get, set)]
    pub address: RefCell<String>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for SymRowObject {
    const NAME: &str = "DbgModSymRowObject";
    type Type = super::SymRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for SymRowObject {}
}

gtk::glib::wrapper! {
  pub struct SymRowObject(ObjectSubclass<sym_row_obj::SymRowObject>);
}

impl SymRowObject {
  fn new(name: &str, address: &str) -> Self {
    gtk::glib::Object::builder().property("name", name).property("address", address).build()
  }

  fn to_row(&self) -> gtk::Widget {
    let name_lbl = gtk::Label::new(Some(&self.name()));
    name_lbl.set_xalign(0.0);
    name_lbl.set_hexpand(true);
    name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let addr_lbl = gtk::Label::new(Some(&self.address()));
    addr_lbl.set_xalign(0.0);
    addr_lbl.set_size_request(170, -1);
    addr_lbl.add_css_class("dbg-mono");

    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    box_.set_margin_start(8);
    box_.set_margin_end(8);
    box_.append(&name_lbl);
    box_.append(&addr_lbl);
    box_.upcast::<gtk::Widget>()
  }
}

// ── Helpers ──

/// Extract text from the first label (name column) in a row's child box.
fn row_name(row: &gtk::ListBoxRow) -> Option<String> {
  let child = row.child()?;
  let bx = child.downcast_ref::<gtk::Box>()?;
  let first = bx.first_child()?;
  let lbl = first.downcast_ref::<gtk::Label>()?;
  Some(lbl.text().to_string())
}

/// Extract address from the second label (address column) in a row's child box.
fn row_address(row: &gtk::ListBoxRow) -> Option<u64> {
  let child = row.child()?;
  let bx = child.downcast_ref::<gtk::Box>()?;
  let addr_lbl = bx.first_child()?.next_sibling()?;
  let lbl = addr_lbl.downcast_ref::<gtk::Label>()?;
  let txt = lbl.text();
  let s = txt.trim().trim_start_matches("0x").trim_start_matches("0X");
  u64::from_str_radix(s, 16).ok()
}

fn row_size(row: &gtk::ListBoxRow) -> Option<String> {
  let child = row.child()?;
  let bx = child.downcast_ref::<gtk::Box>()?;
  let size_lbl = bx.first_child()?.next_sibling()?.next_sibling()?;
  let lbl = size_lbl.downcast_ref::<gtk::Label>()?;
  Some(lbl.text().to_string())
}

fn row_path(row: &gtk::ListBoxRow) -> Option<String> {
  let child = row.child()?;
  let bx = child.downcast_ref::<gtk::Box>()?;
  let path_lbl = bx.first_child()?.next_sibling()?.next_sibling()?.next_sibling()?;
  let lbl = path_lbl.downcast_ref::<gtk::Label>()?;
  Some(lbl.text().to_string())
}

/// Get the address of a row from its second label (works for both mod and sec rows).
fn row_addr_from_label(row: &gtk::ListBoxRow) -> Option<u64> {
  let child = row.child()?;
  let bx = child.downcast_ref::<gtk::Box>()?;
  let addr_lbl = bx.first_child()?.next_sibling()?;
  let lbl = addr_lbl.downcast_ref::<gtk::Label>()?;
  let txt = lbl.text();
  let s = txt.trim().trim_start_matches("0x").trim_start_matches("0X");
  u64::from_str_radix(s, 16).ok()
}

/// Check if a row has a given CSS class on its child ListBoxRow.
fn row_has_class(row: &gtk::ListBoxRow, class: &str) -> bool {
  row.css_classes().iter().any(|c| c.as_str() == class)
}

// ── Section parser (ELF + PE) ──

struct BinSection {
  name: String,
  addr: u64,
  size: u64,
}

fn parse_sections(path: &str) -> Vec<BinSection> {
  use std::io::{Read, Seek, SeekFrom};

  let mut f = match std::fs::File::open(path) {
    Ok(f) => f,
    Err(_) => return vec![],
  };

  let mut magic = [0u8; 4];
  if f.read_exact(&mut magic).is_err() {
    return vec![];
  }
  if f.seek(SeekFrom::Start(0)).is_err() {
    return vec![];
  }

  if magic == *b"\x7fELF" {
    parse_elf_sections(&mut f)
  } else if magic[0..2] == *b"MZ" {
    parse_pe_sections(&mut f)
  } else {
    vec![]
  }
}

fn parse_elf_sections(f: &mut std::fs::File) -> Vec<BinSection> {
  use std::io::{Read, Seek, SeekFrom};

  let mut hdr = [0u8; 64];
  if f.read_exact(&mut hdr).is_err() {
    return vec![];
  }

  let e_shoff = u64::from_le_bytes(hdr[40..48].try_into().unwrap());
  let e_shentsize = u16::from_le_bytes(hdr[58..60].try_into().unwrap()) as usize;
  let e_shnum = u16::from_le_bytes(hdr[60..62].try_into().unwrap()) as usize;
  let e_shstrndx = u16::from_le_bytes(hdr[62..64].try_into().unwrap()) as usize;

  if e_shnum == 0 || e_shoff == 0 {
    return vec![];
  }

  let shdr_total = e_shnum * e_shentsize;
  let mut shdr_buf = vec![0u8; shdr_total];
  if f.seek(SeekFrom::Start(e_shoff)).is_err() {
    return vec![];
  }
  if f.read_exact(&mut shdr_buf).is_err() {
    return vec![];
  }

  let str_hdr_off = e_shstrndx * e_shentsize;
  if str_hdr_off + e_shentsize > shdr_buf.len() {
    return vec![];
  }
  let str_off = u64::from_le_bytes(shdr_buf[str_hdr_off + 24..str_hdr_off + 32].try_into().unwrap()) as usize;
  let str_size = u64::from_le_bytes(shdr_buf[str_hdr_off + 32..str_hdr_off + 40].try_into().unwrap()) as usize;

  let mut strtab = vec![0u8; str_size];
  if f.seek(SeekFrom::Start(str_off as u64)).is_err() {
    return vec![];
  }
  if f.read_exact(&mut strtab).is_err() {
    return vec![];
  }

  let mut sections = Vec::new();
  for i in 0..e_shnum {
    let off = i * e_shentsize;
    if off + e_shentsize > shdr_buf.len() {
      continue;
    }
    let sh_name = u32::from_le_bytes(shdr_buf[off..off + 4].try_into().unwrap()) as usize;
    let sh_addr = u64::from_le_bytes(shdr_buf[off + 16..off + 24].try_into().unwrap());
    let sh_size = u64::from_le_bytes(shdr_buf[off + 32..off + 40].try_into().unwrap());

    if sh_size == 0 || sh_addr == 0 {
      continue;
    }

    let name_end = strtab[sh_name..].iter().position(|&b| b == 0).unwrap_or(0);
    let name = String::from_utf8_lossy(&strtab[sh_name..sh_name + name_end]).to_string();

    if !name.is_empty() {
      sections.push(BinSection { name, addr: sh_addr, size: sh_size });
    }
  }

  sections
}

fn parse_pe_sections(f: &mut std::fs::File) -> Vec<BinSection> {
  use std::io::{Read, Seek, SeekFrom};

  let mut dos = [0u8; 64];
  if f.read_exact(&mut dos).is_err() {
    return vec![];
  }
  let e_lfanew = u32::from_le_bytes(dos[0x3C..0x40].try_into().unwrap()) as u64;

  if f.seek(SeekFrom::Start(e_lfanew)).is_err() {
    return vec![];
  }
  let mut pe_sig = [0u8; 4];
  if f.read_exact(&mut pe_sig).is_err() {
    return vec![];
  }
  if pe_sig != *b"PE\0\0" {
    return vec![];
  }

  let mut coff = [0u8; 20];
  if f.read_exact(&mut coff).is_err() {
    return vec![];
  }
  let num_sections = u16::from_le_bytes(coff[2..4].try_into().unwrap()) as usize;
  let size_opt_hdr = u16::from_le_bytes(coff[16..18].try_into().unwrap()) as u64;

  if f.seek(SeekFrom::Current(size_opt_hdr as i64)).is_err() {
    return vec![];
  }

  let mut sections_buf = vec![0u8; num_sections * 40];
  if f.read_exact(&mut sections_buf).is_err() {
    return vec![];
  }

  let mut sections = Vec::new();
  for i in 0..num_sections {
    let off = i * 40;
    let name_bytes = &sections_buf[off..off + 8];
    let name_end = name_bytes.iter().position(|&b| b == 0).unwrap_or(8);
    let name = String::from_utf8_lossy(&name_bytes[..name_end]).to_string();
    let virtual_size = u32::from_le_bytes(sections_buf[off + 8..off + 12].try_into().unwrap()) as u64;
    let virtual_addr = u32::from_le_bytes(sections_buf[off + 12..off + 16].try_into().unwrap()) as u64;
    let raw_size = u32::from_le_bytes(sections_buf[off + 16..off + 20].try_into().unwrap()) as u64;

    let size = if virtual_size > 0 { virtual_size } else { raw_size };
    if size == 0 || virtual_addr == 0 {
      continue;
    }

    if !name.is_empty() {
      sections.push(BinSection { name, addr: virtual_addr, size });
    }
  }

  sections
}

// ── Context menus ──

/// Add a right-click context menu to a module listbox.
fn attach_module_context_menu(listbox: &gtk::ListBox, win: &gtk::ApplicationWindow) {
  let gesture = gtk::GestureClick::new();
  gesture.set_button(3);
  let mw = win.clone();
  gesture.connect_pressed(move |gesture, _, gx, gy| {
    let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
      Some(lb) => lb,
      None => return,
    };
    let row = match lb.row_at_y(gy as i32) {
      Some(r) => r,
      None => return,
    };
    if row_has_class(&row, "mod-hdr") || row_has_class(&row, "sec-row") {
      return;
    }

    let pop_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // autohide(true) only closes on outside click / Escape, not on an item
    // click, so each copy action must dismiss the popover explicitly.
    let pop = gtk::Popover::builder().child(&pop_box).autohide(true).has_arrow(false).build();
    pop.set_parent(&mw);
    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(gx as i32, gy as i32, 1, 1)));

    macro_rules! add_copy_btn {
      ($label:expr, $text:expr) => {{
        let t = $text;
        let b = gtk::Button::with_label($label);
        b.add_css_class("flat");
        let t2 = t.clone();
        let pop_c = pop.clone();
        b.connect_clicked(move |_| { kutility::gtk::GTKutility::copy_text(&t2); pop_c.popdown(); });
        pop_box.append(&b);
      }};
    }

    let name = row_name(&row).unwrap_or_default();
    let addr = row_address(&row).map(|a| format!("{:#X}", a)).unwrap_or_default();
    let end_addr = match (row_address(&row), row_size(&row)) {
      (Some(a), Some(s)) => {
        let sz = u64::from_str_radix(s.trim_start_matches("0x").trim_start_matches("0X"), 16).unwrap_or(0);
        format!("{:#X}", a.wrapping_add(sz))
      }
      _ => "-".to_string(),
    };
    let size = row_size(&row).unwrap_or_default();
    let path = row_path(&row).unwrap_or_default();

    add_copy_btn!(&Strings::ModulesCtxCopyName.get(), name);
    add_copy_btn!(&Strings::ModulesCtxCopyStartAddr.get(), addr);
    add_copy_btn!(&Strings::ModulesCtxCopyEndAddr.get(), end_addr);
    add_copy_btn!(&Strings::ModulesCtxCopySize.get(), size);
    add_copy_btn!(&Strings::ModulesCtxCopyPath.get(), path);

    pop.popup();
  });
  listbox.add_controller(gesture);
}

/// Add a right-click context menu to a symbol/variable listbox.
fn attach_symbol_context_menu(listbox: &gtk::ListBox, win: &gtk::ApplicationWindow) {
  let gesture = gtk::GestureClick::new();
  gesture.set_button(3);
  let mw = win.clone();
  gesture.connect_pressed(move |gesture, _, gx, gy| {
    let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
      Some(lb) => lb,
      None => return,
    };
    let row = match lb.row_at_y(gy as i32) {
      Some(r) => r,
      None => return,
    };
    if row_has_class(&row, "mod-hdr") {
      return;
    }

    let pop_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // autohide(true) only closes on outside click / Escape, not on an item
    // click, so each copy action must dismiss the popover explicitly.
    let pop = gtk::Popover::builder().child(&pop_box).autohide(true).has_arrow(false).build();
    pop.set_parent(&mw);
    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(gx as i32, gy as i32, 1, 1)));

    macro_rules! add_copy_btn {
      ($label:expr, $text:expr) => {{
        let t = $text;
        let b = gtk::Button::with_label($label);
        b.add_css_class("flat");
        let t2 = t.clone();
        let pop_c = pop.clone();
        b.connect_clicked(move |_| { kutility::gtk::GTKutility::copy_text(&t2); pop_c.popdown(); });
        pop_box.append(&b);
      }};
    }

    let name = row_name(&row).unwrap_or_default();
    let addr = row_address(&row).map(|a| format!("{:#X}", a)).unwrap_or_default();

    add_copy_btn!(&Strings::ModulesCtxCopyName.get(), name);
    add_copy_btn!(&Strings::ModulesCtxCopyAddress.get(), addr);

    pop.popup();
  });
  listbox.add_controller(gesture);
}

// ── Section sub-row creation ──

fn make_sec_row(module_addr: u64, sec: &BinSection) -> gtk::ListBoxRow {
  let name_lbl = gtk::Label::new(Some(&sec.name));
  name_lbl.set_xalign(0.0);
  name_lbl.set_size_request(200, -1);
  name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
  name_lbl.set_opacity(0.7);

  let abs_addr = module_addr.wrapping_add(sec.addr);
  let addr_lbl = gtk::Label::new(Some(&format!("{:#x}", abs_addr)));
  addr_lbl.set_xalign(0.0);
  addr_lbl.set_size_request(170, -1);
  addr_lbl.add_css_class("dbg-mono");
  addr_lbl.set_opacity(0.7);

  let size_lbl = gtk::Label::new(Some(&format!("{:#X}", sec.size)));
  size_lbl.set_xalign(0.0);
  size_lbl.set_size_request(90, -1);
  size_lbl.add_css_class("dbg-mono");
  size_lbl.set_opacity(0.7);

  let desc_lbl = gtk::Label::new(Some(&sec.name));
  desc_lbl.set_xalign(0.0);
  desc_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
  desc_lbl.set_opacity(0.5);

  let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  box_.set_margin_start(32);
  box_.set_margin_end(8);
  box_.append(&name_lbl);
  box_.append(&addr_lbl);
  box_.append(&size_lbl);
  box_.append(&desc_lbl);

  let row = gtk::ListBoxRow::new();
  row.set_child(Some(&box_));
  row.add_css_class("sec-row");
  row.set_activatable(true);
  row
}

// ── Toggle expand/collapse (lazy-loads ELF sections on first expand) ──

fn toggle_module_expand(listbox: &gtk::ListBox, mod_row: &gtk::ListBoxRow, sections_cache: &Rc<RefCell<HashMap<String, Vec<gtk::ListBoxRow>>>>) {
  let addr_str = match row_address(mod_row) {
    Some(a) => format!("{:x}", a),
    None => return,
  };
  let module_addr = match row_address(mod_row) {
    Some(a) => a,
    None => return,
  };

  // Check if currently expanded (section rows visible)
  let idx = mod_row.index();
  let is_expanded = listbox.row_at_index(idx + 1)
    .map_or(false, |r| row_has_class(&r, "sec-row") && r.is_visible());

  let new_state = !is_expanded;

  // Update indicator in the name label
  if let Some(child) = mod_row.child() {
    if let Some(bx) = child.downcast_ref::<gtk::Box>() {
      if let Some(first) = bx.first_child() {
        if let Some(lbl) = first.downcast_ref::<gtk::Label>() {
          let text = lbl.text().to_string();
          let new_text = if new_state {
            text.replacen("\u{25B6}", "\u{25BC}", 1)
          } else {
            text.replacen("\u{25BC}", "\u{25B6}", 1)
          };
          lbl.set_text(&new_text);
        }
      }
    }
  }

  if new_state {
    // Expanding: lazy-load sections if not cached yet
    let needs_load = !sections_cache.borrow().contains_key(&addr_str);
    if needs_load {
      let path_str = row_path(mod_row).unwrap_or_default();
      let sections = parse_sections(&path_str);
      let sec_rows: Vec<_> = sections.iter().map(|sec| make_sec_row(module_addr, sec)).collect();
      sections_cache.borrow_mut().insert(addr_str.clone(), sec_rows.clone());
      // Insert section rows into listbox after the module row (reverse insert order)
      for (i, sec_row) in sec_rows.iter().enumerate() {
        listbox.insert(sec_row, idx + 1 + i as i32);
      }
    }
    // Show section rows
    if let Some(sec_rows) = sections_cache.borrow().get(&addr_str) {
      for sec_row in sec_rows {
        sec_row.set_visible(true);
      }
    }
  } else {
    // Collapsing: hide section rows
    if let Some(sec_rows) = sections_cache.borrow().get(&addr_str) {
      for sec_row in sec_rows {
        sec_row.set_visible(false);
      }
    }
  }
}

// ── Populate ──

fn populate_modules(listbox: &gtk::ListBox, aps: &Arc<RwLock<AppState>>) {
  while let Some(row) = listbox.row_at_index(0) {
    listbox.remove(&row);
  }

  let groups = aps
    .read()
    .proc_info
    .as_ref()
    .and_then(|pi| module_groups(pi.proc).ok())
    .unwrap_or_default();
  let native = groups.native;
  let external = groups.external;

  let add_section = |listbox: &gtk::ListBox, label: &str| {
    let hdr = gtk::Label::new(Some(label));
    hdr.set_xalign(0.0);
    hdr.set_margin_start(8);
    hdr.set_margin_top(4);
    hdr.set_margin_bottom(4);
    hdr.add_css_class("dim-label");
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&hdr));
    row.add_css_class("mod-hdr");
    row.set_activatable(false);
    row.set_selectable(false);
    listbox.append(&row);
  };

  if !native.is_empty() {
    add_section(listbox, &Strings::ModulesHdrNative.get());
    for m in &native {
      let path_str = m.path.clone().unwrap_or_default();
      let obj = ModRowObject::new(&m.name, &format!("{:#018x}", m.address), &format!("{:#X}", m.size), &path_str, true);
      let row = gtk::ListBoxRow::new();
      row.set_child(Some(&obj.to_row()));
      row.add_css_class("mod-row");
      listbox.append(&row);
    }
  }

  if !external.is_empty() {
    add_section(listbox, &Strings::ModulesHdrExternal.get());
    for m in &external {
      let path_str = m.path.clone().unwrap_or_default();
      let obj = ModRowObject::new(&m.name, &format!("{:#018x}", m.address), &format!("{:#X}", m.size), &path_str, false);
      let row = gtk::ListBoxRow::new();
      row.set_child(Some(&obj.to_row()));
      row.add_css_class("mod-row");
      listbox.append(&row);
    }
  }
}

fn populate_symbols(listbox: &gtk::ListBox, aps: &Arc<RwLock<AppState>>) {
  while let Some(row) = listbox.row_at_index(0) {
    listbox.remove(&row);
  }

  let host = aps.read().script_host.read().clone();
  let host_ref = match host {
    Some(ref h) => h,
    None => return,
  };

  let mut syms = host_ref.symbols();
  syms.sort_by(|a, b| a.0.cmp(&b.0));

  for (name, addr) in &syms {
    let obj = SymRowObject::new(name, &format!("{:#018x}", addr));
    listbox.append(&obj.to_row());
  }
}

fn populate_user_symbols(listbox: &gtk::ListBox, aps: &Arc<RwLock<AppState>>) {
  while let Some(row) = listbox.row_at_index(0) {
    listbox.remove(&row);
  }

  let host = aps.read().script_host.read().clone();
  let host_ref = match host {
    Some(ref h) => h,
    None => return,
  };

  let mut syms = host_ref.user_symbols();
  syms.sort_by(|a, b| a.0.cmp(&b.0));

  for (name, addr) in &syms {
    let obj = SymRowObject::new(name, &format!("{:#018x}", addr));
    listbox.append(&obj.to_row());
  }
}

// ── Click handlers ──

fn attach_module_click_handlers(
  listbox: &gtk::ListBox,
  sections_cache: &Rc<RefCell<HashMap<String, Vec<gtk::ListBoxRow>>>>,
) {
  let gesture = gtk::GestureClick::new();
  gesture.set_button(1);
  let lb_weak = listbox.downgrade();
  let cache_weak = Rc::downgrade(sections_cache);
  gesture.connect_pressed(move |_gesture, click_count, _gx, gy| {
    let lb = match lb_weak.upgrade() {
      Some(lb) => lb,
      None => return,
    };
    let row = match lb.row_at_y(gy as i32) {
      Some(r) => r,
      None => return,
    };

    // Section rows: just select, no toggle
    if row_has_class(&row, "sec-row") {
      lb.select_row(Some(&row));
      if click_count >= 2 {
        if let Some(addr) = row_addr_from_label(&row) {
          if addr > 0 {
            if let Some(sender) = crate::ui::gtk::scroll::JUMP_CHANNEL.lock().unwrap().as_ref() {
              let _ = sender.send((addr, "disasm".to_string()));
            }
          }
        }
      }
      return;
    }

    // Header rows: skip entirely
    if row_has_class(&row, "mod-hdr") {
      return;
    }

    // Module rows
    lb.select_row(Some(&row));

    if click_count >= 2 {
      // Double-click: navigate
      if let Some(addr) = row_address(&row) {
        if addr > 0 {
          if let Some(sender) = crate::ui::gtk::scroll::JUMP_CHANNEL.lock().unwrap().as_ref() {
            let _ = sender.send((addr, "disasm".to_string()));
          }
        }
      }
    } else if let Some(cache) = cache_weak.upgrade() {
      // Single click: toggle expand/collapse
      toggle_module_expand(&lb, &row, &cache);
    }
  });
  listbox.add_controller(gesture);
}

fn attach_sym_click_handlers(listbox: &gtk::ListBox) {
  let gesture = gtk::GestureClick::new();
  gesture.set_button(1);
  let lb_weak = listbox.downgrade();
  gesture.connect_pressed(move |_gesture, click_count, _gx, gy| {
    let lb = match lb_weak.upgrade() {
      Some(lb) => lb,
      None => return,
    };
    let row = match lb.row_at_y(gy as i32) {
      Some(r) => r,
      None => return,
    };
    lb.select_row(Some(&row));
    if click_count >= 2 {
      if let Some(addr) = row_address(&row) {
        if addr > 0 {
          if let Some(sender) = crate::ui::gtk::scroll::JUMP_CHANNEL.lock().unwrap().as_ref() {
            let _ = sender.send((addr, "disasm".to_string()));
          }
        }
      }
    }
  });
  listbox.add_controller(gesture);
}

// ── Search filtering ──

fn filter_listbox(listbox: &gtk::ListBox, query: &str) {
  let q = query.to_lowercase();
  let mut i = 0;
  while let Some(row) = listbox.row_at_index(i) {
    if q.is_empty() {
      row.set_visible(true);
    } else {
      let text = row_name(&row).unwrap_or_default().to_lowercase();
      let addr = row_address(&row).map(|a| format!("{:#x}", a)).unwrap_or_default().to_lowercase();
      let size = row_size(&row).unwrap_or_default().to_lowercase();
      let path = row_path(&row).unwrap_or_default().to_lowercase();
      let matches = text.contains(&q) || addr.contains(&q) || size.contains(&q) || path.contains(&q);
      row.set_visible(matches);
    }
    i += 1;
  }
}

// ── Public entry point ──

pub fn show_modules_window(aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Modules) { return; }

  let consts = crate::CONSTS.clone();
  let win = gtk::ApplicationWindow::builder()
    .transient_for(mw)
    .modal(false)
    .default_width(760)
    .default_height(450)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Modules, &win);

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::ModulesTitle.get())));
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  // Tab highlight CSS
  {
    let css = gtk::CssProvider::new();
    css.load_from_string(
      ".modules-switcher button:checked { font-weight: bold; }",
    );
    if let Some(display) = gtk::gdk::Display::default() {
      gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
  }

  let stack = gtk::Stack::new();
  stack.set_transition_type(gtk::StackTransitionType::Crossfade);
  stack.set_transition_duration(150);

  let switcher = gtk::StackSwitcher::new();
  switcher.set_stack(Some(&stack));
  switcher.set_halign(gtk::Align::Center);
  switcher.add_css_class("modules-switcher");
  vbox.append(&switcher);

  // Shared section cache for module expand/collapse
  let sections_cache: Rc<RefCell<HashMap<String, Vec<gtk::ListBoxRow>>>> = Rc::new(RefCell::new(HashMap::new()));

  // ── Modules tab ──
  let mod_lb_slot: Option<gtk::ListBox>;
  {
    let mod_page = gtk::Box::new(gtk::Orientation::Vertical, 4);

    let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    hdr.set_margin_start(8);
    hdr.set_margin_end(8);
    hdr.add_css_class("dbg-mono");
    let mk_hdr = |text: &str, w: i32| {
      let l = gtk::Label::new(Some(text));
      l.set_size_request(w, -1);
      l.set_xalign(0.0);
      l
    };
    hdr.append(&mk_hdr("\u{25B6} \u{2605} Name", 200));
    hdr.append(&mk_hdr(&Strings::ModulesHdrAddress.get(), 170));
    hdr.append(&mk_hdr(&Strings::ModulesHdrSize.get(), 90));
    hdr.append(&mk_hdr(&Strings::ModulesHdrPath.get(), 200));
    mod_page.append(&hdr);

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&Strings::ModulesSearchPlaceholder.get()));
    mod_page.append(&search);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_overlay_scrolling(false);
    scrolled.set_vexpand(true);
    mod_page.append(&scrolled);

    let mod_listbox = gtk::ListBox::new();
    mod_listbox.set_selection_mode(gtk::SelectionMode::Single);
    scrolled.set_child(Some(&mod_listbox));

    let cache_c = sections_cache.clone();
    populate_modules(&mod_listbox, aps);

    attach_module_click_handlers(&mod_listbox, &cache_c);
    attach_module_context_menu(&mod_listbox, &win);

    {
      let lb = mod_listbox.clone();
      search.connect_search_changed(move |entry| {
        filter_listbox(&lb, &entry.text());
      });
    }

    mod_lb_slot = Some(mod_listbox);
    stack.add_titled(&mod_page, Some("modules"), &Strings::ModulesTabModules.get());
  }

  // ── Symbols tab ──
  let sym_lb_slot: Option<gtk::ListBox>;
  {
    let sym_page = gtk::Box::new(gtk::Orientation::Vertical, 4);

    let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    hdr.set_margin_start(8);
    hdr.set_margin_end(8);
    hdr.add_css_class("dbg-mono");
    let name_hdr = gtk::Label::new(Some(&Strings::ModulesHdrName.get()));
    name_hdr.set_hexpand(true);
    name_hdr.set_xalign(0.0);
    hdr.append(&name_hdr);
    let addr_hdr = gtk::Label::new(Some(&Strings::ModulesHdrAddress.get()));
    addr_hdr.set_xalign(0.0);
    hdr.append(&addr_hdr);
    sym_page.append(&hdr);

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&Strings::ModulesSearchPlaceholder.get()));
    sym_page.append(&search);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_overlay_scrolling(false);
    scrolled.set_vexpand(true);
    sym_page.append(&scrolled);

    let sym_listbox = gtk::ListBox::new();
    sym_listbox.set_selection_mode(gtk::SelectionMode::Single);
    scrolled.set_child(Some(&sym_listbox));

    populate_symbols(&sym_listbox, aps);

    attach_sym_click_handlers(&sym_listbox);
    attach_symbol_context_menu(&sym_listbox, &win);

    {
      let lb = sym_listbox.clone();
      search.connect_search_changed(move |entry| {
        filter_listbox(&lb, &entry.text());
      });
    }

    sym_lb_slot = Some(sym_listbox);
    stack.add_titled(&sym_page, Some("symbols"), &Strings::ModulesTabSymbols.get());
  }

  // ── Variables tab ──
  let var_lb_slot: Option<gtk::ListBox>;
  {
    let var_page = gtk::Box::new(gtk::Orientation::Vertical, 4);

    let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    hdr.set_margin_start(8);
    hdr.set_margin_end(8);
    hdr.add_css_class("dbg-mono");
    let name_hdr = gtk::Label::new(Some(&Strings::ModulesHdrName.get()));
    name_hdr.set_hexpand(true);
    name_hdr.set_xalign(0.0);
    hdr.append(&name_hdr);
    let addr_hdr = gtk::Label::new(Some(&Strings::ModulesHdrAddress.get()));
    addr_hdr.set_xalign(0.0);
    hdr.append(&addr_hdr);
    var_page.append(&hdr);

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&Strings::ModulesSearchPlaceholder.get()));
    var_page.append(&search);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_overlay_scrolling(false);
    scrolled.set_vexpand(true);
    var_page.append(&scrolled);

    let var_listbox = gtk::ListBox::new();
    var_listbox.set_selection_mode(gtk::SelectionMode::Single);
    scrolled.set_child(Some(&var_listbox));

    populate_user_symbols(&var_listbox, aps);

    attach_sym_click_handlers(&var_listbox);
    attach_symbol_context_menu(&var_listbox, &win);

    {
      let lb = var_listbox.clone();
      search.connect_search_changed(move |entry| {
        filter_listbox(&lb, &entry.text());
      });
    }

    var_lb_slot = Some(var_listbox);
    stack.add_titled(&var_page, Some("variables"), &Strings::ModulesTabVariables.get());
  }

  // ── Shared refresh button ──
  {
    let aps_r = aps.clone();
    let mod_lb = mod_lb_slot.clone();
    let sym_lb = sym_lb_slot.clone();
    let var_lb = var_lb_slot.clone();
    let stack_c = stack.clone();
    let exp_r = sections_cache.clone();
    let refresh_btn = gtk::Button::with_label(&Strings::BpBtnRefresh.get());
    refresh_btn.connect_clicked(move |_| {
      match stack_c.visible_child_name().as_deref() {
        Some("modules") => {
          if let Some(ref lb) = mod_lb {
            // Clear section cache before full refresh
            exp_r.borrow_mut().clear();
            populate_modules(lb, &aps_r);
          }
        }
        Some("symbols") => {
          if let Some(ref lb) = sym_lb { populate_symbols(lb, &aps_r); }
        }
        Some("variables") => {
          if let Some(ref lb) = var_lb { populate_user_symbols(lb, &aps_r); }
        }
        _ => {}
      }
    });
    header.pack_end(&refresh_btn);
  }

  stack.set_visible_child_name("modules");
  vbox.append(&stack);

  win.present();
}
