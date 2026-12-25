use crate::AppState;
use crate::ui::gtk::script::editor::{long_script_editor, save_route_watched};
use crate::ui::gtk::scroll::{SaveOutcome, SaveTarget};
use crate::ui::gtk::scroll::dnd::refresh_listbox;
use crate::ui::gtk::scroll::{DropdownItem, OverwriteMode, ScrollEntry, value_to_bytes_hex_e, write_entry_value_e};
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::Model;
use crate::ui::gtk::widgets::lb::virtual_scroll::VirtualScrollList;
use black_box::{AddrDisplay, HostApi, ModuleInfo, VType};
use gtk::prelude::*;
use gtk4 as gtk;
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub fn show_entry_dialog(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>, entries: Arc<RwLock<Vec<ScrollEntry>>>, next_id: Option<Arc<RwLock<u64>>>, edit_id: Option<u64>, bin_path: std::path::PathBuf, _ron_path: std::path::PathBuf, lb: gtk::Overlay, vlist: VirtualScrollList, model: Model, current_scale: Arc<RwLock<Option<gtk::Scrollbar>>>, _search_filter: Arc<RwLock<String>>) {
  let is_add = edit_id.is_none();
  let prefill = edit_id.and_then(|id| entries.read().iter().find(|e| e.id == id).cloned());

  // The same resolver the list uses to recognise one address however it is
  // spelled. Shared rather than repeated, because the dialog is what writes those
  // spellings and `resolve_entry_address` is what reads them back: two
  // resolvers would be two answers to "which place is this", and they would
  // only agree by luck.
  let eval_sym: Rc<dyn Fn(&str) -> u64> = Rc::new({
    let aps = aps.clone();
    move |s: &str| -> u64 { crate::ui::gtk::scroll::resolve_entry_address(&aps.read(), s) }
  });

  let consts = crate::CONSTS.clone();

  let title = if is_add { Strings::DlgTitleAdd.to_string() } else { Strings::DlgTitleEdit.to_string() };
  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(true).resizable(false).title(&title).default_width(480).default_height(200).build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  grid.set_margin_all(consts.margin);
  win.set_child(Some(&grid));

  let mut row = 0i32;

  let name_lbl = gtk::Label::new(Some(&Strings::DlgLblName.get()));
  grid.attach(&name_lbl, 0, row, 1, 1);
  let name_entry = gtk::Entry::new();
  if let Some(ref e) = prefill {
    name_entry.set_text(&e.name);
  }
  name_entry.set_hexpand(true);
  grid.attach(&name_entry, 1, row, 1, 1);
  row += 1;

  let is_script_edit = edit_id.is_some() && prefill.as_ref().map(|e| e.typ == VType::Script).unwrap_or(false);
  let is_none_edit = edit_id.is_some() && prefill.as_ref().map(|e| e.typ == VType::None).unwrap_or(false);
  let type_names = if is_script_edit || is_none_edit { VType::list() } else { VType::list_scanable() };
  let v_model = gtk::StringList::new(&type_names.iter().map(|s| s.as_str()).collect::<Vec<&str>>());
  let selected = prefill.as_ref().map(|e| e.typ as u32).unwrap_or(2);
  let type_dd = gtk::DropDown::builder().model(&v_model).hexpand(true).selected(selected).build();
  if is_script_edit {
    type_dd.set_sensitive(false);
  }
  let ptr_cb = gtk::CheckButton::builder().label(&Strings::DlgTipPointer.get()).tooltip_text(&Strings::DlgTipPointer.get()).build();
  if let Some(ref e) = prefill {
    ptr_cb.set_active(e.pointer);
  }
  let type_ptr_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad * 2);
  type_ptr_box.set_hexpand(true);
  type_ptr_box.append(&type_dd);
  // type_ptr_box.append(&gtk::Label::new(Some(&Strings::DlgLblPointer.get())));
  type_ptr_box.append(&ptr_cb);
  grid.attach(&type_ptr_box, 1, row, 1, 1);
  let row_lbl = gtk::Label::new(Some(&Strings::DlgLblType.get()));
  grid.attach(&row_lbl, 0, row, 1, 1);
  row += 1;

  let addr_lbl = gtk::Label::new(Some(&Strings::DlgLblAddress.get()));
  grid.attach(&addr_lbl, 0, row, 1, 1);
  let addr_entry = gtk::Entry::new();
  if let Some(ref e) = prefill {
    addr_entry.set_text(e.address.as_deref().unwrap_or(""));
  }
  addr_entry.set_hexpand(true);
  let rt_lbl = gtk::Label::new(None);
  rt_lbl.set_xalign(0.0);
  rt_lbl.set_margin_start(consts.ipad);
  let addr_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  addr_box.set_hexpand(true);
  addr_box.append(&addr_entry);
  let conv_dd = gtk::DropDown::from_strings(&["Symbol", "Module", "Raw"]);
  conv_dd.set_tooltip_text(Some("Convert address format"));
  addr_box.append(&conv_dd);
  addr_box.append(&gtk::Label::new(Some(&Strings::DlgChainArrow.get())));
  addr_box.append(&rt_lbl);
  grid.attach(&addr_box, 1, row, 1, 1);
  {
    let addr_text = prefill.as_ref().and_then(|e| e.address.as_deref()).unwrap_or("").trim();
    let init_idx = if addr_text.starts_with("0x") || addr_text.starts_with("0X") {
      AddrDisplay::Raw.to_index()
    } else {
      aps.read().set.addr_display.to_index()
    };
    conv_dd.set_selected(init_idx);
  }
  {
    let ae_c = addr_entry.clone();
    let aps_c = aps.clone();
    let eval_sym_c = eval_sym.clone();
    conv_dd.clone().connect_selected_notify(move |_| {
      let mode = AddrDisplay::from_index(conv_dd.selected());
      let s = ae_c.text().trim().to_string();
      if s.is_empty() {
        return;
      }
      let addr = eval_sym_c(&s);
      if addr == 0 {
        return;
      }
      let fallback;
      let syms;
      let mods: Vec<(String, u64, usize)>;
      {
        let guard = aps_c.read();
        fallback = guard.set.addr_display_fallback;
        let host = guard.script_host.read().clone();
        syms = host.as_ref().map(|h| h.symbols()).unwrap_or_default();
        mods = guard
          .proc_info
          .as_ref()
          .and_then(|pi| ModuleInfo::modules(pi.proc).ok())
          .map(|v| v.into_iter().map(|m| (m.name, m.address as u64, m.size)).collect())
          .unwrap_or_default();
      }
      let out = black_box::resolve_addr_display(addr, mode, &mods, &syms, &syms, fallback);
      if out != s {
        ae_c.set_text(&out);
      }
    });
  }
  let hex_state: Rc<Cell<bool>> = Rc::new(Cell::new(prefill.as_ref().map(|e| e.hex).unwrap_or(false)));
  {
    let win_c = win.clone();
    let rt = rt_lbl.clone();
    let ae = addr_entry.clone();
    let td = type_dd.clone();
    let aps_c = aps.clone();
    let eval_sym = eval_sym.clone();
    let hex_state_c = hex_state.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
      let rate = aps_c.read().set.refresh_rate;
      if rate == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      if !win_c.is_visible() {
        return gtk::glib::ControlFlow::Break;
      }
      let addr_str = ae.text().to_string();
      if addr_str.is_empty() {
        rt.set_label("");
        return gtk::glib::ControlFlow::Continue;
      }
      let addr = eval_sym(&addr_str) as usize;
      if addr == 0 {
        rt.set_label("");
        return gtk::glib::ControlFlow::Continue;
      }
      let selected = td.selected();
      let vt = VType::from_repr(selected as usize).unwrap_or(VType::Bit32);
      let size = vt.size();
      if size == 0 {
        rt.set_label("");
        return gtk::glib::ControlFlow::Continue;
      }
      let pi = match aps_c.read().proc_info.clone() {
        Some(p) if p.id > 0 => p,
        _ => {
          rt.set_label(&Strings::ErrRead.get());
          return gtk::glib::ControlFlow::Continue;
        }
      };
      let val_str = match black_box::read(&pi.proc, addr, size) {
        Ok(bytes) => {
          if hex_state_c.get() { vt.vec_to_str_hex(&bytes).unwrap() } else { vt.vec_to_str(&bytes).unwrap() }
        }
        Err(_) => Strings::ErrRead.get(),
      };
      rt.set_label(&val_str);
      gtk::glib::ControlFlow::Continue
    });
  }
  row += 1;

  // Offsets — only visible when Pointer is checked
  let off_lbl = gtk::Label::new(Some(&Strings::DlgLblOffsets.get()));
  grid.attach(&off_lbl, 0, row, 1, 1);
  let off_store: Arc<RwLock<Vec<u64>>> = Arc::new(RwLock::new(prefill.as_ref().map(|e| e.offsets.clone()).unwrap_or_default()));
  let off_list = gtk::ListBox::new();
  off_list.set_height_request(60);
  off_list.set_selection_mode(gtk::SelectionMode::None);
  off_list.set_activate_on_single_click(false);
  let off_sel: Rc<RefCell<std::collections::HashSet<usize>>> = Rc::new(RefCell::new(std::collections::HashSet::new()));
  let off_anchor: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
  let off_right_click: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
  let off_edit_btn = gtk::Button::with_label(&Strings::RowGlyphEdit.get());
  off_edit_btn.set_tooltip_text(Some("Edit selected offset"));
  off_edit_btn.set_sensitive(false);

  // Primary click: shift+click range, ctrl+click toggle
  {
    let off_sel = off_sel.clone();
    let off_anchor = off_anchor.clone();
    let off_right_click_g = off_right_click.clone();
    let off_list_g = off_list.clone();
    let off_edit_g = off_edit_btn.clone();
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_PRIMARY);
    click.connect_pressed(move |g, n_press, _, y| {
      if n_press != 1 {
        return;
      }
      *off_right_click_g.borrow_mut() = None;
      let Some(row) = off_list_g.row_at_y(y as i32) else {
        return;
      };
      let idx = row.index() as usize;
      let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
      let ctrl = g.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
      if shift {
        let anchor = off_anchor.borrow().unwrap_or(idx);
        let (lo, hi) = if anchor <= idx { (anchor, idx) } else { (idx, anchor) };
        off_sel.borrow_mut().clear();
        for i in lo..=hi {
          off_sel.borrow_mut().insert(i);
        }
      } else if ctrl {
        let mut sel = off_sel.borrow_mut();
        if sel.contains(&idx) {
          sel.remove(&idx);
        } else {
          sel.insert(idx);
        }
      } else {
        off_sel.borrow_mut().clear();
        off_sel.borrow_mut().insert(idx);
      }
      *off_anchor.borrow_mut() = Some(idx);
      // sync visual selection
      let sel = off_sel.borrow();
      let mut i = 0i32;
      while let Some(r) = off_list_g.row_at_index(i) {
        if sel.contains(&(i as usize)) {
          r.set_state_flags(gtk::StateFlags::SELECTED, false);
        } else {
          r.unset_state_flags(gtk::StateFlags::SELECTED);
        }
        i += 1;
      }
      off_edit_g.set_sensitive(sel.len() == 1);
    });
    off_list.add_controller(click);
  }

  // Right-click context menu with Copy
  {
    let off_list_rc = off_list.clone();
    let off_list_ac = off_list.clone();
    let off_sel_ac = off_sel.clone();
    let off_right_click_ac = off_right_click.clone();
    let action_group = gtk::gio::SimpleActionGroup::new();
    let copy_action = gtk::gio::SimpleAction::new("off-copy", None);
    copy_action.connect_activate(move |_, _| {
      let sel = off_sel_ac.borrow();
      let idxs: Vec<usize> = if sel.is_empty() {
        (*off_right_click_ac.borrow()).into_iter().collect()
      } else {
        let mut sorted: Vec<usize> = sel.iter().copied().collect();
        sorted.sort();
        sorted
      };
      let mut lines: Vec<String> = Vec::new();
      for i in idxs {
        if let Some(row) = off_list_ac.row_at_index(i as i32) {
          if let Some(content) = row.child() {
            if let Some(box_) = content.downcast_ref::<gtk::Box>() {
              let mut parts: Vec<String> = Vec::new();
              let mut child = box_.first_child();
              while let Some(ref w) = child {
                if let Some(lbl) = w.downcast_ref::<gtk::Label>() {
                  parts.push(lbl.text().to_string());
                }
                child = w.next_sibling();
              }
              if !parts.is_empty() {
                lines.push(parts.join(" ").trim().to_string());
              }
            }
          }
        }
      }
      let text = lines.join("\n");
      if !text.is_empty() {
        kutility::GTKutility::copy_text(&text);
      }
    });
    action_group.add_action(&copy_action);
    off_list.insert_action_group("offset", Some(&action_group));

    let menu = gtk::gio::Menu::new();
    menu.append(Some("Copy"), Some("offset.off-copy"));
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_parent(&off_list);

    let off_sel_rc = off_sel.clone();
    let off_right_click_rc = off_right_click.clone();
    let off_edit_rc = off_edit_btn.clone();
    let right_click = gtk::GestureClick::new();
    right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
    right_click.connect_pressed(move |_g, _n_press, x, y| {
      if let Some(row) = off_list_rc.row_at_y(y as i32) {
        *off_right_click_rc.borrow_mut() = Some(row.index() as usize);
        off_edit_rc.set_sensitive(off_sel_rc.borrow().len() == 1);
      }
      popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
      popover.popup();
    });
    off_list.add_controller(right_click);
  }
  fn read_dest(aps: &Arc<RwLock<AppState>>, addr: u64) -> String {
    let guard = aps.read();
    let psz = black_box::pointer_size(guard.bitness) as u64;
    match guard.proc_info.as_ref() {
      Some(ref pi) => match black_box::read(&pi.proc, addr as usize, psz as usize) {
        Ok(bytes) if bytes.len() as u64 >= psz => {
          let val = black_box::bytes_to_ptr(&bytes, guard.bitness);
          format!("{:#X}", val)
        }
        _ => Strings::ErrRead.to_string(),
      },
      None => Strings::ErrRead.to_string(),
    }
  }
  // Offsets are drawn with `{:#X}`, so the box takes `0x38` exactly as it takes a bare
  // `38`; anything else is refused rather than landing as a zero offset.
  fn push_label(row: &gtk::Box, text: &str, width: i32, align: f32) {
    let lbl = gtk::Label::new(Some(text));
    if width > 0 {
      lbl.set_width_chars(width);
    }
    lbl.set_xalign(align);
    row.append(&lbl);
  }
  fn rebuild_off_list(list: &gtk::ListBox, store: &Arc<RwLock<Vec<u64>>>, addr_str: &str, aps: &Arc<RwLock<AppState>>, eval_sym: &dyn Fn(&str) -> u64) {
    while let Some(row) = list.row_at_index(0) {
      list.remove(&row);
    }
    let consts = crate::CONSTS.clone();
    let base = eval_sym(addr_str) as usize;
    let mut chained: Option<u64> = None;
    if base != 0 {
      // Deref the base once: the address field points to a pointer (CE).
      let p0 = read_dest(aps, base as u64);
      chained = kutility::bytes::parse_u64(&p0);
    }
    let guard = store.read();
    for (i, &off) in guard.iter().enumerate() {
      let (sum_str, val_str) = match chained {
        Some(c) => {
          let sum = c.wrapping_add(off);
          let val = read_dest(aps, sum);
          chained = kutility::bytes::parse_u64(&val);
          (format!("{:#X}", sum), val)
        }
        None => (Strings::ErrRead.to_string(), Strings::ErrRead.to_string()),
      };
      let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
      push_label(&row, &i.to_string(), 3, 0.1);
      push_label(&row, &format!("{:#X}", off), 8, 0.0);
      push_label(&row, &sum_str, 16, 0.0);
      push_label(&row, &Strings::DlgChainArrow.get(), 4, 0.0);
      push_label(&row, &val_str, 0, 0.0);
      list.append(&row);
    }
  }
  let off_entry = gtk::Entry::builder().placeholder_text(&Strings::DlgPhOffset.get()).hexpand_set(true).build();
  off_entry.set_tooltip_text(Some("Hex offset, e.g. 0x38"));
  let off_add_btn = gtk::Button::with_label(&Strings::DlgBtnAdd.get());
  off_add_btn.set_tooltip_text(Some("Add offset"));
  let off_rem_btn = gtk::Button::with_label(&Strings::DlgBtnRemove.get());
  off_rem_btn.set_tooltip_text(Some("Remove selected offset"));
  let off_up_btn = gtk::Button::with_label(&Strings::DlgBtnUp.get());
  off_up_btn.set_tooltip_text(Some("Move offset up"));
  let off_down_btn = gtk::Button::with_label(&Strings::DlgBtnDown.get());
  off_down_btn.set_tooltip_text(Some("Move offset down"));
  let off_err = gtk::Label::new(Some(&Strings::DlgErrOffset.get()));
  off_err.set_halign(gtk::Align::Start);
  off_err.add_css_class("error");
  off_err.set_visible(false);
  let off_box = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  let off_entry_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  off_entry_box.append(&off_entry);
  off_entry_box.append(&off_add_btn);
  off_entry_box.append(&off_edit_btn);
  off_entry_box.append(&off_rem_btn);
  off_entry_box.append(&off_up_btn);
  off_entry_box.append(&off_down_btn);
  off_box.append(&off_list);
  off_box.append(&off_entry_box);
  off_box.append(&off_err);
  grid.attach(&off_box, 1, row, 1, 1);
  rebuild_off_list(&off_list, &off_store, &addr_entry.text(), &aps, &*eval_sym);
  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let aps_c_off = aps.clone();
    let eval_sym_c = eval_sym.clone();
    addr_entry.connect_changed(move |ae| {
      rebuild_off_list(&off_list_c, &off_store_c, &ae.text(), &aps_c_off, &*eval_sym_c);
    });
  }
  let show_off = prefill.as_ref().map(|e| e.pointer).unwrap_or(false);
  off_lbl.set_visible(show_off);
  off_box.set_visible(show_off);
  ptr_cb.connect_toggled({
    let off_lbl = off_lbl.clone();
    let off_box = off_box.clone();
    move |cb| {
      let visible = cb.is_active();
      off_lbl.set_visible(visible);
      off_box.set_visible(visible);
    }
  });
  row += 1;

  let val_lbl = gtk::Label::new(Some(&Strings::DlgLblValue.get()));
  grid.attach(&val_lbl, 0, row, 1, 1);
  let val_entry = gtk::Entry::new();
  if let Some(ref e) = prefill {
    let current_val = (|| {
      let vt = e.typ;
      let size = if vt == VType::Str { crate::ui::gtk::scroll::STR_READ_LEN } else { vt.size() };
      if size == 0 {
        return None;
      }
      e.address.as_ref().and_then(|addr_str| {
        if addr_str.is_empty() {
          return None;
        }
        let addr = eval_sym(addr_str) as usize;
        if addr == 0 {
          return None;
        }
        let aps_guard = aps.read();
        let procinfo = aps_guard.proc_info.clone()?;
        if e.pointer && !e.offsets.is_empty() {
          let chain_val = crate::ui::gtk::scroll::resolve_pointer_chain(&procinfo.proc, aps_guard.bitness, addr, &e.offsets)?;
          let vs = match vt {
            VType::Bit8 => if e.hex { vt.format_value_hex(&(chain_val as u8).to_ne_bytes()) } else { vt.format_value(&(chain_val as u8).to_ne_bytes()) },
            VType::Bit16 => if e.hex { vt.format_value_hex(&(chain_val as u16).to_ne_bytes()) } else { vt.format_value(&(chain_val as u16).to_ne_bytes()) },
            VType::Bit32 => if e.hex { vt.format_value_hex(&(chain_val as u32).to_ne_bytes()) } else { vt.format_value(&(chain_val as u32).to_ne_bytes()) },
            VType::Bit64 => if e.hex { vt.format_value_hex(&(chain_val as u64).to_ne_bytes()) } else { vt.format_value(&(chain_val as u64).to_ne_bytes()) },
            VType::Bit128 => if e.hex { vt.format_value_hex(&(chain_val as u128).to_ne_bytes()) } else { vt.format_value(&(chain_val as u128).to_ne_bytes()) },
            VType::Float32 => vt.format_value(&(chain_val as f32).to_ne_bytes()),
            VType::Float64 => vt.format_value(&(chain_val as f64).to_ne_bytes()),
            _ => return None,
          };
          Some(vs)
        } else if vt == VType::Str {
          let bytes = black_box::read(&procinfo.proc, addr, size).ok()?;
          Some(crate::ui::gtk::scroll::bytes_to_display_string(&bytes))
        } else {
          let bytes = black_box::read(&procinfo.proc, addr, size).ok()?;
          Some(if e.hex { vt.format_value_hex(&bytes) } else { vt.format_value(&bytes) })
        }
      })
    })();
    val_entry.set_text(current_val.as_deref().unwrap_or(e.value.as_deref().unwrap_or("")));
  }
  val_entry.set_hexpand(true);
  let val_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  val_box.append(&val_entry);
  let val_edit_cb = gtk::CheckButton::with_label("Edit");
  val_edit_cb.set_active(false);
  val_box.append(&val_edit_cb);
  grid.attach(&val_box, 1, row, 1, 1);
  // Toggle sensitive and tooltip
  {
    let ve = val_entry.clone();
    val_edit_cb.connect_toggled(move |cb| {
      let edit = cb.is_active();
      ve.set_sensitive(edit);
      if !edit {
        ve.set_tooltip_text(None);
      } else {
        ve.set_tooltip_text(Some("Live updates paused while editing"));
      }
    });
  }
  val_entry.set_sensitive(false);
  {
    let win_c = win.clone();
    let ae = addr_entry.clone();
    let ve = val_entry.clone();
    let td = type_dd.clone();
    let pc = ptr_cb.clone();
    let os = off_store.clone();
    let ec = val_edit_cb.clone();
    let aps_c = aps.clone();
    let eval_sym = eval_sym.clone();
    let hex_state = hex_state.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
      if !win_c.is_visible() {
        return gtk::glib::ControlFlow::Break;
      }
      if ec.is_active() {
        return gtk::glib::ControlFlow::Continue;
      }
      let addr_str = ae.text().to_string();
      if addr_str.is_empty() {
        return gtk::glib::ControlFlow::Continue;
      }
      let base_addr = eval_sym(&addr_str);
      if base_addr == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      let selected = td.selected();
      let vt = VType::from_repr(selected as usize).unwrap_or(VType::Bit32);
      let is_str = vt == VType::Str;
      let size = if is_str { crate::ui::gtk::scroll::STR_READ_LEN } else { vt.size() };
      if size == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      let is_ptr = pc.is_active();
      let offs = os.read().clone();
      let pi = match aps_c.read().proc_info.clone() {
        Some(p) if p.id > 0 => p,
        _ => return gtk::glib::ControlFlow::Continue,
      };
      let fmt = |vt: VType, bytes: &[u8]| -> String {
        crate::ui::gtk::scroll::format_display_bytes(vt, bytes, hex_state.get(), aps_c.read().endianness)
      };
      let val_str = if is_str {
        match black_box::read(&pi.proc, base_addr as usize, size) {
          Ok(bytes) => fmt(vt, &bytes),
          Err(_) => Strings::ErrRead.get(),
        }
      } else if is_ptr && !offs.is_empty() {
        let psz = black_box::pointer_size(aps_c.read().bitness) as u64;
        let mut addr = base_addr;
        let mut ok = true;
        for &off in &offs {
          let read_at = addr.wrapping_add(off);
          let buf = match black_box::read(&pi.proc, read_at as usize, psz as usize) {
            Ok(b) => b,
            Err(_) => {
              ok = false;
              break;
            }
          };
          let ptr = black_box::bytes_to_ptr(&buf, aps_c.read().bitness);
          addr = ptr;
        }
        if !ok {
          return gtk::glib::ControlFlow::Continue;
        }
        let fmt = |vt: VType, bytes: &[u8]| -> String {
          if hex_state.get() { vt.format_value_hex(bytes) } else { vt.format_value(bytes) }
        };
        match vt {
          VType::Bit8 => fmt(vt, &(addr as u8).to_ne_bytes()),
          VType::Bit16 => fmt(vt, &(addr as u16).to_ne_bytes()),
          VType::Bit32 => fmt(vt, &(addr as u32).to_ne_bytes()),
          VType::Bit64 => fmt(vt, &(addr as u64).to_ne_bytes()),
          VType::Bit128 => fmt(vt, &(addr as u128).to_ne_bytes()),
          VType::Float32 => vt.format_value(&(addr as f32).to_ne_bytes()),
          VType::Float64 => vt.format_value(&(addr as f64).to_ne_bytes()),
          _ => Strings::ErrRead.get(),
        }
      } else {
        let fmt = |vt: VType, bytes: &[u8]| -> String {
          if hex_state.get() { vt.format_value_hex(bytes) } else { vt.format_value(bytes) }
        };
        match black_box::read(&pi.proc, base_addr as usize, size) {
          Ok(bytes) => fmt(vt, &bytes),
          Err(_) => Strings::ErrRead.get(),
        }
      };
      ve.set_text(&val_str);
      gtk::glib::ControlFlow::Continue
    });
  }

  row += 1;

  // Script — only visible when type is script
  let script_text: Arc<parking_lot::RwLock<String>> = Arc::new(parking_lot::RwLock::new(prefill.as_ref().map(|e| e.script.clone()).unwrap_or_default()));
  let show_script = prefill.as_ref().map(|e| e.typ == VType::Script).unwrap_or(false);

  // Language selector — only visible when type is script
  let lang_lbl = gtk::Label::new(Some("Language"));
  grid.attach(&lang_lbl, 0, row, 1, 1);
  let lang_model = gtk::StringList::new(&["BBS", "CE", "Rhai", "Lua"]);
  let lang_dd = gtk::DropDown::new(Some(lang_model), None::<&gtk::Expression>);
  lang_dd.set_selected(prefill.as_ref().map(|e| e.lang).unwrap_or(0).min(3));
  let script_lang_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  let edit_btn = gtk::Button::with_label("Edit");
  let ex_edit_btn = gtk::Button::with_label(&Strings::DlgBtnExEdit.get());
  script_lang_box.append(&lang_dd);
  script_lang_box.append(&edit_btn);
  script_lang_box.append(&ex_edit_btn);
  grid.attach(&script_lang_box, 1, row, 1, 1);
  lang_lbl.set_visible(show_script);
  script_lang_box.set_visible(show_script);
  row += 1;

  // Shared persist: commit script (and optionally lang) to an existing entry, then
  // write ron + filtered bin and refresh the list. Used by both the editor Save flow
  // and the external editor watcher.
  let persist_script: Rc<dyn Fn(u64, String, Option<u32>)> = {
    let entries_p = entries.clone();
    let bin_path_p = bin_path.clone();
    let lb_p = lb.clone();
    let vlist_p = vlist.clone();
    let model_p = model.clone();
    let cs_p = current_scale.clone();
    let aps_p = aps.clone();
    Rc::new(move |id: u64, script: String, lang: Option<u32>| {
      {
        let mut guard = entries_p.write();
        if let Some(e) = guard.iter_mut().find(|e| e.id == id) {
          e.script = script.clone();
          if let Some(l) = lang {
            e.lang = l;
          }
        }
      }
      crate::ui::gtk::scroll::persist_now();
      refresh_listbox(&lb_p, &vlist_p, &model_p, &bin_path_p, &cs_p, aps_p.read().set.scroll_step);
    })
  };

  // Edit button opens the full script editor
  //
  // A row that exists is saved straight into it, by the panel that owns it, so
  // the snapshot and the rows move together exactly as they do for every other
  // save. A dialog for a row that does *not* exist yet keeps the text here
  // instead: this dialog is what decides whether the entry is worth creating,
  // and a script appearing in the list before the fields beside it are filled in
  // would be a row nobody asked for.
  {
    let aps_c = aps.clone();
    let win_c = win.clone();
    let script_text_c = script_text.clone();
    let lang_dd_c = lang_dd.clone();
    edit_btn.connect_clicked(move |_| {
      let current_script = script_text_c.read().clone();
      let current_lang = lang_dd_c.selected() as u32;
      let target = match edit_id {
        Some(id) => SaveTarget::Entry(id),
        None => SaveTarget::TextOnly,
      };
      let (tx, rx) = crossbeam::channel::unbounded();
      let Some(route) = save_route_watched(target, tx) else {
        // The editor says this itself when its Save is pressed, so the user is
        // not left guessing -- but there is nothing to wait for here, and a poll
        // on a channel nobody holds would sit on the main loop until this dialog
        // closed.
        crate::log!("[script] the scroll list is not listening: the editor cannot save into it");
        return;
      };
      long_script_editor(aps_c.clone(), &win_c, Some(current_script), None, current_lang, Some(route)).present();
      let text2 = script_text_c.clone();
      let lang2 = lang_dd_c.clone();
      gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        match rx.try_recv() {
          Ok(outcome) => {
            match outcome {
              // Bring this dialog's own copy of the script up to date. The
              // editor is where the change was just made, and this is the buffer
              // the entry would be built from if Save were pressed here next.
              SaveOutcome::Entry { script, lang, .. } | SaveOutcome::TextOnly { script, lang } => {
                *text2.write() = script;
                lang2.set_selected(lang.min(3));
              },
              // The row is gone. The editor still holds the script and will ask
              // for a new name next time; nothing to bring up to date here.
              SaveOutcome::Gone => {}
            }
            gtk::glib::ControlFlow::Break
          }
          Err(crossbeam::channel::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
          Err(crossbeam::channel::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
        }
      });
    });
  }

  // Ex Edit button opens the script in the configured external editor
  {
    let aps_c = aps.clone();
    let win_c = win.clone();
    let script_text_c = script_text.clone();
    let lang_dd_c = lang_dd.clone();
    let persist_c = persist_script.clone();
    ex_edit_btn.connect_clicked(move |_| {
      let editor_cfg = match aps_c.read().set.editor.clone() {
        Some(c) => c,
        None => {
          crate::ui::gtk::notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Editor", Strings::ScrMsgNoEditor.get()));
          return;
        }
      };
      let script = script_text_c.read().clone();
      let lang = lang_dd_c.selected() as u32;
      let ext = match lang { 0 => "bbs", 1 => "ce", 2 => "rhai", _ => "lua" };
      let scripts_dir = std::env::temp_dir().join("muramasa").join("scripts");
      let _ = std::fs::create_dir_all(&scripts_dir);
      let key = edit_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| {
          let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
          format!("new_{nanos}")
        });
      let file_path = scripts_dir.join(format!("{key}.{ext}"));
      let binary = editor_cfg.binary.clone();
      let args: Vec<String> = editor_cfg.args.split_whitespace().map(|s| s.to_string()).collect();
      let text_c = script_text_c.clone();
      let persist_c2 = persist_c.clone();
      let launched = crate::ui::gtk::scroll::ex_edit::spawn_external_edit(binary, args, file_path, script, move |new_script| {
        *text_c.write() = new_script.clone();
        if let Some(id) = edit_id {
          persist_c2(id, new_script, None);
        }
      });
      if !launched {
        crate::log!("[ExEdit] failed to launch external editor");
      }
    });
  }

  // ── More (expandable: Colour, Flags, Dropdown) ──
  // Use a sub-grid so label/widget column alignment matches the main grid
  let more_grid = gtk::Grid::new();
  more_grid.set_column_spacing(consts.upad);
  more_grid.set_row_spacing(consts.upad);
  let mut mrow: i32 = 0;

  let colour_lbl = gtk::Label::new(Some(&Strings::DlgLblColour.get()));
  let colour_btn = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
  if let Some(ref e) = prefill {
    let c = e.colour;
    let rgba = gtk::gdk::RGBA::new(((c >> 24) & 0xFF) as f32 / 255.0, ((c >> 16) & 0xFF) as f32 / 255.0, ((c >> 8) & 0xFF) as f32 / 255.0, (c & 0xFF) as f32 / 255.0);
    colour_btn.set_rgba(&rgba);
  } else {
    colour_btn.set_rgba(&gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
  }
  more_grid.attach(&colour_lbl, 0, mrow, 1, 1);
  more_grid.attach(&colour_btn, 1, mrow, 1, 1);
  mrow += 1;

  let is_static_init = prefill.as_ref().map(|e| e.typ == VType::Script || e.typ == VType::None).unwrap_or(false);
  let enabled_cb = gtk::CheckButton::with_label(&Strings::DlgCbEnabled.get());
  enabled_cb.set_active(prefill.as_ref().map(|e| e.enabled).unwrap_or(false));

  let overwrite_lbl = gtk::Label::new(Some("Overwrite"));
  more_grid.attach(&overwrite_lbl, 0, mrow, 1, 1);
  let ow_model = gtk::StringList::new(&OverwriteMode::list().iter().map(|s| s.as_str()).collect::<Vec<&str>>());
  let ow_selected = match prefill.as_ref().map(|e| e.overwrite).unwrap_or(OverwriteMode::None) {
    OverwriteMode::None => 0,
    OverwriteMode::Exact => 1,
    OverwriteMode::Increasable => 2,
    OverwriteMode::Decreasable => 3,
  };
  let overwrite_dd = gtk::DropDown::builder().model(&ow_model).selected(ow_selected).hexpand(true).build();
  let ow_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  ow_box.append(&overwrite_dd);
  more_grid.attach(&ow_box, 1, mrow, 1, 1);
  mrow += 1;

  // initial visibility
  overwrite_lbl.set_visible(!is_static_init);
  overwrite_dd.set_visible(!is_static_init);

  let endian_lbl = gtk::Label::new(Some("Endianness"));
  more_grid.attach(&endian_lbl, 0, mrow, 1, 1);
  let endian_default = prefill.as_ref().map(|e| e.endianness).unwrap_or_else(|| aps.read().endianness);
  let endian_model = gtk::StringList::new(&["Little-endian", "Big-endian"]);
  let endian_selected = if endian_default == black_box::Endian::Big { 1 } else { 0 };
  let endian_dd = gtk::DropDown::builder().model(&endian_model).selected(endian_selected).hexpand(true).build();
  let endian_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  endian_box.append(&endian_dd);
  more_grid.attach(&endian_box, 1, mrow, 1, 1);
  endian_lbl.set_visible(!is_static_init);
  endian_dd.set_visible(!is_static_init);
  mrow += 1;

  let flags_lbl = gtk::Label::new(Some(&Strings::DlgLblFlags.get()));
  more_grid.attach(&flags_lbl, 0, mrow, 1, 1);
  let flags_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  flags_box.set_hexpand(true);
  let readonly_cb = gtk::CheckButton::with_label(&Strings::DlgCbReadonly.get());
  let hex_cb = gtk::CheckButton::with_label(&Strings::DlgCbHex.get());
  let signed_cb = gtk::CheckButton::with_label(&Strings::DlgCbSigned.get());
  if let Some(ref e) = prefill {
    readonly_cb.set_active(e.readonly);
    hex_cb.set_active(e.hex);
    signed_cb.set_active(e.signed);
  }
  flags_box.append(&readonly_cb);
  flags_box.append(&hex_cb);
  flags_box.append(&signed_cb);
  flags_box.append(&enabled_cb);
  {
    let hex_state = hex_state.clone();
    hex_cb.connect_toggled(move |cb| hex_state.set(cb.is_active()));
  }
  more_grid.attach(&flags_box, 1, mrow, 1, 1);
  mrow += 1;

  // Flag: row button that writes a configured value to the address
  let flag_lbl = gtk::Label::new(Some(&Strings::DlgCbFlag.get()));
  more_grid.attach(&flag_lbl, 0, mrow, 1, 1);
  let flag_cb = gtk::CheckButton::new();
  flag_cb.set_active(prefill.as_ref().map(|e| e.flag).unwrap_or(false));
  let flag_val_entry = gtk::Entry::builder().placeholder_text(&Strings::DlgPhFlagVal.get()).hexpand(true).build();
  flag_val_entry.set_text(prefill.as_ref().and_then(|e| e.flag_value.as_deref()).unwrap_or("1"));
  flag_val_entry.set_sensitive(flag_cb.is_active());
  let flag_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  flag_box.append(&flag_cb);
  flag_box.append(&flag_val_entry);
  more_grid.attach(&flag_box, 1, mrow, 1, 1);
  {
    let fv = flag_val_entry.clone();
    flag_cb.connect_toggled(move |cb| fv.set_sensitive(cb.is_active()));
  }
  mrow += 1;

  // Dropdown
  let dd_lbl = gtk::Label::new(Some(&Strings::DlgLblDropdown.get()));
  more_grid.attach(&dd_lbl, 0, mrow, 1, 1);
  let dd_store: Arc<RwLock<Vec<DropdownItem>>> = Arc::new(RwLock::new(prefill.as_ref().and_then(|e| e.dropdown.clone()).unwrap_or_default()));
  let dd_list = gtk::ListBox::new();
  let dd_sw = gtk::ScrolledWindow::new();
  dd_sw.set_min_content_height(80);
  dd_sw.set_max_content_height(200);
  dd_sw.set_child(Some(&dd_list));
  {
    let store = dd_store.read();
    for item in store.iter() {
      let lbl = gtk::Label::new(Some(&format!("{}: {}", item.description, item.value)));
      dd_list.append(&lbl);
    }
  }
  let dd_add_entry_desc = gtk::Entry::builder().placeholder_text(&Strings::DlgPhDesc.get()).build();
  let dd_add_entry_val = gtk::Entry::builder().placeholder_text(&Strings::DlgPhValue.get()).build();
  let dd_add_btn = gtk::Button::with_label(&Strings::DlgBtnAdd.get());
  dd_add_btn.set_tooltip_text(Some("Add dropdown item"));
  let dd_rem_btn = gtk::Button::with_label(&Strings::DlgBtnRemove.get());
  dd_rem_btn.set_tooltip_text(Some("Remove selected dropdown item"));
  let dd_desc_cb = gtk::CheckButton::with_label(&Strings::DlgCbDropdownDescOnly.get());
  dd_desc_cb.set_tooltip_text(Some("Show only descriptions in the row dropdown"));
  dd_desc_cb.set_active(prefill.as_ref().map(|e| e.dropdown_desc_only).unwrap_or(false));
  dd_desc_cb.set_sensitive(dd_store.read().len() > 0);
  let dd_box = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  let dd_entry_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  dd_entry_box.append(&dd_add_entry_desc);
  dd_entry_box.append(&dd_add_entry_val);
  dd_entry_box.append(&dd_add_btn);
  dd_entry_box.append(&dd_rem_btn);
  dd_box.append(&dd_desc_cb);
  dd_box.append(&dd_sw);
  dd_box.append(&dd_entry_box);
  more_grid.attach(&dd_box, 1, mrow, 1, 1);

  // Per-entry hotkeys live here rather than in Settings: each entry owns its own
  // list, its own action verb and its own operand, so they belong next to the
  // entry's other per-entry properties.
  //
  // The editor itself is a window of its own.  Inline, its six-row form grew
  // this dialog to fit and GTK never gave the height back, so cancelling the
  // editor left the dialog at its tallest.  What stays here is one row: the
  // count, and the button that opens the editor.
  let hk_store: Arc<RwLock<Vec<black_box::EntryHotkey>>> = Arc::new(RwLock::new(prefill.as_ref().map(|e| e.hotkeys.clone()).unwrap_or_default()));
  let hk_lbl = gtk::Label::new(Some(&Strings::SetHkLblHotkeys.get()));
  more_grid.attach(&hk_lbl, 0, mrow, 1, 1);
  let hk_count = gtk::Label::new(None);
  hk_count.set_xalign(0.0);
  hk_count.set_hexpand(true);
  hk_count.add_css_class("dim-label");
  let hk_open_btn = gtk::Button::with_label(&Strings::SetHkChange.get());
  hk_open_btn.set_halign(gtk::Align::Start);
  let hk_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  hk_box.append(&hk_count);
  hk_box.append(&hk_open_btn);
  more_grid.attach(&hk_box, 1, mrow, 1, 1);
  {
    // The count is derived, never stored, so it cannot drift from the list.
    let refresh = |lbl: &gtk::Label, store: &Arc<RwLock<Vec<black_box::EntryHotkey>>>| {
      let n = store.read().len();
      let text = if n == 0 { Strings::SetHkUnbound.get() } else { n.to_string() };
      lbl.set_text(&text);
    };
    refresh(&hk_count, &hk_store);
    let hk_win = crate::ui::gtk::scroll::hk_edit::HotkeysWindow::new();
    let win_c = win.clone();
    let store_c = hk_store.clone();
    let lbl_c = hk_count.clone();
    hk_open_btn.connect_clicked(move |_| {
      let lbl_c2 = lbl_c.clone();
      let store_c2 = store_c.clone();
      hk_win.open(&win_c, store_c.clone(), move || refresh(&lbl_c2, &store_c2));
    });
  }
  mrow += 1;

  let expander = gtk::Expander::new(Some("More"));
  expander.set_hexpand(true);
  more_grid.set_hexpand(true);
  expander.set_child(Some(&more_grid));
  grid.attach(&expander, 0, row, 2, 1);
  row += 1;

  // ── initial visibility based on type ─────────────────────
  ptr_cb.set_visible(!is_static_init);
  addr_lbl.set_visible(!is_static_init);
  addr_box.set_visible(!is_static_init);
  val_lbl.set_visible(!is_static_init);
  val_box.set_visible(!is_static_init);
  if is_static_init {
    addr_box.set_height_request(0);
    val_box.set_height_request(0);
    off_lbl.set_visible(false);
    off_box.set_height_request(0);
    off_box.set_visible(false);
  }
  overwrite_lbl.set_visible(!is_static_init);
  overwrite_dd.set_visible(!is_static_init);
  enabled_cb.set_visible(is_static_init);
  flags_lbl.set_visible(!is_none_edit);
  flags_box.set_visible(!is_none_edit);
  hex_cb.set_visible(!is_static_init);
  signed_cb.set_visible(!is_static_init);
  dd_lbl.set_visible(!is_static_init);
  dd_box.set_visible(!is_static_init);
  flag_lbl.set_visible(!is_static_init);
  flag_box.set_visible(!is_static_init);

  // ── type-change signal ──────────────────────────────────
  {
    let script_lang_box = script_lang_box.clone();
    let lang_lbl = lang_lbl.clone();
    let lang_dd = lang_dd.clone();
    let ptr_cb = ptr_cb.clone();
    let addr_lbl = addr_lbl.clone();
    let addr_box = addr_box.clone();
    let val_lbl = val_lbl.clone();
    let val_box = val_box.clone();
    let off_lbl = off_lbl.clone();
    let off_box = off_box.clone();
    let hex_cb = hex_cb.clone();
    let signed_cb = signed_cb.clone();
    let flags_lbl = flags_lbl.clone();
    let flags_box = flags_box.clone();
    let overwrite_lbl = overwrite_lbl.clone();
    let overwrite_dd = overwrite_dd.clone();
    let enabled_cb = enabled_cb.clone();
    let dd_lbl = dd_lbl.clone();
    let dd_box = dd_box.clone();
    let flag_lbl = flag_lbl.clone();
    let flag_box = flag_box.clone();
    let type_dd = type_dd.clone();
    type_dd.connect_selected_notify(move |dd| {
      let idx = dd.selected();
      let is_scroll = idx == VType::Script as u32;
      let is_none = idx == VType::None as u32;
      script_lang_box.set_visible(is_scroll);
      lang_lbl.set_visible(is_scroll);
      lang_dd.set_visible(is_scroll);
      ptr_cb.set_visible(!is_scroll && !is_none);
      addr_lbl.set_visible(!is_scroll && !is_none);
      addr_box.set_visible(!is_scroll && !is_none);
      val_lbl.set_visible(!is_scroll && !is_none);
      val_box.set_visible(!is_scroll && !is_none);
      if is_scroll || is_none {
        addr_box.set_height_request(0);
        val_box.set_height_request(0);
        off_box.set_height_request(0);
        off_lbl.set_visible(false);
        off_box.set_visible(false);
      } else {
        addr_box.set_height_request(-1);
        val_box.set_height_request(-1);
        off_box.set_height_request(-1);
        let ptr_on = ptr_cb.is_active();
        off_lbl.set_visible(ptr_on);
        off_box.set_visible(ptr_on);
      }
      overwrite_lbl.set_visible(!is_scroll && !is_none);
      overwrite_dd.set_visible(!is_scroll && !is_none);
      enabled_cb.set_visible(is_scroll || is_none);
      flags_lbl.set_visible(!is_none);
      flags_box.set_visible(!is_none);
      hex_cb.set_visible(!is_scroll && !is_none);
      signed_cb.set_visible(!is_scroll && !is_none);
      dd_lbl.set_visible(!is_scroll && !is_none);
      dd_box.set_visible(!is_scroll && !is_none);
      flag_lbl.set_visible(!is_scroll && !is_none);
      flag_box.set_visible(!is_scroll && !is_none);
    });
  }

  let ok_btn = gtk::Button::with_label(&Strings::DlgBtnOk.get());
  ok_btn.set_hexpand(true);
  ok_btn.add_css_class(&Strings::DlgCssSuggested.get());
  let cancel_btn = gtk::Button::with_label(&Strings::DlgBtnCancel.get());
  cancel_btn.set_hexpand(true);
  let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  btn_box.set_hexpand(true);
  btn_box.set_halign(gtk::Align::Fill);
  // Cancellation on the left, confirmation on the right. Both expand so they
  // read as equal choices.
  btn_box.append(&cancel_btn);
  btn_box.append(&ok_btn);
  grid.attach(&btn_box, 0, row, 2, 1);

  // Return commits: the OK button is the default widget and the primary
  // entries (name/address/value) forward their activate signal to it.
  win.set_default_widget(Some(&ok_btn));
  {
    let ok_btn_c = ok_btn.clone();
    name_entry.connect_activate(move |_| ok_btn_c.emit_clicked());
  }
  {
    let ok_btn_c = ok_btn.clone();
    addr_entry.connect_activate(move |_| ok_btn_c.emit_clicked());
  }
  {
    let ok_btn_c = ok_btn.clone();
    val_entry.connect_activate(move |_| ok_btn_c.emit_clicked());
  }

  win.present();

  // Focus the name field only once the window is actually mapped — present()
  // is asynchronous, and grabbing focus too early silently no-ops.
  {
    let name_entry_f = name_entry.clone();
    gtk::glib::idle_add_local(move || {
      let _ = name_entry_f.grab_focus();
      gtk::glib::ControlFlow::Break
    });
  }

  // Escape cancels: key events bubble from the focused widget up to the
  // window, so a window-level controller catches Escape everywhere.
  {
    let key_ctrl = gtk::EventControllerKey::new();
    let win_c = win.clone();
    key_ctrl.connect_key_pressed(move |_, keyval, _keycode, _state| {
      if keyval == gtk::gdk::Key::Escape {
        win_c.close();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    win.add_controller(key_ctrl);
  }

  let entries_c = entries.clone();
  let aps_c = aps.clone();
  let cs = current_scale.clone();

  cancel_btn.connect_clicked({
    let win = win.clone();
    move |_| win.close()
  });

  // Dropdown add/remove callbacks
  {
    let dd_store_clone = dd_store.clone();
    let dd_list_clone = dd_list.clone();
    let dd_desc_cb_c = dd_desc_cb.clone();
    dd_add_btn.connect_clicked(move |_| {
      let desc = dd_add_entry_desc.text().to_string();
      let val = dd_add_entry_val.text().to_string();
      if !desc.is_empty() || !val.is_empty() {
        dd_store_clone.write().push(DropdownItem { description: desc, value: val });
        let lbl = gtk::Label::new(Some(&format!("{}: {}", dd_add_entry_desc.text(), dd_add_entry_val.text())));
        dd_list_clone.append(&lbl);
        dd_add_entry_desc.set_text("");
        dd_add_entry_val.set_text("");
        dd_desc_cb_c.set_sensitive(true);
      }
    });
  }
  {
    let dd_store_clone = dd_store.clone();
    let dd_list_clone = dd_list.clone();
    let dd_desc_cb_c = dd_desc_cb.clone();
    dd_rem_btn.connect_clicked(move |_| {
      if let Some(row) = dd_list_clone.selected_row() {
        let idx = row.index() as usize;
        dd_store_clone.write().remove(idx);
        dd_list_clone.remove(&row);
        if dd_store_clone.read().is_empty() {
          dd_desc_cb_c.set_sensitive(false);
          dd_desc_cb_c.set_active(false);
        }
      }
    });
  }

  // Offsets callbacks
  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let off_entry_c = off_entry.clone();
    let aps_c_off = aps.clone();
    let addr_entry_c = addr_entry.clone();
    let off_sel_c = off_sel.clone();
    let off_err_c = off_err.clone();
    let off_edit_c = off_edit_btn.clone();
    let eval_sym_c = eval_sym.clone();
    off_add_btn.connect_clicked(move |_| {
      let text = off_entry_c.text();
      let Some(val) = kutility::bytes::parse_u64(&text) else {
        if !text.trim().is_empty() {
          off_err_c.set_visible(true);
        }
        return;
      };
      off_err_c.set_visible(false);
      off_store_c.write().push(val);
      off_sel_c.borrow_mut().clear();
      off_edit_c.set_sensitive(false);
      rebuild_off_list(&off_list_c, &off_store_c, &addr_entry_c.text(), &aps_c_off, &*eval_sym_c);
      off_entry_c.set_text("");
    });
  }
  {
    let off_err_c = off_err.clone();
    off_entry.connect_changed(move |_| off_err_c.set_visible(false));
  }
  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let aps_c_off = aps.clone();
    let addr_entry_c = addr_entry.clone();
    let off_sel_c = off_sel.clone();
    let off_edit_c = off_edit_btn.clone();
    let eval_sym_c = eval_sym.clone();
    off_rem_btn.connect_clicked(move |_| {
      let mut sorted: Vec<usize> = off_sel_c.borrow_mut().drain().collect();
      if sorted.is_empty() {
        return;
      }
      sorted.sort_unstable_by(|a, b| b.cmp(a)); // descending to preserve indices
      {
        let mut store = off_store_c.write();
        for idx in sorted {
          if idx < store.len() {
            store.remove(idx);
          }
        }
      }
      off_edit_c.set_sensitive(false);
      rebuild_off_list(&off_list_c, &off_store_c, &addr_entry_c.text(), &aps_c_off, &*eval_sym_c);
    });
  }
  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let aps_c_off = aps.clone();
    let addr_entry_c = addr_entry.clone();
    let off_sel_c = off_sel.clone();
    let off_anchor_c = off_anchor.clone();
    let eval_sym_c = eval_sym.clone();
    off_up_btn.connect_clicked(move |_| {
      let anchor = off_anchor_c.borrow().and_then(|i| {
        let sel = off_sel_c.borrow();
        if sel.contains(&i) { Some(i) } else { None }
      }).or_else(|| off_sel_c.borrow().iter().min().copied());
      if let Some(idx) = anchor {
        if idx > 0 {
          let mut store = off_store_c.write();
          store.swap(idx, idx - 1);
          drop(store);
          let mut sel = off_sel_c.borrow_mut();
          sel.remove(&idx);
          sel.insert(idx - 1);
          *off_anchor_c.borrow_mut() = Some(idx - 1);
          drop(sel);
          rebuild_off_list(&off_list_c, &off_store_c, &addr_entry_c.text(), &aps_c_off, &*eval_sym_c);
        }
      }
    });
  }
  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let aps_c_off = aps.clone();
    let addr_entry_c = addr_entry.clone();
    let off_sel_c = off_sel.clone();
    let off_anchor_c = off_anchor.clone();
    let eval_sym_c = eval_sym.clone();
    off_down_btn.connect_clicked(move |_| {
      let anchor = off_anchor_c.borrow().and_then(|i| {
        let sel = off_sel_c.borrow();
        if sel.contains(&i) { Some(i) } else { None }
      }).or_else(|| off_sel_c.borrow().iter().min().copied());
      if let Some(idx) = anchor {
        let store = off_store_c.read();
        if idx + 1 < store.len() {
          drop(store);
          off_store_c.write().swap(idx, idx + 1);
          let mut sel = off_sel_c.borrow_mut();
          sel.remove(&idx);
          sel.insert(idx + 1);
          *off_anchor_c.borrow_mut() = Some(idx + 1);
          drop(sel);
          rebuild_off_list(&off_list_c, &off_store_c, &addr_entry_c.text(), &aps_c_off, &*eval_sym_c);
        } else {
          drop(store);
        }
      }
    });
  }

  {
    let off_store_c = off_store.clone();
    let off_list_c = off_list.clone();
    let aps_c_off = aps.clone();
    let addr_entry_c = addr_entry.clone();
    let off_sel_c = off_sel.clone();
    let eval_sym_c = eval_sym.clone();
    let parent = win.clone();
    let ipad = consts.ipad;
    let margin = consts.margin;
    off_edit_btn.connect_clicked(move |_| {
      let selected: Vec<usize> = off_sel_c.borrow().iter().copied().collect();
      if selected.len() != 1 {
        return;
      }
      let idx = selected[0];
      let Some(off) = off_store_c.read().get(idx).copied() else {
        return;
      };
      let dlg = gtk::Window::builder().title(&Strings::DlgTitleEditOffset.get()).transient_for(&parent).modal(true).default_width(280).build();
      let header = crate::ui::gtk::widgets::app_header();
      dlg.set_titlebar(Some(&header));
      let vbox = gtk::Box::new(gtk::Orientation::Vertical, ipad);
      vbox.set_margin_all(margin);
      dlg.set_child(Some(&vbox));
      let entry = gtk::Entry::new();
      entry.set_text(&format!("{:#X}", off));
      entry.set_width_chars(12);
      entry.set_hexpand(true);
      entry.set_tooltip_text(Some("Hex offset, e.g. 0x38"));
      vbox.append(&entry);
      let err_lbl = gtk::Label::new(Some(&Strings::DlgErrOffset.get()));
      err_lbl.set_halign(gtk::Align::Start);
      err_lbl.add_css_class("error");
      err_lbl.set_visible(false);
      vbox.append(&err_lbl);
      let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, ipad);
      btn_box.set_halign(gtk::Align::End);
      vbox.append(&btn_box);
      let dlg_cancel_btn = gtk::Button::with_label(&Strings::DlgBtnCancel.get());
      let dlg_ok_btn = gtk::Button::with_label(&Strings::DlgBtnOk.get());
      dlg_ok_btn.add_css_class(&Strings::DlgCssSuggested.get());
      btn_box.append(&dlg_cancel_btn);
      btn_box.append(&dlg_ok_btn);
      dlg.set_default_widget(Some(&dlg_ok_btn));
      {
        let dlg_c = dlg.clone();
        dlg_cancel_btn.connect_clicked(move |_| dlg_c.close());
      }
      {
        let ok_c = dlg_ok_btn.clone();
        entry.connect_activate(move |_| ok_c.emit_clicked());
      }
      {
        let dlg_c = dlg.clone();
        let entry_c = entry.clone();
        let err_c = err_lbl.clone();
        let store_c = off_store_c.clone();
        let list_c = off_list_c.clone();
        let addr_c = addr_entry_c.clone();
        let aps_c = aps_c_off.clone();
        let eval_c = eval_sym_c.clone();
        dlg_ok_btn.connect_clicked(move |_| {
          let Some(val) = kutility::bytes::parse_u64(&entry_c.text()) else {
            err_c.set_visible(true);
            return;
          };
          {
            let mut store = store_c.write();
            if let Some(slot) = store.get_mut(idx) {
              *slot = val;
            }
          }
          rebuild_off_list(&list_c, &store_c, &addr_c.text(), &aps_c, &*eval_c);
          dlg_c.close();
        });
      }
      dlg.present();
    });
  }
  {
    let off_edit_c = off_edit_btn.clone();
    off_list.connect_row_activated(move |_, _| off_edit_c.emit_clicked());
  }

  // OK button
  let eval_sym = eval_sym.clone();
  let hk_store = hk_store.clone();
  ok_btn.connect_clicked(move |_| {
    let name = name_entry.text().to_string();
    let st = VType::from_repr(type_dd.selected() as usize).unwrap_or_default();
    let address = {
      let s = addr_entry.text().to_string().trim().to_string();
      if s.is_empty() { None } else { Some(s) }
    };
    let value = {
      let s = val_entry.text().to_string().trim().to_string();
      if s.is_empty() { None } else { Some(s) }
    };
    let offsets = {
      let d = off_store.read();
      d.clone()
    };
    let script = script_text.read().clone();
    let lang = lang_dd.selected() as u32;
    let rgba = colour_btn.rgba();
    let colour = ((rgba.red() * 255.0) as u32).min(255) << 24 | ((rgba.green() * 255.0) as u32).min(255) << 16 | ((rgba.blue() * 255.0) as u32).min(255) << 8 | ((rgba.alpha() * 255.0) as u32).min(255);
    let pointer = ptr_cb.is_active();
    let overwrite = match overwrite_dd.selected() {
      0 => OverwriteMode::None,
      1 => OverwriteMode::Exact,
      2 => OverwriteMode::Increasable,
      3 => OverwriteMode::Decreasable,
      _ => OverwriteMode::None,
    };
    let enabled = enabled_cb.is_active();
    let readonly = readonly_cb.is_active();
    let hex = hex_cb.is_active();
    let signed = signed_cb.is_active();
    let endianness = if endian_dd.selected() == 1 { black_box::Endian::Big } else { black_box::Endian::Little };
    let dropdown = {
      let d = dd_store.read();
      if d.is_empty() { None } else { Some(d.clone()) }
    };
    let flag = flag_cb.is_active();
    let flag_value = {
      let s = flag_val_entry.text().to_string().trim().to_string();
      if flag && !s.is_empty() { Some(s) } else { None }
    };
    let dropdown_desc_only = dd_desc_cb.is_active() && dropdown.is_some();
    let hotkeys = hk_store.read().clone();

    match edit_id {
      None => {
        let id = next_id
          .as_ref()
          .map(|n| {
            let mut g = n.write();
            let v = *g;
            *g += 1;
            v
          })
          .unwrap_or(0);
        let entry = ScrollEntry {
          id,
          name,
          typ: st,
          address,
          value: if overwrite != OverwriteMode::None { value } else { None },
          pointer,
          offsets,
          script,
          lang,
          colour,
          overwrite,
          enabled,
          readonly,
          hex,
          signed,
          dropdown,
          flag,
          flag_value,
          dropdown_desc_only,
          endianness,
          hotkeys,
          ..Default::default()
        };
        entries_c.write().push(entry);
      }
      Some(id) => {
        let add = address.clone();
        let val = value.clone();
        let vt = st;
        let offs_for_write = offsets.clone();
        {
          let mut guard = entries_c.write();
          if let Some(e) = guard.iter_mut().find(|e| e.id == id) {
            e.name = name;
            e.typ = st;
            e.address = address;
            e.value = if overwrite != OverwriteMode::None { value } else { None };
            e.pointer = pointer;
            e.offsets = offsets;
            e.script = script;
            e.lang = lang;
            e.colour = colour;
            e.overwrite = overwrite;
            e.enabled = enabled;
            e.readonly = readonly;
            e.hex = hex;
            e.signed = signed;
            e.dropdown = dropdown;
            e.flag = flag;
            e.flag_value = flag_value;
            e.dropdown_desc_only = dropdown_desc_only;
            e.endianness = endianness;
            e.hotkeys = hotkeys.clone();
          }
        }
        if let (Some(ref addr), Some(ref val)) = (add, val) {
          let aps = aps_c.read();
          let target_addr = if pointer && !offs_for_write.is_empty() {
            let base_addr = eval_sym(addr) as usize;
            aps.proc_info.as_ref().and_then(|pi| crate::ui::gtk::scroll::resolve_pointer_chain_addr(&pi.proc, aps.bitness, base_addr, &offs_for_write)).map(|a| format!("{:#X}", a)).unwrap_or_else(|| format!("{:#X}", eval_sym(addr)))
          } else {
            format!("{:#X}", eval_sym(addr))
          };
          if hex {
            let bytes = value_to_bytes_hex_e(val, vt, endianness);
            if let Some(proc) = aps.proc_info.as_ref().map(|pi| &pi.proc) {
              let addr = kutility::bytes::parse_u64(&target_addr).unwrap_or(0) as usize;
              let _ = black_box::write(proc, addr, &bytes);
            }
          } else {
            write_entry_value_e(aps.proc_info.as_ref().map(|pi| &pi.proc), &target_addr, val, vt, endianness);
          }
        }
      }
    }

    crate::ui::gtk::scroll::persist_now();
    refresh_listbox(&lb, &vlist, &model, &bin_path, &cs, aps.read().set.scroll_step);
    win.close();
  });
}
