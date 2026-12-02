use crate::{AppState, WorkerTask, ui::gtk::strings::Strings};
use kutility::gtk::ChMsg;
use black_box::{TypeCategory, ValueType, detect_layout};
use gtk4::gio;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

// ── Type definitions ──────────────────────────────────────────────

const DEFAULT_TYPE: ValueType = ValueType::DecU32;

// ── Column state ──────────────────────────────────────────────────

#[derive(Clone)]
struct ColumnState {
  address: u64,
  byte_count: usize,
  group: u32,
  paused: bool,
  bytes: Vec<u8>,
  failed: bool,
}

// ── Row descriptor ────────────────────────────────────────────────

#[derive(Clone)]
struct RowDesc {
  offset: u64,
  type_val: ValueType,
}

// ── Per-row value label cell ──────────────────────────────────────

struct ValueCell {
  label: gtk::Label,
  col_idx: usize,
  last_text: String,
  last_css: Option<&'static str>,
}

// ── Helpers ───────────────────────────────────────────────────────

fn collect_groups(cols: &[ColumnState]) -> Vec<u32> {
  let mut groups: Vec<u32> = cols.iter().map(|c| c.group).collect();
  groups.sort();
  groups.dedup();
  groups
}

fn update_group_dropdown(dd: &gtk::DropDown, groups: &[u32]) {
  let mut strings: Vec<String> = groups.iter().map(|&g| format!("Group {g}")).collect();
  strings.push(Strings::StructCmpNewGroup.get().to_string());
  let str_refs: Vec<&str> = strings.iter().map(|s| s.as_str()).collect();
  dd.set_model(Some(&gtk::StringList::new(&str_refs)));
}

fn parse_address(text: &str) -> Option<u64> {
  let text = text.trim();
  if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) { u64::from_str_radix(hex, 16).ok() } else { text.parse::<u64>().ok() }
}

fn cat_name(cat: TypeCategory) -> &'static str {
  match cat {
    TypeCategory::Decimal => "Decimal",
    TypeCategory::Hex => "Hex",
    TypeCategory::Float => "Float",
    TypeCategory::String => "String",
  }
}

// ── Format a single value cell ────────────────────────────────────

fn format_cell(cols: &[ColumnState], display_order: &[usize], desc: &RowDesc, ci: usize, bitness: u32) -> (String, Option<&'static str>) {
  let col = &cols[ci];
  let off = desc.offset as usize;
  let sz = desc.type_val.stride_for_display();
  let val_bytes = if off + sz <= col.bytes.len() {
    &col.bytes[off..off + sz]
  } else if desc.type_val.is_string() && off < col.bytes.len() {
    &col.bytes[off..]
  } else {
    &[]
  };

  if col.failed {
    return ("error".into(), Some("scmp-err"));
  }
  if val_bytes.is_empty() {
    return ("--".into(), None);
  }

  let txt = desc.type_val.format_bytes(val_bytes, bitness);
  let ref_ci = display_order.iter().copied().find(|&other| cols[other].group == col.group);
  if let Some(ref_idx) = ref_ci {
    if ref_idx == ci {
      return (txt, None);
    }
    let ref_col = &cols[ref_idx];
    let ref_off = desc.offset as usize;
    let ref_bytes = if ref_off + sz <= ref_col.bytes.len() {
      &ref_col.bytes[ref_off..ref_off + sz]
    } else if desc.type_val.is_string() && ref_off < ref_col.bytes.len() {
      &ref_col.bytes[ref_off..]
    } else {
      &[]
    };
    if ref_bytes.is_empty() {
      return (txt, None);
    }
    let ref_txt = desc.type_val.format_bytes(ref_bytes, bitness);
    if txt == ref_txt { (txt, Some("scmp-same")) } else { (txt, Some("scmp-diff")) }
  } else {
    (txt, None)
  }
}

// ── Detect types for all row offsets using the reference column ──

// Returns true if row structure changed (callers should rebuild listbox).
fn detect_types_for_columns(columns: &Rc<RefCell<Vec<ColumnState>>>, row_descs: &Rc<RefCell<Vec<RowDesc>>>, display_order: &Rc<RefCell<Vec<usize>>>, aps: &Arc<RwLock<AppState>>, rebuild_listbox: &Rc<dyn Fn()>, last_ref_hash: &Rc<Cell<u64>>) -> bool {
  let (ref_bytes, _ref_addr, bitness) = {
    let cols = columns.borrow();
    let order = display_order.borrow();
    let b = aps.read().bitness;
    let mut found = None;
    for &ci in order.iter() {
      let col = &cols[ci];
      if !col.paused && !col.bytes.is_empty() {
        found = Some((col.bytes.clone(), col.address));
        break;
      }
    }
    match found {
      Some((bytes, addr)) => (bytes, addr, b),
      None => return false,
    }
  };

  // Quick hash to skip detection when bytes are identical
  let hash: u64 = ref_bytes.iter().enumerate().fold(0u64, |acc, (i, &b)| acc.wrapping_mul(31).wrapping_add(b as u64).wrapping_add(i as u64));
  if hash == last_ref_hash.get() {
    return false;
  }
  last_ref_hash.set(hash);

  // Walk through bytes with variable strides based on detected type
  let (layout, ptr_byte_offsets) = detect_layout(&ref_bytes, bitness);
  let new_rows: Vec<RowDesc> = layout.into_iter().map(|f| RowDesc { offset: f.offset as u64, type_val: f.type_val }).collect();

  // Check if row structure actually changed
  let changed = {
    let descs = row_descs.borrow();
    descs.len() != new_rows.len() || descs.iter().zip(new_rows.iter()).any(|(old, new)| old.offset != new.offset || old.type_val != new.type_val)
  };

  if changed {
    {
      let mut descs = row_descs.borrow_mut();
      *descs = new_rows;
    }
  }

  // Validate pointer candidates on the worker thread (only when structure changed)
  if changed && !ptr_byte_offsets.is_empty() {
    let (tx, rx) = crossbeam::channel::bounded(1);
    let tsk = aps.read().tsk.ch.0.clone();
    let _ = tsk.send(WorkerTask::ValidatePointers(ref_bytes, ptr_byte_offsets.clone(), bitness, tx));

    let row_descs_c = row_descs.clone();
    let rebuild_c = rebuild_listbox.clone();
    kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(valid) => {
        let mut any_changed = false;
        {
          let mut descs = row_descs_c.borrow_mut();
          for (vi, &byte_off) in ptr_byte_offsets.iter().enumerate() {
            if vi < valid.len() && !valid[vi] {
              if let Some(rd) = descs.iter_mut().find(|r| r.offset as usize == byte_off) {
                if rd.type_val != ValueType::Hex32 {
                  rd.type_val = ValueType::Hex32;
                  any_changed = true;
                }
              }
            }
          }
        }
        if any_changed {
          rebuild_c();
        }
        gtk::glib::ControlFlow::Break
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  changed
}

fn do_fetch(columns: &Rc<RefCell<Vec<ColumnState>>>, row_descs: &Rc<RefCell<Vec<RowDesc>>>, display_order: &Rc<RefCell<Vec<usize>>>, aps: &Arc<RwLock<AppState>>, rebuild_listbox: &Rc<dyn Fn()>, on_done: Rc<dyn Fn()>, fetch_in_progress: &Rc<Cell<bool>>, last_ref_hash: &Rc<Cell<u64>>) {
  if fetch_in_progress.get() {
    return;
  }
  let pairs: Vec<(u64, usize)> = columns.borrow().iter().filter(|c| !c.paused).map(|c| (c.address, c.byte_count)).collect();
  if pairs.is_empty() {
    return;
  }
  fetch_in_progress.set(true);
  let (tx, rx) = crossbeam::channel::bounded(1);
  let tsk = aps.read().tsk.ch.0.clone();
  let _ = tsk.send(WorkerTask::FetchStructCompare(pairs, tx));

  let cols_c = columns.clone();
  let rd_c = row_descs.clone();
  let do_c = display_order.clone();
  let aps_c = aps.clone();
  let rl_c = rebuild_listbox.clone();
  let fip_c = fetch_in_progress.clone();
  let lrh_c = last_ref_hash.clone();
  kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
    ChMsg::Data(Ok(data)) => {
      {
        let mut guard = cols_c.borrow_mut();
        let mut di = 0;
        for col in guard.iter_mut() {
          if !col.paused {
            match data.get(di) {
              Some(Ok(bytes)) => {
                col.bytes = bytes.clone();
                col.failed = false;
              }
              Some(Err(_)) | None => {
                col.failed = true;
              }
            }
            di += 1;
          }
        }
      }
      let changed = detect_types_for_columns(&cols_c, &rd_c, &do_c, &aps_c, &rl_c, &lrh_c);
      if changed {
        rl_c();
      }
      fip_c.set(false);
      on_done();
      gtk::glib::ControlFlow::Break
    }
    ChMsg::Data(Err(_)) => {
      {
        let mut guard = cols_c.borrow_mut();
        for col in guard.iter_mut() {
          if !col.paused {
            col.failed = true;
          }
        }
      }
      fip_c.set(false);
      on_done();
      gtk::glib::ControlFlow::Break
    }
    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
    ChMsg::Closed => {
      {
        let mut guard = cols_c.borrow_mut();
        for col in guard.iter_mut() {
          if !col.paused {
            col.failed = true;
          }
        }
      }
      fip_c.set(false);
      on_done();
      gtk::glib::ControlFlow::Break
    }
  });
}

// ── Main window ───────────────────────────────────────────────────

pub fn open_struct_compare(aps: &Arc<RwLock<AppState>>, initial_addresses: Vec<u64>, _source_name: &str, parent: &impl gtk::prelude::IsA<gtk::Window>) {
  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().title(&Strings::StructCmpTitle.get()).transient_for(parent).default_width(1100).default_height(800).build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  // ── State ──
  let columns: Rc<RefCell<Vec<ColumnState>>> = Rc::new(RefCell::new(Vec::new()));
  let row_descs: Rc<RefCell<Vec<RowDesc>>> = Rc::new(RefCell::new(Vec::new()));
  let next_group_id: Rc<Cell<u32>> = Rc::new(Cell::new(0));
  let rebuild_fn: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
  let display_order: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
  let value_cells: Rc<RefCell<Vec<Vec<ValueCell>>>> = Rc::new(RefCell::new(Vec::new()));

  // ── Toolbar ──
  let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  toolbar.set_margin_all(consts.ipad);

  let lbl_addr = gtk::Label::new(Some("Addr:"));
  toolbar.append(&lbl_addr);
  let entry_addr = gtk::Entry::new();
  entry_addr.set_placeholder_text(Some("0x..."));
  entry_addr.set_width_chars(16);
  toolbar.append(&entry_addr);

  let lbl_bytes = gtk::Label::new(Some(&Strings::StructCmpBytes.get()));
  toolbar.append(&lbl_bytes);
  let aps_bc = aps.clone();
  let adj_bytes = gtk::Adjustment::new(aps_bc.read().set.struct_compare_ptr_read_size as f64, 1.0, 65536.0, 1.0, 64.0, 0.0);
  let spin_bytes = gtk::SpinButton::new(Some(&adj_bytes), 1.0, 0);
  spin_bytes.set_width_chars(6);
  crate::ui::gtk::widgets::spin::block_spin_wheel(&spin_bytes);
  spin_bytes.connect_value_changed({
    let aps_bc = aps_bc.clone();
    move |s| {
      aps_bc.write().set.struct_compare_ptr_read_size = s.value() as usize;
      let _ = aps_bc.read().set.export();
    }
  });
  toolbar.append(&spin_bytes);

  let lbl_group = gtk::Label::new(Some(&Strings::StructCmpGroup.get()));
  toolbar.append(&lbl_group);
  let dd_group = gtk::DropDown::from_strings(&["Group 0", &Strings::StructCmpNewGroup.get()]);
  toolbar.append(&dd_group);

  let btn_add = gtk::Button::with_label(&Strings::StructCmpAdd.get());
  btn_add.set_tooltip_text(Some("Add column"));
  btn_add.set_css_classes(&["flat", "circular"]);
  toolbar.append(&btn_add);

  header.set_title_widget(Some(&toolbar));

  // ── Main content: header (sticky) + scrollable data ──
  let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
  win.set_child(Some(&outer));

  // Header row: sits above the ScrolledWindow so it stays fixed vertically.
  // Uses External horizontal policy so its scroll position is synced with the data.
  let hdr_scroll = gtk::ScrolledWindow::new();
  hdr_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
  hdr_scroll.set_hexpand(true);
  hdr_scroll.set_vexpand(false);

  let hdr_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  hdr_box.set_margin_top(consts.ipad / 2);
  hdr_box.set_margin_bottom(consts.ipad / 2);
  hdr_scroll.set_child(Some(&hdr_box));
  outer.append(&hdr_scroll);

  // Separator line between header and data
  let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
  outer.append(&sep);

  // Data area
  let scroll = gtk::ScrolledWindow::new();
  scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
  scroll.set_vexpand(true);
  scroll.set_hexpand(true);

  let listbox = gtk::ListBox::new();
  listbox.set_selection_mode(gtk::SelectionMode::None);
  scroll.set_child(Some(&listbox));
  outer.append(&scroll);

  // Sync horizontal scroll: when data scrolls right, header follows
  {
    let hdr_adj = hdr_scroll.hadjustment();
    let main_adj = scroll.hadjustment();
    main_adj.connect_value_changed(move |adj| {
      hdr_adj.set_value(adj.value());
    });
  }

  // ── CSS ──
  {
    let css_provider = gtk::CssProvider::new();
    css_provider.load_from_string(
      ".scmp-diff { background-color: alpha(var(--danger), 0.25); }\n\
       .scmp-same  { background-color: alpha(@success_color, 0.12); }\n\
       .scmp-hdr  { font-weight: bold; background-color: alpha(@theme_selected_bg_color, 0.15); }\n\
       .scmp-off  { font-weight: bold; color: @theme_selected_bg_color; }\n\
       .scmp-err  { color: var(--danger); font-style: italic; }\n\
       .scmp-grp0 { background-color: alpha(@accent_bg_color, 0.10); }\n\
       .scmp-grp1 { background-color: alpha(@warning_color, 0.10); }\n\
       .scmp-grp2 { background-color: alpha(@success_color, 0.10); }\n\
       .scmp-hdrbox { border-bottom: 1px solid alpha(@borders, 0.3); }",
    );
    if let Some(display) = gtk::gdk::Display::default() {
      gtk::style_context_add_provider_for_display(&display, &css_provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
  }

  // ── Populate initial columns ──
  {
    let mut guard = columns.borrow_mut();
    for &addr in &initial_addresses {
      guard.push(ColumnState {
        address: addr,
        byte_count: adj_bytes.value() as usize,
        group: 0,
        paused: false,
        bytes: Vec::new(),
        failed: false,
      });
    }
    if !initial_addresses.is_empty() {
      next_group_id.set(1);
    }
  }

  // ── Regenerate row descriptors ──
  let regenerate_rows: Rc<dyn Fn()> = {
    let columns = columns.clone();
    let row_descs = row_descs.clone();
    Rc::new(move || {
      let cols = columns.borrow();
      let max_bytes = cols.iter().map(|c| c.byte_count).max().unwrap_or(0);
      drop(cols);
      let mut descs = row_descs.borrow_mut();
      // Compute the last occupied end offset from existing rows
      let last_end = descs.last().map(|d| d.offset + d.type_val.byte_count() as u64).unwrap_or(0);
      let stride = DEFAULT_TYPE.byte_count() as u64;
      // Truncate rows that no longer fit
      while let Some(last) = descs.last() {
        if last.offset + last.type_val.byte_count() as u64 > max_bytes as u64 {
          descs.pop();
        } else {
          break;
        }
      }
      // Append new rows up to max_bytes
      let mut offset = if descs.is_empty() { 0 } else { last_end };
      while offset + stride <= max_bytes as u64 {
        descs.push(RowDesc { offset, type_val: DEFAULT_TYPE });
        offset += stride;
      }
    })
  };

  // ── Update value labels in-place (fast path, called from timer) ──
  let update_values: Rc<dyn Fn()> = {
    let columns = columns.clone();
    let row_descs = row_descs.clone();
    let display_order = display_order.clone();
    let value_cells = value_cells.clone();
    let aps = aps.clone();
    Rc::new(move || {
      let mut cells = value_cells.borrow_mut();
      if cells.is_empty() {
        return;
      }
      let cols = columns.borrow();
      let descs = row_descs.borrow();
      let order = display_order.borrow();
      let bitness = aps.read().bitness;
      for (row_idx, row_cells) in cells.iter_mut().enumerate() {
        if let Some(desc) = descs.get(row_idx) {
          for vc in row_cells.iter_mut() {
            if let Some((txt, css)) = order.get(vc.col_idx).map(|&ci| format_cell(&cols, &order, desc, ci, bitness)) {
              if vc.last_text == txt && vc.last_css == css {
                continue;
              }
              if vc.last_text != txt {
                vc.label.set_text(&txt);
                vc.last_text = txt;
              }
              if vc.last_css != css {
                vc.label.remove_css_class("scmp-diff");
                vc.label.remove_css_class("scmp-same");
                vc.label.remove_css_class("scmp-err");
                if let Some(cls) = css {
                  vc.label.add_css_class(cls);
                }
                vc.last_css = css;
              }
            }
          }
        }
      }
    })
  };

  // ── Rebuild the header box (columns change) ──
  let rebuild_header: Rc<dyn Fn()> = {
    let hdr_box = hdr_box.clone();
    let columns = columns.clone();
    let display_order = display_order.clone();
    let rebuild_fn = rebuild_fn.clone();
    let update_values = update_values.clone();
    let aps = aps.clone();
    Rc::new(move || {
      while let Some(child) = hdr_box.first_child() {
        hdr_box.remove(&child);
      }

      let cols = columns.borrow();
      let order = display_order.borrow().clone();

      let lbl_off = gtk::Label::new(Some(&Strings::StructCmpOffset.get()));
      lbl_off.set_width_chars(10);
      lbl_off.set_xalign(0.0);
      hdr_box.append(&lbl_off);

      let lbl_type_hdr = gtk::Label::new(Some(&Strings::StructCmpType.get()));
      lbl_type_hdr.set_width_chars(6);
      lbl_type_hdr.set_xalign(0.5);
      hdr_box.append(&lbl_type_hdr);

      for (pos, &ci) in order.iter().enumerate() {
        let col = &cols[ci];
        let col_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);

        let is_first_in_group = pos == 0 || cols[order[pos - 1]].group != col.group;
        if is_first_in_group {
          let grp_cls = format!("scmp-grp{}", col.group % 3);
          let lbl_grp = gtk::Label::new(Some(&format!("G{}", col.group)));
          lbl_grp.set_width_chars(3);
          lbl_grp.set_xalign(0.5);
          lbl_grp.add_css_class(&grp_cls);
          col_box.append(&lbl_grp);
        }

        // ── Address: always an Entry ──
        let entry = gtk::Entry::new();
        entry.set_text(&format!("0x{:X}", col.address));
        entry.set_width_chars(18);
        col_box.append(&entry);

        // ── Column context menu (right-click on entry) ──
        {
          let group = gtk::gio::SimpleActionGroup::new();
          let cols_c = columns.clone();
          let rebuild_fn_c = rebuild_fn.clone();
          let uv = update_values.clone();
          let ci_act = ci;
          let aps_c = aps.clone();

          // Pause / Resume
          {
            let cols_ac = cols_c.clone();
            let rebuild_ac = rebuild_fn_c.clone();
            let paused = col.paused;
            let act_name = if paused { "ctx-resume" } else { "ctx-pause" };
            let act = gtk::gio::SimpleAction::new(act_name, None);
            act.connect_activate(move |_, _| {
              {
                let mut guard = cols_ac.borrow_mut();
                if let Some(col) = guard.get_mut(ci_act) {
                  col.paused = !col.paused;
                }
              }
              if let Some(ref f) = *rebuild_ac.borrow() {
                f();
              }
            });
            group.add_action(&act);
          }

          // Regenerate
          {
            let act = gtk::gio::SimpleAction::new("ctx-regen", None);
            let cols_ac = cols_c.clone();
            let aps_ac = aps_c.clone();
            let uv_ac = uv.clone();
            act.connect_activate(move |_, _| {
              let (addr, byte_count) = {
                let guard = cols_ac.borrow();
                let col = &guard[ci_act];
                (col.address, col.byte_count)
              };
              let (tx, rx) = crossbeam::channel::bounded(1);
              let tsk = aps_ac.read().tsk.ch.0.clone();
              let _ = tsk.send(WorkerTask::FetchStructCompare(vec![(addr, byte_count)], tx));
              let cols_rc = cols_ac.clone();
              let uv_c = uv_ac.clone();
              kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
                ChMsg::Data(Ok(data)) => {
                  if let Some(result) = data.into_iter().next() {
                    let mut guard = cols_rc.borrow_mut();
                    if let Some(col) = guard.get_mut(ci_act) {
                      match result {
                        Ok(bytes) => {
                          col.bytes = bytes;
                          col.failed = false;
                        }
                        Err(_) => {
                          col.failed = true;
                        }
                      }
                    }
                  }
                  uv_c();
                  gtk::glib::ControlFlow::Break
                }
                ChMsg::Data(Err(_)) => {
                  let mut guard = cols_rc.borrow_mut();
                  if let Some(col) = guard.get_mut(ci_act) {
                    col.failed = true;
                  }
                  uv_c();
                  gtk::glib::ControlFlow::Break
                }
                ChMsg::Tick => gtk::glib::ControlFlow::Continue,
                ChMsg::Closed => {
                  let mut guard = cols_rc.borrow_mut();
                  if let Some(col) = guard.get_mut(ci_act) {
                    col.failed = true;
                  }
                  uv_c();
                  gtk::glib::ControlFlow::Break
                }
              });
            });
            group.add_action(&act);
          }

          // Remove
          {
            let act = gtk::gio::SimpleAction::new("ctx-remove", None);
            let cols_ac = cols_c.clone();
            let rebuild_ac = rebuild_fn_c.clone();
            act.connect_activate(move |_, _| {
              cols_ac.borrow_mut().remove(ci_act);
              if let Some(ref f) = *rebuild_ac.borrow() {
                f();
              }
            });
            group.add_action(&act);
          }

          col_box.insert_action_group("scmp", Some(&group));

          // Build menu model
          let menu = gtk::gio::Menu::new();
          if col.paused {
            menu.append(Some(&Strings::StructCmpCtxResume.get()), Some("scmp.ctx-resume"));
          } else {
            menu.append(Some(&Strings::StructCmpCtxPause.get()), Some("scmp.ctx-pause"));
          }
          menu.append(Some(&Strings::StructCmpCtxRegen.get()), Some("scmp.ctx-regen"));
          menu.append(Some(&Strings::StructCmpCtxRemove.get()), Some("scmp.ctx-remove"));

          let popover = gtk::PopoverMenu::from_model(Some(&menu));
          popover.set_parent(&entry);

          let popover_c = popover.clone();
          let right_click = gtk::GestureClick::new();
          right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
          right_click.connect_pressed(move |_g, _n, x, y| {
            popover_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover_c.popup();
          });
          entry.add_controller(right_click);
        }

        // ── Address commit: Enter → apply, Escape → reset ──
        {
          let entry_c = entry.clone();
          let cols_ec = columns.clone();
          let rebuild_ec = rebuild_fn.clone();
          let ci_ec = ci;
          entry.connect_activate(move |e| {
            let text = e.text().to_string();
            if let Some(a) = parse_address(&text) {
              if let Some(col) = cols_ec.borrow_mut().get_mut(ci_ec) {
                col.address = a;
                col.bytes.clear();
                col.failed = false;
              }
              if let Some(ref f) = *rebuild_ec.borrow() {
                f();
              }
            } else {
              // Reset to current address on invalid input
              let addr = cols_ec.borrow().get(ci_ec).map(|c| c.address).unwrap_or(0);
              entry_c.set_text(&format!("0x{:X}", addr));
            }
          });
          let entry_ec = entry.clone();
          let cols_ke = columns.clone();
          let ci_ke = ci;
          let key_ctrl = gtk::EventControllerKey::new();
          key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
              let addr = cols_ke.borrow().get(ci_ke).map(|c| c.address).unwrap_or(0);
              entry_ec.set_text(&format!("0x{:X}", addr));
              entry_ec.grab_focus_without_selecting();
              gtk::glib::Propagation::Stop
            } else {
              gtk::glib::Propagation::Proceed
            }
          });
          entry.add_controller(key_ctrl);
        }

        hdr_box.append(&col_box);
      }
    })
  };

  // ── Rebuild the entire listbox data rows (structural changes only) ──
  let rebuild_listbox: Rc<dyn Fn()> = {
    let columns = columns.clone();
    let row_descs = row_descs.clone();
    let listbox = listbox.clone();
    let scroll = scroll.clone();
    let aps = aps.clone();
    let rebuild_fn = rebuild_fn.clone();
    let dd_group = dd_group.clone();
    let display_order = display_order.clone();
    let value_cells = value_cells.clone();
    let rebuild_header = rebuild_header.clone();
    let win = win.clone();
    Rc::new(move || {
      let saved_pos = scroll.vadjustment().value();
      while let Some(child) = listbox.first_child() {
        listbox.remove(&child);
      }
      value_cells.borrow_mut().clear();

      let cols = columns.borrow();
      let descs = row_descs.borrow();
      let bitness = aps.read().bitness;

      let groups = collect_groups(&cols);
      update_group_dropdown(&dd_group, &groups);

      if cols.is_empty() || descs.is_empty() {
        display_order.borrow_mut().clear();
        rebuild_header();
        return;
      }

      let mut order: Vec<usize> = (0..cols.len()).collect();
      order.sort_by_key(|&i| (cols[i].group, i));
      *display_order.borrow_mut() = order.clone();

      // Rebuild the sticky header
      rebuild_header();

      // ── Data rows ──
      let mut all_cells: Vec<Vec<ValueCell>> = Vec::with_capacity(descs.len());
      for (row_idx, desc) in descs.iter().enumerate() {
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
        row_box.set_margin_top(1);
        row_box.set_margin_bottom(1);

        let lbl_off = gtk::Label::new(Some(&format!("0x{:04X}", desc.offset)));
        lbl_off.set_width_chars(10);
        lbl_off.set_xalign(0.0);
        row_box.append(&lbl_off);

        let lbl_type = gtk::Label::new(Some(desc.type_val.name()));
        lbl_type.set_width_chars(6);
        lbl_type.set_xalign(0.5);

        // ── Type context menu on row right-click ──
        {
          let group = gtk::gio::SimpleActionGroup::new();
          let row_descs_c = row_descs.clone();
          let rebuild_fn_c = rebuild_fn.clone();
          let ri = row_idx;
          let aps_c = aps.clone();
          let cols_c = columns.clone();

          // Register an action for every ValueType
          for &vt in ValueType::all() {
            let act = gtk::gio::SimpleAction::new(vt.action_name(), None);
            let rdc = row_descs_c.clone();
            let rfc = rebuild_fn_c.clone();
            act.connect_activate(move |_, _| {
              if let Some(d) = rdc.borrow_mut().get_mut(ri) {
                d.type_val = vt;
              }
              if let Some(ref f) = *rfc.borrow() {
                f();
              }
            });
            group.add_action(&act);
          }

          // Copy address+offset
          {
            let act = gtk::gio::SimpleAction::new("copy-addr", None);
            let rdc_cc = row_descs_c.clone();
            let cols_cc = cols_c.clone();
            act.connect_activate(move |_, _| {
              let text = {
                let descs = rdc_cc.borrow();
                let cols = cols_cc.borrow();
                let offset = descs.get(ri).map(|d| d.offset).unwrap_or(0);
                // Use first column's address
                cols.first().map(|c| format!("0x{:X}+0x{:X}", c.address, offset)).unwrap_or_default()
              };
              kutility::gtk::GTKutility::copy_text(&text);
            });
            group.add_action(&act);
          }

          // Insert Row (opens dialog for offset + type)
          {
            let act = gtk::gio::SimpleAction::new("insert-row", None);
            let rdc_ir = row_descs_c.clone();
            let rfc_ir = rebuild_fn_c.clone();
            let win_ir = win.clone();
            act.connect_activate(move |_, _| {
              let default_offset = {
                let descs = rdc_ir.borrow();
                descs.get(ri).map(|d| d.offset + d.type_val.byte_count() as u64).unwrap_or(0)
              };
              let dlg = gtk::Window::builder().title(&Strings::StructCmpInsertRowTitle.get()).transient_for(&win_ir).modal(true).default_width(300).build();
              let header = crate::ui::gtk::widgets::app_header();
              dlg.set_titlebar(Some(&header));
              let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
              vbox.set_margin_all(12);
              dlg.set_child(Some(&vbox));
              // Offset row
              let off_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 6);
              vbox.append(&off_hbox);
              let off_lbl = gtk::Label::new(Some(&Strings::StructCmpInsertRowOffset.get()));
              off_hbox.append(&off_lbl);
              let off_entry = gtk::Entry::new();
              off_entry.set_text(&format!("0x{:04X}", default_offset));
              off_entry.set_width_chars(12);
              off_entry.set_hexpand(true);
              off_hbox.append(&off_entry);
              // Type dropdown
              let type_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 6);
              vbox.append(&type_hbox);
              let type_lbl = gtk::Label::new(Some(&Strings::StructCmpInsertRowType.get()));
              type_hbox.append(&type_lbl);
              let all_types = ValueType::all();
              let type_strs: Vec<String> = all_types
                .iter()
                .map(|vt| {
                  let cat = match vt.category() {
                    TypeCategory::Decimal => "Dec",
                    TypeCategory::Hex => "Hex",
                    TypeCategory::Float => "Flt",
                    TypeCategory::String => "Str",
                  };
                  format!("{}: {}", cat, vt.menu_label())
                })
                .collect();
              let str_refs: Vec<&str> = type_strs.iter().map(|s| s.as_str()).collect();
              let dd_type = gtk::DropDown::from_strings(&str_refs);
              // Default selection to DecU32
              if let Some(idx) = all_types.iter().position(|vt| *vt == DEFAULT_TYPE) {
                dd_type.set_selected(idx as u32);
              }
              dd_type.set_hexpand(true);
              type_hbox.append(&dd_type);
              // Buttons
              let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
              btn_box.set_halign(gtk::Align::End);
              vbox.append(&btn_box);
              let cancel_btn = gtk::Button::with_label("Cancel");
              btn_box.append(&cancel_btn);
              let ok_btn = gtk::Button::with_label("OK");
              btn_box.append(&ok_btn);
              let err_lbl = gtk::Label::new(Some(""));
              err_lbl.set_halign(gtk::Align::Start);
              err_lbl.add_css_class("error");
              err_lbl.set_visible(false);
              vbox.append(&err_lbl);
              let dlg_c = dlg.clone();
              cancel_btn.connect_clicked(move |_| {
                dlg_c.close();
              });
              let dlg_c2 = dlg.clone();
              let rdc_ok = rdc_ir.clone();
              let rfc_ok = rfc_ir.clone();
              let off_entry_c = off_entry.clone();
              let dd_type_c = dd_type.clone();
              let all_types_c: Vec<ValueType> = all_types.to_vec();
              ok_btn.connect_clicked(move |_| {
                let text = off_entry_c.text().to_string();
                let Some(new_off) = parse_address(&text) else {
                  return;
                };
                let sel = dd_type_c.selected() as usize;
                let new_type = all_types_c.get(sel).copied().unwrap_or(DEFAULT_TYPE);
                // Check offset uniqueness
                {
                  let descs = rdc_ok.borrow();
                  if descs.iter().any(|d| d.offset == new_off) {
                    return; // duplicate offset, do nothing
                  }
                }
                // Find correct insertion position (sorted by offset)
                let insert_pos = {
                  let descs = rdc_ok.borrow();
                  descs.iter().position(|d| d.offset > new_off).unwrap_or(descs.len())
                };
                rdc_ok.borrow_mut().insert(insert_pos, RowDesc { offset: new_off, type_val: new_type });
                if let Some(ref f) = *rfc_ok.borrow() {
                  f();
                }
                dlg_c2.close();
              });
              let ok_c = ok_btn.clone();
              off_entry.connect_activate(move |_| {
                ok_c.emit_clicked();
              });
              // Live validation: disable OK if offset already exists
              {
                let ok_btn_v = ok_btn.clone();
                let err_v = err_lbl.clone();
                let rdc_v = rdc_ir.clone();
                let entry_v = off_entry.clone();
                off_entry.connect_changed(move |_| {
                  let text = entry_v.text().to_string();
                  match parse_address(&text) {
                    Some(off) => {
                      let descs = rdc_v.borrow();
                      if descs.iter().any(|d| d.offset == off) {
                        ok_btn_v.set_sensitive(false);
                        err_v.set_text("Offset already exists");
                        err_v.set_visible(true);
                      } else {
                        ok_btn_v.set_sensitive(true);
                        err_v.set_visible(false);
                      }
                    }
                    None => {
                      ok_btn_v.set_sensitive(false);
                      err_v.set_text("Invalid offset");
                      err_v.set_visible(true);
                    }
                  }
                });
                // Trigger initial validation for the default offset
                {
                  let text = off_entry.text().to_string();
                  if let Some(off) = parse_address(&text) {
                    let descs = rdc_ir.borrow();
                    if descs.iter().any(|d| d.offset == off) {
                      ok_btn.set_sensitive(false);
                      err_lbl.set_text("Offset already exists");
                      err_lbl.set_visible(true);
                    }
                  }
                }
              }
              dlg.present();
            });
            group.add_action(&act);
          }

          // Remove Row
          {
            let act = gtk::gio::SimpleAction::new("remove-row", None);
            let rdc_rr = row_descs_c.clone();
            let rfc_rr = rebuild_fn_c.clone();
            act.connect_activate(move |_, _| {
              let len = rdc_rr.borrow().len();
              if len > 1 {
                rdc_rr.borrow_mut().remove(ri);
                if let Some(ref f) = *rfc_rr.borrow() {
                  f();
                }
              }
            });
            group.add_action(&act);
          }

          // Edit Offset
          {
            let act = gtk::gio::SimpleAction::new("edit-offset", None);
            let rdc_eo = row_descs_c.clone();
            let cols_eo = cols_c.clone();
            let rfc_eo = rebuild_fn_c.clone();
            let win_eo = win.clone();
            act.connect_activate(move |_, _| {
              let current_offset = {
                let descs = rdc_eo.borrow();
                descs.get(ri).map(|d| d.offset).unwrap_or(0)
              };
              let dlg = gtk::Window::builder().title(&Strings::StructCmpCtxEditOffset.get()).transient_for(&win_eo).modal(true).default_width(250).build();
              let header = crate::ui::gtk::widgets::app_header();
              dlg.set_titlebar(Some(&header));
              let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
              vbox.set_margin_all(12);
              dlg.set_child(Some(&vbox));
              let entry = gtk::Entry::new();
              entry.set_text(&format!("0x{:04X}", current_offset));
              entry.set_width_chars(12);
              vbox.append(&entry);
              let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
              btn_box.set_halign(gtk::Align::End);
              vbox.append(&btn_box);
              let cancel_btn = gtk::Button::with_label("Cancel");
              btn_box.append(&cancel_btn);
              let ok_btn = gtk::Button::with_label("OK");
              btn_box.append(&ok_btn);
              let err_lbl = gtk::Label::new(Some(""));
              err_lbl.set_halign(gtk::Align::Start);
              err_lbl.add_css_class("error");
              err_lbl.set_visible(false);
              vbox.append(&err_lbl);
              let dlg_c = dlg.clone();
              cancel_btn.connect_clicked(move |_| {
                dlg_c.close();
              });
              let dlg_c2 = dlg.clone();
              let rdc_ok = rdc_eo.clone();
              let rfc_ok = rfc_eo.clone();
              let entry_c = entry.clone();
              ok_btn.connect_clicked(move |_| {
                let text = entry_c.text().to_string();
                if let Some(new_off) = parse_address(&text) {
                  if let Some(d) = rdc_ok.borrow_mut().get_mut(ri) {
                    d.offset = new_off;
                  }
                  if let Some(ref f) = *rfc_ok.borrow() {
                    f();
                  }
                }
                dlg_c2.close();
              });
              let ok_btn_for_activate = ok_btn.clone();
              entry.connect_activate(move |_| {
                ok_btn_for_activate.emit_clicked();
              });
              // Live validation: disable OK if offset conflicts with another row
              {
                let ok_btn_v = ok_btn.clone();
                let err_v = err_lbl.clone();
                let rdc_v = rdc_eo.clone();
                let entry_v = entry.clone();
                let my_idx = ri;
                entry.connect_changed(move |_| {
                  let text = entry_v.text().to_string();
                  match parse_address(&text) {
                    Some(off) => {
                      let descs = rdc_v.borrow();
                      if descs.iter().enumerate().any(|(i, d)| i != ri && d.offset == off) {
                        ok_btn_v.set_sensitive(false);
                        err_v.set_text("Offset already exists");
                        err_v.set_visible(true);
                      } else {
                        ok_btn_v.set_sensitive(true);
                        err_v.set_visible(false);
                      }
                    }
                    None => {
                      ok_btn_v.set_sensitive(false);
                      err_v.set_text("Invalid offset");
                      err_v.set_visible(true);
                    }
                  }
                });
                // Trigger initial validation for the current offset
                {
                  let text = entry.text().to_string();
                  if let Some(off) = parse_address(&text) {
                    let descs = rdc_eo.borrow();
                    if descs.iter().enumerate().any(|(i, d)| i != my_idx && d.offset == off) {
                      ok_btn.set_sensitive(false);
                      err_lbl.set_text("Offset already exists");
                      err_lbl.set_visible(true);
                    }
                  }
                }
              }
              dlg.present();
            });
            group.add_action(&act);
          }

          // Add to Scroll List
          {
            let act = gtk::gio::SimpleAction::new("add-to-scroll", None);
            let rdc_as = row_descs_c.clone();
            let cols_as = cols_c.clone();
            act.connect_activate(move |_, _| {
              let (addr, offset, typ) = {
                let descs = rdc_as.borrow();
                let cols = cols_as.borrow();
                let rd = match descs.get(ri) {
                  Some(d) => d.clone(),
                  None => return,
                };
                let addr = cols.first().map(|c| c.address).unwrap_or(0);
                (addr, rd.offset, rd.type_val)
              };
              let scroll_addr = addr.wrapping_add(offset);
              let scroll_entries = crate::ui::gtk::scroll::SCROLL_ENTRIES.lock().unwrap();
              if let Some(ref entries) = *scroll_entries {
                let entry = crate::ui::gtk::scroll::ScrollEntry {
                  address: Some(format!("{:#X}", scroll_addr)),
                  typ: black_box::VType::Bit32,
                  ..Default::default()
                };
                entries.write().push(entry);
              }
            });
            group.add_action(&act);
          }

          // Show in Hex Dump
          {
            let act = gtk::gio::SimpleAction::new("show-hex", None);
            let rdc_sh = row_descs_c.clone();
            let cols_sh = cols_c.clone();
            act.connect_activate(move |_, _| {
              let addr = {
                let descs = rdc_sh.borrow();
                let cols = cols_sh.borrow();
                let rd = match descs.get(ri) {
                  Some(d) => d.clone(),
                  None => return,
                };
                let base = cols.first().map(|c| c.address).unwrap_or(0);
                base.wrapping_add(rd.offset)
              };
              if let Some(sender) = crate::ui::gtk::scroll::JUMP_CHANNEL.lock().unwrap().as_ref() {
                let _ = sender.send((addr, "hex".to_string()));
              }
            });
            group.add_action(&act);
          }

          // Overwrite Row Values
          {
            let act = gtk::gio::SimpleAction::new("overwrite", None);
            let rdc_ov = row_descs_c.clone();
            let cols_ov = cols_c.clone();
            let aps_ov = aps_c.clone();
            act.connect_activate(move |_, _| {
              let (row_offset, row_type) = {
                let descs = rdc_ov.borrow();
                match descs.get(ri) {
                  Some(d) => (d.offset, d.type_val),
                  None => return,
                }
              };
              let cols = cols_ov.borrow();
              let bitness = aps_ov.read().bitness;
              for col in cols.iter() {
                if col.failed {
                  continue;
                }
                let off = row_offset as usize;
                let sz = row_type.stride_for_display();
                if off + sz > col.bytes.len() {
                  continue;
                }
                let val_bytes = &col.bytes[off..off + sz];
                let val_text = row_type.format_bytes(val_bytes, bitness);
                let Some(new_bytes) = row_type.parse_from_str(&val_text, bitness) else {
                  continue;
                };
                let addr = (col.address + row_offset) as usize;
                if let Some(ref h) = aps_ov.read().dbg_handle {
                  let original = aps_ov.read().d.as_ref().and_then(|d| d.read().read_mem(addr, new_bytes.len()).ok()).unwrap_or_default();
                  let _ = h.write_memory(addr, new_bytes.clone());
                  if let Some(ref d) = aps_ov.read().d {
                    d.write().add_memory_edit(black_box::MemoryEdit { address: addr, original_bytes: original, new_bytes: new_bytes.clone() });
                  }
                } else if let Some(ref d) = aps_ov.read().d {
                  let _ = d.write().write_bytes(addr, &new_bytes);
                }
              }
            });
            group.add_action(&act);
          }

          row_box.insert_action_group("scmpt", Some(&group));

          // Build menu model dynamically (with live previews, truncated)
          let popover = gtk::PopoverMenu::from_model(None::<&gio::Menu>);
          popover.set_parent(&row_box);

          let pop_c = popover.clone();
          let cols_gc = cols_c.clone();
          let rdc2 = row_descs_c.clone();
          let aps_gc = aps_c.clone();
          let right_click = gtk::GestureClick::new();
          right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
          right_click.connect_pressed(move |_g, _n, x, y| {
            let menu = gio::Menu::new();
            let bitness = aps_gc.read().bitness;
            let row_offset = {
              let descs = rdc2.borrow();
              descs.get(ri).map(|d| d.offset).unwrap_or(0)
            };

            for &cat in &[TypeCategory::Decimal, TypeCategory::Hex, TypeCategory::Float, TypeCategory::String] {
              let sub = gio::Menu::new();
              let types = ValueType::for_category(cat);
              for &vt in types {
                let preview = {
                  let cols = cols_gc.borrow();
                  let off = row_offset as usize;
                  let sz = vt.stride_for_display();
                  let mut text = String::new();
                  for col in cols.iter() {
                    if !col.failed && off + sz <= col.bytes.len() {
                      text = vt.format_bytes(&col.bytes[off..off + sz], bitness);
                      break;
                    } else if !col.failed && off < col.bytes.len() && vt.is_string() {
                      text = vt.format_bytes(&col.bytes[off..], bitness);
                      break;
                    }
                  }
                  if text.is_empty() { "--".to_string() } else { text }
                };
                let label = format!("{}: {}", vt.menu_label(), kutility::misc::truncate_preview(&preview, 20));
                sub.append(Some(&label), Some(&format!("scmpt.{}", vt.action_name())));
              }
              menu.append_submenu(Some(&cat_name(cat)), &sub);
            }

            // Pointer as top-level item
            let preview_ptr = {
              let cols = cols_gc.borrow();
              let off = row_offset as usize;
              let sz = ValueType::Pointer.stride_for_display();
              let mut text = String::new();
              for col in cols.iter() {
                if !col.failed && off + sz <= col.bytes.len() {
                  text = ValueType::Pointer.format_bytes(&col.bytes[off..off + sz], bitness);
                  break;
                }
              }
              if text.is_empty() { "--".to_string() } else { text }
            };
            let ptr_label = format!("Pointer: {}", kutility::misc::truncate_preview(&preview_ptr, 20));
            menu.append(Some(&ptr_label), Some(&format!("scmpt.{}", ValueType::Pointer.action_name())));

            // Separator + row actions
            menu.append(Some(&Strings::StructCmpCtxEditOffset.get()), Some("scmpt.edit-offset"));
            menu.append(Some(&Strings::StructCmpCtxCopyAddr.get()), Some("scmpt.copy-addr"));
            menu.append(Some(&Strings::StructCmpCtxInsertRow.get()), Some("scmpt.insert-row"));
            menu.append(Some(&Strings::StructCmpCtxRemoveRow.get()), Some("scmpt.remove-row"));
            menu.append(Some(&Strings::StructCmpCtxAddToScroll.get()), Some("scmpt.add-to-scroll"));
            menu.append(Some(&Strings::StructCmpCtxShowHex.get()), Some("scmpt.show-hex"));
            menu.append(Some(&Strings::StructCmpCtxOverwrite.get()), Some("scmpt.overwrite"));

            pop_c.set_menu_model(Some(&menu));
            pop_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            pop_c.popup();
          });
          row_box.add_controller(right_click);
        }

        row_box.append(&lbl_type);

        let mut row_cells: Vec<ValueCell> = Vec::new();
        for (pos, &ci) in order.iter().enumerate() {
          let (display, css_class) = format_cell(&cols, &order, desc, ci, bitness);

          let col_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);

          let is_first_in_group = pos == 0 || cols[order[pos - 1]].group != cols[ci].group;
          if is_first_in_group {
            let lbl_grp = gtk::Label::new(Some(""));
            lbl_grp.set_width_chars(3);
            lbl_grp.set_xalign(0.5);
            col_box.append(&lbl_grp);
          }

          let lbl = gtk::Label::new(Some(&display));
          lbl.set_xalign(0.0);
          lbl.set_width_chars(21);
          lbl.set_max_width_chars(21);
          lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
          if let Some(cls) = css_class {
            lbl.add_css_class(cls);
          }

          // Clickable for write-back
          {
            let gesture = gtk::GestureClick::new();
            let cols_c = columns.clone();
            let aps_gc = aps.clone();
            let row_descs_c = row_descs.clone();
            let lbl_c = lbl.clone();
            let ci_wb = ci;
            let ri_wb = row_idx;
            let order_c = order.clone();
            gesture.connect_released(move |_, _, _, _| {
              let (col_addr, row_type, row_offset) = {
                let guard = cols_c.borrow();
                let descs_guard = row_descs_c.borrow();
                let col = &guard[ci_wb];
                let rd = &descs_guard[ri_wb];
                (col.address, rd.type_val, rd.offset)
              };
              let off = row_offset as usize;
              let sz = row_type.stride_for_display();
              let current_val = {
                let guard = cols_c.borrow();
                let col = &guard[ci_wb];
                if off < col.bytes.len() {
                  let bitness = aps_gc.read().bitness;
                  let slice = if off + sz <= col.bytes.len() { &col.bytes[off..off + sz] } else { &col.bytes[off..] };
                  row_type.format_bytes(slice, bitness)
                } else {
                  "0".into()
                }
              };
              let popover = gtk::Popover::new();
              popover.set_parent(&lbl_c);
              let pbox = gtk::Box::new(gtk::Orientation::Horizontal, 4);
              popover.set_child(Some(&pbox));
              let entry = gtk::Entry::new();
              entry.set_text(&current_val);
              entry.set_width_chars(20);
              pbox.append(&entry);
              let write_btn = gtk::Button::with_label(&Strings::StructCmpWrite.get());
              write_btn.set_css_classes(&["flat"]);
              pbox.append(&write_btn);
              let popover_c = popover.clone();
              let cols_c2 = cols_c.clone();
              let aps_c2 = aps_gc.clone();
              let entry_c = entry.clone();
              let _order_wb = order_c.clone();
              write_btn.connect_clicked(move |_| {
                let text = entry_c.text().to_string();
                let Some(new_bytes) = row_type.parse_from_str(&text, aps_c2.read().bitness) else {
                  return;
                };
                let addr = (col_addr + row_offset) as usize;
                let n = new_bytes.len();
                let r = if let Some(ref h) = aps_c2.read().dbg_handle {
                  let original = aps_c2.read().d.as_ref().and_then(|d| d.read().read_mem(addr, n).ok()).unwrap_or_default();
                  let r = h.write_memory(addr, new_bytes.clone());
                  if r.is_ok() {
                    if let Some(ref d) = aps_c2.read().d {
                      d.write().add_memory_edit(black_box::MemoryEdit { address: addr, original_bytes: original, new_bytes });
                    }
                  }
                  r
                } else if let Some(ref d) = aps_c2.read().d {
                  d.write().write_bytes(addr, &new_bytes)
                } else {
                  return;
                };
                if r.is_ok() {
                  let _ = aps_c2.read().refresh.ch.0.send(());
                  let (a, bc) = {
                    let guard = cols_c2.borrow();
                    let col = &guard[ci_wb];
                    (col.address, col.byte_count)
                  };
                  let (tx, rx) = crossbeam::channel::bounded(1);
                  let tsk = aps_c2.read().tsk.ch.0.clone();
                  let _ = tsk.send(WorkerTask::FetchStructCompare(vec![(a, bc)], tx));
                  let cols_rc = cols_c2.clone();
                  kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
                    ChMsg::Data(Ok(data)) => {
                      if let Some(result) = data.into_iter().next() {
                        let mut guard = cols_rc.borrow_mut();
                        if let Some(col) = guard.get_mut(ci_wb) {
                          match result {
                            Ok(bytes) => {
                              col.bytes = bytes;
                              col.failed = false;
                            }
                            Err(_) => {
                              col.failed = true;
                            }
                          }
                        }
                      }
                      gtk::glib::ControlFlow::Break
                    }
                    ChMsg::Data(Err(_)) => gtk::glib::ControlFlow::Break,
                    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
                    ChMsg::Closed => gtk::glib::ControlFlow::Break,
                  });
                }
                popover_c.popdown();
              });
              {
                let wb = write_btn.clone();
                entry.connect_activate(move |_| {
                  wb.emit_clicked();
                });
              }
              popover.popup();
              entry.grab_focus();
            });
            lbl.add_controller(gesture);
          }

          row_cells.push(ValueCell {
            label: lbl.clone(),
            col_idx: order.iter().position(|&x| x == ci).unwrap_or(0),
            last_text: String::new(),
            last_css: None,
          });
          col_box.append(&lbl);
          row_box.append(&col_box);
        }

        all_cells.push(row_cells);
        listbox.append(&row_box);
      }
      *value_cells.borrow_mut() = all_cells;
      scroll.vadjustment().set_value(saved_pos);
    })
  };
  *rebuild_fn.borrow_mut() = Some(rebuild_listbox.clone());

  // ── Connections ──

  // Add address column
  {
    let columns = columns.clone();
    let entry_addr = entry_addr.clone();
    let _aps = aps.clone();
    let regenerate_rows = regenerate_rows.clone();
    let rebuild_listbox = rebuild_listbox.clone();
    let dd_group = dd_group.clone();
    let next_group_id = next_group_id.clone();
    btn_add.connect_clicked(move |_| {
      let text = entry_addr.text().to_string();
      let Some(addr) = parse_address(&text) else {
        return;
      };
      let byte_count = adj_bytes.value() as usize;
      let group = {
        let sel = dd_group.selected() as usize;
        let guard = columns.borrow();
        let groups = collect_groups(&guard);
        if sel < groups.len() {
          groups[sel]
        } else {
          let g = next_group_id.get();
          next_group_id.set(g + 1);
          g
        }
      };
      columns.borrow_mut().push(ColumnState { address: addr, byte_count, group, paused: false, bytes: Vec::new(), failed: false });
      entry_addr.set_text("");
      regenerate_rows();
      rebuild_listbox();
    });
  }

  // ── Live refresh timer ──
  let fetch_in_progress = Rc::new(Cell::new(false));
  let last_ref_hash = Rc::new(Cell::new(0u64));
  {
    let columns = columns.clone();
    let aps = aps.clone();
    let update_values = update_values.clone();
    let row_descs = row_descs.clone();
    let display_order = display_order.clone();
    let rebuild_listbox = rebuild_listbox.clone();
    let fetch_in_progress = fetch_in_progress.clone();
    let last_ref_hash = last_ref_hash.clone();

    let _id = gtk::glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
      let has_proc = aps.read().proc_info.as_ref().map(|p| p.id > 0).unwrap_or(false);
      if !has_proc {
        return gtk::glib::ControlFlow::Continue;
      }
      let has_unpaused = columns.borrow().iter().any(|c| !c.paused);
      if !has_unpaused {
        return gtk::glib::ControlFlow::Continue;
      }
      do_fetch(&columns, &row_descs, &display_order, &aps, &rebuild_listbox, update_values.clone(), &fetch_in_progress, &last_ref_hash);
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── Initial data fetch ──
  regenerate_rows();
  rebuild_listbox();
  do_fetch(&columns, &row_descs, &display_order, &aps, &rebuild_listbox, update_values.clone(), &fetch_in_progress, &last_ref_hash);

  win.present();
}
