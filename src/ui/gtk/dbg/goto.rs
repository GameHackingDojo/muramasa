use crate::AppState;
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::{MAX_LOADED_ROWS, VirtualScrollHandle};
use black_box::{is_native_module_path, main_module_dir, sort_modules, Accessor, HexFormat, HexViewType, HostApi, ModuleInfo, NavPane, Process};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

fn read_ptr_nop(_: u64) -> Option<u64> { None }

fn update_resolved_label(label: &gtk::Label, text: &str, syms: &[(String, u64)], mods: &[(String, u64, usize)], bitness: u32, offset_active: bool, sel_module: u64, cols: &crate::ui::gtk::wins::set::SyntaxColors) {
  let (raw, module, sym) = if text.is_empty() {
    ("-".into(), "-".into(), "-".into())
  } else {
    let mut addr = black_box::resolve_expr(text, syms, mods, &read_ptr_nop, bitness);
    if offset_active && sel_module > 0 {
      addr = sel_module.wrapping_add(addr);
    }
    if addr == 0 {
      ("-".into(), "-".into(), "-".into())
    } else {
      let raw = format!("{:#X}", addr);
      let module = {
        if let Some((name, base, _size)) = mods.iter().find(|(_, base, size)| addr >= *base && addr < *base + *size as u64) {
          let offset = addr - base;
          if offset == 0 { name.clone() } else { format!("{}+{:#X}", name, offset) }
        } else {
          "-".to_string()
        }
      };
      let sym = {
        if let Some((name, sym_addr)) = syms.iter().filter(|(_, a)| *a <= addr).max_by_key(|(_, a)| *a) {
          let offset = addr - sym_addr;
          if offset == 0 { name.clone() } else { format!("{}+{:#X}", name, offset) }
        } else {
          "-".to_string()
        }
      };
      (raw, module, sym)
    }
  };
  let c_label = &cols.label;
  let c_number = &cols.number;
  let c_mnemonic = &cols.mnemonic;
  let c_default = &cols.default_text;
  let s = format!(
    "<span foreground=\"{c_default}\">Raw: </span><span foreground=\"{c_number}\">{}</span>\n\
     <span foreground=\"{c_default}\">Module: </span><span foreground=\"{c_label}\">{}</span>\n\
     <span foreground=\"{c_default}\">Symbol: </span><span foreground=\"{c_mnemonic}\">{}</span>",
    raw.replace('&', "&amp;").replace('#', "&#35;"),
    module.replace('&', "&amp;").replace('#', "&#35;"),
    sym.replace('&', "&amp;").replace('#', "&#35;")
  );
  label.set_markup(&s);
}

fn setup_resolved_lbl(entry: &gtk::Entry, resolved_lbl: &gtk::Label, offset_cb: &gtk::CheckButton, sel_module: &Rc<RefCell<u64>>, aps: &Arc<RwLock<AppState>>, mods_raw: &[(String, u64, usize)]) {
  let e2_for_change = entry.clone();
  let lbl_for_change = resolved_lbl.clone();
  let aps_for_change = aps.clone();
  let mods_for_change = mods_raw.to_vec();
  let ocb_for_change = offset_cb.clone();
  let sel_m_for_change = sel_module.clone();
  entry.connect_changed(move |e| {
    let guard = aps_for_change.read();
    let bitness = guard.bitness;
    let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
    let cols = guard.set.syntax_colors.clone();
    drop(guard);
    update_resolved_label(&lbl_for_change, &e2_for_change.text(), &syms, &mods_for_change, bitness, ocb_for_change.is_active(), *sel_m_for_change.borrow(), &cols);
  });
  {
    let guard = aps.read();
    let bitness = guard.bitness;
    let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
    let cols = guard.set.syntax_colors.clone();
    drop(guard);
    update_resolved_label(resolved_lbl, &entry.text(), &syms, mods_raw, bitness, offset_cb.is_active(), *sel_module.borrow(), &cols);
  }
  {
    let lbl = resolved_lbl.clone();
    let e2 = entry.clone();
    let aps_t = aps.clone();
    let mods_t = mods_raw.to_vec();
    let ocb_t = offset_cb.clone();
    let sel_m_t = sel_module.clone();
    offset_cb.connect_toggled(move |_| {
      let guard = aps_t.read();
      let bitness = guard.bitness;
      let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
      let cols = guard.set.syntax_colors.clone();
      drop(guard);
      update_resolved_label(&lbl, &e2.text(), &syms, &mods_t, bitness, ocb_t.is_active(), *sel_m_t.borrow(), &cols);
    });
  }
}

pub(super) fn go_address_dialog(d: &Arc<RwLock<Accessor>>, hex_vh: &Rc<RefCell<Option<VirtualScrollHandle>>>, mw: &gtk::ApplicationWindow, hex_vt: &Rc<RefCell<HexViewType>>, hlm: &Rc<RefCell<HashMap<u64, black_box::HexLine>>>, aps: &Arc<RwLock<AppState>>) {
  let consts = crate::CONSTS.clone();
  let pid = d.read().pid();
  let process = pid.map(Process::Unix);
  let modules_raw = process.and_then(|process| ModuleInfo::modules(process).ok()).unwrap_or_default();
  let main_mod = process.and_then(|process| ModuleInfo::main_module(process).ok());
  let main_dir = process.and_then(main_module_dir);
  let main_dir_ref = main_dir.as_deref();
  let modules = sort_modules(modules_raw, main_dir_ref);
  let module_addrs: Vec<u64> = modules.iter().map(|m| m.address as u64).collect();
  let module_strs: Vec<String> = modules.iter().map(|m| {
    let prefix = if is_native_module_path(m.path.as_deref(), main_dir_ref) { "★ " } else { "" };
    format!("{}{}  [{:#010X}]", prefix, m.name, m.address)
  }).collect();
  let module_refs: Vec<&str> = module_strs.iter().map(|s| s.as_str()).collect();
  let mods_raw: Vec<(String, u64, usize)> = modules.iter().map(|m| (m.name.clone(), m.address as u64, m.size)).collect();
  let sel_module: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
  if let Some(ref mm) = main_mod {
    *sel_module.borrow_mut() = mm.address as u64;
  }

  let win = gtk::Window::builder().title(&Strings::MsgTitleGoAddr.get()).transient_for(mw).modal(true).default_width(450).default_height(260).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
  vbox.set_margin_all(consts.margin);
  let entry = gtk::Entry::new();
  entry.set_placeholder_text(Some(&Strings::DbgPhAddr.get()));
  entry.set_width_chars(22);
  vbox.append(&entry);
  let offset_cb = gtk::CheckButton::with_label(&Strings::DbgCbOffset.get());

  let resolved_lbl = gtk::Label::new(None);
  resolved_lbl.set_halign(gtk::Align::Start);
  resolved_lbl.set_selectable(true);
  resolved_lbl.add_css_class("monospace");

  if !module_strs.is_empty() {
    let mod_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let dd = gtk::DropDown::from_strings(&module_refs);
    if let Some(ref mm) = main_mod {
      if let Some(idx) = module_addrs.iter().position(|&a| a == mm.address as u64) {
        dd.set_selected(idx as u32);
        let guard = aps.read();
        let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
        let sym_mods: Vec<(String, u64, usize)> = guard.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
        let formatted = black_box::fmt_addr(mm.address as u64, &syms, &syms, &sym_mods);
        entry.set_text(&formatted);
      }
    }
    mod_hbox.append(&dd);
    mod_hbox.append(&offset_cb);
    vbox.append(&mod_hbox);
    let e2 = entry.clone();
    let ocb = offset_cb.clone();
    let sel_m = sel_module.clone();
    let aps_dd = aps.clone();
    dd.connect_selected_notify(move |dd| {
      let idx = dd.selected() as usize;
      if let Some(&a) = module_addrs.get(idx) {
        *sel_m.borrow_mut() = a;
        if !ocb.is_active() {
          let guard = aps_dd.read();
          let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
          let sym_mods: Vec<(String, u64, usize)> = guard.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
          let formatted = black_box::fmt_addr(a, &syms, &syms, &sym_mods);
          drop(guard);
          e2.set_text(&formatted);
        }
      }
    });
  }

  vbox.append(&resolved_lbl);
  setup_resolved_lbl(&entry, &resolved_lbl, &offset_cb, &sel_module, aps, &mods_raw);

  let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let go_btn = gtk::Button::with_label(&Strings::DbgBtnGo.get());
  btn_box.append(&go_btn);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  btn_box.append(&close_btn);
  vbox.append(&btn_box);

  go_btn.connect_clicked({
    let hex_vh = hex_vh.clone();
    let hex_vt = hex_vt.clone();
    let d = d.clone();
    let w = win.clone();
    let e2 = entry.clone();
    let ocb = offset_cb.clone();
    let sel_m = sel_module.clone();
    let hlm = hlm.clone();
    let aps_c = aps.clone();
    let mods = mods_raw.clone();
    move |_| {
      let guard = aps_c.read();
      let bitness = guard.bitness;
      let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
      let raw = black_box::resolve_expr(&e2.text(), &syms, &mods, &read_ptr_nop, bitness);
      drop(guard);
      let addr = if ocb.is_active() {
        let base = *sel_m.borrow();
        if base > 0 { base.wrapping_add(raw) } else { raw }
      } else {
        raw
      };
      if addr > 0 {
        d.write().push_nav(NavPane::Hex, addr, format!("{:#X}", addr));
        if let Some(d) = d.try_read() {
          let Ok(lines) = d.hex_dump(addr, MAX_LOADED_ROWS * 16, HexFormat::Ascii, *hex_vt.borrow()) else { return };
          {
            let mut map = hlm.borrow_mut();
            map.clear();
            for line in &lines {
              map.insert(line.address, line.clone());
            }
          }
        }
        if let Some(ref h) = *hex_vh.borrow() {
          h.jump_to((addr / 16) as usize);
        }
        w.close();
      }
    }
  });
  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });
  win.set_child(Some(&vbox));
  win.present();
}

pub(super) fn go_address_dialog_disasm(d: &Arc<RwLock<Accessor>>, disasm_vh: &Rc<RefCell<Option<VirtualScrollHandle>>>, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  let consts = crate::CONSTS.clone();
  let pid = d.read().pid();
  let process = pid.map(Process::Unix);
  let modules_raw = process.and_then(|process| ModuleInfo::modules(process).ok()).unwrap_or_default();
  let main_mod = process.and_then(|process| ModuleInfo::main_module(process).ok());
  let main_dir = process.and_then(main_module_dir);
  let main_dir_ref = main_dir.as_deref();
  let modules = sort_modules(modules_raw, main_dir_ref);
  let module_addrs: Vec<u64> = modules.iter().map(|m| m.address as u64).collect();
  let module_strs: Vec<String> = modules.iter().map(|m| {
    let prefix = if is_native_module_path(m.path.as_deref(), main_dir_ref) { "★ " } else { "" };
    format!("{}{}  [{:#010X}]", prefix, m.name, m.address)
  }).collect();
  let module_refs: Vec<&str> = module_strs.iter().map(|s| s.as_str()).collect();
  let mods_raw: Vec<(String, u64, usize)> = modules.iter().map(|m| (m.name.clone(), m.address as u64, m.size)).collect();
  let sel_module: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
  if let Some(ref mm) = main_mod {
    *sel_module.borrow_mut() = mm.address as u64;
  }

  let win = gtk::Window::builder().title(&Strings::MsgTitleGoAddr.get()).transient_for(mw).modal(true).default_width(450).default_height(260).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
  vbox.set_margin_all(consts.margin);
  let entry = gtk::Entry::new();
  entry.set_placeholder_text(Some(&Strings::DbgPhAddr.get()));
  entry.set_width_chars(22);
  vbox.append(&entry);
  let offset_cb = gtk::CheckButton::with_label(&Strings::DbgCbOffset.get());

  let resolved_lbl = gtk::Label::new(None);
  resolved_lbl.set_halign(gtk::Align::Start);
  resolved_lbl.set_selectable(true);
  resolved_lbl.add_css_class("monospace");

  if !module_strs.is_empty() {
    let mod_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let dd = gtk::DropDown::from_strings(&module_refs);
    if let Some(ref mm) = main_mod {
      if let Some(idx) = module_addrs.iter().position(|&a| a == mm.address as u64) {
        dd.set_selected(idx as u32);
        let guard = aps.read();
        let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
        let sym_mods: Vec<(String, u64, usize)> = guard.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
        let formatted = black_box::fmt_addr(mm.address as u64, &syms, &syms, &sym_mods);
        entry.set_text(&formatted);
      }
    }
    mod_hbox.append(&dd);
    mod_hbox.append(&offset_cb);
    vbox.append(&mod_hbox);
    let e2 = entry.clone();
    let ocb = offset_cb.clone();
    let sel_m = sel_module.clone();
    let aps_dd = aps.clone();
    dd.connect_selected_notify(move |dd| {
      let idx = dd.selected() as usize;
      if let Some(&a) = module_addrs.get(idx) {
        *sel_m.borrow_mut() = a;
        if !ocb.is_active() {
          let guard = aps_dd.read();
          let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
          let sym_mods: Vec<(String, u64, usize)> = guard.proc_info.as_ref().and_then(|pi| ModuleInfo::modules(pi.proc).ok()).map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect()).unwrap_or_default();
          let formatted = black_box::fmt_addr(a, &syms, &syms, &sym_mods);
          drop(guard);
          e2.set_text(&formatted);
        }
      }
    });
  }

  vbox.append(&resolved_lbl);
  setup_resolved_lbl(&entry, &resolved_lbl, &offset_cb, &sel_module, aps, &mods_raw);

  let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let go_btn = gtk::Button::with_label(&Strings::DbgBtnGo.get());
  btn_box.append(&go_btn);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  btn_box.append(&close_btn);
  vbox.append(&btn_box);

  go_btn.connect_clicked({
    let d_c = d.clone();
    let disasm_vh = disasm_vh.clone();
    let w = win.clone();
    let mw = mw.clone();
    let e2 = entry.clone();
    let ocb = offset_cb.clone();
    let sel_m = sel_module.clone();
    let aps_c = aps.clone();
    let mods = mods_raw.clone();
    move |_| {
      let guard = aps_c.read();
      let bitness = guard.bitness;
      let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
      let raw = black_box::resolve_expr(&e2.text(), &syms, &mods, &read_ptr_nop, bitness);
      drop(guard);
      let addr = if ocb.is_active() {
        let base = *sel_m.borrow();
        if base > 0 { base.wrapping_add(raw) } else { raw }
      } else {
        raw
      };
      if addr > 0 {
        d_c.write().push_nav(NavPane::Disasm, addr, format!("{:#X}", addr));
        let ok = if let Some(ref h) = *disasm_vh.borrow() { h.jump_to_force(addr as usize) } else { false };
        if ok {
          w.close();
        } else {
          crate::ui::gtk::notify::notify(&w, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), format!("No instructions found at {:#X}", addr)));
        }
      }
    }
  });
  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });
  win.set_child(Some(&vbox));
  win.present();
}
