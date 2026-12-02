use crate::{AppState, ui::gtk::{gtk::{ICON_DEBUGGER_BUTTON_BYTES, ICON_PROCESS_BUTTON_BYTES, ICON_SCROLLS_BUTTON_BYTES, ICON_SEARCH_BUTTON_BYTES, ICON_SETTINGS_BUTTON_BYTES}, icons, scroll::saved_locations::{register_saved_locations_tile_tooltip, register_saved_locations_tooltip, toggle_saved_locations_window}, strings::Strings, widgets::dnd::{self as dnd_widget, DragSpec}, wins::set::{AppSettings, PanelLayout}}};
use gtk4::{self as gtk, gio::prelude::ListModelExt, glib::prelude::Cast, prelude::*};
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, rc::Rc, sync::Arc};

const DRAG_PREFIX: &str = "muramasa-tool:";
const TOOLS_NAME: &str = "muramasa-panel-tools";
pub(crate) const RAIL_NAME: &str = "muramasa-panel-rail";
pub(crate) const TOOL_SEARCH_NAME: &str = "muramasa-tools-search";

thread_local! {
  static REBUILD: RefCell<Vec<Rc<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
  static EDIT_UI: RefCell<Vec<Rc<dyn Fn(bool)>>> = const { RefCell::new(Vec::new()) };
  static EDITING: Cell<bool> = const { Cell::new(false) };
  static DRAFT: RefCell<Option<PanelLayout>> = const { RefCell::new(None) };
  static TOOLTIPS: RefCell<Vec<(Tool, gtk::glib::WeakRef<gtk::Button>)>> = const { RefCell::new(Vec::new()) };
  static SINGLETON_WINDOWS: RefCell<HashMap<Tool, gtk::Window>> = RefCell::new(HashMap::new());
}

pub(crate) fn singleton_window_handle(tool: Tool) -> Option<gtk::Window> {
  SINGLETON_WINDOWS.with(|slot| slot.borrow().get(&tool).cloned())
}

pub(crate) fn toggle_singleton_window(tool: Tool) -> bool {
  let Some(win) = singleton_window_handle(tool) else { return false };
  if win.is_visible() { win.close(); } else { win.present(); }
  true
}

pub(crate) fn register_singleton_window_with(tool: Tool, win: &impl IsA<gtk::Window>, on_show: Rc<dyn Fn()>, on_hide: Rc<dyn Fn()>) {
  let win = win.upcast_ref::<gtk::Window>();
  win.set_hide_on_close(true);
  win.connect_show(move |_| on_show());
  win.connect_hide(move |_| on_hide());
  SINGLETON_WINDOWS.with(|slot| {
    slot.borrow_mut().insert(tool, Clone::clone(win));
  });
}

pub(crate) fn register_singleton_window(tool: Tool, win: &impl IsA<gtk::Window>) {
  register_singleton_window_with(tool, win, Rc::new(|| {}), Rc::new(|| {}))
}

pub(crate) fn singleton_window(tool: Tool, open: impl FnOnce() -> gtk::Window) {
  if toggle_singleton_window(tool) { return; }
  let win = open();
  register_singleton_window(tool, &win);
}

fn draft_layout() -> Option<PanelLayout> {
  DRAFT.with(|slot| slot.borrow().clone())
}

fn set_draft_layout(layout: Option<PanelLayout>) {
  DRAFT.with(|slot| *slot.borrow_mut() = layout);
}

fn take_draft_layout() -> Option<PanelLayout> {
  DRAFT.with(|slot| slot.borrow_mut().take())
}

fn edit_draft<R>(edit: impl FnOnce(&mut Option<PanelLayout>) -> R) -> R {
  DRAFT.with(|slot| edit(&mut slot.borrow_mut()))
}

#[derive(Clone)]
pub(crate) struct ToolContext {
  pub(crate) mwin: gtk::ApplicationWindow,
  pub(crate) aps: Arc<RwLock<AppState>>,
  pub(crate) scanner: gtk::Widget,
  pub(crate) scroll: gtk::Box,
  pub(crate) dbg: gtk::Box,
  pub(crate) script_eng: gtk::ApplicationWindow,
  pub(crate) css_provider: gtk::CssProvider,
  pub(crate) dbg_font_css: gtk::CssProvider,
  pub(crate) ed_font_css: gtk::CssProvider,
  pub(crate) ui_font_css: gtk::CssProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
  Processes,
  Scanner,
  Scroll,
  Debugger,
  Tools,
  Strings,
  Modules,
  ResolveSymbols,
  Breakpoints,
  Watchpoint,
  InstructionTrace,
  ValueConverter,
  PointerScan,
  ModuleXref,
  InstructionXref,
  Assistant,
  SavedLocations,
  StructCompare,
  DebugLog,
  NotificationLog,
  DrawingStudio,
  ScriptEngine,
  ScriptEditor,
  Settings,
  Changelog,
  About,
}

#[derive(Clone, Copy)]
pub(crate) enum TileMode {
  Launch,
  Palette,
}

impl Tool {
  pub(crate) const ALL: [Tool; 26] = [
    Tool::Processes, Tool::Scanner, Tool::Scroll, Tool::Debugger, Tool::Tools, Tool::Strings, Tool::Modules, Tool::ResolveSymbols,
    Tool::Breakpoints, Tool::Watchpoint, Tool::InstructionTrace, Tool::ValueConverter, Tool::PointerScan, Tool::ModuleXref,
    Tool::InstructionXref, Tool::Assistant, Tool::SavedLocations, Tool::StructCompare, Tool::DebugLog, Tool::NotificationLog,
    Tool::DrawingStudio, Tool::ScriptEngine, Tool::ScriptEditor, Tool::Settings, Tool::Changelog, Tool::About,
  ];

  pub(crate) fn id(self) -> &'static str {
    match self {
      Tool::Processes => "processes",
      Tool::Scanner => "scanner",
      Tool::Scroll => "scroll",
      Tool::Debugger => "debugger",
      Tool::Tools => "tools",
      Tool::Strings => "strings",
      Tool::Modules => "modules",
      Tool::ResolveSymbols => "resolve_symbols",
      Tool::Breakpoints => "breakpoints",
      Tool::Watchpoint => "watchpoint",
      Tool::InstructionTrace => "instruction_trace",
      Tool::ValueConverter => "value_converter",
      Tool::PointerScan => "pointer_scan",
      Tool::ModuleXref => "module_xref",
      Tool::InstructionXref => "instruction_xref",
      Tool::Assistant => "assistant",
      Tool::SavedLocations => "saved_locations",
      Tool::StructCompare => "struct_compare",
      Tool::DebugLog => "debug_log",
      Tool::NotificationLog => "notification_log",
      Tool::DrawingStudio => "drawing_studio",
      Tool::ScriptEngine => "script_engine",
      Tool::ScriptEditor => "script_editor",
      Tool::Settings => "settings",
      Tool::Changelog => "changelog",
      Tool::About => "about",
    }
  }

  pub(crate) fn from_id(id: &str) -> Option<Tool> { Tool::ALL.into_iter().find(|tool| tool.id() == id) }

  pub(crate) fn label(self) -> String {
    match self {
      Tool::Processes => "Processes".into(),
      Tool::Scanner => "Scanner".into(),
      Tool::Scroll => "Scroll".into(),
      Tool::Debugger => "Debugger".into(),
      Tool::Tools => "Tools".into(),
      Tool::Strings => "Strings".into(),
      Tool::Modules => "Modules".into(),
      Tool::ResolveSymbols => "Resolve Symbols".into(),
      Tool::Breakpoints => "Breakpoints".into(),
      Tool::Watchpoint => Strings::WpTool.get(),
      Tool::InstructionTrace => "Instruction Trace".into(),
      Tool::ValueConverter => "Value Converter".into(),
      Tool::PointerScan => "Pointer Scan".into(),
      Tool::ModuleXref => "Module Xref".into(),
      Tool::InstructionXref => "Instruction Xref".into(),
      Tool::Assistant => "Assistant".into(),
      Tool::SavedLocations => "Saved Locations".into(),
      Tool::StructCompare => "Struct Compare".into(),
      Tool::DebugLog => "Debug Log".into(),
      Tool::NotificationLog => "Notification Log".into(),
      Tool::DrawingStudio => "Drawing Studio".into(),
      Tool::ScriptEngine => "Script Engine".into(),
      Tool::ScriptEditor => "Script Editor".into(),
      Tool::Settings => "Settings".into(),
      Tool::Changelog => "Changelog".into(),
      Tool::About => "About".into(),
    }
  }

  pub(crate) fn description(self) -> &'static str {
    match self {
      Tool::Processes => "Attach to or inject into a selected process",
      Tool::Scanner => "Scan process memory for values and patterns",
      Tool::Scroll => "Browse and edit memory entries in a scrolling list",
      Tool::Debugger => "Show disassembly, hex, registers, and stack",
      Tool::Tools => "Open the searchable catalog of all tools",
      Tool::Strings => "Scan process memory for strings and export results",
      Tool::Modules => "Browse loaded modules, symbols, and variables",
      Tool::ResolveSymbols => "Load symbols for selected native and external modules",
      Tool::Breakpoints => "List and manage placed breakpoints",
      Tool::Watchpoint => "Place a hardware watchpoint at an address",
      Tool::InstructionTrace => "Configure and run an instruction execution trace",
      Tool::ValueConverter => "Convert values across numeric, text, and assembly formats",
      Tool::PointerScan => "Build pointer maps and find chains to an address",
      Tool::ModuleXref => "Scan selected modules' code and list code references",
      Tool::InstructionXref => "Inspect an address's decoded instruction flow and operands",
      Tool::Assistant => "Open AI chat with configurable providers and rules",
      Tool::SavedLocations => "Toggle the searchable list of saved addresses",
      Tool::StructCompare => "Compare memory values across address columns side by side",
      Tool::DebugLog => "View filtered chronological debug log records",
      Tool::NotificationLog => "View session notification history",
      Tool::DrawingStudio => "Draw graph or freehand shapes, optionally overlay them in-target",
      Tool::ScriptEngine => "Open the scripting console with output and documentation",
      Tool::ScriptEditor => "Edit and run multi-language scripts",
      Tool::Settings => "Open application settings",
      Tool::Changelog => "Show application release notes",
      Tool::About => "Show version, license, and project links",
    }
  }

  pub(crate) fn category(self) -> Option<&'static str> {
    match self {
      Tool::Processes | Tool::Scanner | Tool::Scroll | Tool::Debugger => Some("Target"),
      Tool::Strings | Tool::Modules | Tool::ResolveSymbols | Tool::Breakpoints | Tool::Watchpoint | Tool::InstructionTrace => Some("Debugger"),
      Tool::ValueConverter | Tool::PointerScan | Tool::ModuleXref | Tool::InstructionXref | Tool::Assistant | Tool::SavedLocations | Tool::StructCompare | Tool::DebugLog | Tool::NotificationLog => Some("Utilities"),
      Tool::DrawingStudio | Tool::ScriptEngine | Tool::ScriptEditor => Some("Studio"),
      Tool::Settings | Tool::Changelog | Tool::About => Some("Application"),
      Tool::Tools => None,
    }
  }

  fn symbolic_icon(self) -> &'static str {
    match self {
      Tool::Processes => "system-run-symbolic",
      Tool::Strings => "format-text-plaintext-symbolic",
      Tool::Modules => "application-x-addon-symbolic",
      Tool::ResolveSymbols => "accessories-character-map-symbolic",
      Tool::Breakpoints => "view-list-symbolic",
      Tool::Watchpoint => "view-reveal-symbolic",
      Tool::InstructionTrace => "media-playback-start-symbolic",
      Tool::ValueConverter => "accessories-calculator-symbolic",
      Tool::PointerScan => "find-location-symbolic",
      Tool::ModuleXref => "insert-link-symbolic",
      Tool::InstructionXref => "go-jump-symbolic",
      Tool::Assistant => "applications-science-symbolic",
      Tool::SavedLocations => "text-x-generic-symbolic",
      Tool::StructCompare => "view-grid-symbolic",
      Tool::DebugLog => "dialog-information-symbolic",
      Tool::NotificationLog => "preferences-system-notifications-symbolic",
      Tool::DrawingStudio => "applications-graphics-symbolic",
      Tool::ScriptEngine => "utilities-terminal-symbolic",
      Tool::ScriptEditor => "text-x-generic-symbolic",
      Tool::Settings => "preferences-system-symbolic",
      Tool::Changelog => "document-open-recent-symbolic",
      Tool::About => "help-about-symbolic",
      Tool::Scanner | Tool::Scroll | Tool::Debugger | Tool::Tools => "view-app-grid-symbolic",
    }
  }

  pub(crate) fn is_permanent(self) -> bool { self == Tool::Tools }

  pub(crate) fn is_removable(self) -> bool { !self.is_permanent() }

  pub(crate) fn is_single_instance(self) -> bool {
    matches!(self,
      Tool::Tools | Tool::Processes | Tool::Strings | Tool::Modules | Tool::ResolveSymbols | Tool::Breakpoints |
      Tool::ValueConverter | Tool::PointerScan | Tool::ModuleXref | Tool::InstructionXref |
      Tool::Assistant | Tool::SavedLocations | Tool::DebugLog | Tool::NotificationLog |
      Tool::DrawingStudio | Tool::ScriptEngine | Tool::Settings | Tool::Changelog | Tool::About)
  }

  fn toggle_name(self) -> Option<&'static str> {
    match self {
      Tool::Scanner => Some("scanner"),
      Tool::Scroll => Some("scroll"),
      Tool::Debugger => Some("debugger"),
      Tool::Tools => Some("Tools"),
      _ => None,
    }
  }

  fn toggle_target(self, ctx: &ToolContext) -> Option<gtk::Widget> {
    match self {
      Tool::Scanner => Some(ctx.scanner.clone()),
      Tool::Scroll => Some(ctx.scroll.clone().upcast()),
      Tool::Debugger => Some(ctx.dbg.clone().upcast()),
      _ => None,
    }
  }

  pub(crate) fn activate(self, ctx: &ToolContext) {
    match self {
      Tool::Processes => crate::ui::gtk::wins::process::process_win(&ctx.mwin, ctx.aps.clone()),
      Tool::Scanner | Tool::Scroll | Tool::Debugger => {
        let Some(target) = self.toggle_target(ctx) else { return };
        let shown = !target.get_visible();
        target.set_visible(shown);
        notify_visible(self, shown);
      }
      Tool::Tools => crate::ui::gtk::wins::tools::toggle_tools_win(ctx, Rc::new(|shown| notify_visible(Tool::Tools, shown))),
      Tool::Strings => activate_action(&ctx.mwin, "dbg.strings"),
      Tool::Modules => activate_action(&ctx.mwin, "dbg.modules"),
      Tool::ResolveSymbols => activate_action(&ctx.mwin, "dbg.resolve-symbols"),
      Tool::Breakpoints => activate_action(&ctx.mwin, "dbg.bp-list"),
      Tool::Watchpoint => {
        let spec = crate::ui::gtk::dbg::watchpoint::WatchpointSpec { address: 0, size: 4, condition: black_box::HwCondition::Write };
        crate::ui::gtk::dbg::watchpoint::prompt(&ctx.mwin, &ctx.aps, spec, None);
      }
      Tool::InstructionTrace => activate_action(&ctx.mwin, "dbg.trace"),
      Tool::ValueConverter => crate::ui::gtk::wins::vcvt::vcvt_win(&ctx.mwin, ctx.aps.clone()),
      Tool::PointerScan => crate::ui::gtk::wins::ptrscan::ptrscan_window(&ctx.mwin, ctx.aps.clone(), None),
      Tool::ModuleXref => crate::ui::gtk::wins::analyse::module_xref_window(&ctx.mwin, &ctx.aps),
      Tool::InstructionXref => {
        let addr = ctx.aps.read().last_bp_hit_addr.load(std::sync::atomic::Ordering::Relaxed);
        crate::ui::gtk::wins::analyse::instruction_xref_window(&ctx.mwin, &ctx.aps, (addr != 0).then_some(addr));
      }
      Tool::Assistant => crate::ui::gtk::wins::assistant::assistant_window(&ctx.mwin, ctx.aps.clone()),
      Tool::SavedLocations => {
        let (locations, dbg, cols) = {
          let aps = ctx.aps.read();
          let locations = crate::ui::gtk::scroll::SAVED_LOCATIONS.lock().unwrap().clone();
          let dbg = aps.d.clone().unwrap_or_else(|| Arc::new(RwLock::new(black_box::Accessor::default())));
          let cols = aps.set.syntax_colors.clone();
          (locations, dbg, cols)
        };
        toggle_saved_locations_window(Rc::new(RefCell::new(locations)), &dbg, &ctx.mwin, cols, ctx.aps.clone());
      }
      Tool::StructCompare => crate::ui::gtk::wins::struct_compare::open_struct_compare(&ctx.aps, Vec::new(), "", &ctx.mwin),
      Tool::DebugLog => crate::ui::gtk::wins::debug_log::debug_log_window(&ctx.mwin, ctx.aps.clone()),
      Tool::NotificationLog => crate::ui::gtk::wins::notify_log::notify_log_window(&ctx.mwin),
      Tool::DrawingStudio => crate::ui::gtk::studio::studio_win(&ctx.mwin, ctx.aps.clone()),
      Tool::ScriptEngine => {
        if singleton_window_handle(Tool::ScriptEngine).is_none() {
          register_singleton_window(Tool::ScriptEngine, &ctx.script_eng);
        }
        let _ = toggle_singleton_window(Tool::ScriptEngine);
      }
      Tool::ScriptEditor => {
        crate::ui::gtk::script::editor::long_script_editor(ctx.aps.clone(), &ctx.mwin, None, None, 0, None).present();
      }
      Tool::Settings => crate::ui::gtk::wins::set::settings_win(&ctx.mwin, ctx.aps.clone(), &ctx.css_provider, &ctx.dbg_font_css, &ctx.ed_font_css, &ctx.ui_font_css),
      Tool::Changelog => crate::ui::gtk::wins::changelog::changelog_win(&ctx.mwin),
      Tool::About => crate::ui::gtk::wins::about::about_win(&ctx.mwin),
    }
  }
}

fn activate_action(mwin: &gtk::ApplicationWindow, name: &str) {
  let _ = WidgetExt::activate_action(mwin, name, None);
}

#[derive(Clone, Copy)]
pub(crate) enum TooltipStyle {
  Simple,
  Described,
}

fn apply_tooltip(btn: &gtk::Button, tool: Tool, style: TooltipStyle, heading: String) {
  let text = match style {
    TooltipStyle::Simple => heading,
    TooltipStyle::Described => format!("{}\n{}", heading, tool.description()),
  };
  btn.set_tooltip_text(Some(&text));
}

pub(crate) fn set_tool_tooltip(btn: &gtk::Button, tool: Tool, detail: Option<&str>, style: TooltipStyle) {
  let heading = match detail {
    Some(detail) => format!("{} — {}", tool.label(), detail),
    None => tool.label(),
  };
  apply_tooltip(btn, tool, style, heading);
}

pub(crate) fn set_toggle_tooltip(btn: &gtk::Button, tool: Tool, shown: bool, style: TooltipStyle) {
  let action = if shown { "Hide" } else { "Show" };
  apply_tooltip(btn, tool, style, format!("{} {}", action, tool.label()));
}

fn register_rail_tooltip(tool: Tool, btn: &gtk::Button, ctx: &ToolContext) {
  if tool.toggle_name().is_some() {
    set_toggle_tooltip(btn, tool, tool_visible(tool, ctx), TooltipStyle::Simple);
  }
  TOOLTIPS.with(|slot| {
    let mut items = slot.borrow_mut();
    items.retain(|(_, weak)| weak.upgrade().is_some());
    items.push((tool, btn.downgrade()));
  });
}

fn tool_visible(tool: Tool, ctx: &ToolContext) -> bool {
  match tool {
    Tool::Tools => crate::ui::gtk::wins::tools::tools_visible(),
    _ => tool.toggle_target(ctx).is_some_and(|target| target.get_visible()),
  }
}

fn notify_visible(tool: Tool, shown: bool) {
  TOOLTIPS.with(|slot| {
    slot.borrow_mut().retain(|(owner, weak)| {
      if *owner != tool { return true; }
      match weak.upgrade() {
        Some(btn) => {
          if tool.toggle_name().is_some() { set_toggle_tooltip(&btn, *owner, shown, TooltipStyle::Simple); }
          true
        }
        None => false,
      }
    });
  });
}

pub(crate) fn register_layout_rebuild(cb: Rc<dyn Fn()>) {
  REBUILD.with(|slot| slot.borrow_mut().push(cb));
}

pub(crate) fn notify_layout_rebuild() {
  REBUILD.with(|slot| {
    for cb in slot.borrow().iter() {
      cb();
    }
  });
}

pub(crate) fn register_edit_ui(cb: Rc<dyn Fn(bool)>) {
  EDIT_UI.with(|slot| slot.borrow_mut().push(cb));
}

fn show_edit_ui(editing: bool) {
  EDIT_UI.with(|slot| {
    for cb in slot.borrow().iter() {
      cb(editing);
    }
  });
}

pub(crate) fn is_editing_layout() -> bool {
  EDITING.get()
}

pub(crate) fn tool_from_payload(value: &gtk::glib::Value) -> Option<Tool> {
  let payload = dnd_widget::payload(value)?;
  payload.strip_prefix(DRAG_PREFIX).and_then(Tool::from_id)
}

pub(crate) fn tool_in_displayed_layout(ctx: &ToolContext, tool: Tool) -> bool {
  let layout = displayed_layout(&ctx.aps.read().set);
  [&layout.top, &layout.middle, &layout.bottom]
    .iter()
    .any(|zone| zone.iter().any(|id| id == tool.id()))
}

pub(crate) fn displayed_layout(set: &AppSettings) -> PanelLayout {
  if EDITING.get() {
    draft_layout().unwrap_or_else(|| resolve_layout(set))
  } else {
    resolve_layout(set)
  }
}

pub(crate) fn default_layout() -> PanelLayout {
  PanelLayout {
    top: vec![Tool::Processes.id().to_string()],
    middle: vec![Tool::Scanner.id().to_string(), Tool::Scroll.id().to_string(), Tool::Debugger.id().to_string(), Tool::Tools.id().to_string()],
    bottom: vec![Tool::Settings.id().to_string(), Tool::About.id().to_string()],
  }
}

pub(crate) fn resolve_layout(set: &AppSettings) -> PanelLayout {
  let Some(saved) = &set.side_panel else { return default_layout() };
  let mut seen = HashSet::new();
  let mut clean = |ids: &Vec<String>| -> Vec<String> {
    ids.iter()
      .filter_map(|id| Tool::from_id(id))
      .filter(|tool| seen.insert(*tool))
      .map(|tool| tool.id().to_string())
      .collect()
  };
  let mut layout = PanelLayout { top: clean(&saved.top), middle: clean(&saved.middle), bottom: clean(&saved.bottom) };
  let defaults = default_layout();
  let id = Tool::Tools.id();
  if ![&layout.top, &layout.middle, &layout.bottom].iter().any(|zone| zone.iter().any(|existing| existing == id)) {
    let (zone_index, index) = [0, 1, 2]
      .into_iter()
      .find_map(|index| zone(&defaults, index).iter().position(|existing| existing == id).map(|position| (index, position)))
      .unwrap_or((1, 0));
    let target = zone_mut(&mut layout, zone_index);
    target.insert(index.min(target.len()), id.to_string());
  }
  layout
}

fn zone(layout: &PanelLayout, index: usize) -> &Vec<String> {
  match index {
    0 => &layout.top,
    1 => &layout.middle,
    _ => &layout.bottom,
  }
}

fn zone_mut(layout: &mut PanelLayout, index: usize) -> &mut Vec<String> {
  match index {
    0 => &mut layout.top,
    1 => &mut layout.middle,
    _ => &mut layout.bottom,
  }
}

fn insert_into(layout: &mut PanelLayout, zone_index: usize, id: &str, index: usize) {
  if Tool::from_id(id).is_none() {
    return;
  }
  let mut at = index;
  if let Some(old) = zone(layout, zone_index).iter().position(|existing| existing == id) {
    if old < at {
      at -= 1;
    }
  }
  for i in 0..3 {
    zone_mut(layout, i).retain(|existing| existing != id);
  }
  let target = zone_mut(layout, zone_index);
  let at = at.min(target.len());
  target.insert(at, id.to_string());
}

fn remove_from(layout: &mut PanelLayout, id: &str) {
  if !Tool::from_id(id).is_some_and(Tool::is_removable) {
    return;
  }
  for i in 0..3 {
    zone_mut(layout, i).retain(|existing| existing != id);
  }
}

fn persist_layout(ctx: &ToolContext) {
  let _ = ctx.aps.read().set.export();
  notify_layout_rebuild();
}

fn reset_in(set: &mut AppSettings) {
  set.side_panel = None;
}

fn remove_in(set: &mut AppSettings, id: &str) {
  let mut layout = resolve_layout(set);
  remove_from(&mut layout, id);
  set.side_panel = Some(layout);
}

pub(crate) fn begin_layout_edit(ctx: &ToolContext) {
  if EDITING.get() {
    return;
  }
  set_draft_layout(Some(resolve_layout(&ctx.aps.read().set)));
  EDITING.set(true);
  show_edit_ui(true);
  notify_layout_rebuild();
}

pub(crate) fn commit_layout_edit(ctx: &ToolContext) {
  if !EDITING.get() {
    return;
  }
  let layout = take_draft_layout().unwrap_or_else(|| resolve_layout(&ctx.aps.read().set));
  ctx.aps.write().set.side_panel = Some(layout);
  EDITING.set(false);
  show_edit_ui(false);
  persist_layout(ctx);
}

pub(crate) fn cancel_layout_edit(ctx: &ToolContext) {
  if !EDITING.get() {
    return;
  }
  take_draft_layout();
  EDITING.set(false);
  show_edit_ui(false);
  notify_layout_rebuild();
}

pub(crate) fn reset_layout(ctx: &ToolContext) {
  if EDITING.get() {
    set_draft_layout(Some(default_layout()));
    notify_layout_rebuild();
    return;
  }
  {
    let mut aps = ctx.aps.write();
    reset_in(&mut aps.set);
  }
  persist_layout(ctx);
}

fn insert_tool(ctx: &ToolContext, zone_index: usize, id: &str, index: usize) {
  if !EDITING.get() {
    return;
  }
  edit_draft(|slot| {
    if let Some(layout) = slot.as_mut() {
      insert_into(layout, zone_index, id, index);
    }
  });
  notify_layout_rebuild();
}

pub(crate) fn remove_tool(ctx: &ToolContext, id: &str) {
  if EDITING.get() {
    edit_draft(|slot| {
      if let Some(layout) = slot.as_mut() {
        remove_from(layout, id);
      }
    });
    notify_layout_rebuild();
    return;
  }
  {
    let mut aps = ctx.aps.write();
    remove_in(&mut aps.set, id);
  }
  persist_layout(ctx);
}

pub(crate) fn rail_icon(tool: Tool, size: i32) -> gtk::Image {
  match tool {
    Tool::Processes => icons::themed("muramasa-processes-symbolic", ICON_PROCESS_BUTTON_BYTES, size),
    Tool::Scanner => icons::themed("muramasa-fishing-symbolic", ICON_SEARCH_BUTTON_BYTES, size),
    Tool::Scroll => icons::themed("muramasa-scripts-symbolic", ICON_SCROLLS_BUTTON_BYTES, size),
    Tool::Debugger => icons::themed("muramasa-debugger-symbolic", ICON_DEBUGGER_BUTTON_BYTES, size),
    Tool::Settings => icons::themed("muramasa-settings-symbolic", ICON_SETTINGS_BUTTON_BYTES, size),
    Tool::About => icons::app_logo(size),
    _ => {
      let image = gtk::Image::from_icon_name(tool.symbolic_icon());
      image.set_pixel_size(size);
      image
    }
  }
}

pub(crate) fn rail_button(tool: Tool, ctx: &ToolContext, size: i32) -> gtk::Button {
  let btn = gtk::Button::builder().child(&rail_icon(tool, size)).build();
  if tool.is_permanent() {
    btn.set_widget_name(TOOLS_NAME);
  }
  set_initial_tooltip(tool, &btn, ctx);
  register_tool_tooltip(tool, &btn, ctx);
  let context = ctx.clone();
  btn.connect_clicked(move |_| tool.activate(&context));
  install_drag_source(&btn, tool, gtk::gdk::DragAction::MOVE, is_editing_layout);
  install_panel_menu(&btn, ctx);
  btn
}

fn set_initial_tooltip(tool: Tool, btn: &gtk::Button, ctx: &ToolContext) {
  match tool {
    Tool::Scanner | Tool::Scroll | Tool::Debugger | Tool::Tools => set_toggle_tooltip(btn, tool, tool_visible(tool, ctx), TooltipStyle::Simple),
    Tool::SavedLocations => register_saved_locations_tooltip(btn),
    _ => set_tool_tooltip(btn, tool, None, TooltipStyle::Simple),
  }
}

fn register_tool_tooltip(tool: Tool, btn: &gtk::Button, ctx: &ToolContext) {
  match tool {
    Tool::Scanner | Tool::Scroll | Tool::Debugger | Tool::Tools => register_rail_tooltip(tool, btn, ctx),
    _ => {}
  }
}

fn install_drag_source(btn: &gtk::Button, tool: Tool, action: gtk::gdk::DragAction, enabled: impl Fn() -> bool + 'static) {
  let payload = format!("{DRAG_PREFIX}{}", tool.id());
  let label = tool.label();
  DragSpec::new(action, move || payload.clone(), move || label.clone())
    .enabled_when(enabled)
    .source_class(Strings::DndCssSource.get())
    .install(btn);
}

fn panel_menu_model() -> gtk::gio::Menu {
  let menu = gtk::gio::Menu::new();
  menu.append(Some(&Strings::PanelEditLayout.get()), Some("panel.edit"));
  menu.append(Some(&Strings::PanelReset.get()), Some("panel.reset"));
  menu
}

pub(crate) fn install_panel_menu<W>(widget: &W, ctx: &ToolContext)
where
  W: IsA<gtk::Widget> + Clone,
{
  let action_group = gtk::gio::SimpleActionGroup::new();

  let edit_action = gtk::gio::SimpleAction::new("edit", None);
  {
    let ctx_c = ctx.clone();
    edit_action.connect_activate(move |_, _| begin_layout_edit(&ctx_c));
  }
  action_group.add_action(&edit_action);

  let reset_action = gtk::gio::SimpleAction::new("reset", None);
  {
    let ctx_c = ctx.clone();
    reset_action.connect_activate(move |_, _| reset_layout(&ctx_c));
  }
  action_group.add_action(&reset_action);

  let popover = gtk::PopoverMenu::from_model(Some(&panel_menu_model()));
  popover.insert_action_group("panel", Some(&action_group));
  let anchor = widget.clone().upcast::<gtk::Widget>();
  popover.set_parent(&anchor);

  let gesture = gtk::GestureClick::new();
  gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
  let popover_c = popover.clone();
  let anchor_c = anchor.clone();
  let edit_action_c = edit_action.clone();
  gesture.connect_pressed(move |gesture, _, x, y| {
    gesture.set_state(gtk::EventSequenceState::Claimed);
    edit_action_c.set_enabled(!is_editing_layout());
    if let Some(p) = anchor_c.compute_point(&anchor_c, &gtk::graphene::Point::new(x as f32, y as f32)) {
      popover_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
    }
    popover_c.popup();
  });
  widget.add_controller(gesture);
}

pub(crate) fn tile(flow: &gtk::FlowBox, tool: Tool, ctx: &ToolContext, mode: TileMode) -> gtk::Button {
  let content = gtk::Box::new(gtk::Orientation::Vertical, crate::CONSTS.ipad / 2);
  content.set_halign(gtk::Align::Center);
  content.set_valign(gtk::Align::Center);
  let image = rail_icon(tool, 24);
  content.append(&image);
  let text = gtk::Label::new(Some(&tool.label()));
  text.set_justify(gtk::Justification::Center);
  text.set_wrap(true);
  content.append(&text);
  let button = gtk::Button::builder().child(&content).build();
  set_tool_tooltip(&button, tool, None, TooltipStyle::Described);
  button.set_widget_name(tool.id());
  button.add_css_class("flat");
  button.set_size_request(150, 64);
  match mode {
    TileMode::Launch => {
      let context = ctx.clone();
      button.connect_clicked(move |_| tool.activate(&context));
      install_drag_source(&button, tool, gtk::gdk::DragAction::COPY, is_editing_layout);
    }
    TileMode::Palette => {
      button.set_can_focus(false);
      let ctx_c = ctx.clone();
      install_drag_source(&button, tool, gtk::gdk::DragAction::COPY, move || {
        is_editing_layout() && !tool_in_displayed_layout(&ctx_c, tool)
      });
      let sync: Rc<dyn Fn()> = {
        let button_c = button.clone();
        let ctx_c = ctx.clone();
        Rc::new(move || {
          let present = tool_in_displayed_layout(&ctx_c, tool);
          button_c.set_sensitive(!present);
          if tool != Tool::SavedLocations {
            if present {
              set_tool_tooltip(&button_c, tool, Some(&Strings::PanelTileAlreadyAdded.get()), TooltipStyle::Described);
            } else {
              set_tool_tooltip(&button_c, tool, None, TooltipStyle::Described);
            }
          }
        })
      };
      register_layout_rebuild(sync.clone());
      sync();
    }
  }
  if tool == Tool::SavedLocations {
    register_saved_locations_tile_tooltip(&button);
  }
  flow.append(&button);
  button
}

fn rail_children(zone: &gtk::Box) -> Vec<gtk::Button> {
  let items = zone.observe_children();
  (0..items.n_items())
    .filter_map(|index| items.item(index).and_then(|item| item.downcast::<gtk::Button>().ok()))
    .collect()
}

fn insertion_index(zone: &gtk::Box, y: f64) -> usize {
  let buttons = rail_children(zone);
  for (index, btn) in buttons.iter().enumerate() {
    let allocation = btn.allocation();
    if (y as i32) < allocation.y() + allocation.height() / 2 {
      return index;
    }
  }
  buttons.len()
}

pub(crate) fn install_drop_target(zone: &gtk::Box, zone_index: usize, ctx: &ToolContext) {
  dnd_widget::ensure_css();
  let target = gtk::DropTarget::new(gtk::glib::Type::STRING, gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE);
  let zone_c = zone.clone();
  let highlight = Rc::new(dnd_widget::DropHighlight::new());

  let clear: Rc<dyn Fn()> = {
    let highlight = highlight.clone();
    Rc::new(move || highlight.clear())
  };

  {
    let zone_c = zone_c.clone();
    let highlight = highlight.clone();
    let clear = clear.clone();
    target.connect_motion(move |_, _, y| {
      clear();
      if !is_editing_layout() {
        return gtk::gdk::DragAction::NONE;
      }
      let buttons = rail_children(&zone_c);
      let index = insertion_index(&zone_c, y);
      let (widget, class) = if index < buttons.len() {
        (buttons[index].clone().upcast::<gtk::Widget>(), Strings::DndCssAbove.get())
      } else if let Some(last) = buttons.last() {
        (last.clone().upcast::<gtk::Widget>(), Strings::DndCssBelow.get())
      } else {
        (zone_c.clone().upcast(), Strings::DndCssHover.get())
      };
      highlight.set(&widget, &[class.as_str()]);
      gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE
    });
  }

  {
    let clear = clear.clone();
    target.connect_leave(move |_| clear());
  }

  {
    let clear = clear.clone();
    let ctx_c = ctx.clone();
    target.connect_drop(move |_, value, _, y| {
      clear();
      if !is_editing_layout() {
        return false;
      }
      let Some(id) = tool_from_payload(value) else { return false };
      let index = insertion_index(&zone_c, y);
      let context = ctx_c.clone();
      gtk::glib::idle_add_local_once(move || insert_tool(&context, zone_index, id.id(), index));
      true
    });
  }

  zone.add_controller(target);
}

#[cfg(test)]
mod tests {
  use super::*;

  fn test_context() -> ToolContext {
    ToolContext {
      mwin: gtk::ApplicationWindow::builder().build(),
      aps: Arc::new(RwLock::new(crate::AppState::default())),
      scanner: gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
      scroll: gtk::Box::new(gtk::Orientation::Vertical, 0),
      dbg: gtk::Box::new(gtk::Orientation::Vertical, 0),
      script_eng: gtk::ApplicationWindow::builder().build(),
      css_provider: gtk::CssProvider::new(),
      dbg_font_css: gtk::CssProvider::new(),
      ed_font_css: gtk::CssProvider::new(),
      ui_font_css: gtk::CssProvider::new(),
    }
  }

  fn grid_flows(grid: &gtk::Box) -> Vec<gtk::FlowBox> {
    (0..grid.observe_children().n_items())
      .filter_map(|index| grid.observe_children().item(index).and_then(|item| item.downcast::<gtk::FlowBox>().ok()))
      .collect()
  }

  fn find_tile(flows: &[gtk::FlowBox], id: &str) -> gtk::Button {
    flows
      .iter()
      .flat_map(|flow| {
        let items = flow.observe_children();
        (0..items.n_items()).filter_map(move |index| {
          items
            .item(index)
            .and_then(|item| item.downcast::<gtk::FlowBoxChild>().ok())
            .and_then(|child| child.child())
            .and_then(|widget| widget.downcast::<gtk::Button>().ok())
        })
      })
      .find(|button| button.widget_name().as_str() == id)
      .expect("the tile exists")
  }

  fn tile_visible(button: &gtk::Button) -> bool {
    button
      .parent()
      .and_then(|parent| parent.downcast::<gtk::FlowBoxChild>().ok())
      .map(|child| child.is_visible())
      .unwrap_or_else(|| button.is_visible())
  }

  #[test]
  fn every_tool_id_round_trips() {
    for tool in Tool::ALL {
      assert_eq!(Tool::from_id(tool.id()), Some(tool));
    }
  }

  #[test]
  fn every_tool_has_a_distinct_description() {
    let mut seen = HashSet::new();
    for tool in Tool::ALL {
      let description = tool.description();
      assert!(!description.trim().is_empty());
      assert_ne!(description, tool.label());
      assert!(seen.insert(description), "duplicate description for {}", tool.id());
    }
  }

  #[test]
  fn single_instance_tools_are_complete() {
    let singles: Vec<Tool> = Tool::ALL.iter().copied().filter(|tool| tool.is_single_instance()).collect();
    assert_eq!(singles, vec![
      Tool::Processes, Tool::Tools, Tool::Strings, Tool::Modules, Tool::ResolveSymbols, Tool::Breakpoints,
      Tool::ValueConverter, Tool::PointerScan, Tool::ModuleXref, Tool::InstructionXref,
      Tool::Assistant, Tool::SavedLocations, Tool::DebugLog, Tool::NotificationLog,
      Tool::DrawingStudio, Tool::ScriptEngine, Tool::Settings, Tool::Changelog, Tool::About,
    ]);
    for tool in [Tool::Watchpoint, Tool::InstructionTrace, Tool::ScriptEditor, Tool::StructCompare] {
      assert!(!tool.is_single_instance());
    }
  }

  #[test]
  fn singleton_windows_toggle_and_keep_widget_state_after_close() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let win = gtk::ApplicationWindow::builder().build();
      let entry = gtk::Entry::new();
      win.set_child(Some(&entry));
      let shown = Rc::new(Cell::new(0));
      let hidden = Rc::new(Cell::new(0));
      let on_show = {
        let shown = shown.clone();
        Rc::new(move || shown.set(shown.get() + 1))
      };
      let on_hide = {
        let hidden = hidden.clone();
        Rc::new(move || hidden.set(hidden.get() + 1))
      };
      register_singleton_window_with(Tool::About, &win, on_show, on_hide);
      win.present();
      entry.set_text("keep me");

      assert!(toggle_singleton_window(Tool::About));
      assert!(!win.is_visible());
      assert_eq!(hidden.get(), 1);

      assert!(toggle_singleton_window(Tool::About));
      assert!(win.is_visible());
      assert_eq!(singleton_window_handle(Tool::About), Some(win.upcast::<gtk::Window>()));
      assert_eq!(entry.text().as_str(), "keep me");
      assert_eq!(shown.get(), 2);
    });
  }

  #[test]
  fn strings_uses_a_text_icon() {
    assert_eq!(Tool::Strings.symbolic_icon(), "format-text-plaintext-symbolic");
  }

  #[test]
  fn analysis_tools_have_distinct_icons() {
    let icons: Vec<&str> = [Tool::ResolveSymbols, Tool::PointerScan, Tool::ModuleXref, Tool::InstructionXref]
      .iter()
      .map(|tool| tool.symbolic_icon())
      .collect();
    assert_eq!(icons, vec![
      "accessories-character-map-symbolic",
      "find-location-symbolic",
      "insert-link-symbolic",
      "go-jump-symbolic",
    ]);
    assert_eq!(icons.iter().collect::<HashSet<_>>().len(), icons.len());
  }

  #[test]
  fn default_layout_contains_the_movable_tools_button() {
    let layout = default_layout();
    let ids: Vec<&String> = layout.top.iter().chain(layout.middle.iter()).chain(layout.bottom.iter()).collect();
    for id in &ids {
      assert!(Tool::from_id(id).is_some());
    }
    assert!(ids.iter().any(|id| *id == Tool::Tools.id()));
    assert_eq!(zone(&layout, 1).len(), 4);
  }

  #[test]
  fn stale_and_duplicate_ids_are_filtered() {
    let mut set = AppSettings::default();
    set.side_panel = Some(PanelLayout {
      top: vec!["processes".into(), "removed_tool".into(), "processes".into(), "tools".into()],
      middle: vec!["scroll".into(), "scroll".into()],
      bottom: Vec::new(),
    });
    let resolved = resolve_layout(&set);
    assert_eq!(resolved.top, vec!["processes", "tools"]);
    assert_eq!(resolved.middle, vec!["scroll"]);
    assert!(resolved.bottom.is_empty());
  }

  #[test]
  fn drag_payloads_resolve_to_tools() {
    assert_eq!(tool_from_payload(&"muramasa-tool:scanner".to_value()), Some(Tool::Scanner));
    assert_eq!(tool_from_payload(&"muramasa-tool:unknown".to_value()), None);
  }

  #[test]
  fn the_panel_menu_has_only_edit_and_reset() {
    assert_eq!(panel_menu_model().n_items(), 2);
  }

  #[test]
  fn target_tools_are_offered_in_the_tools_window() {
    assert_eq!(Tool::Scanner.category(), Some("Target"));
    assert_eq!(Tool::Scroll.category(), Some("Target"));
    assert_eq!(Tool::Debugger.category(), Some("Target"));
    assert_eq!(Tool::Tools.category(), None);
  }

  #[test]
  fn only_the_tools_button_cannot_be_removed() {
    assert!(Tool::Scanner.is_removable());
    assert!(Tool::Scroll.is_removable());
    assert!(Tool::Debugger.is_removable());
    assert!(!Tool::Tools.is_removable());

    let mut layout = default_layout();
    remove_from(&mut layout, Tool::Scanner.id());
    assert!(![&layout.top, &layout.middle, &layout.bottom].iter().flat_map(|zone| zone.iter()).any(|id| id == Tool::Scanner.id()));
    remove_from(&mut layout, Tool::Tools.id());
    assert!([&layout.top, &layout.middle, &layout.bottom].iter().flat_map(|zone| zone.iter()).any(|id| id == Tool::Tools.id()));
  }

  #[test]
  fn a_missing_layout_resolves_to_defaults() {
    let set = AppSettings::default();
    assert_eq!(resolve_layout(&set), default_layout());
  }

  #[test]
  fn layout_edits_are_staged_and_cancel_restores_the_saved_layout() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let saved = PanelLayout {
        top: vec!["processes".into()],
        middle: vec!["tools".into(), "scanner".into()],
        bottom: Vec::new(),
      };
      ctx.aps.write().set.side_panel = Some(saved.clone());

      begin_layout_edit(&ctx);
      assert!(is_editing_layout());
      insert_tool(&ctx, 0, "strings", 0);
      insert_tool(&ctx, 0, Tool::Tools.id(), 0);
      assert_eq!(displayed_layout(&ctx.aps.read().set).top.first().map(String::as_str), Some("tools"));
      assert_eq!(ctx.aps.read().set.side_panel.as_ref().unwrap().top, saved.top);
      assert_eq!(ctx.aps.read().set.side_panel.as_ref().unwrap().middle, saved.middle);

      cancel_layout_edit(&ctx);
      assert!(!is_editing_layout());
      assert_eq!(displayed_layout(&ctx.aps.read().set), resolve_layout(&ctx.aps.read().set));
    });
  }

  #[test]
  fn reset_and_remove_update_the_saved_layout_directly() {
    let mut set = AppSettings::default();
    set.side_panel = Some(PanelLayout { top: vec!["strings".into()], middle: Vec::new(), bottom: Vec::new() });
    reset_in(&mut set);
    assert!(set.side_panel.is_none());

    set.side_panel = Some(default_layout());
    remove_in(&mut set, Tool::Scroll.id());
    {
      let layout = set.side_panel.as_ref().unwrap();
      assert!(![&layout.top, &layout.middle, &layout.bottom].iter().flat_map(|zone| zone.iter()).any(|id| id == Tool::Scroll.id()));
    }
    remove_in(&mut set, Tool::Tools.id());
    let layout = set.side_panel.as_ref().unwrap();
    assert!([&layout.top, &layout.middle, &layout.bottom].iter().flat_map(|zone| zone.iter()).any(|id| id == Tool::Tools.id()));
  }

  #[test]
  fn reset_stages_the_default_layout_during_an_active_edit() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let saved = PanelLayout { top: vec!["strings".into()], middle: Vec::new(), bottom: Vec::new() };
      ctx.aps.write().set.side_panel = Some(saved.clone());

      begin_layout_edit(&ctx);
      reset_layout(&ctx);
      assert!(is_editing_layout());
      assert_eq!(displayed_layout(&ctx.aps.read().set), default_layout());
      assert_eq!(ctx.aps.read().set.side_panel, Some(saved));
      cancel_layout_edit(&ctx);
    });
  }

  #[test]
  fn adding_removing_and_reordering_uses_stable_ids() {
    let mut layout = default_layout();
    insert_into(&mut layout, 1, "strings", 2);
    insert_into(&mut layout, 0, "watchpoint", 0);
    insert_into(&mut layout, 2, "tools", 0);
    assert_eq!(layout.top, vec!["watchpoint", "processes"]);
    assert_eq!(layout.middle, vec!["scanner", "scroll", "strings", "debugger"]);
    assert_eq!(layout.bottom.first().map(String::as_str), Some("tools"));

    remove_from(&mut layout, "strings");
    assert!(!layout.middle.iter().any(|id| id == "strings"));

    insert_into(&mut layout, 0, "processes", 0);
    assert_eq!(layout.top, vec!["processes", "watchpoint"]);
    assert_eq!(layout.top.iter().filter(|id| **id == "processes").count(), 1);
  }

  #[test]
  fn the_panel_builds_each_zone_and_includes_the_tools_button() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let rail = crate::ui::gtk::vpanel::vpanel_ui(&ctx);
      assert_eq!(rail.widget_name(), RAIL_NAME);
      let controls = crate::ui::gtk::vpanel::layout_controls_ui(&ctx);
      assert!(controls.has_css_class("panel-edit-controls"));
      assert!(!controls.is_visible());
      let zones: Vec<gtk::Box> = (0..rail.observe_children().n_items())
        .filter_map(|index| rail.observe_children().item(index).and_then(|item| item.downcast::<gtk::Box>().ok()))
        .collect();
      assert_eq!(zones.len(), 3);
      assert_eq!(zones[0].observe_children().n_items(), 1);
      assert_eq!(zones[1].observe_children().n_items(), 4);
      assert_eq!(zones[2].observe_children().n_items(), 2);
      assert_eq!(zones[1].observe_children().item(3).and_then(|item| item.downcast::<gtk::Button>().ok()).map(|btn| btn.widget_name().to_string()), Some(TOOLS_NAME.to_string()));
    });
  }

  #[test]
  fn the_edit_palette_reuses_the_tools_catalog_and_appears_only_while_editing() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let grid = crate::ui::gtk::wins::tools::tools_grid(&ctx, TileMode::Palette);
      let flows = grid_flows(&grid);
      assert_eq!(flows[0].observe_children().n_items(), 4);

      let palette = crate::ui::gtk::wins::tools::tools_palette_ui(&ctx);
      assert!(palette.has_css_class("tool-edit-palette"));
      assert!(!palette.is_visible());

      begin_layout_edit(&ctx);
      assert!(palette.is_visible());
      cancel_layout_edit(&ctx);
      assert!(!palette.is_visible());
    });
  }

  #[test]
  fn palette_tiles_do_not_launch_tools_and_track_duplicates() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let grid = crate::ui::gtk::wins::tools::tools_grid(&ctx, TileMode::Palette);
      let flows = grid_flows(&grid);
      let scanner = find_tile(&flows, Tool::Scanner.id());
      let strings = find_tile(&flows, Tool::Strings.id());
      assert!(!scanner.is_sensitive());
      assert!(strings.is_sensitive());
      let scanner_tip = scanner.tooltip_text().expect("scanner tile tooltip");
      assert!(scanner_tip.contains(Tool::Scanner.description()));
      let strings_tip = strings.tooltip_text().expect("strings tile tooltip");
      assert!(strings_tip.contains(Tool::Strings.description()));

      ctx.scanner.set_visible(false);
      scanner.emit_clicked();
      assert!(!ctx.scanner.get_visible());

      begin_layout_edit(&ctx);
      insert_tool(&ctx, 0, Tool::Strings.id(), 0);
      assert!(!strings.is_sensitive());
      cancel_layout_edit(&ctx);
      assert!(strings.is_sensitive());
    });
  }

  #[test]
  fn tool_tiles_do_not_advertise_drag_add() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      for mode in [TileMode::Launch, TileMode::Palette] {
        let grid = crate::ui::gtk::wins::tools::tools_grid(&ctx, mode);
        let flows = grid_flows(&grid);
        let scanner = find_tile(&flows, Tool::Scanner.id());
        let tip = scanner.tooltip_text().expect("scanner tile tooltip");
        assert!(!tip.contains("Drag onto the side panel to add"));
        assert!(tip.contains(Tool::Scanner.description()));
        let saved = find_tile(&flows, Tool::SavedLocations.id());
        let saved_tip = saved.tooltip_text().expect("saved locations tile tooltip");
        assert!(saved_tip.contains(Tool::SavedLocations.description()));
      }
    });
  }

  #[test]
  fn tools_are_searchable_without_rebuilding_tiles() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let grid = crate::ui::gtk::wins::tools::tools_grid(&ctx, TileMode::Palette);
      let search = (0..grid.observe_children().n_items())
        .filter_map(|index| grid.observe_children().item(index).and_then(|item| item.downcast::<gtk::SearchEntry>().ok()))
        .next()
        .expect("the grid has a search entry");
      assert_eq!(search.widget_name().as_str(), TOOL_SEARCH_NAME);
      let flows = grid_flows(&grid);
      let scanner = find_tile(&flows, Tool::Scanner.id());
      let pointer = find_tile(&flows, Tool::PointerScan.id());
      assert!(tile_visible(&scanner));
      assert!(tile_visible(&pointer));

      search.set_text("pointer");
      search.emit_by_name::<()>("search-changed", &[]);
      assert!(!tile_visible(&scanner));
      assert!(tile_visible(&pointer));

      search.set_text("");
      search.emit_by_name::<()>("search-changed", &[]);
      assert!(tile_visible(&scanner));
      assert!(tile_visible(&pointer));
    });
  }

  #[test]
  fn rail_buttons_are_built_from_the_registry() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let ctx = test_context();
      let btn = rail_button(Tool::Watchpoint, &ctx, 20);
      assert_eq!(btn.tooltip_text().as_deref(), Some("Watchpoint"));
      ctx.scanner.set_visible(false);
      let scanner = rail_button(Tool::Scanner, &ctx, 20);
      assert_eq!(scanner.tooltip_text().as_deref(), Some("Show Scanner"));
      let saved = rail_button(Tool::SavedLocations, &ctx, 20);
      let saved_tip = saved.tooltip_text().expect("saved locations tooltip");
      assert!(saved_tip.starts_with("Show ") || saved_tip.starts_with("Hide "));
      assert!(!saved_tip.contains('\n'));
      let pinned = rail_button(Tool::Tools, &ctx, 20);
      assert_eq!(pinned.widget_name(), TOOLS_NAME);
      let zone = gtk::Box::new(gtk::Orientation::Vertical, 0);
      install_drop_target(&zone, 0, &ctx);
      assert_eq!(zone.observe_children().n_items(), 0);
    });
  }
}
