use crate::ui::gtk::dbg::disasm::DisasmRowObject;
use crate::ui::gtk::scroll::JUMP_CHANNEL;
use crate::ui::gtk::widgets::lb::{
  model::VirtualScrollHandle,
  selection::{ListSelection, ListSetup, SelectMode},
  virtual_scroll::VirtualScrollList,
};
use crate::{AnalysisResult, AppState, ModuleXrefResult, WorkerTask, XrefModule, XrefPreset, XrefSelection};
use gtk4::{self as gtk, prelude::*};
use kutility::gtk::{bridge_channel, ChMsg};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, collections::HashSet, rc::Rc, sync::Arc, time::Duration};

type Row = (Option<u64>, String);

fn parse_address(text: &str) -> Option<u64> {
  let text = text.trim();
  let hex = text.trim_start_matches("0x").trim_start_matches("0X");
  u64::from_str_radix(hex, 16).ok().or_else(|| text.parse().ok())
}

fn mib(bytes: u64) -> String {
  format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

fn result_status(result: &ModuleXrefResult) -> String {
  let skipped = if result.skipped.is_empty() { String::new() } else { format!(", {} unreadable range(s)", result.skipped.len()) };
  let module = result.module.as_deref().unwrap_or("selected modules");
  format!("{} reference(s) in {module}{skipped}", result.rows.len())
}

fn preset_row(preset: XrefPreset) -> u32 {
  match preset {
    XrefPreset::All => 0,
    XrefPreset::Native => 1,
    XrefPreset::External => 2,
    XrefPreset::Custom => 3,
  }
}

fn preset_from_row(row: u32) -> XrefPreset {
  match row {
    1 => XrefPreset::Native,
    2 => XrefPreset::External,
    3 => XrefPreset::Custom,
    _ => XrefPreset::All,
  }
}

fn preset_from_checked(modules: &[XrefModule], checked: &HashSet<String>) -> XrefPreset {
  if modules.is_empty() || checked.is_empty() {
    return XrefPreset::Custom;
  }
  let native: Vec<&XrefModule> = modules.iter().filter(|m| m.native).collect();
  let external: Vec<&XrefModule> = modules.iter().filter(|m| !m.native).collect();
  if checked.len() == modules.len() {
    XrefPreset::All
  } else if !native.is_empty() && native.iter().all(|m| checked.contains(&m.key)) && external.iter().all(|m| !checked.contains(&m.key)) {
    XrefPreset::Native
  } else if !external.is_empty() && external.iter().all(|m| checked.contains(&m.key)) && native.iter().all(|m| !checked.contains(&m.key)) {
    XrefPreset::External
  } else {
    XrefPreset::Custom
  }
}

fn render_rows(list: &gtk::ListBox, store: &Rc<RefCell<Vec<Row>>>, rows: Vec<Row>, markup: bool) {
  while let Some(row) = list.row_at_index(0) {
    list.remove(&row);
  }
  let labels = {
    let mut data = store.borrow_mut();
    *data = rows;
    data.iter().map(|r| r.1.clone()).collect::<Vec<_>>()
  };
  for label in labels {
    let row = gtk::ListBoxRow::new();
    let lbl = gtk::Label::new(None);
    if markup {
      lbl.set_markup(&label);
    } else {
      lbl.set_text(&label);
    }
    lbl.set_xalign(0.0);
    lbl.set_selectable(false);
    lbl.add_css_class("dbg-mono");
    row.set_child(Some(&lbl));
    list.append(&row);
  }
}

fn bind_navigation(list: &gtk::ListBox, store: Rc<RefCell<Vec<Row>>>) {
  list.connect_row_activated(move |_, row| {
    let addr = store.borrow().get(row.index() as usize).and_then(|r| r.0);
    if let Some(addr) = addr {
      if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
        let _ = sender.send((addr, "disasm".to_string()));
      }
    }
  });
}

fn clear_virtual_rows(
  vlist: &VirtualScrollList,
  host: &gtk::Box,
  store: &Rc<RefCell<Vec<Row>>>,
  handle: &Rc<RefCell<Option<VirtualScrollHandle>>>,
  scrollbar: &Rc<RefCell<Option<gtk::Scrollbar>>>,
  selection: &Rc<ListSelection>,
) {
  selection.clear();
  *store.borrow_mut() = Vec::new();
  vlist.model.replace_all(&Vec::<gtk::glib::Object>::new());
  *handle.borrow_mut() = None;
  if let Some(scroll) = scrollbar.borrow_mut().take() {
    host.remove(&scroll);
  }
}

fn install_virtual_rows(
  vlist: &VirtualScrollList,
  host: &gtk::Box,
  store: &Rc<RefCell<Vec<Row>>>,
  handle: &Rc<RefCell<Option<VirtualScrollHandle>>>,
  scrollbar: &Rc<RefCell<Option<gtk::Scrollbar>>>,
  rows: Vec<Row>,
) {
  *store.borrow_mut() = rows;
  if let Some(scroll) = scrollbar.borrow_mut().take() {
    host.remove(&scroll);
  }
  *handle.borrow_mut() = None;
  let total = store.borrow().len();
  if total == 0 {
    vlist.model.replace_all(&Vec::<gtk::glib::Object>::new());
    return;
  }
  let rows_c = store.clone();
  let loader = move |start: usize, count: usize, end_pos: &mut usize| {
    let rows = rows_c.borrow();
    let start = start.min(rows.len());
    let end = start.saturating_add(count).min(rows.len());
    *end_pos = end;
    rows[start..end].iter().enumerate().map(|(offset, row)| {
      let object = DisasmRowObject::new(row.0.unwrap_or(0), &row.1, false).upcast::<gtk::glib::Object>();
      ((start + offset) as u64, row.1.clone(), object)
    }).collect::<Vec<_>>()
  };
  if let Some((scroll, new_handle)) = vlist.model.handle_virtual(total, loader, 8) {
    scroll.set_halign(gtk::Align::End);
    scroll.set_valign(gtk::Align::Fill);
    scroll.set_vexpand(true);
    scroll.set_hexpand(false);
    host.append(&scroll);
    vlist.connect_wheel_to_adjustment(&scroll.adjustment(), 3);
    new_handle.jump_to_force(0);
    *handle.borrow_mut() = Some(new_handle);
    *scrollbar.borrow_mut() = Some(scroll);
  }
}

fn start_module(
  aps: &Arc<RwLock<AppState>>,
  selection: XrefSelection,
  tx: &crossbeam::channel::Sender<AnalysisResult>,
  status: &gtk::Label,
  progress: &gtk::ProgressBar,
  button: &gtk::Button,
) {
  crate::log!("[analyse] queued module scan: preset={:?}, {} module(s)", selection.preset, selection.modules.len());
  status.set_label("Analysing cross-references in the selected modules…");
  progress.set_fraction(0.0);
  progress.set_text(Some("0%"));
  progress.set_visible(true);
  button.set_sensitive(false);
  if aps.read().tsk.ch.0.send(WorkerTask::AnalyseModuleXref(selection, tx.clone())).is_err() {
    crate::log!("[analyse] module scan was not queued: worker channel is closed");
    status.set_label("Worker is not available");
    progress.set_visible(false);
    button.set_sensitive(true);
  }
}

fn start_instruction(
  aps: &Arc<RwLock<AppState>>,
  target: u64,
  tx: &crossbeam::channel::Sender<AnalysisResult>,
  status: &gtk::Label,
  button: &gtk::Button,
) {
  crate::log!("[analyse] queued instruction inspection at {target:#x}");
  status.set_label(&format!("Reading the instruction at {target:#x}…"));
  button.set_sensitive(false);
  if aps.read().tsk.ch.0.send(WorkerTask::AnalyseInstructionXref(target, tx.clone())).is_err() {
    crate::log!("[analyse] instruction inspection was not queued: worker channel is closed");
    status.set_label("Worker is not available");
    button.set_sensitive(true);
  }
}

pub fn module_xref_window(mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::ModuleXref) { return; }

  let saved_result = aps.read().module_xref_result.clone();
  let saved_selection = aps.read().module_xref_selection.clone();
  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(false).default_width(900).default_height(560).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::ModuleXref, &win);
  win.set_title(Some("Module Xref"));

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some("Module Xref")));
  win.set_titlebar(Some(&header));

  let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
  root.set_margin_all(crate::CONSTS.margin);
  win.set_child(Some(&root));

  let status = gtk::Label::new(Some("Loading executable modules…"));
  status.set_xalign(0.0);
  status.set_wrap(true);
  root.append(&status);
  let progress = gtk::ProgressBar::new();
  progress.set_show_text(true);
  progress.set_visible(false);
  root.append(&progress);

  let notebook = gtk::Notebook::new();
  notebook.set_scrollable(true);
  root.append(&notebook);

  let module_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  module_page.set_margin_all(crate::CONSTS.margin);
  notebook.append_page(&module_page, Some(&gtk::Label::new(Some("Modules"))));

  let module_controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  module_page.append(&module_controls);
  let preset_lbl = gtk::Label::new(Some("Preset"));
  module_controls.append(&preset_lbl);
  let preset_model = gtk::StringList::new(&["All", "Native", "External", "Custom"]);
  let preset = gtk::DropDown::builder().model(&preset_model).selected(preset_row(XrefPreset::Native)).build();
  module_controls.append(&preset);

  let module_scrolled = gtk::ScrolledWindow::new();
  module_scrolled.set_vexpand(true);
  module_scrolled.set_min_content_height(240);
  module_page.append(&module_scrolled);
  let module_list = gtk::ListBox::new();
  module_list.set_selection_mode(gtk::SelectionMode::None);
  module_scrolled.set_child(Some(&module_list));

  let module_button = gtk::Button::with_label("Analyse");
  module_button.set_sensitive(false);
  header.pack_end(&module_button);

  let references_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  references_page.set_margin_all(crate::CONSTS.margin);
  notebook.append_page(&references_page, Some(&gtk::Label::new(Some("References"))));
  let references_host = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  references_host.set_vexpand(true);
  references_page.append(&references_host);
  let references_vlist = VirtualScrollList::new::<DisasmRowObject>();
  references_vlist.scrolled.set_min_content_height(240);
  references_host.append(&references_vlist.container);

  let reference_rows = Rc::new(RefCell::new(Vec::new()));
  let references_handle: Rc<RefCell<Option<VirtualScrollHandle>>> = Rc::new(RefCell::new(None));
  let references_scrollbar: Rc<RefCell<Option<gtk::Scrollbar>>> = Rc::new(RefCell::new(None));
  let reference_selection = ListSelection::attach(
    &references_vlist.listbox,
    &references_vlist.model,
    ListSetup {
      mode: SelectMode::Multi,
      key_of: Rc::new(|_, obj| obj.downcast_ref::<DisasmRowObject>().map(|row| row.address())),
      keyboard: false,
      allow_select_all: false,
    },
    None,
  );
  reference_selection.connect_activate(Rc::new(|address| {
    if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
      let _ = sender.send((address, "disasm".to_string()));
    }
  }));

  let module_defs: Rc<RefCell<Vec<XrefModule>>> = Rc::new(RefCell::new(Vec::new()));
  let module_checked: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
  let module_cbs: Rc<RefCell<Vec<(String, gtk::CheckButton)>>> = Rc::new(RefCell::new(Vec::new()));
  let module_selection: Rc<RefCell<XrefSelection>> = Rc::new(RefCell::new(saved_selection.clone().unwrap_or(XrefSelection { preset: XrefPreset::Native, modules: Vec::new() })));
  let syncing: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  let suppress: Rc<Cell<bool>> = Rc::new(Cell::new(false));

  let (reply_tx, reply_rx) = crossbeam::channel::bounded(4);
  {
    let aps_c = aps.clone();
    let selection_c = module_selection.clone();
    let status_c = status.clone();
    let progress_c = progress.clone();
    let button_c = module_button.clone();
    let tx_c = reply_tx.clone();
    module_button.connect_clicked(move |_| {
      let selection = selection_c.borrow().clone();
      if selection.modules.is_empty() {
        crate::log!("[analyse] module scan ignored: no modules selected");
        status_c.set_label("Select at least one module");
        return;
      }
      start_module(&aps_c, selection, &tx_c, &status_c, &progress_c, &button_c);
    });
  }
  {
    let defs_c = module_defs.clone();
    let cbs_c = module_cbs.clone();
    let checked_c = module_checked.clone();
    let selection_c = module_selection.clone();
    let syncing_c = syncing.clone();
    let suppress_c = suppress.clone();
    preset.connect_selected_notify(move |dd| {
      if suppress_c.get() {
        return;
      }
      let preset = preset_from_row(dd.selected());
      let keys: Vec<String> = match preset {
        XrefPreset::All => defs_c.borrow().iter().map(|m| m.key.clone()).collect(),
        XrefPreset::Native => defs_c.borrow().iter().filter(|m| m.native).map(|m| m.key.clone()).collect(),
        XrefPreset::External => defs_c.borrow().iter().filter(|m| !m.native).map(|m| m.key.clone()).collect(),
        XrefPreset::Custom => selection_c.borrow().modules.clone(),
      };
      let selected: HashSet<String> = keys.into_iter().collect();
      syncing_c.set(true);
      for (key, cb) in cbs_c.borrow().iter() {
        cb.set_active(selected.contains(key));
      }
      syncing_c.set(false);
      *checked_c.borrow_mut() = selected.clone();
      *selection_c.borrow_mut() = XrefSelection { preset, modules: selected.into_iter().collect() };
    });
  }
  {
    let status_c = status.clone();
    let progress_c = progress.clone();
    let button_c = module_button.clone();
    let module_list_c = module_list.clone();
    let references_host_c = references_host.clone();
    let references_vlist_c = references_vlist.clone();
    let references_handle_c = references_handle.clone();
    let references_scrollbar_c = references_scrollbar.clone();
    let reference_rows_c = reference_rows.clone();
    let reference_selection_c = reference_selection.clone();
    let module_defs_c = module_defs.clone();
    let module_checked_c = module_checked.clone();
    let module_cbs_c = module_cbs.clone();
    let module_selection_c = module_selection.clone();
    let preset_c = preset.clone();
    let syncing_c = syncing.clone();
    let suppress_c = suppress.clone();
    let notebook_c = notebook.clone();
    let aps_c = aps.clone();
    let saved_selection_c = saved_selection.clone();
    let saved_result_c = saved_result.clone();
    bridge_channel(reply_rx, Duration::from_millis(100), move |msg| {
      match msg {
        ChMsg::Data(AnalysisResult::Modules(Ok(modules))) => {
          progress_c.set_visible(false);
          syncing_c.set(true);
          while let Some(row) = module_list_c.row_at_index(0) {
            module_list_c.remove(&row);
          }
          module_cbs_c.borrow_mut().clear();
          module_checked_c.borrow_mut().clear();
          let mut last_native = None;
          for module in &modules {
            if last_native != Some(module.native) {
              let header = gtk::Label::new(Some(if module.native { "Native" } else { "External" }));
              header.add_css_class("dim-label");
              header.set_xalign(0.0);
              module_list_c.append(&header);
              last_native = Some(module.native);
            }
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let cb = gtk::CheckButton::new();
            cb.set_active(saved_selection_c.as_ref().map(|s| s.modules.contains(&module.key)).unwrap_or(module.native));
            let key = module.key.clone();
            let checked_c = module_checked_c.clone();
            let defs_c = module_defs_c.clone();
            let selection_c = module_selection_c.clone();
            let preset_c = preset_c.clone();
            let syncing_c = syncing_c.clone();
            let suppress_c = suppress_c.clone();
            cb.connect_toggled(move |cb| {
              if syncing_c.get() {
                return;
              }
              if cb.is_active() {
                checked_c.borrow_mut().insert(key.clone());
              } else {
                checked_c.borrow_mut().remove(&key);
              }
              let chosen = preset_from_checked(&defs_c.borrow(), &checked_c.borrow());
              let modules = checked_c.borrow().iter().cloned().collect();
              *selection_c.borrow_mut() = XrefSelection { preset: chosen, modules };
              suppress_c.set(true);
              preset_c.set_selected(preset_row(chosen));
              suppress_c.set(false);
            });
            row_box.append(&cb);
            let label = gtk::Label::new(Some(&module.label));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            row_box.append(&label);
            module_list_c.append(&row_box);
            if saved_selection_c.as_ref().map(|s| s.modules.contains(&module.key)).unwrap_or(module.native) {
              module_checked_c.borrow_mut().insert(module.key.clone());
            }
            module_cbs_c.borrow_mut().push((module.key.clone(), cb));
          }
          let count = modules.len();
          let native_count = modules.iter().filter(|m| m.native).count();
          let (chosen, selected_keys) = match &saved_selection_c {
            Some(saved) => (saved.preset, saved.modules.iter().cloned().collect::<HashSet<_>>()),
            None => (XrefPreset::Native, modules.iter().filter(|m| m.native).map(|m| m.key.clone()).collect::<HashSet<_>>()),
          };
          let selected_count = selected_keys.len();
          *module_defs_c.borrow_mut() = modules.iter().map(|m| m.clone()).collect();
          *module_selection_c.borrow_mut() = XrefSelection { preset: chosen, modules: selected_keys.iter().cloned().collect() };
          suppress_c.set(true);
          preset_c.set_selected(preset_row(chosen));
          suppress_c.set(false);
          syncing_c.set(false);
          if saved_result_c.is_none() {
            status_c.set_label(&format!("{count} executable module(s) available, {selected_count} selected"));
          }
          button_c.set_sensitive(selected_count > 0);
          crate::log!("[analyse] module picker populated: {count} module(s), {selected_count} selected");
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(AnalysisResult::Modules(Err(error))) => {
          crate::log!("[analyse] module picker failed: {error}");
          progress_c.set_visible(false);
          status_c.set_label(&error);
          button_c.set_sensitive(false);
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(AnalysisResult::ModuleProgress { done, total, modules }) => {
          let fraction = if total == 0 { 1.0 } else { (done as f64 / total as f64).min(1.0) };
          let pct = (fraction * 100.0).round() as u32;
          progress_c.set_visible(true);
          progress_c.set_fraction(fraction);
          progress_c.set_text(Some(&format!("{pct}%")));
          status_c.set_label(&format!("Analysing {modules} module(s): {pct}% ({}/{} scanned)…", mib(done), mib(total)));
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(AnalysisResult::Module(Ok(result))) => {
          let saved = result.clone();
          let skipped_count = saved.skipped.len();
          let total = saved.rows.len();
          progress_c.set_visible(false);
          crate::ui::gtk::dbg::set_xref_refs(saved.refs.clone());
          {
            let mut guard = aps_c.write();
            guard.module_xref_result = Some(saved.clone());
            guard.module_xref_selection = Some(module_selection_c.borrow().clone());
          }
          install_virtual_rows(&references_vlist_c, &references_host_c, &reference_rows_c, &references_handle_c, &references_scrollbar_c, saved.rows.clone());
          notebook_c.set_current_page(Some(1));
          status_c.set_label(&result_status(&saved));
          button_c.set_sensitive(true);
          crate::log!("[analyse] module scan result displayed: {total} reference(s), {skipped_count} unreadable range(s)");
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(AnalysisResult::Module(Err(error))) => {
          crate::log!("[analyse] module scan failed: {error}");
          progress_c.set_visible(false);
          status_c.set_label(&error);
          button_c.set_sensitive(true);
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(_) => gtk::glib::ControlFlow::Continue,
        ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => {
          button_c.set_sensitive(true);
          gtk::glib::ControlFlow::Break
        }
      }
    });
  }

  if let Some(result) = &saved_result {
    install_virtual_rows(&references_vlist, &references_host, &reference_rows, &references_handle, &references_scrollbar, result.rows.clone());
    notebook.set_current_page(Some(1));
    status.set_label(&result_status(result));
  }

  if aps.read().tsk.ch.0.send(WorkerTask::FetchXrefModules(reply_tx.clone())).is_err() {
    status.set_label("Worker is not available");
  }

  win.present();
}

pub fn instruction_xref_window(mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial: Option<u64>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::InstructionXref) { return; }

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(false).default_width(760).default_height(520).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::InstructionXref, &win);
  win.set_title(Some("Instruction Xref"));

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some("Instruction Xref")));
  win.set_titlebar(Some(&header));

  let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
  root.set_margin_all(crate::CONSTS.margin);
  win.set_child(Some(&root));

  let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  root.append(&controls);
  let entry = gtk::Entry::new();
  entry.set_hexpand(true);
  entry.set_placeholder_text(Some("Instruction address (hex)"));
  if let Some(addr) = initial {
    entry.set_text(&format!("{addr:#x}"));
  }
  controls.append(&entry);
  let button = gtk::Button::with_label("Analyse");
  header.pack_end(&button);

  let status = gtk::Label::new(Some("Select an instruction in the disassembler, then analyse it."));
  status.set_xalign(0.0);
  status.set_wrap(true);
  root.append(&status);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_vexpand(true);
  root.append(&scrolled);
  let list = gtk::ListBox::new();
  list.set_activate_on_single_click(false);
  scrolled.set_child(Some(&list));
  let rows = Rc::new(RefCell::new(Vec::new()));
  bind_navigation(&list, rows.clone());

  let (reply_tx, reply_rx) = crossbeam::channel::bounded(4);
  {
    let aps_c = aps.clone();
    let entry_c = entry.clone();
    let status_c = status.clone();
    let button_c = button.clone();
    let tx_c = reply_tx.clone();
    button.connect_clicked(move |_| {
      let Some(target) = parse_address(&entry_c.text()) else {
        status_c.set_label("Enter a valid address");
        return;
      };
      start_instruction(&aps_c, target, &tx_c, &status_c, &button_c);
    });
  }
  {
    let status_c = status.clone();
    let button_c = button.clone();
    let list_c = list.clone();
    let rows_c = rows.clone();
    bridge_channel(reply_rx, Duration::from_millis(100), move |msg| {
      match msg {
        ChMsg::Data(AnalysisResult::Instruction(Ok(info))) => {
          let mut rows = vec![
            (None, format!("bytes: {}", info.bytes)),
            (None, format!("instruction: {}", info.text)),
            (None, format!("flow: {}", info.flow.label())),
          ];
          if let Some(target) = info.target {
            rows.push((Some(target), format!("target: {target:#x}  (double-click to follow)")));
          }
          if let Some(target) = info.ip_relative {
            rows.push((Some(target), format!("rip-relative: {target:#x}  (double-click to follow)")));
          }
          for memory in info.memory {
            rows.push((None, format!("memory: {memory}")));
          }
          render_rows(&list_c, &rows_c, rows, false);
          status_c.set_label(&format!("instruction at {:#x}", info.address));
          button_c.set_sensitive(true);
          crate::log!("[analyse] instruction result displayed at {:#x}", info.address);
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(AnalysisResult::Instruction(Err(error))) => {
          crate::log!("[analyse] instruction inspection failed: {error}");
          status_c.set_label(&error);
          button_c.set_sensitive(true);
          gtk::glib::ControlFlow::Continue
        }
        ChMsg::Data(_) => gtk::glib::ControlFlow::Continue,
        ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => {
          button_c.set_sensitive(true);
          gtk::glib::ControlFlow::Break
        }
      }
    });
  }

  if let Some(addr) = initial {
    start_instruction(aps, addr, &reply_tx, &status, &button);
  }

  win.present();
}

#[cfg(test)]
mod tests {
  use super::*;

  fn module(key: &str, native: bool) -> XrefModule {
    XrefModule { key: key.to_string(), label: key.to_string(), native, start: 0, end: 0, path: Some(key.to_string()) }
  }

  #[test]
  fn preset_reflects_single_multiple_and_all_module_selection() {
    let modules = vec![module("a", true), module("b", true), module("c", false)];
    let all = modules.iter().map(|m| m.key.clone()).collect::<HashSet<_>>();
    assert_eq!(preset_from_checked(&modules, &all), XrefPreset::All);
    let native = ["a".to_string(), "b".to_string()].into_iter().collect::<HashSet<_>>();
    assert_eq!(preset_from_checked(&modules, &native), XrefPreset::Native);
    let external = ["c".to_string()].into_iter().collect::<HashSet<_>>();
    assert_eq!(preset_from_checked(&modules, &external), XrefPreset::External);
    let one = ["a".to_string()].into_iter().collect::<HashSet<_>>();
    assert_eq!(preset_from_checked(&modules, &one), XrefPreset::Custom);
    let multiple = ["b".to_string(), "c".to_string()].into_iter().collect::<HashSet<_>>();
    assert_eq!(preset_from_checked(&modules, &multiple), XrefPreset::Custom);
  }
}
