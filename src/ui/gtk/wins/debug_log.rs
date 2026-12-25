use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crate::AppState;

struct LogPoller {
  source: RefCell<Option<gtk::glib::SourceId>>,
  alive: Cell<bool>,
}

impl LogPoller {
  fn new() -> Self {
    Self { source: RefCell::new(None), alive: Cell::new(true) }
  }

  fn stop(&self) {
    self.alive.set(false);
    if let Some(source) = self.source.borrow_mut().take() {
      source.remove();
    }
  }
}

// ── Debug log window ───────────────────────────────────────────────────────

/// Write the live module state back into the settings and flush it to disk.
///
/// Only deviations from the compiled-in defaults are stored, so a module added
/// by a later build keeps its own default instead of being pinned to whatever
/// this build happened to ship.
fn persist_modules(aps: &Arc<RwLock<AppState>>) {
  aps.write().set.log_modules = crate::diag::overrides();
  let _ = aps.read().set.export();
}

/// One row of the toggles list: a checkbox and the label that names it.
///
/// A `CheckButton` rather than a `Switch` because a group's row has to be able
/// to say "some of these are on".  `GtkSwitch` is two-state in GTK4;
/// `GtkCheckButton` has the third state, and using one widget for the whole list
/// beats having a header row that looks like a different kind of control.
fn toggle_row(label: &str, tooltip: Option<String>, indent: bool, heading: bool) -> (gtk::Box, gtk::CheckButton) {
  let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let btn = gtk::CheckButton::new();
  btn.set_valign(gtk::Align::Center);
  let lbl = gtk::Label::new(Some(label));
  lbl.set_xalign(0.0);
  lbl.set_hexpand(true);
  if indent {
    lbl.set_margin_start(8);
  }
  if heading {
    lbl.add_css_class("heading");
  }
  if let Some(t) = tooltip {
    lbl.set_tooltip_text(Some(&t));
  }
  row.append(&btn);
  row.append(&lbl);
  (row, btn)
}


/// One checkbox in the toggles list, kept together with the key it stands for so
/// the whole list can be re-read from the module table without having to match
/// on widget names.
#[derive(Clone)]
struct ModuleSwitch {
  key: &'static str,
  is_group: bool,
  button: gtk::CheckButton,
}

/// The popover's contents, plus the checkboxes in them.
///
/// The button list is kept beside the widget rather than discovered from it,
/// because the two things that need it -- the reset button and the popover's own
/// open handler -- have to re-read state, and the module table is the authority.
/// Walking the widget tree to work that out would be a second, silently-different
/// copy of the same mapping.
#[derive(Clone)]
struct ModulesList {
  view: gtk::ScrolledWindow,
  buttons: Rc<Vec<ModuleSwitch>>,
  syncing: Rc<Cell<bool>>,
}

impl ModulesList {
  /// Re-read the live module state into every checkbox.
  ///
  /// Members first, groups second: a member being switched off has to be visible
  /// before its group is recomputed, or a group that is still fully on would
  /// read as mixed for the length of a frame.  One shared guard covers the whole
  /// pass, so no intermediate state is observable at all.
  fn refresh(&self) {
    self.syncing.set(true);
    for entry in self.buttons.iter().filter(|e| !e.is_group) {
      entry.button.set_active(crate::diag::enabled(entry.key));
    }
    for entry in self.buttons.iter().filter(|e| e.is_group) {
      set_group_button(&entry.button, entry.key);
    }
    self.syncing.set(false);
  }
}

/// Show what a group's members currently add up to on the group's checkbox.
///
/// `inconsistent` and `active` are independent properties, so each arm clears the
/// other: leaving a stale one set is how a group ends up showing neither "on"
/// nor "mixed".
fn set_group_button(btn: &gtk::CheckButton, group_key: &str) {
  match crate::diag::group_state(group_key) {
    crate::diag::GroupState::AllOn => {
      btn.set_inconsistent(false);
      btn.set_active(true);
    }
    crate::diag::GroupState::Mixed => {
      btn.set_active(false);
      btn.set_inconsistent(true);
    }
    crate::diag::GroupState::AllOff => {
      btn.set_inconsistent(false);
      btn.set_active(false);
    }
  }
}

/// Build the module-toggles list: one tri-state checkbox per group, one checkbox
/// per module beneath it.
fn build_modules_list(aps: Arc<RwLock<AppState>>) -> ModulesList {
  let consts = crate::CONSTS.clone();
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
  vbox.set_margin_all(consts.ipad * 2);

  // Raised while the list is writing checkbox states itself, so a programmatic
  // `set_active` does not come back through a handler and fight the state that
  // was just computed.
  let syncing = Rc::new(Cell::new(false));

  // ── Pass 1: layout. ───────────────────────────────────────────────────────
  // Handlers are wired in pass 2 so that all of them can see the finished button
  // list, which the reset button needs in order to re-read state.
  let mut all: Vec<ModuleSwitch> = Vec::new();
  let mut groups: Vec<(&'static str, gtk::CheckButton, Vec<gtk::CheckButton>)> = Vec::new();
  let mut module_rows: Vec<(gtk::CheckButton, &'static str, &'static str, gtk::CheckButton)> = Vec::new();

  for group in crate::diag::GROUPS {
    let (group_row, group_btn) = toggle_row(group.name, None, false, true);
    set_group_button(&group_btn, group.key);
    vbox.append(&group_row);
    all.push(ModuleSwitch { key: group.key, is_group: true, button: group_btn.clone() });

    let mut members: Vec<gtk::CheckButton> = Vec::new();
    for module in crate::diag::modules_in(group.key) {
      // The tooltip lists the line prefixes the module claims, which is the only
      // thing that makes the mapping from a module name to actual output legible.
      let (row, btn) = toggle_row(module.name, Some(module.prefixes.join("\n")), true, false);
      btn.set_active(crate::diag::enabled(module.key));
      vbox.append(&row);
      all.push(ModuleSwitch { key: module.key, is_group: false, button: btn.clone() });
      module_rows.push((btn.clone(), module.key, group.key, group_btn.clone()));
      members.push(btn);
    }
    groups.push((group.key, group_btn, members));

    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
  }

  // ── Pass 2: behaviour. ────────────────────────────────────────────────────
  for (btn, key, group_key, group_btn) in module_rows {
    let syncing = syncing.clone();
    let aps_c = aps.clone();
    btn.connect_toggled(move |btn| {
      if syncing.get() {
        return;
      }
      crate::diag::set_enabled(key, btn.is_active());
      set_group_button(&group_btn, group_key);
      persist_modules(&aps_c);
    });
  }

  for (group_key, group_btn, members) in groups {
    let syncing = syncing.clone();
    let aps_c = aps.clone();
    group_btn.connect_toggled(move |btn| {
      if syncing.get() {
        return;
      }
      // A group the user clicks goes fully on or fully off.  Clicking a mixed
      // group lands on "off", which is what GTK itself does with an inconsistent
      // check button, and is at least a state the user can see and undo.
      let on = btn.is_active();
      crate::diag::set_group(group_key, on);
      // Under the guard, so the members adopt the new state without re-entering
      // `set_group` once per member.
      syncing.set(true);
      for member in &members {
        member.set_active(on);
      }
      syncing.set(false);
      set_group_button(btn, group_key);
      persist_modules(&aps_c);
    });
  }

  let view = gtk::ScrolledWindow::new();
  view.set_child(Some(&vbox));
  view.set_propagate_natural_height(true);
  view.set_max_content_height(520);
  view.set_hscrollbar_policy(gtk::PolicyType::Never);

  let list = ModulesList { view, buttons: Rc::new(all), syncing };

  // ── Pass 3: the reset button, which needs the finished button list. ───────
  let reset_btn = gtk::Button::with_label("Reset to defaults");
  reset_btn.set_hexpand(true);
  {
    let list = list.clone();
    let aps_c = aps.clone();
    reset_btn.connect_clicked(move |_| {
      crate::diag::reset_to_defaults();
      list.refresh();
      persist_modules(&aps_c);
    });
  }
  vbox.append(&reset_btn);

  list
}

pub fn debug_log_window(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::DebugLog) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mwin)
    .modal(false)
    .resizable(true)
    .title("Debug Log")
    .default_width(700)
    .default_height(500)
    .build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let clear_btn = gtk::Button::with_label("Clear");

  // Module toggles.  The list lives in a popover rather than the window body
  // because the log text is what this window is for; the toggles are a
  // setting, not part of the output.
  let modules_popover = gtk::Popover::new();
  let modules_list = build_modules_list(aps.clone());
  modules_popover.set_child(Some(&modules_list.view));
  // The module state is process-global and this window can sit behind the rest of
  // the app for a whole session, so the checkboxes are re-read on open rather
  // than trusted to still match what the table says.
  {
    let list = modules_list.clone();
    modules_popover.connect_show(move |_| list.refresh());
  }
  let modules_btn = gtk::MenuButton::builder()
    .icon_name("open-menu-symbolic")
    .tooltip_text("Choose which logging modules are shown")
    .popover(&modules_popover)
    .build();
  header.pack_start(&modules_btn);
  header.pack_start(&clear_btn);

  let text_view = gtk::TextView::new();
  text_view.set_editable(false);
  text_view.set_monospace(true);
  text_view.add_css_class("ed-mono");
  text_view.set_wrap_mode(gtk::WrapMode::None);
  text_view.set_cursor_visible(false);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_child(Some(&text_view));
  scrolled.set_hexpand(true);
  scrolled.set_vexpand(true);
  scrolled.set_margin_all(consts.margin);

  win.set_child(Some(&scrolled));

  let poller = Rc::new(LogPoller::new());

  let buf = text_view.buffer().clone();
  let buf_changed = buf.clone();
  let buf_poll = buf.clone();
  let buf_clear = buf.clone();

  // Auto-scroll to bottom on new content
  let vadj = scrolled.vadjustment();
  let vadj_poller = poller.clone();
  buf_changed.connect_changed(move |_b| {
    if !vadj_poller.alive.get() {
      return;
    }
    let max = vadj.upper() - vadj.page_size();
    if max > 0.0 {
      vadj.set_value(max);
    }
  });

  // Poll for new log entries every 250 ms
  let seen: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
  let seen_c = seen.clone();
  let source = {
    let poller = poller.clone();
    gtk::glib::source::timeout_add_local(std::time::Duration::from_millis(250), move || {
      if !poller.alive.get() {
        return gtk::glib::ControlFlow::Break;
      }
      let s = *seen_c.borrow();
      let count = crate::diag::len();
      if count > s {
        let lines = crate::diag::read_since(s);
        *seen_c.borrow_mut() = count;
        let mut text = String::new();
        for line in &lines {
          text.push_str(line);
          text.push('\n');
        }
        let mut end = buf_poll.end_iter();
        buf_poll.insert_markup(&mut end, &text);
      }
      // Only where there is no stderr tee for these to have come through.  `log_mm!`
      // writes to stderr *and* to the `mm` crate's own buffer, so on a tee'd
      // platform draining it here would print every `mm` line in the window twice.
      #[cfg(not(any(unix, windows)))]
      {
        // Nothing has filtered these, so the module filter is applied here instead.
        let mm_lines: Vec<String> = black_box::mm_log_drain().into_iter().filter(|line| crate::diag::passes(line)).collect();
        if !mm_lines.is_empty() {
          let mut text = String::new();
          for line in &mm_lines {
            text.push_str(line);
            text.push('\n');
          }
          let mut end = buf_poll.end_iter();
          buf_poll.insert_markup(&mut end, &text);
        }
      }
      gtk::glib::ControlFlow::Continue
    })
  };
  *poller.source.borrow_mut() = Some(source);

  // Clear button
  clear_btn.connect_clicked(move |_| {
    crate::diag::clear();
    black_box::mm_log_clear();
    buf_clear.set_text("");
    *seen.borrow_mut() = 0;
  });

  let poller_destroy = poller.clone();
  win.connect_destroy(move |_| poller_destroy.stop());

  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::DebugLog, &win);
  win.present();
}