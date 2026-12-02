use crate::ui::gtk::dbg::disasm::display_tokens_markup;
use crate::ui::gtk::dbg::registers::{build_regs_panel_core, connect_inspector_controls, populate_gp, populate_more, RegInspectorControls, RegsPanelWidgets, update_inspector};
use crate::ui::gtk::dbg::utils::{addr_color, pango_escape};
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::Model;
use crate::ui::gtk::widgets::lb::selection::{ListSelection, ListSetup, SelectMode};
use crate::ui::gtk::wins::set::{AddrDisplay, SyntaxColors};
use black_box::trace::{build_trace_tree, TraceEntry, TraceNode};
use black_box::{detect_cpu_features, Registers};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt::Write as FmtWrite;
use std::rc::Rc;

fn indent_for_depth(depth: i32) -> String {
  "  ".repeat(depth.max(0) as usize)
}

fn collect_collapsible(nodes: &[TraceNode], out: &mut HashSet<usize>) {
  for node in nodes {
    if !node.children.is_empty() {
      out.insert(node.entry_index);
    }
    collect_collapsible(&node.children, out);
  }
}

fn collect_visible(nodes: &[TraceNode], collapsed: &HashSet<usize>, out: &mut HashSet<usize>) {
  for node in nodes {
    out.insert(node.entry_index);
    if collapsed.contains(&node.entry_index) {
      continue;
    }
    collect_visible(&node.children, collapsed, out);
  }
}

fn collect_depths(nodes: &[TraceNode], depth: i32, out: &mut Vec<(usize, i32)>) {
  for node in nodes {
    out.push((node.entry_index, depth));
    collect_depths(&node.children, depth + 1, out);
  }
}

fn block_prefix(depth: i32, collapsible: bool) -> String {
  let depth = depth.max(0);
  if collapsible {
    format!("{}->", indent_for_depth(depth))
  } else if depth == 0 {
    String::new()
  } else {
    format!("{} ", indent_for_depth(depth))
  }
}

fn gutter_markup(depth: i32, collapsible: bool) -> String {
  pango_escape(&block_prefix(depth, collapsible))
}

fn tag_markup(tag: &str, cols: &SyntaxColors) -> String {
  if tag.is_empty() {
    String::new()
  } else {
    let color = if tag.starts_with("FAULT") { cols.hex_cell_changed.as_str() } else { cols.number.as_str() };
    format!("<span foreground=\"{}\">{} </span>", color, pango_escape(tag))
  }
}


pub fn trace_title(label: Option<&str>, addr_str: Option<&str>, suffix: &str) -> String {
  let mut parts = vec![Strings::TraceTitle.get()];
  if let Some(label) = label.filter(|s| !s.is_empty()) {
    parts.push(label.to_string());
  }
  if let Some(addr) = addr_str {
    parts.push(addr.to_string());
  }
  parts.push(suffix.to_string());
  parts.join(" — ")
}

fn entry_markup(
  entry: &TraceEntry,
  cols: &SyntaxColors,
  modules: &[(String, u64, usize)],
  symbols: &[(String, u64)],
  anchor_symbols: &[(String, u64)],
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
) -> (String, String, String, String) {
  let display = black_box::DisasmDisplay {
    mode: addr_display,
    fallback,
    modules: modules.to_vec(),
    symbols: symbols.to_vec(),
    anchor_symbols: anchor_symbols.to_vec(),
  };

  let bytes_text = entry.bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ");
  let bytes_markup = format!("<span foreground=\"{}\">{}</span>", cols.hex_cell, pango_escape(&format!("{:<48}", bytes_text)));

  let addr_str = display.resolve(entry.address);
  let addr_markup = addr_color(&format!("{:<20}", addr_str), cols);

  let disasm_markup = display_tokens_markup(&display.format_tokens(&entry.tokens), cols);

  let deref_markup = if entry.dereferenced.is_empty() {
    String::new()
  } else {
    let parts: Vec<String> = entry.dereferenced.iter().map(|d| {
      let addr_str = display.resolve(d.resolved_address);
      format!("{} = [{}] = {}", pango_escape(&d.operand_text), pango_escape(&addr_str), pango_escape(&d.value_text))
    }).collect();
    let raw = parts.join("; ");
    format!("<span foreground=\"{}\">  → {}</span>", cols.label, raw)
  };
  (addr_markup, disasm_markup, bytes_markup, deref_markup)
}

mod trace_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::{Cell, RefCell};

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::TraceRowObject)]
  pub struct TraceRowObject {
    #[property(get, set)]
    row_index: Cell<u64>,
    #[property(get, set)]
    address: Cell<u64>,
    #[property(get, set)]
    addr_text: RefCell<String>,
    #[property(get, set)]
    disasm_markup: RefCell<String>,
    #[property(get, set)]
    bytes_markup: RefCell<String>,
    #[property(get, set)]
    deref_markup: RefCell<String>,
    #[property(get, set)]
    depth: Cell<i32>,
    #[property(get, set)]
    tree_depth: Cell<i32>,
    #[property(get, set)]
    kind_tag: RefCell<String>,
    #[property(get, set)]
    collapsible: Cell<bool>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for TraceRowObject {
    const NAME: &str = "DbgTraceRowObject";
    type Type = super::TraceRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for TraceRowObject {}
}

gtk::glib::wrapper! {
  pub struct TraceRowObject(ObjectSubclass<trace_row_obj::TraceRowObject>);
}

impl TraceRowObject {
  fn new(
    entry_index: usize,
    entry: &TraceEntry,
    cols: &SyntaxColors,
    modules: &[(String, u64, usize)],
    symbols: &[(String, u64)],
    anchor_symbols: &[(String, u64)],
    addr_display: AddrDisplay,
    fallback: AddrDisplay,
  ) -> Self {
    let kind_tag = match &entry.kind {
      black_box::trace::TraceEntryKind::Call { .. } => "CALL".to_string(),
      black_box::trace::TraceEntryKind::Ret { .. } => "RET".to_string(),
      black_box::trace::TraceEntryKind::Syscall { .. } => "SYSCALL".to_string(),
      black_box::trace::TraceEntryKind::Rep { iteration_count } => format!("REP x{}", iteration_count),
      black_box::trace::TraceEntryKind::ConditionalBranch { taken } => {
        if *taken { "JMP>T".to_string() } else { "JMP>F".to_string() }
      }
      black_box::trace::TraceEntryKind::Normal => String::new(),
    };

    let (addr_markup, disasm_markup, bytes_markup, deref_markup) = entry_markup(entry, cols, modules, symbols, anchor_symbols, addr_display, fallback);

    gtk::glib::Object::builder()
      .property("row-index", entry_index as u64)
      .property("address", entry.address)
      .property("addr-text", &addr_markup)
      .property("disasm-markup", &disasm_markup)
      .property("bytes-markup", &bytes_markup)
      .property("deref-markup", &deref_markup)
      .property("depth", entry.depth)
      .property("tree-depth", entry.depth)
      .property("kind-tag", &kind_tag)
      .property("collapsible", false)
      .build()
  }

  fn refresh_prefix(&self, row: &gtk::ListBoxRow, cols: &SyntaxColors) {
    let Some(hbox) = row.child().and_then(|child| child.downcast::<gtk::Box>().ok()) else {
      return;
    };
    if let Some(gutter) = child_label(&hbox, "trace-prefix") {
      gutter.set_markup(&gutter_markup(self.tree_depth(), self.collapsible()));
    }
    if let Some(tag) = child_label(&hbox, "trace-kind") {
      tag.set_markup(&tag_markup(&self.kind_tag(), cols));
    }
  }

  fn refresh_for_theme(
    &self,
    row: &gtk::ListBoxRow,
    entry: &TraceEntry,
    cols: &SyntaxColors,
    modules: &[(String, u64, usize)],
    symbols: &[(String, u64)],
    anchor_symbols: &[(String, u64)],
    addr_display: AddrDisplay,
    fallback: AddrDisplay,
  ) {
    let (addr_markup, disasm_markup, bytes_markup, deref_markup) = entry_markup(entry, cols, modules, symbols, anchor_symbols, addr_display, fallback);
    self.set_addr_text(addr_markup);
    self.set_disasm_markup(disasm_markup);
    self.set_bytes_markup(bytes_markup);
    self.set_deref_markup(deref_markup);
    if let Some(hbox) = row.child().and_then(|child| child.downcast::<gtk::Box>().ok()) {
      if let Some(label) = child_label(&hbox, "trace-addr") { label.set_markup(&self.addr_text()); }
      if let Some(label) = child_label(&hbox, "trace-bytes") { label.set_markup(&self.bytes_markup()); }
      if let Some(label) = child_label(&hbox, "trace-instr") { label.set_markup(&self.disasm_markup()); }
      if let Some(label) = child_label(&hbox, "trace-deref") { label.set_markup(&self.deref_markup()); }
    }
    self.refresh_prefix(row, cols);
  }

  fn to_row(&self, cols: &SyntaxColors) -> gtk::Widget {
    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);

    let prefix_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    prefix_box.set_widget_name("trace-prefix-box");
    prefix_box.set_size_request(80, -1);

    let gutter_lbl = gtk::Label::new(None);
    gutter_lbl.set_widget_name("trace-prefix");
    gutter_lbl.set_markup(&gutter_markup(self.tree_depth(), self.collapsible()));
    gutter_lbl.set_xalign(0.0);
    gutter_lbl.add_css_class("dbg-mono");
    prefix_box.append(&gutter_lbl);

    let tag_lbl = gtk::Label::new(None);
    tag_lbl.set_widget_name("trace-kind");
    tag_lbl.set_markup(&tag_markup(&self.kind_tag(), cols));
    tag_lbl.set_xalign(0.0);
    tag_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    tag_lbl.add_css_class("dbg-mono");
    prefix_box.append(&tag_lbl);

    hbox.append(&prefix_box);

    let addr_lbl = gtk::Label::new(None);
    addr_lbl.set_widget_name("trace-addr");
    addr_lbl.set_markup(&self.addr_text());
    addr_lbl.set_size_request(190, -1);
    addr_lbl.set_xalign(0.0);
    addr_lbl.add_css_class("dbg-mono");
    hbox.append(&addr_lbl);

    let bytes_lbl = gtk::Label::new(None);
    bytes_lbl.set_widget_name("trace-bytes");
    bytes_lbl.set_markup(&self.bytes_markup());
    bytes_lbl.set_size_request(380, -1);
    bytes_lbl.set_xalign(0.0);
    bytes_lbl.add_css_class("dbg-mono");
    hbox.append(&bytes_lbl);

    let disasm_lbl = gtk::Label::new(None);
    disasm_lbl.set_widget_name("trace-instr");
    disasm_lbl.set_markup(&self.disasm_markup());
    disasm_lbl.set_hexpand(true);
    disasm_lbl.set_size_request(0, -1);
    disasm_lbl.set_xalign(0.0);
    disasm_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    disasm_lbl.add_css_class("dbg-mono");
    hbox.append(&disasm_lbl);

    let deref = self.deref_markup();
    if !deref.is_empty() {
      let deref_lbl = gtk::Label::new(None);
      deref_lbl.set_widget_name("trace-deref");
      deref_lbl.set_xalign(0.0);
      deref_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
      deref_lbl.add_css_class("dbg-mono");
      deref_lbl.set_markup(&deref);
      hbox.append(&deref_lbl);
    }

    hbox.into()
  }
}

fn child_widget(hbox: &gtk::Box, name: &str) -> Option<gtk::Widget> {
  let mut child = hbox.first_child();
  while let Some(widget) = child {
    if widget.widget_name() == name {
      return Some(widget);
    }
    if let Some(inner) = widget.downcast_ref::<gtk::Box>() {
      if let Some(found) = child_widget(inner, name) {
        return Some(found);
      }
    }
    child = widget.next_sibling();
  }
  None
}

fn child_label(hbox: &gtk::Box, name: &str) -> Option<gtk::Label> {
  child_widget(hbox, name).and_then(|widget| widget.downcast::<gtk::Label>().ok())
}

fn extract_row_texts(row: &gtk::ListBoxRow) -> Option<(String, String, String, String)> {
  let hbox = row.child()?.downcast::<gtk::Box>().ok()?;
  let addr = child_label(&hbox, "trace-addr")?.text().to_string();
  let bytes = child_label(&hbox, "trace-bytes")?.text().to_string();
  let instr = child_label(&hbox, "trace-instr")?.text().to_string();
  let full = [addr.as_str(), bytes.as_str(), instr.as_str()].iter().map(|s| s.trim()).collect::<Vec<_>>().join("  ");
  Some((addr.trim().to_string(), bytes.trim().to_string(), instr.trim().to_string(), full))
}

#[allow(dead_code)]
struct RegsPanel {
  gp_model: Model,
  gp_cache: Rc<RefCell<Vec<String>>>,
  gp_lb: gtk::ListBox,
  more_model: Model,
  more_cache: Rc<RefCell<Vec<String>>>,
  more_lb: gtk::ListBox,
  has_avx: bool,
  has_avx512: bool,
  current_regs: Rc<RefCell<Option<Registers>>>,
  current_fpu: Rc<RefCell<Option<black_box::FpuState>>>,
  modules: Vec<(String, u64, usize)>,
  symbols: Vec<(String, u64)>,
  ins_name_lbl: gtk::Label,
  ins_val_lbl: gtk::Label,
  ins_interp_lbl: gtk::Label,
  ins_frame: gtk::Frame,
  ins_controls: RegInspectorControls,
  sel_reg: Rc<RefCell<Option<usize>>>,
  sel_tab: Rc<RefCell<bool>>,
}

fn build_regs_panel(cols: &Rc<RefCell<SyntaxColors>>, modules: &[(String, u64, usize)], symbols: &[(String, u64)], anchor_symbols: &[(String, u64)]) -> (gtk::Widget, Rc<RegsPanel>) {
  let cpu = detect_cpu_features();
  let has_avx = cpu.avx;
  let has_avx512 = cpu.avx512f;

  let RegsPanelWidgets { gp_model, gp_cache, gp_lb, more_model, more_cache, more_lb, regs_paned, ins_frame, ins_name_lbl, ins_val_lbl, ins_interp_lbl, ins_controls, sel_reg, sel_tab } = build_regs_panel_core();

  let current_regs: Rc<RefCell<Option<Registers>>> = Rc::new(RefCell::new(None));
  let current_fpu: Rc<RefCell<Option<black_box::FpuState>>> = Rc::new(RefCell::new(None));

  let refresh: Rc<dyn Fn()> = Rc::new({
    let sel_reg = sel_reg.clone();
    let sel_tab = sel_tab.clone();
    let ins_f = ins_frame.clone();
    let ins_n = ins_name_lbl.clone();
    let ins_v = ins_val_lbl.clone();
    let ins_i = ins_interp_lbl.clone();
    let ins_c = ins_controls.clone();
    let cr = current_regs.clone();
    let cf = current_fpu.clone();
    let cols = cols.clone();
    let mods = modules.to_vec();
    let syms = symbols.to_vec();
    let anchors = anchor_symbols.to_vec();
    move || {
      let (idx, is_more) = match (*sel_reg.borrow(), *sel_tab.borrow()) {
        (Some(i), m) => (i, m),
        _ => {
          ins_f.set_visible(false);
          return;
        }
      };
      let regs = cr.borrow().clone();
      let fpu = cf.borrow().clone();
      update_inspector(idx, is_more, 64, has_avx, has_avx512, &regs, &fpu, &ins_n, &ins_v, &ins_i, &ins_f, &ins_c, &mods, &syms, &anchors, None, &cols.borrow());
    }
  });
  connect_inspector_controls(&ins_controls, refresh.clone());

  {
    let sel_tab = sel_tab.clone();
    let sel_r = sel_reg.clone();
    let ins_f = ins_frame.clone();
    let refresh = refresh.clone();
    gp_lb.connect_row_selected(move |_, row| {
      *sel_tab.borrow_mut() = false;
      *sel_r.borrow_mut() = row.map(|r| r.index() as usize);
      if row.is_some() {
        refresh();
      } else {
        ins_f.set_visible(false);
      }
    });
  }

  {
    let sel_tab = sel_tab.clone();
    let sel_r = sel_reg.clone();
    let ins_f = ins_frame.clone();
    let refresh = refresh.clone();
    more_lb.connect_row_selected(move |_, row| {
      *sel_tab.borrow_mut() = true;
      *sel_r.borrow_mut() = row.map(|r| r.index() as usize);
      if row.is_some() {
        refresh();
      } else {
        ins_f.set_visible(false);
      }
    });
  }

  let panel = Rc::new(RegsPanel {
    gp_model,
    gp_cache,
    gp_lb,
    more_model,
    more_cache,
    more_lb,
    has_avx,
    has_avx512,
    current_regs,
    current_fpu,
    modules: modules.to_vec(),
    symbols: symbols.to_vec(),
    ins_name_lbl,
    ins_val_lbl,
    ins_interp_lbl,
    ins_frame,
    ins_controls,
    sel_reg,
    sel_tab,
  });

  (regs_paned.upcast::<gtk::Widget>(), panel)
}

fn populate_regs_panel(panel: &RegsPanel, entry: &TraceEntry, cols: &SyntaxColors) {
  populate_gp(&panel.gp_lb, &panel.gp_cache, &panel.gp_model, cols, &entry.registers, 64);
  populate_more(&panel.more_lb, &panel.more_cache, &panel.more_model, cols, &entry.registers, entry.fpu.as_ref(), panel.has_avx, panel.has_avx512);
  *panel.current_regs.borrow_mut() = Some(entry.registers.clone());
  *panel.current_fpu.borrow_mut() = entry.fpu.clone();
  panel.ins_frame.set_visible(false);
}

fn setup_trace_gestures(
  listbox: &gtk::ListBox,
  selection: &Rc<ListSelection>,
  parent: &gtk::Widget,
) -> Rc<RefCell<Vec<u64>>> {
  let row_addrs: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
  let right_click_info: Rc<RefCell<Option<(u64, u64)>>> = Rc::new(RefCell::new(None));

  fn copy_targets(
    listbox: &gtk::ListBox,
    selection: &ListSelection,
    info: &RefCell<Option<(u64, u64)>>,
  ) -> Vec<gtk::ListBoxRow> {
    let rows: Vec<gtk::ListBoxRow> = selection.selected_keys().into_iter()
      .filter_map(|key| listbox.row_at_index(key as i32))
      .filter(|row| row.is_visible())
      .collect();
    if !rows.is_empty() {
      return rows;
    }
    info.borrow()
      .and_then(|(key, _)| listbox.row_at_index(key as i32))
      .filter(|row| row.is_visible())
      .into_iter()
      .collect()
  }

  fn copy_field(
    listbox: &gtk::ListBox,
    selection: &ListSelection,
    info: &RefCell<Option<(u64, u64)>>,
    field: usize,
  ) {
    let values: Vec<String> = copy_targets(listbox, selection, info)
      .iter()
      .filter_map(extract_row_texts)
      .map(|(addr, bytes, instr, full)| match field {
        0 => addr,
        1 => bytes,
        2 => instr,
        _ => full,
      })
      .collect();
    if !values.is_empty() {
      kutility::gtk::GTKutility::copy_text(&values.join("\n"));
    }
  }

  let copy_addr_action = gtk::gio::SimpleAction::new("tv-copy-addr", None);
  {
    let info = right_click_info.clone();
    let lb = listbox.clone();
    let sel = selection.clone();
    copy_addr_action.connect_activate(move |_, _| copy_field(&lb, &sel, &info, 0));
  }

  let copy_bytes_action = gtk::gio::SimpleAction::new("tv-copy-bytes", None);
  {
    let info = right_click_info.clone();
    let lb = listbox.clone();
    let sel = selection.clone();
    copy_bytes_action.connect_activate(move |_, _| copy_field(&lb, &sel, &info, 1));
  }

  let copy_instr_action = gtk::gio::SimpleAction::new("tv-copy-instr", None);
  {
    let info = right_click_info.clone();
    let lb = listbox.clone();
    let sel = selection.clone();
    copy_instr_action.connect_activate(move |_, _| copy_field(&lb, &sel, &info, 2));
  }

  let copy_line_action = gtk::gio::SimpleAction::new("tv-copy-line", None);
  {
    let info = right_click_info.clone();
    let lb = listbox.clone();
    let sel = selection.clone();
    copy_line_action.connect_activate(move |_, _| copy_field(&lb, &sel, &info, 3));
  }

  let action_group = gtk::gio::SimpleActionGroup::new();
  action_group.add_action(&copy_addr_action);
  action_group.add_action(&copy_bytes_action);
  action_group.add_action(&copy_instr_action);
  action_group.add_action(&copy_line_action);

  let menu_model = gtk::gio::Menu::new();
  menu_model.append(Some(&Strings::DbgCtxCopyAddress.get()), Some("tv.tv-copy-addr"));
  menu_model.append(Some(&Strings::DbgCtxCopyBytes.get()), Some("tv.tv-copy-bytes"));
  menu_model.append(Some(&Strings::DbgCtxCopyOpcode.get()), Some("tv.tv-copy-instr"));
  menu_model.append(Some(&Strings::DbgCtxCopyLine.get()), Some("tv.tv-copy-line"));

  let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
  popover.insert_action_group("tv", Some(&action_group));
  popover.set_parent(parent);

  let gesture_rclk = gtk::GestureClick::new();
  gesture_rclk.set_button(3);
  {
    let info = right_click_info.clone();
    let ra = row_addrs.clone();
    let pop = popover.clone();
    let lb = listbox.clone();
    let sel = selection.clone();
    let parent_pop = parent.clone();
    gesture_rclk.connect_pressed(move |_, _, gx, gy| {
      let row = lb.row_at_y(gy as i32);
      let key = row.as_ref().and_then(|r| sel.key_at(r.index() as usize));
      let addr = row.as_ref().and_then(|r| ra.borrow().get(r.index() as usize).copied());
      if let Some(key) = key {
        *info.borrow_mut() = Some((key, addr.unwrap_or(0)));
        if let Some(p) = lb.compute_point(&parent_pop, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
          pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
        }
      }
      pop.popup();
    });
  }
  listbox.add_controller(gesture_rclk);

  row_addrs
}

pub struct TraceViewState {
  win: gtk::ApplicationWindow,
  title_lbl: gtk::Label,
  listbox: gtk::ListBox,
  status_lbl: gtk::Label,
  addr_toggle: gtk::ToggleButton,
  bytes_toggle: gtk::ToggleButton,
  entries: Rc<RefCell<Vec<TraceEntry>>>,
  row_addrs: Rc<RefCell<Vec<u64>>>,
  rows: RefCell<Vec<gtk::ListBoxRow>>,
  row_objs: RefCell<Vec<TraceRowObject>>,
  trace_model: Model,
  selection: Rc<ListSelection>,
  tree: RefCell<Vec<TraceNode>>,
  visible: Rc<RefCell<HashSet<usize>>>,
  collapsed: RefCell<HashSet<usize>>,
  collapsible: RefCell<HashSet<usize>>,
  block_toggles: RefCell<HashSet<usize>>,
  addr_visible: Cell<bool>,
  bytes_visible: Cell<bool>,
  cols: Rc<RefCell<SyntaxColors>>,
  regs_panel: Rc<RegsPanel>,
  modules: Vec<(String, u64, usize)>,
  symbols: Vec<(String, u64)>,
  anchor_symbols: Vec<(String, u64)>,
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
  name: Rc<RefCell<Option<String>>>,
  suffix: RefCell<String>,
  start_address: Option<u64>,
}

impl TraceViewState {
  fn sync_tree(&self) {
    let tree = build_trace_tree(&self.entries.borrow());
    let mut collapsible = HashSet::new();
    collect_collapsible(&tree, &mut collapsible);
    *self.collapsible.borrow_mut() = collapsible;
    *self.tree.borrow_mut() = tree;
    self.refresh_visible();
  }

  fn refresh_visible(&self) {
    let mut visible = HashSet::new();
    {
      let tree = self.tree.borrow();
      let collapsed = self.collapsed.borrow();
      collect_visible(&tree, &collapsed, &mut visible);
    }
    *self.visible.borrow_mut() = visible;
  }

  fn apply_visibility(&self) {
    let (rows, retained) = {
      let visible = self.visible.borrow();
      let rows = self.rows.borrow().iter().enumerate()
        .map(|(index, row)| (row.clone(), visible.contains(&index)))
        .collect::<Vec<_>>();
      let retained = self.selection.selected_keys().into_iter()
        .filter(|key| visible.contains(&(*key as usize)))
        .collect::<Vec<_>>();
      (rows, retained)
    };
    for (row, show) in rows {
      row.set_visible(show);
    }
    self.selection.set_selection(&retained);
  }

  fn toggle_block(self: &Rc<Self>, entry_index: usize) {
    let mut collapsed = self.collapsed.borrow_mut();
    if !collapsed.remove(&entry_index) {
      collapsed.insert(entry_index);
    }
    drop(collapsed);
    self.refresh_visible();
    self.apply_visibility();
  }

  fn attach_block_toggle(self: &Rc<Self>, row: &gtk::ListBoxRow, entry_index: usize) {
    let Some(hbox) = row.child().and_then(|child| child.downcast::<gtk::Box>().ok()) else {
      return;
    };
    let Some(label) = child_label(&hbox, "trace-prefix") else {
      return;
    };
    let controller = gtk::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(self);
    controller.connect_event(move |_, event| {
      if event.event_type() != gtk::gdk::EventType::ButtonPress {
        return gtk::glib::Propagation::Proceed;
      }
      let Ok(button) = event.clone().downcast::<gtk::gdk::ButtonEvent>() else {
        return gtk::glib::Propagation::Proceed;
      };
      if button.button() != gtk::gdk::BUTTON_PRIMARY {
        return gtk::glib::Propagation::Proceed;
      }
      if let Some(view) = weak.upgrade() {
        view.toggle_block(entry_index);
      }
      gtk::glib::Propagation::Stop
    });
    label.add_controller(controller);
  }

  fn ensure_block_toggles(self: &Rc<Self>) {
    let collapsible = self.collapsible.borrow().clone();
    let rows = self.rows.borrow();
    for entry_index in collapsible {
      if !self.block_toggles.borrow_mut().insert(entry_index) {
        continue;
      }
      if let Some(row) = rows.get(entry_index) {
        self.attach_block_toggle(row, entry_index);
      }
    }
  }

  fn set_columns_visible(&self, addr: bool, bytes: bool) {
    self.addr_visible.set(addr);
    self.bytes_visible.set(bytes);
    for row in self.rows.borrow().iter() {
      let Some(hbox) = row.child().and_then(|child| child.downcast::<gtk::Box>().ok()) else {
        continue;
      };
      if let Some(label) = child_label(&hbox, "trace-addr") {
        label.set_visible(addr);
        label.set_size_request(if addr { 190 } else { 0 }, -1);
        label.set_sensitive(addr);
      }
      if let Some(label) = child_label(&hbox, "trace-bytes") {
        label.set_visible(bytes);
        label.set_size_request(if bytes { 380 } else { 0 }, -1);
        label.set_sensitive(bytes);
      }
    }
  }

  fn update_indentation(&self) {
    let mut depths = vec![0; self.entries.borrow().len()];
    let mut flat = Vec::new();
    collect_depths(&self.tree.borrow(), 0, &mut flat);
    for (index, depth) in flat {
      if let Some(slot) = depths.get_mut(index) {
        *slot = depth;
      }
    }
    let rows = self.rows.borrow();
    let objs = self.row_objs.borrow();
    let collapsible = self.collapsible.borrow();
    for (index, (row, obj)) in rows.iter().zip(objs.iter()).enumerate() {
      let depth = depths.get(index).copied().unwrap_or(0);
      obj.set_tree_depth(depth);
      obj.set_collapsible(collapsible.contains(&index));
      obj.refresh_prefix(row, &self.cols.borrow());
    }
  }

  pub fn append_entries(self: &Rc<Self>, batch: &[TraceEntry]) {
    {
      let mut entries = self.entries.borrow_mut();
      let mut addrs = self.row_addrs.borrow_mut();
      for entry in batch {
        addrs.push(entry.address);
        entries.push(entry.clone());
      }
    }
    if !batch.is_empty() {
      self.status_lbl.set_visible(false);
    }
    self.sync_tree();
    let base = self.row_objs.borrow().len();
    for (offset, entry) in batch.iter().enumerate() {
      let entry_index = base + offset;
      let obj = TraceRowObject::new(entry_index, entry, &self.cols.borrow(), &self.modules, &self.symbols, &self.anchor_symbols, self.addr_display, self.fallback);
      let row = gtk::ListBoxRow::new();
      row.set_child(Some(&obj.to_row(&self.cols.borrow())));
      self.listbox.append(&row);
      self.rows.borrow_mut().push(row);
      self.row_objs.borrow_mut().push(obj.clone());
      self.trace_model.add_bot(&obj);
    }
    self.update_indentation();
    self.ensure_block_toggles();
    self.apply_visibility();
    let addr = self.addr_toggle.is_active();
    let bytes = self.bytes_toggle.is_active();
    self.set_columns_visible(addr, bytes);
  }

  pub fn refresh_theme(&self, fresh: &SyntaxColors) {
    *self.cols.borrow_mut() = fresh.clone();
    {
      let entries = self.entries.borrow();
      let rows = self.rows.borrow();
      let objs = self.row_objs.borrow();
      for (index, obj) in objs.iter().enumerate() {
        let (Some(entry), Some(row)) = (entries.get(index), rows.get(index)) else { break };
        obj.refresh_for_theme(row, entry, fresh, &self.modules, &self.symbols, &self.anchor_symbols, self.addr_display, self.fallback);
      }
    }
    let entry = {
      let entries = self.entries.borrow();
      let selected = self.selection.selected_keys().last().map(|key| *key as usize);
      selected.and_then(|index| entries.get(index)).cloned().or_else(|| entries.first().cloned())
    };
    if let Some(entry) = entry {
      populate_regs_panel(&self.regs_panel, &entry, fresh);
    }
  }

  pub fn set_status(&self, text: &str) {
    self.status_lbl.set_text(text);
    self.status_lbl.set_visible(true);
  }

  fn update_title(&self, suffix: &str) {
    let addr_str = self.start_address.map(|addr| {
      black_box::resolve_addr_display(addr, self.addr_display, &self.modules, &self.symbols, &self.anchor_symbols, self.fallback)
    });
    let name = self.name.borrow().clone();
    let title = trace_title(name.as_deref(), addr_str.as_deref(), suffix);
    self.win.set_title(Some(&title));
    self.title_lbl.set_text(&title);
  }

  pub fn set_title_suffix(&self, suffix: &str) {
    *self.suffix.borrow_mut() = suffix.to_string();
    self.update_title(suffix);
  }

  pub fn present(&self) {
    self.win.present();
  }

  fn export(&self) {
    let dialog = gtk::FileDialog::new();
    dialog.set_title(&Strings::TraceExportTitle.get());
    dialog.set_initial_name(Some("trace.txt"));
    let win = self.win.clone();
    let entries = self.entries.borrow().clone();
    let modules = self.modules.clone();
    let symbols = self.symbols.clone();
    let anchors = self.anchor_symbols.clone();
    let addr_display = self.addr_display;
    let fallback = self.fallback;
    dialog.save(Some(&win), None::<&gtk::gio::Cancellable>, move |result| {
      if let Ok(file) = result {
        if let Some(path) = file.path() {
          let display = black_box::DisasmDisplay {
            mode: addr_display,
            fallback,
            modules,
            symbols,
            anchor_symbols: anchors,
          };
          let mut content = String::new();
          for entry in &entries {
            let indent = indent_for_depth(entry.depth);
            let bytes = entry.bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ");
            let addr = display.resolve(entry.address);
            let plain_disasm: String = display.format_tokens(&entry.tokens).iter().map(|t| t.text.as_str()).collect();
            let deref = if entry.dereferenced.is_empty() {
              String::new()
            } else {
              format!("  ; {}", entry.dereferenced.iter().map(|d| {
                let addr = display.resolve(d.resolved_address);
                format!("{} = 0x{:X} ({})", d.operand_text, d.resolved_address, addr)
              }).collect::<Vec<_>>().join(", "))
            };
            let _ = writeln!(content, "{indent}{:<20}  {:<48}  {}{}", addr, bytes, plain_disasm, deref);
          }
          if let Err(e) = std::fs::write(path, content) {
            crate::log!("[trace] {}", Strings::TraceExportFailed.get());
            crate::log!("[trace] {e}");
          }
        }
      }
    });
  }
}

#[allow(clippy::too_many_arguments)]
fn build_trace_window(
  parent: &impl IsA<gtk::Window>,
  label: Option<String>,
  start_address: Option<u64>,
  initial_suffix: String,
  initial_status: Option<String>,
  entries: &[TraceEntry],
  cols: &SyntaxColors,
  modules: &[(String, u64, usize)],
  symbols: &[(String, u64)],
  anchor_symbols: &[(String, u64)],
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
  on_navigate: Option<Rc<dyn Fn(u64)>>,
) -> Rc<TraceViewState> {
  let consts = crate::CONSTS.clone();
  let cols: Rc<RefCell<SyntaxColors>> = Rc::new(RefCell::new(cols.clone()));
  let addr_str = start_address.map(|addr| black_box::resolve_addr_display(addr, addr_display, modules, symbols, anchor_symbols, fallback));
  let title = trace_title(label.as_deref(), addr_str.as_deref(), &initial_suffix);

  let win = gtk::ApplicationWindow::builder()
    .transient_for(parent)
    .default_width(1400)
    .default_height(700)
    .build();
  win.set_title(Some(&title));

  let title_lbl = gtk::Label::new(Some(&title));
  let header = crate::ui::gtk::widgets::app_header_with_title(&title_lbl);
  win.set_titlebar(Some(&header));

  let name_entry = gtk::Entry::new();
  name_entry.set_text(label.as_deref().unwrap_or(""));
  name_entry.set_placeholder_text(Some(&Strings::TraceHdrName.get()));
  name_entry.set_tooltip_text(Some(&Strings::TraceHdrName.get()));
  header.pack_start(&name_entry);

  let addr_toggle = gtk::ToggleButton::with_label(&Strings::TraceHdrAddress.get());
  addr_toggle.set_active(true);
  let bytes_toggle = gtk::ToggleButton::with_label(&Strings::TraceHdrBytes.get());
  bytes_toggle.set_active(true);
  header.pack_end(&addr_toggle);
  header.pack_end(&bytes_toggle);

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
  vbox.set_margin_all(consts.margin);

  let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
  paned.set_vexpand(true);
  paned.set_hexpand(true);

  let scroll = gtk::ScrolledWindow::new();
  scroll.set_vexpand(true);
  scroll.set_hexpand(true);

  let listbox = gtk::ListBox::new();
  let trace_model = Model::new();
  let visible: Rc<RefCell<HashSet<usize>>> = Rc::new(RefCell::new(HashSet::new()));
  let visible_keys = visible.clone();
  let selection = ListSelection::attach(
    &listbox,
    &trace_model,
    ListSetup {
      mode: SelectMode::Multi,
      key_of: Rc::new(move |_, item| {
        let index = item.downcast_ref::<TraceRowObject>()?.row_index() as usize;
        visible_keys.borrow().contains(&index).then_some(index as u64)
      }),
      keyboard: true,
      allow_select_all: false,
    },
    None,
  );
  let row_addrs = setup_trace_gestures(&listbox, &selection, scroll.upcast_ref::<gtk::Widget>());
  if let Some(nav) = on_navigate {
    let ra = row_addrs.clone();
    selection.connect_activate(Rc::new(move |key| {
      if let Some(&addr) = ra.borrow().get(key as usize) {
        nav(addr);
      }
    }));
  }
  scroll.set_child(Some(&listbox));
  paned.set_start_child(Some(&scroll));

  let shared_entries: Rc<RefCell<Vec<TraceEntry>>> = Rc::new(RefCell::new(Vec::new()));
  let (regs_widget, regs_panel) = build_regs_panel(&cols, modules, symbols, anchor_symbols);
  if let Some(first) = entries.first() {
    populate_regs_panel(&regs_panel, first, &cols.borrow());
  }
  paned.set_end_child(Some(&regs_widget));
  paned.set_position(1000);

  vbox.append(&paned);

  let status_lbl = gtk::Label::new(initial_status.as_deref());
  status_lbl.set_halign(gtk::Align::Center);
  status_lbl.set_vexpand(true);
  status_lbl.add_css_class("title-1");
  status_lbl.set_visible(initial_status.is_some());
  vbox.append(&status_lbl);

  let name = Rc::new(RefCell::new(label.clone()));
  let state = Rc::new(TraceViewState {
    win: win.clone(),
    title_lbl,
    listbox,
    status_lbl,
    addr_toggle: addr_toggle.clone(),
    bytes_toggle: bytes_toggle.clone(),
    entries: shared_entries,
    row_addrs,
    rows: RefCell::new(Vec::new()),
    row_objs: RefCell::new(Vec::new()),
    trace_model,
    selection: selection.clone(),
    tree: RefCell::new(Vec::new()),
    visible,
    collapsed: RefCell::new(HashSet::new()),
    collapsible: RefCell::new(HashSet::new()),
    block_toggles: RefCell::new(HashSet::new()),
    addr_visible: Cell::new(true),
    bytes_visible: Cell::new(true),
    cols: cols.clone(),
    regs_panel: regs_panel.clone(),
    modules: modules.to_vec(),
    symbols: symbols.to_vec(),
    anchor_symbols: anchor_symbols.to_vec(),
    addr_display,
    fallback,
    name,
    suffix: RefCell::new(initial_suffix.clone()),
    start_address,
  });

  {
    let sel = selection.clone();
    let sel_cb = sel.clone();
    let rp = regs_panel.clone();
    let se = state.entries.clone();
    let cols_clone = cols.clone();
    sel.connect_changed(Rc::new(move || {
      let Some(&key) = sel_cb.selected_keys().last() else {
        return;
      };
      let entries = se.borrow();
      if let Some(entry) = entries.get(key as usize) {
        populate_regs_panel(&rp, entry, &cols_clone.borrow());
      }
    }));
  }

  {
    let weak = Rc::downgrade(&state);
    name_entry.connect_changed(move |entry| {
      let text = entry.text().trim().to_string();
      if let Some(view) = weak.upgrade() {
        *view.name.borrow_mut() = if text.is_empty() { None } else { Some(text) };
        let suffix = view.suffix.borrow().clone();
        view.update_title(&suffix);
      }
    });
  }

  {
    let weak = Rc::downgrade(&state);
    let bytes_toggle_c = bytes_toggle.clone();
    addr_toggle.connect_toggled(move |button| {
      if let Some(view) = weak.upgrade() {
        view.set_columns_visible(button.is_active(), bytes_toggle_c.is_active());
      }
    });
  }
  {
    let weak = Rc::downgrade(&state);
    let addr_toggle_c = addr_toggle.clone();
    bytes_toggle.connect_toggled(move |button| {
      if let Some(view) = weak.upgrade() {
        view.set_columns_visible(addr_toggle_c.is_active(), button.is_active());
      }
    });
  }

  let export_btn = gtk::Button::with_label(&Strings::TraceBtnExport.get());
  {
    let weak = Rc::downgrade(&state);
    export_btn.connect_clicked(move |_| {
      if let Some(view) = weak.upgrade() {
        view.export();
      }
    });
  }
  header.pack_end(&export_btn);

  let close_btn = gtk::Button::with_label(&Strings::TraceBtnClose.get());
  close_btn.add_css_class("destructive-action");
  close_btn.connect_clicked(move |btn| {
    if let Some(w) = btn.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok()) {
      w.close();
    }
  });
  header.pack_end(&close_btn);

  const TRACE_VIEW_KEY: &str = "muramasa-trace-view-state";
  unsafe {
    win.set_data(TRACE_VIEW_KEY, state.clone());
  }
  let win_destroy = win.clone();
  win.connect_destroy(move |_| {
    let _: Option<Rc<TraceViewState>> = unsafe { win_destroy.steal_data(TRACE_VIEW_KEY) };
  });

  win.set_child(Some(&vbox));
  state.append_entries(entries);
  state
}

pub fn create_trace_window(
  parent: &impl IsA<gtk::Window>,
  label: Option<String>,
  start_address: Option<u64>,
  cols: &SyntaxColors,
  modules: &[(String, u64, usize)],
  symbols: &[(String, u64)],
  anchor_symbols: &[(String, u64)],
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
  on_navigate: Option<Rc<dyn Fn(u64)>>,
) -> Rc<TraceViewState> {
  let addr_str = start_address.map(|addr| black_box::resolve_addr_display(addr, addr_display, modules, symbols, anchor_symbols, fallback));
  let suffix = if addr_str.is_some() { Strings::TraceWaiting.get() } else { Strings::TraceRunning.get() };
  let status = addr_str.as_ref().map(|addr| format!("{} {}", Strings::TraceWaiting.get(), addr)).or_else(|| Some(Strings::TraceRunning.get()));
  build_trace_window(parent, label, start_address, suffix, status, &[], cols, modules, symbols, anchor_symbols, addr_display, fallback, on_navigate)
}

pub fn show_trace_window(
  entries: Vec<TraceEntry>,
  label: Option<String>,
  cols: &SyntaxColors,
  modules: &[(String, u64, usize)],
  symbols: &[(String, u64)],
  anchor_symbols: &[(String, u64)],
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
  parent: &impl IsA<gtk::Window>,
  start_address: Option<u64>,
  on_navigate: Option<Rc<dyn Fn(u64)>>,
) -> Rc<TraceViewState> {
  let view = build_trace_window(parent, label, start_address, format!("{} instructions", entries.len()), None, &entries, cols, modules, symbols, anchor_symbols, addr_display, fallback, on_navigate);
  view.present();
  view
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn block_prefix_matches_trace_txt() {
    assert_eq!(block_prefix(0, true), "->");
    assert_eq!(block_prefix(1, true), "  ->");
    assert_eq!(block_prefix(2, true), "    ->");
    assert_eq!(block_prefix(0, false), "");
    assert_eq!(block_prefix(1, false), "   ");
    assert_eq!(block_prefix(2, false), "     ");
  }
}
