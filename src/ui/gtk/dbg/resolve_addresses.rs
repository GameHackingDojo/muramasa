use crate::AppState;
use crate::ui::gtk::dbg::bp_toggle::BpToggle;
use crate::ui::gtk::dbg::context::context_values;
use crate::ui::gtk::dbg::disasm::{display_from, display_tokens_markup};
use crate::ui::gtk::dbg::utils::addr_color;
use super::value_type_picker::{TypePicker, TypePickerScope};
use crate::ui::gtk::dbg::write_value::write_typed_values_dialog;
use crate::ui::gtk::notify::notify;
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::Model;
use crate::ui::gtk::wins::set::{syntax_colors_if_changed, AddrDisplay, SyntaxColors};
use black_box::{Accessor, DisasmDisplay, DisassembledInstr, TypeCategory, ValueType, VType, WatchpointHit};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::{Arc, Mutex}, time::Duration};

const HIT_COL_WIDTH: i32 = 60;
const ADDRESS_COL_WIDTH: i32 = 190;
const VALUE_COL_WIDTH: i32 = 250;
const DEFAULT_VALUE_TYPE: ValueType = ValueType::DecU32;

mod ra_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::{Cell, RefCell};

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::ResolveAddressRowObject)]
  pub struct ResolveAddressRowObject {
    #[property(get, set)]
    pub hit_count: Cell<u64>,
    #[property(get, set)]
    pub address: RefCell<String>,
    #[property(get, set)]
    pub value: RefCell<String>,
    #[property(get, set)]
    pub raw_address: Cell<u64>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ResolveAddressRowObject {
    const NAME: &str = "DbgResolveAddressRowObject";
    type Type = super::ResolveAddressRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ResolveAddressRowObject {}
}

gtk::glib::wrapper! {
  pub struct ResolveAddressRowObject(ObjectSubclass<ra_row_obj::ResolveAddressRowObject>);
}

impl ResolveAddressRowObject {
  fn new(addr: u64, count: u64, address: &str, value: &str) -> Self {
    gtk::glib::Object::builder()
      .property("hit_count", count)
      .property("address", address)
      .property("value", value)
      .property("raw_address", addr)
      .build()
  }
}

#[derive(Clone)]
struct AddrRow {
  raw: u64,
  size: usize,
  obj: ResolveAddressRowObject,
}

impl AddrRow {
  fn new(obj: ResolveAddressRowObject, size: usize) -> Self {
    Self { raw: obj.raw_address(), size, obj }
  }
}

#[derive(Clone, Copy)]
enum CopyKind {
  Address,
  Value,
  Row,
}

fn tally_resolved(hits: &[WatchpointHit], refs: &[black_box::insn::MemRef]) -> Vec<(u64, u64, usize)> {
  let mut rows: Vec<(u64, u64, usize)> = Vec::new();
  let mut index: HashMap<u64, usize> = HashMap::new();
  for hit in hits {
    for (ri, mem) in refs.iter().enumerate() {
      let Some(addr) = mem.effective_address(&hit.registers) else { continue };
      match index.get(&addr) {
        Some(&i) => rows[i].1 += 1,
        None => {
          index.insert(addr, rows.len());
          rows.push((addr, 1, ri));
        }
      }
    }
  }
  rows
}

fn category_label(cat: TypeCategory) -> &'static str {
  match cat {
    TypeCategory::Decimal => "Dec",
    TypeCategory::Hex => "Hex",
    TypeCategory::Float => "Flt",
    TypeCategory::String => "Str",
  }
}

fn type_label(vt: ValueType) -> String {
  format!("{}: {}", category_label(vt.category()), vt.menu_label())
}

fn scroll_type(vt: ValueType, bitness: u32) -> VType {
  match vt {
    ValueType::DecU8 | ValueType::DecI8 | ValueType::Hex8 => VType::Bit8,
    ValueType::DecU16 | ValueType::DecI16 | ValueType::Hex16 => VType::Bit16,
    ValueType::DecU32 | ValueType::DecI32 | ValueType::Hex32 => VType::Bit32,
    ValueType::DecU64 | ValueType::DecI64 | ValueType::Hex64 => VType::Bit64,
    ValueType::DecU128 | ValueType::DecI128 | ValueType::Hex128 => VType::Bit128,
    ValueType::F32 => VType::Float32,
    ValueType::F64 => VType::Float64,
    ValueType::StrUtf8 | ValueType::StrUtf16 | ValueType::StrUtf16BE => VType::Str,
    ValueType::Pointer => if bitness == 32 { VType::Bit32 } else { VType::Bit64 },
  }
}

fn value_from_bytes(bytes: &[u8], vt: ValueType, bitness: u32) -> String {
  vt.format_bytes(bytes, bitness)
}

fn read_value(d: &Arc<RwLock<Accessor>>, addr: u64, vt: ValueType, bitness: u32) -> String {
  d.try_read()
    .and_then(|r| r.read_memory(addr as usize, vt.stride_for_display()).ok())
    .map(|bytes| value_from_bytes(&bytes, vt, bitness))
    .unwrap_or_else(|| "??".to_string())
}

pub(crate) fn memory_operand_count(d: &Arc<RwLock<Accessor>>, addr: u64) -> usize {
  let Some(r) = d.try_read() else { return 0 };
  let pid = r.pid().unwrap_or(0);
  let bitness = r.resolved_bitness_for(pid, addr).unwrap_or_else(|_| r.bitness().unwrap_or(64));
  let Some(instr) = r.disassemble(addr, 1).ok().and_then(|v| v.into_iter().next()) else { return 0 };
  black_box::insn::mem_refs(&instr.bytes, instr.address, bitness).len()
}

fn column_header(text: &str, width: i32, expand: bool) -> gtk::Label {
  let label = gtk::Label::new(Some(text));
  label.set_size_request(width, -1);
  label.set_xalign(0.5);
  label.set_hexpand(expand);
  label
}

fn row_widget(obj: &ResolveAddressRowObject, cols: &SyntaxColors) -> gtk::Widget {
  let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);

  let count_lbl = gtk::Label::new(None);
  count_lbl.set_widget_name("hit-count");
  count_lbl.set_size_request(HIT_COL_WIDTH, -1);
  count_lbl.set_xalign(0.5);
  count_lbl.set_hexpand(false);
  obj.bind_property("hit_count", &count_lbl, "label")
    .sync_create()
    .transform_to(|_, count: u64| Some(count.to_string()))
    .build();
  box_.append(&count_lbl);

  let addr_lbl = gtk::Label::new(None);
  addr_lbl.set_widget_name("resolve-address");
  addr_lbl.set_size_request(ADDRESS_COL_WIDTH, -1);
  addr_lbl.set_xalign(0.5);
  addr_lbl.set_hexpand(false);
  addr_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
  addr_lbl.add_css_class("dbg-mono");
  let addr_cols = cols.clone();
  addr_lbl.set_markup(&addr_color(&obj.address(), &addr_cols));
  let addr_lbl_c = addr_lbl.clone();
  let addr_cols_c = addr_cols.clone();
  obj.connect_notify_local(Some("address"), move |obj, _| {
    addr_lbl_c.set_markup(&addr_color(&obj.address(), &addr_cols_c));
  });
  box_.append(&addr_lbl);

  let value_lbl = gtk::Label::new(None);
  value_lbl.set_widget_name("resolve-value");
  value_lbl.set_size_request(VALUE_COL_WIDTH, -1);
  value_lbl.set_xalign(0.5);
  value_lbl.set_hexpand(true);
  value_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
  value_lbl.add_css_class("dbg-mono");
  obj.bind_property("value", &value_lbl, "label").sync_create().build();
  box_.append(&value_lbl);

  box_.upcast::<gtk::Widget>()
}

fn row_address(display: &DisasmDisplay, addr: u64) -> String { display.resolve(addr) }

fn build_rows(d: &Arc<RwLock<Accessor>>, display: &DisasmDisplay, hits: &[WatchpointHit], refs: &[black_box::insn::MemRef], vt: ValueType, bitness: u32) -> Vec<AddrRow> {
  tally_resolved(hits, refs)
    .into_iter()
    .map(|(addr, count, ri)| {
      let size = refs[ri].size.max(1) as usize;
      let value = read_value(d, addr, vt, bitness);
      let obj = ResolveAddressRowObject::new(addr, count, &row_address(display, addr), &value);
      AddrRow::new(obj, size)
    })
    .collect()
}

fn instruction_markup(display: &DisasmDisplay, instr: Option<&DisassembledInstr>, cols: &SyntaxColors) -> String {
  let Some(i) = instr else { return "Instruction unavailable".into() };
  let tokens = display.format_tokens(&i.tokens);
  format!("{}  {}", addr_color(&display.resolve(i.address), cols), display_tokens_markup(&tokens, cols))
}

fn copy_lines(rows: &[(u64, u64, String, String)], kind: CopyKind) -> String {
  rows.iter()
    .map(|&(_, count, ref addr, ref value)| match kind {
      CopyKind::Address => addr.clone(),
      CopyKind::Value => value.clone(),
      CopyKind::Row => format!("{}\t{}\t{}", count, addr, value),
    })
    .collect::<Vec<_>>()
    .join("\n")
}

fn row_draft(row: &AddrRow, vt: ValueType, bitness: u32) -> crate::ui::gtk::scroll::EntryDraft {
  crate::ui::gtk::scroll::EntryDraft {
    name: row.obj.address(),
    typ: scroll_type(vt, bitness),
    address: Some(format!("{:#X}", row.raw)),
    value: Some(row.obj.value()),
    pointer: vt == ValueType::Pointer,
    offsets: Vec::new(),
  }
}

fn add_rows_to_scroll(win: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, rows: &[AddrRow], vt: ValueType) {
  let bitness = aps.read().bitness;
  let mut added = 0;
  let mut error = None;
  for row in rows {
    let draft = row_draft(row, vt, bitness);
    match crate::ui::gtk::scroll::add_entry(draft) {
      Ok(()) => added += 1,
      Err(e) => {
        error = Some(e);
        break;
      }
    }
  }
  let body = match error {
    Some(e) => format!("Added {added} row(s) to the scroll list; {e}"),
    None => format!("Added {added} row(s) to the scroll list."),
  };
  notify(win, aps, kutility::UIMessage::new("Resolve Addresses", body));
}

fn rows_for_indices(indices: Vec<usize>, model: &Model, registry: &Mutex<HashMap<u64, AddrRow>>) -> Vec<AddrRow> {
  let reg = registry.lock().unwrap();
  let mut rows = Vec::new();
  for i in indices {
    let Some(obj) = model.item(i as u32) else { continue };
    let Some(row) = obj.downcast_ref::<ResolveAddressRowObject>() else { continue };
    if let Some(r) = reg.get(&row.raw_address()) {
      rows.push(r.clone());
    }
  }
  rows
}

pub fn show_window(bp_id: u64, instr_addr: u64, d: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  crate::sync_breakpoint_cache(aps);
  let Some(bp) = d.read().breakpoints().iter().find(|b| b.id == bp_id).cloned() else { return };

  let (instr, bitness) = {
    let r = d.read();
    let pid = r.pid().unwrap_or(0);
    let bitness = r.resolved_bitness_for(pid, instr_addr).unwrap_or_else(|_| r.bitness().unwrap_or(64));
    (r.disassemble(instr_addr, 1).ok().and_then(|v| v.into_iter().next()), bitness)
  };
  let refs = instr.as_ref().map(|i| black_box::insn::mem_refs(&i.bytes, i.address, bitness)).unwrap_or_default();
  let display = display_from(&aps.read());
  let initial_vt = DEFAULT_VALUE_TYPE;
  let vt_state: Rc<RefCell<ValueType>> = Rc::new(RefCell::new(initial_vt));
  let display_cell: Rc<RefCell<DisasmDisplay>> = Rc::new(RefCell::new(display.clone()));

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mw)
    .modal(false)
    .default_width(760)
    .default_height(420)
    .title(format!("Resolve Addresses — BP {} @ {:#X}", bp_id, instr_addr))
    .build();

  let title_lbl = gtk::Label::new(Some(&format!("Resolve Addresses — {}", display.resolve(instr_addr))));
  let header = crate::ui::gtk::widgets::app_header_with_title(&title_lbl);
  win.set_titlebar(Some(&header));

  let bp_toggle = BpToggle::new();
  let toggle_btn = gtk::ToggleButton::new();
  toggle_btn.set_active(bp.enabled);
  BpToggle::style(&toggle_btn, bp.enabled);
  header.pack_start(&toggle_btn);

  let type_picker = TypePicker::new(TypePickerScope::All, initial_vt);
  type_picker.root().set_tooltip_text(Some(&Strings::RaTipValueType.get()));
  type_picker.root().set_hexpand(true);
  header.pack_start(type_picker.root());

  let consts = crate::CONSTS.clone();
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  let cols: Rc<RefCell<SyntaxColors>> = Rc::new(RefCell::new(aps.read().set.syntax_colors.clone()));
  let instr_lbl = gtk::Label::new(None);
  instr_lbl.set_xalign(0.0);
  instr_lbl.add_css_class("dbg-mono");
  instr_lbl.set_markup(&instruction_markup(&display_cell.borrow(), instr.as_ref(), &cols.borrow()));
  vbox.append(&instr_lbl);

  let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  hdr.add_css_class("dbg-mono");
  hdr.append(&column_header("Hit", HIT_COL_WIDTH, false));
  hdr.append(&column_header("Address", ADDRESS_COL_WIDTH, false));
  hdr.append(&column_header("Value", VALUE_COL_WIDTH, true));
  vbox.append(&hdr);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_overlay_scrolling(true);
  scrolled.set_vexpand(true);
  scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);

  let model = Model::new();
  let registry: Arc<Mutex<HashMap<u64, AddrRow>>> = Arc::new(Mutex::new(HashMap::new()));
  let listbox = gtk::ListBox::new();
  listbox.set_activate_on_single_click(false);
  listbox.set_selection_mode(gtk::SelectionMode::Multiple);
  listbox.set_hexpand(true);

  let cols_bind = cols.clone();
  listbox.bind_model(Some(&model), move |item| {
    let Some(obj) = item.downcast_ref::<ResolveAddressRowObject>() else {
      return gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast::<gtk::Widget>();
    };
    row_widget(obj, &cols_bind.borrow())
  });

  let list_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
  list_holder.append(&listbox);
  scrolled.set_child(Some(&list_holder));
  vbox.append(&scrolled);

  let refresh_values: Rc<dyn Fn()> = {
    let d_r = d.clone();
    let aps_r = aps.clone();
    let vt_r = vt_state.clone();
    let registry_r = registry.clone();
    Rc::new(move || {
      let vt = *vt_r.borrow();
      let snapshot: Vec<AddrRow> = registry_r.lock().unwrap().values().cloned().collect();
      for row in snapshot {
        let value = read_value(&d_r, row.raw, vt, aps_r.read().bitness);
        if row.obj.value() != value {
          row.obj.set_value(value.as_str());
        }
      }
    })
  };

  let refresh_addresses: Rc<dyn Fn()> = {
    let instr_r = instr.clone();
    let display_r = display_cell.clone();
    let cols_r = cols.clone();
    let registry_r = registry.clone();
    let instr_lbl_r = instr_lbl.clone();
    Rc::new(move || {
      let dsp = display_r.borrow();
      instr_lbl_r.set_markup(&instruction_markup(&dsp, instr_r.as_ref(), &cols_r.borrow()));
      let reg = registry_r.lock().unwrap();
      for row in reg.values() {
        let addr = dsp.resolve(row.raw);
        if row.obj.address() != addr {
          row.obj.set_address(addr.as_str());
        }
      }
    })
  };

  let apply_type: Rc<dyn Fn(ValueType)> = {
    let vt_a = vt_state.clone();
    let refresh_a = refresh_values.clone();
    Rc::new(move |vt| {
      *vt_a.borrow_mut() = vt;
      refresh_a();
    })
  };

  type_picker.connect_changed({
    let apply = apply_type.clone();
    move |vt| apply(vt)
  });

  if refs.is_empty() {
    let msg = gtk::Label::new(Some("Selected instruction has no memory operand"));
    msg.set_margin_all(8);
    list_holder.append(&msg);
  } else {
    let init_rows = build_rows(d, &display_cell.borrow(), &bp.hits, &refs, initial_vt, bitness);
    {
      let mut reg = registry.lock().unwrap();
      for row in &init_rows {
        reg.insert(row.raw, row.clone());
      }
    }
    for row in &init_rows {
      model.add_bot(&row.obj);
    }
  }

  let target_rows: Rc<dyn Fn(Option<i32>) -> Vec<AddrRow>> = {
    let lb_t = listbox.clone();
    let model_t = model.clone();
    let registry_t = registry.clone();
    Rc::new(move |clicked| {
      let selected: Vec<usize> = lb_t.selected_rows().iter().map(|r| r.index() as usize).collect();
      let indices = match clicked {
        Some(c) if c >= 0 => {
          let c = c as usize;
          if selected.contains(&c) && !selected.is_empty() {
            context_values(selected, None)
          } else {
            context_values(Vec::new(), Some(c))
          }
        }
        _ => context_values(selected, None),
      };
      rows_for_indices(indices, &model_t, &registry_t)
    })
  };

  let action_group = gtk::gio::SimpleActionGroup::new();
  for &vt in ValueType::all() {
    let act = gtk::gio::SimpleAction::new(vt.action_name(), None);
    let apply = apply_type.clone();
    let picker = type_picker.clone();
    act.connect_activate(move |_, _| {
      picker.set_value_type(vt);
      apply(vt);
    });
    action_group.add_action(&act);
  }

  let clicked: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));

  let add_act = gtk::gio::SimpleAction::new("add-to-scroll", None);
  {
    let target = target_rows.clone();
    let clicked_a = clicked.clone();
    let aps_a = aps.clone();
    let win_a = win.clone();
    let vt_a = vt_state.clone();
    add_act.connect_activate(move |_, _| {
      let rows = target(*clicked_a.borrow());
      add_rows_to_scroll(&win_a, &aps_a, &rows, *vt_a.borrow());
    });
  }
  action_group.add_action(&add_act);

  for (action, kind) in [("copy-address", CopyKind::Address), ("copy-value", CopyKind::Value), ("copy-row", CopyKind::Row)] {
    let act = gtk::gio::SimpleAction::new(action, None);
    let target = target_rows.clone();
    let clicked_c = clicked.clone();
    act.connect_activate(move |_, _| {
      let rows = target(*clicked_c.borrow());
      let tuples: Vec<(u64, u64, String, String)> = rows.iter().map(|r| (r.raw, r.obj.hit_count(), r.obj.address(), r.obj.value())).collect();
      let text = copy_lines(&tuples, kind);
      if !text.is_empty() {
        kutility::gtk::GTKutility::copy_text(&text);
      }
    });
    action_group.add_action(&act);
  }

  let set_act = gtk::gio::SimpleAction::new("set-value", None);
  {
    let target = target_rows.clone();
    let clicked_s = clicked.clone();
    let d_s = d.clone();
    let aps_s = aps.clone();
    let win_s = win.clone();
    let vt_s = vt_state.clone();
    set_act.connect_activate(move |_, _| {
      let rows = target(*clicked_s.borrow());
      let addresses: Vec<u64> = rows.iter().map(|r| r.raw).collect();
      write_typed_values_dialog(&d_s, &addresses, *vt_s.borrow(), &win_s, &aps_s);
    });
  }
  action_group.add_action(&set_act);

  let menu_model = gtk::gio::Menu::new();
  let type_menu = gtk::gio::Menu::new();
  for &cat in &[TypeCategory::Decimal, TypeCategory::Hex, TypeCategory::Float, TypeCategory::String] {
    let sub = gtk::gio::Menu::new();
    for &vt in ValueType::for_category(cat) {
      sub.append(Some(&type_label(vt)), Some(&format!("ra.{}", vt.action_name())));
    }
    type_menu.append_submenu(Some(category_label(cat)), &sub);
  }
  type_menu.append(Some(&type_label(ValueType::Pointer)), Some(&format!("ra.{}", ValueType::Pointer.action_name())));
  menu_model.append_submenu(Some(&Strings::RaCtxValueType.get()), &type_menu);
  menu_model.append(Some(&Strings::RaCtxAddToScroll.get()), Some("ra.add-to-scroll"));
  menu_model.append(Some(&Strings::RaCtxCopyAddress.get()), Some("ra.copy-address"));
  menu_model.append(Some(&Strings::RaCtxCopyValue.get()), Some("ra.copy-value"));
  menu_model.append(Some(&Strings::RaCtxCopyRow.get()), Some("ra.copy-row"));
  menu_model.append(Some(&Strings::RaCtxSetValue.get()), Some("ra.set-value"));

  let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
  popover.insert_action_group("ra", Some(&action_group));
  popover.set_parent(&listbox);

  let clicked_g = clicked.clone();
  let pop_g = popover.clone();
  let lb_g = listbox.clone();
  let right_click = gtk::GestureClick::new();
  right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
  right_click.connect_pressed(move |_, _, x, y| {
    if let Some(row) = lb_g.row_at_y(y as i32) {
      *clicked_g.borrow_mut() = Some(row.index());
      pop_g.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
      pop_g.popup();
    }
  });
  listbox.add_controller(right_click);

  let activate_model = model.clone();
  let activate_registry = registry.clone();
  let activate_aps = aps.clone();
  let activate_win = win.clone();
  let activate_vt = vt_state.clone();
  listbox.connect_row_activated(move |_, row| {
    let rows = rows_for_indices(vec![row.index() as usize], &activate_model, &activate_registry);
    add_rows_to_scroll(&activate_win, &activate_aps, &rows, *activate_vt.borrow());
  });

  let bp_t_state = bp_toggle.clone();

  let d_t = d.clone();
  let aps_t = aps.clone();
  let model_t = model.clone();
  let cols_t = cols.clone();
  let registry_t = registry.clone();
  let toggle_t = toggle_btn.clone();
  let toggle_state_t = bp_t_state.clone();
  let display_t = display_cell.clone();
  let refresh_values_t = refresh_values.clone();
  let refresh_addresses_t = refresh_addresses.clone();
  let vt_state_t = vt_state.clone();
  let refs_t = refs.clone();
  let _timer = gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
    let fresh_colors = {
      let cols = cols_t.borrow();
      syntax_colors_if_changed(&aps_t, &cols)
    };
    if let Some(fresh) = fresh_colors {
      *cols_t.borrow_mut() = fresh.clone();
      let objs: Vec<gtk::glib::Object> = {
        let reg = registry_t.lock().unwrap();
        reg.values().map(|r| r.obj.clone().upcast::<gtk::glib::Object>()).collect()
      };
      model_t.replace_all(&objs);
      refresh_addresses_t();
    }

    let fresh_display = display_from(&aps_t.read());
    let display_changed = {
      let old = display_t.borrow();
      old.mode != fresh_display.mode
        || old.fallback != fresh_display.fallback
        || old.modules != fresh_display.modules
        || old.symbols != fresh_display.symbols
        || old.anchor_symbols != fresh_display.anchor_symbols
    };
    if display_changed {
      *display_t.borrow_mut() = fresh_display;
      refresh_addresses_t();
    }

    let bp_state = crate::cached_bp_state(&aps_t, bp_id);
    match bp_state {
      crate::CachedBpState::Enabled => {}
      crate::CachedBpState::Unreadable => {
        crate::log!("[bp] toggle bp={} cache unreadable; keeping toggle as-is", bp_id);
      }
      state => {
        if toggle_state_t.pending() {
          crate::log!("[bp] toggle bp={} pending; skipping cache-driven reset", bp_id);
        } else if toggle_t.is_active() {
          crate::log!("[bp] toggle bp={} cache {:?}; syncing toggle off", bp_id, state);
          toggle_state_t.set_active(&toggle_t, false);
        }
        return gtk::glib::ControlFlow::Continue;
      }
    }
    let Some(bp) = d_t.try_read().and_then(|r| r.breakpoints().iter().find(|b| b.id == bp_id).cloned()) else {
      crate::log!("[resolve-addresses] bp={} cache unavailable; skipping tick", bp_id);
      return gtk::glib::ControlFlow::Continue;
    };

    let bitness = aps_t.read().bitness;
    let vt = {
      let r = d_t.read();
      let pid = r.pid().unwrap_or(0);
      r.resolved_bitness_for(pid, instr_addr).unwrap_or(bitness)
    };
    let tallies = tally_resolved(&bp.hits, &refs_t);
    let mut pending: Vec<(u64, u64, usize)> = Vec::new();
    {
      let reg = registry_t.lock().unwrap();
      for &(addr, count, ri) in &tallies {
        if let Some(row) = reg.get(&addr) {
          if row.obj.hit_count() != count {
            row.obj.set_hit_count(count);
          }
        } else {
          pending.push((addr, count, ri));
        }
      }
    }

    if !pending.is_empty() {
      let fresh: Vec<AddrRow> = {
        let dsp = display_t.borrow();
        pending
          .iter()
          .map(|&(addr, count, ri)| {
            let size = refs_t[ri].size.max(1) as usize;
            let value = read_value(&d_t, addr, *vt_state_t.borrow(), vt);
            let obj = ResolveAddressRowObject::new(addr, count, &row_address(&dsp, addr), &value);
            AddrRow::new(obj, size)
          })
          .collect()
      };
      {
        let mut reg = registry_t.lock().unwrap();
        for row in &fresh {
          reg.insert(row.raw, row.clone());
        }
      }
      for row in &fresh {
        model_t.add_bot(&row.obj);
      }
      crate::log!("[resolve-addresses] bp={} new resolved addresses: {}", bp_id, fresh.len());
    }

    refresh_values_t();
    gtk::glib::ControlFlow::Continue
  });
  std::mem::forget(_timer);

  let tsk_s = aps.read().tsk.ch.0.clone();
  bp_toggle.connect(&toggle_btn, tsk_s.clone(), bp_id);

  let close_tsk = tsk_s;
  win.connect_close_request(move |_| {
    let _ = close_tsk.send(crate::WorkerTask::RemoveBp(bp_id, None));
    gtk::glib::Propagation::Proceed
  });

  win.present();
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;
  use black_box::insn::mem_refs;

  fn hit(ebp: u64, eax: u64) -> WatchpointHit {
    let mut regs = black_box::Registers::default();
    regs.rbp = ebp;
    regs.rax = eax;
    WatchpointHit { rip: 0x1000, registers: regs, fpu: None, code_bytes: Vec::new(), code_before: Vec::new(), timestamp: std::time::Instant::now() }
  }

  #[test]
  fn row_widget_builds_address_label_without_a_markup_property() {
    run_gtk(|| {
      let obj = ResolveAddressRowObject::new(0x1000, 1, "module+0x10", "7");
      let widget = row_widget(&obj, &SyntaxColors::default());
      let mut child = widget.first_child();
      let mut aligns = Vec::new();
      while let Some(w) = child {
        child = w.next_sibling();
        if let Ok(label) = w.downcast::<gtk::Label>() {
          aligns.push(label.xalign());
        }
      }
      assert_eq!(aligns.len(), 3);
      assert!(aligns.iter().all(|&x| (x - 0.5).abs() < f32::EPSILON));
      obj.set_address("module+0x20");
    });
  }

  #[test]
  fn row_address_follows_the_configured_address_display_mode() {
    let modules = vec![("game.exe".to_string(), 0x400_000u64, 0x10_000usize)];
    let raw = DisasmDisplay { mode: AddrDisplay::Raw, fallback: AddrDisplay::Raw, modules: modules.clone(), symbols: Vec::new(), anchor_symbols: Vec::new() };
    let module = DisasmDisplay { mode: AddrDisplay::Module, fallback: AddrDisplay::Raw, modules, symbols: Vec::new(), anchor_symbols: Vec::new() };
    assert_eq!(row_address(&raw, 0x401_000), "0x401000");
    assert_eq!(row_address(&module, 0x401_000), "game.exe+0x1000");
  }

  #[test]
  fn column_headers_are_centered_on_their_fixed_columns() {
    run_gtk(|| {
      let hit = column_header("Hit", HIT_COL_WIDTH, false);
      let addr = column_header("Address", ADDRESS_COL_WIDTH, false);
      let value = column_header("Value", VALUE_COL_WIDTH, true);
      assert!((hit.xalign() - 0.5).abs() < f32::EPSILON);
      assert!((addr.xalign() - 0.5).abs() < f32::EPSILON);
      assert!((value.xalign() - 0.5).abs() < f32::EPSILON);
      assert_eq!(hit.width_request(), HIT_COL_WIDTH);
      assert_eq!(addr.width_request(), ADDRESS_COL_WIDTH);
      assert_eq!(value.width_request(), VALUE_COL_WIDTH);
    });
  }

  #[test]
  fn groups_hits_by_resolved_address_in_first_appearance_order() {
    let refs = mem_refs(&[0x89, 0x45, 0xE8], 0x1000, 32);
    assert_eq!(refs.len(), 1);
    let hits = vec![hit(0x2000, 0), hit(0x2000, 0), hit(0x3000, 0), hit(0x2000, 0)];
    assert_eq!(tally_resolved(&hits, &refs), vec![(0x1FE8, 3, 0), (0x2FE8, 1, 0)]);
  }

  #[test]
  fn handles_base_index_scale_and_displacement() {
    let refs = mem_refs(&[0x89, 0x44, 0x85, 0xF8], 0x1000, 32);
    assert_eq!(refs.len(), 1);
    assert_eq!(tally_resolved(&[hit(0x5000, 0x10)], &refs), vec![(0x5038, 1, 0)]);
  }

  #[test]
  fn sample_instructions_have_memory_operands_only_when_bracketed() {
    let instructions: [(&[u8], usize); 5] = [
      (&[0xA1, 0x00, 0xB6, 0xA2, 0x00], 1),
      (&[0x8B, 0x40, 0x0C], 1),
      (&[0x85, 0xC0], 0),
      (&[0x74, 0x78], 0),
      (&[0x8B, 0x58, 0x38], 1),
    ];
    let mut addr = 0x50AC40u64;
    for (bytes, expected) in instructions {
      assert_eq!(mem_refs(bytes, addr, 32).len(), expected, "at {:#X}", addr);
      addr += bytes.len() as u64;
    }
  }

  #[test]
  fn value_type_choice_is_global_and_does_not_resolve_values_as_addresses() {
    let bytes = 0x401000u32.to_le_bytes();
    assert_eq!(value_from_bytes(&bytes, ValueType::Hex32, 64), "0x00401000");
    assert_eq!(value_from_bytes(&bytes, ValueType::DecU32, 64), "4198400");
    let pointer_bytes = 0x401000u64.to_le_bytes();
    assert_eq!(value_from_bytes(&pointer_bytes, ValueType::Pointer, 32), "0x00401000");
    assert_eq!(value_from_bytes(&pointer_bytes, ValueType::Pointer, 64), "0x0000000000401000");
    assert_eq!(type_label(ValueType::Hex32), "Hex: 32-bit");
  }

  #[test]
  fn value_type_defaults_to_dec_u32_and_scroll_type_mapping_is_shared() {
    assert_eq!(DEFAULT_VALUE_TYPE, ValueType::DecU32);
    assert_eq!(scroll_type(ValueType::DecI64, 64), VType::Bit64);
    assert_eq!(scroll_type(ValueType::F32, 64), VType::Float32);
    assert_eq!(scroll_type(ValueType::StrUtf16BE, 64), VType::Str);
    assert_eq!(scroll_type(ValueType::Pointer, 32), VType::Bit32);
    assert_eq!(scroll_type(ValueType::Pointer, 64), VType::Bit64);
  }

  #[test]
  fn copy_lines_follow_the_selected_column() {
    let rows = vec![
      (0x1000u64, 3u64, "module+0x10".to_string(), "7".to_string()),
      (0x2000u64, 1u64, "0x2000".to_string(), "0x00000008".to_string()),
    ];
    assert_eq!(copy_lines(&rows, CopyKind::Address), "module+0x10\n0x2000");
    assert_eq!(copy_lines(&rows, CopyKind::Value), "7\n0x00000008");
    assert_eq!(copy_lines(&rows, CopyKind::Row), "3\tmodule+0x10\t7\n1\t0x2000\t0x00000008");
  }

  #[test]
  fn typed_value_parse_is_shared_for_every_selected_address() {
    let bytes = ValueType::Hex32.parse_from_str("0x401000", 64).unwrap();
    assert_eq!(bytes.len(), 4);
    assert_eq!(ValueType::Hex32.format_bytes(&bytes, 64), "0x00401000");
    assert_eq!(ValueType::Pointer.parse_from_str("0x401000", 32).unwrap().len(), 4);
    assert_eq!(ValueType::Pointer.parse_from_str("0x401000", 64).unwrap().len(), 8);
    assert!(ValueType::DecU8.parse_from_str("300", 64).is_none());
  }
}
