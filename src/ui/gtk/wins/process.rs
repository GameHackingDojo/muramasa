use crate::AppState;
use kutility::gtk::ChMsg;
use crate::ui::gtk::modes;
use crate::ui::gtk::strings::Strings;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, rc::Rc, sync::Arc};

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct FavProc {
  pub name: String,
  pub autoattach: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InjectMethod {
  OsApi,
  ManualMap,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcIntent {
  Attach,
  Inject,
}

/// The two states of the process row's favourite glyph, owned here so the row
/// and the Favourite tab cannot drift apart.
fn set_fav_glyph(lbl: &gtk::Label, active: bool) {
  lbl.set_text(if active { "★" } else { "☆" });
}

fn fav_glyph(active: bool) -> gtk::Label {
  let lbl = gtk::Label::new(None);
  lbl.add_css_class("proc-glyph");
  set_fav_glyph(&lbl, active);
  lbl
}

/// The process row's auto-attach glyph.
///
/// The U+26A1 + U+FE0E (text-presentation) cluster is only resolved on Windows
/// when a font carrying it (Segoe UI Symbol) is the primary family: Pango will
/// not hand a variation-selector cluster to a later fallback family, so it
/// tofu'd whenever Ubuntu Sans was the active UI font. Give this one label a
/// symbol-first family.
fn aa_glyph() -> gtk::Label {
  let lbl = gtk::Label::new(Some("⚡\u{FE0E}"));
  lbl.add_css_class("proc-glyph");
  #[cfg(target_os = "windows")]
  lbl.add_css_class("proc-aa");
  lbl
}

mod proc_obj {
  use std::cell::RefCell;

  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;

  use crate::ui::gtk::wins::process;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = process::ProcObject)]
  pub struct ProcObject {
    #[property(get, set)]
    name: RefCell<String>,
    #[property(get, set)]
    id: RefCell<i32>,
    #[property(get, set)]
    path: RefCell<Option<String>>,
    #[property(get, set)]
    wine: RefCell<bool>,
    #[property(get, set)]
    root: RefCell<bool>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ProcObject {
    const NAME: &str = "ProcObject";
    type Type = process::ProcObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ProcObject {}
}

gtk::glib::wrapper! {
  pub struct ProcObject(ObjectSubclass<proc_obj::ProcObject>);
}

impl ProcObject {
  pub fn new(name: &str, id: i32, path: Option<&str>, wine: bool, root: bool) -> Self {
    let b = gtk::glib::Object::builder().property("name", name).property("id", id).property("wine", wine).property("root", root);
    if let Some(p) = path { b.property("path", p).build() } else { b.build() }
  }
}

pub fn process_win(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Processes) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(true).resizable(true).title(&Strings::ProcTitle.get()).default_width(500).default_height(700).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Processes, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  grid.set_margin_all(consts.margin);
  win.set_child(Some(&grid));

  let search_entry = gtk::SearchEntry::new();
  search_entry.set_hexpand(true);

  // ── attach/inject segmented selector ──
  let type_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  type_box.add_css_class("mode-group");
  type_box.set_hexpand(true);
  type_box.set_homogeneous(true);
  let type_buttons: Vec<gtk::ToggleButton> = vec![gtk::ToggleButton::with_label(&Strings::ProcModeAttach.get()), gtk::ToggleButton::with_label(&Strings::ProcModeInject.get())];
  for b in type_buttons.iter() {
    b.set_hexpand(true);
  }

  // ── operation mode segmented selector ──
  let mode_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  mode_box.add_css_class("mode-group");
  mode_box.set_hexpand(true);
  mode_box.set_homogeneous(true);
  let mode_buttons: Vec<gtk::ToggleButton> = modes::ALL
    .iter()
    .map(|m| {
      let b = gtk::ToggleButton::new();
      b.set_child(Some(&modes::labelled(*m, 16, true)));
      b.update_property(&[gtk::accessible::Property::Label(&m.to_string())]);
      b.set_hexpand(true);
      b
    })
    .collect();
  if let Some(b) = mode_buttons.get(modes::index(aps.read().set.operation_mode) as usize) {
    b.set_active(true);
  }
  let busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  let pending_mode: Rc<Cell<black_box::OperationMode>> = Rc::new(Cell::new(aps.read().set.operation_mode));
  for (i, tb) in mode_buttons.iter().cloned().enumerate() {
    let mode = modes::ALL[i];
    let others: Vec<gtk::ToggleButton> = mode_buttons.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| b.clone()).collect();
    let pending_mode_c = pending_mode.clone();
    let busy_c = busy.clone();
    tb.connect_toggled(move |b| {
      if busy_c.get() {
        return;
      }
      busy_c.set(true);
      for o in others.iter() {
        o.set_active(false);
      }
      if b.is_active() {
        pending_mode_c.set(mode);
      } else {
        b.set_active(true);
      }
      busy_c.set(false);
    });
    mode_box.append(&tb);
  }

  // ── inject path row (entry + browse) ──
  let path_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  path_box.set_hexpand(true);
  let path_entry = gtk::Entry::new();
  path_entry.set_hexpand(true);
  path_entry.set_placeholder_text(Some(&Strings::ProcEntryInjectPath.get()));
  path_box.append(&path_entry);
  let browse_btn = gtk::Button::from_icon_name("document-open-symbolic");
  browse_btn.set_tooltip_text(Some(&Strings::ProcBtnBrowse.get()));
  path_box.append(&browse_btn);

  // ── injection method segmented selector ──
  let method_group = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  method_group.add_css_class("mode-group");
  method_group.set_hexpand(true);
  method_group.set_homogeneous(true);
  let method_buttons: Vec<gtk::ToggleButton> = vec![gtk::ToggleButton::with_label(&Strings::ProcMethodOsApi.get()), gtk::ToggleButton::with_label(&Strings::ProcMethodManualMap.get())];
  for b in method_buttons.iter() {
    b.set_hexpand(true);
  }

  let model = crate::ui::gtk::widgets::lb::model::Model::new();

  // Shown while the process list is being enumerated.  The enumeration is a
  // system-wide snapshot and it blocks for long enough to be very visible, so
  // the window goes up empty with a spinner rather than not appearing at all.
  let loading_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
  loading_box.set_halign(gtk::Align::Center);
  loading_box.set_valign(gtk::Align::Center);
  let spinner = gtk::Spinner::new();
  spinner.set_size_request(32, 32);
  spinner.start();
  loading_box.append(&spinner);
  let loading_lbl = gtk::Label::new(Some(&Strings::ProcLoading.get()));
  loading_lbl.add_css_class("dim-label");
  loading_box.append(&loading_lbl);

  struct TabData {
    filter_model: gtk::FilterListModel,
    listbox: gtk::ListBox,
    #[allow(dead_code)]
    scrolled: gtk::ScrolledWindow,
  }

  #[allow(unused_mut)]
  let (s_all, s_user, s_sys, s_fav, s_aa, s_wine) = (Strings::ProcTabAll.get(), Strings::ProcTabUser.get(), Strings::ProcTabSystem.get(), Strings::ProcTabFavourite.get(), Strings::ProcTabAutoAttach.get(), Strings::ProcTabWine.get());
  let mut tab_labels = vec![&s_all, &s_user, &s_sys, &s_fav, &s_aa];
  #[cfg(unix)]
  tab_labels.push(&s_wine);
  let tabs: Rc<RefCell<Vec<TabData>>> = Rc::new(RefCell::new(Vec::new()));
  let notebook = gtk::Notebook::new();
  notebook.set_vexpand(true);
  notebook.set_hexpand(true);

  let search_text: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

  let rebuild_filters = {
    let tabs = Rc::clone(&tabs);
    let aps = aps.clone();
    let search_text = Rc::clone(&search_text);
    move || {
      let st = search_text.borrow().clone();
      for (i, td) in tabs.borrow().iter().enumerate() {
        let kind = i as u8;
        let aps_c = aps.clone();
        let st_c = st.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
          let p = match obj.downcast_ref::<ProcObject>() {
            Some(p) => p,
            None => return true,
          };
          match kind {
            1 => {
              if p.root() {
                return false;
              }
            }
            2 => {
              if !p.root() {
                return false;
              }
            }
            3 => {
              if !aps_c.read().set.favourites.iter().any(|f| f.name == p.name()) {
                return false;
              }
            }
            4 => {
              if !aps_c.read().set.favourites.iter().any(|f| f.autoattach && f.name == p.name()) {
                return false;
              }
            }
            5 => {
              if !p.wine() {
                return false;
              }
            }
            _ => {}
          }
          if !st_c.is_empty() {
            let q = st_c.to_ascii_lowercase();
            let qb = q.as_bytes();
            if memchr::memmem::find(p.name().to_ascii_lowercase().as_bytes(), qb).is_some() {
              return true;
            }
            if memchr::memmem::find(p.id().to_string().as_bytes(), qb).is_some() {
              return true;
            }
            if let Some(pth) = p.path() {
              if memchr::memmem::find(pth.to_ascii_lowercase().as_bytes(), qb).is_some() {
                return true;
              }
            }
            return false;
          }
          true
        });
        td.filter_model.set_filter(Some(&filter));
      }
    }
  };

  // Build initial tabs
  for (i, label) in tab_labels.iter().enumerate() {
    let kind = i as u8;
    let aps_c = aps.clone();
    let st_c = String::new();
    let filter = gtk::CustomFilter::new(move |obj| {
      let p = match obj.downcast_ref::<ProcObject>() {
        Some(p) => p,
        None => return true,
      };
      match kind {
        1 => {
          if p.root() {
            return false;
          }
        }
        2 => {
          if !p.root() {
            return false;
          }
        }
        3 => {
          if !aps_c.read().set.favourites.iter().any(|f| f.name == p.name()) {
            return false;
          }
        }
        4 => {
          if !aps_c.read().set.favourites.iter().any(|f| f.autoattach && f.name == p.name()) {
            return false;
          }
        }
        5 => {
          if !p.wine() {
            return false;
          }
        }
        _ => {}
      }
      if !st_c.is_empty() {
        let q = st_c.to_ascii_lowercase();
        let qb = q.as_bytes();
        if memchr::memmem::find(p.name().to_ascii_lowercase().as_bytes(), qb).is_some() {
          return true;
        }
        if memchr::memmem::find(p.id().to_string().as_bytes(), qb).is_some() {
          return true;
        }
        if let Some(pth) = p.path() {
          if memchr::memmem::find(pth.to_ascii_lowercase().as_bytes(), qb).is_some() {
            return true;
          }
        }
        return false;
      }
      true
    });
    let filter_model = gtk::FilterListModel::new(Some(model.clone()), Some(filter));
    let listbox = gtk::ListBox::new();
    listbox.bind_model(Some(&filter_model), {
      let aps = aps.clone();
      let consts = consts.clone();
      move |item: &gtk::glib::Object| -> gtk::Widget {
        let row = crate::ui::gtk::widgets::lb::listbox::ListBoxRow::new(item);
        row.con(|obj| {
          let p = obj.downcast_ref::<ProcObject>().expect("ProcObject expected");
          let outer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
          outer.set_margin_top(consts.margin / 2);
          outer.set_margin_bottom(consts.margin / 2);
          outer.set_margin_start(consts.margin);
          outer.set_margin_end(consts.margin);
          outer.add_css_class("button");

          let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
          vbox.set_hexpand(true);

          let icons = gtk::Box::new(gtk::Orientation::Vertical, 4);
          icons.set_valign(gtk::Align::Center);
          icons.set_halign(gtk::Align::End);

          let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
          let lbl = gtk::Label::new(Some(&Strings::ProcLblName.get()));
          lbl.add_css_class("dim-label");
          bx.append(&lbl);
          let name_lbl = gtk::Label::new(Some(&p.name()));
          name_lbl.set_hexpand(true);
          bx.append(&name_lbl);
          vbox.append(&bx);

          let name = p.name();
          let name2 = name.clone();

          let is_fav = aps.read().set.favourites.iter().any(|f| f.name == name);
          let fav_lbl = fav_glyph(is_fav);
          let fav_cb = gtk::ToggleButton::new();
          fav_cb.set_has_frame(false);
          fav_cb.add_css_class("proc-fav");
          fav_cb.set_valign(gtk::Align::Center);
          fav_cb.set_tooltip_text(Some(&Strings::ProcCbFavourite.get()));
          fav_cb.set_child(Some(&fav_lbl));
          fav_cb.set_active(is_fav);
          let fav_lbl_c = fav_lbl.clone();
          let aps_f = aps.clone();
          fav_cb.connect_toggled(move |cb| {
            set_fav_glyph(&fav_lbl_c, cb.is_active());
            let mut s = aps_f.write();
            if cb.is_active() {
              if !s.set.favourites.iter().any(|f| f.name == name) {
                s.set.favourites.push(FavProc { name: name.clone(), autoattach: false });
              }
            } else {
              s.set.favourites.retain(|f| f.name != name);
            }
            drop(s);
            let _ = aps_f.read().set.export();
          });
          icons.append(&fav_cb);

          let is_aa = aps.read().set.favourites.iter().any(|f| f.autoattach && f.name == name2);
          let aa_lbl = aa_glyph();
          let aa_cb = gtk::ToggleButton::new();
          aa_cb.set_has_frame(false);
          aa_cb.add_css_class("proc-arrow");
          aa_cb.set_valign(gtk::Align::Center);
          aa_cb.set_tooltip_text(Some(&Strings::ProcCbAutoAttach.get()));
          aa_cb.set_child(Some(&aa_lbl));
          aa_cb.set_active(is_aa);
          let aps_a = aps.clone();
          aa_cb.connect_toggled(move |cb| {
            let mut s = aps_a.write();
            if cb.is_active() {
              if let Some(entry) = s.set.favourites.iter_mut().find(|f| f.name == name2) {
                entry.autoattach = true;
              } else {
                s.set.favourites.push(FavProc { name: name2.clone(), autoattach: true });
              }
            } else if let Some(idx) = s.set.favourites.iter().position(|f| f.name == name2) {
              if s.set.favourites[idx].autoattach {
                // Only clear the flag — keep the entry as a favourite
                s.set.favourites[idx].autoattach = false;
              }
            }
            drop(s);
            let _ = aps_a.read().set.export();
          });
          icons.append(&aa_cb);

          let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
          let lbl = gtk::Label::new(Some(&Strings::ProcLblPID.get()));
          lbl.add_css_class("dim-label");
          bx.append(&lbl);
          let pid_lbl = gtk::Label::new(Some(&format!("{}", p.id())));
          pid_lbl.set_hexpand(true);
          pid_lbl.set_halign(gtk::Align::Center);
          bx.append(&pid_lbl);
          vbox.append(&bx);

          let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
          let lbl = gtk::Label::new(Some(&Strings::ProcLblPath.get()));
          lbl.add_css_class("dim-label");
          bx.append(&lbl);
          let path_lbl = gtk::Label::new(Some(p.path().as_deref().unwrap_or("-")));
          path_lbl.set_hexpand(true);
          path_lbl.set_halign(gtk::Align::Center);
          path_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
          bx.append(&path_lbl);
          vbox.append(&bx);

          outer.append(&vbox);
          outer.append(&icons);

          // ── right-click context menu: copy name / pid / path ──
          let ctx_name = p.name();
          let ctx_pid = p.id().to_string();
          let ctx_path = p.path().clone().unwrap_or_default();

          let group = gtk::gio::SimpleActionGroup::new();

          let act = gtk::gio::SimpleAction::new("copy-name", None);
          let cb = ctx_name.clone();
          act.connect_activate(move |_, _| {
            kutility::gtk::GTKutility::copy_text(&cb);
          });
          group.add_action(&act);

          let act = gtk::gio::SimpleAction::new("copy-pid", None);
          let cb = ctx_pid.clone();
          act.connect_activate(move |_, _| {
            kutility::gtk::GTKutility::copy_text(&cb);
          });
          group.add_action(&act);

          let act = gtk::gio::SimpleAction::new("copy-path", None);
          let cb = ctx_path.clone();
          act.connect_activate(move |_, _| {
            kutility::gtk::GTKutility::copy_text(&cb);
          });
          group.add_action(&act);

          outer.insert_action_group("proc", Some(&group));

          let menu = gtk::gio::Menu::new();
          menu.append(Some(&Strings::ProcCtxCopyName.get()), Some("proc.copy-name"));
          menu.append(Some(&Strings::ProcCtxCopyPID.get()), Some("proc.copy-pid"));
          menu.append(Some(&Strings::ProcCtxCopyPath.get()), Some("proc.copy-path"));
          let popover = gtk::PopoverMenu::from_model(Some(&menu));
          popover.set_parent(&outer);

          let popover_c = popover.clone();
          let right_click = gtk::GestureClick::new();
          right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
          right_click.connect_pressed(move |_g, _n, x, y| {
            popover_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover_c.popup();
          });
          outer.add_controller(right_click);

          outer.upcast::<gtk::Widget>()
        });
        row.upcast::<gtk::Widget>()
      }
    });
    let scrolled = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
    scrolled.set_hexpand(true);
    scrolled.set_vexpand(true);
    scrolled.set_child(Some(&listbox));
    let tab_label: gtk::Widget = match i {
      3 => {
        let icon = fav_glyph(true);
        icon.set_tooltip_text(Some(&s_fav));
        icon.upcast()
      }
      4 => {
        let icon = aa_glyph();
        icon.set_tooltip_text(Some(&s_aa));
        icon.upcast()
      }
      5 => {
        let icon = crate::ui::gtk::icons::wine();
        icon.set_tooltip_text(Some(&s_wine));
        icon.upcast()
      }
      _ => gtk::Label::new(Some(label)).upcast(),
    };
    notebook.append_page(&scrolled, Some(&tab_label));
    tabs.borrow_mut().push(TabData { filter_model, listbox, scrolled });
  }

  let max_tab = tab_labels.len() as u32 - 1;
  let tab = aps.read().set.proc_default_tab.min(max_tab);
  notebook.set_current_page(Some(tab));

  search_entry.connect_search_changed({
    let search_text = Rc::clone(&search_text);
    let rebuild = rebuild_filters;
    move |entry| {
      *search_text.borrow_mut() = entry.text().to_string();
      rebuild();
    }
  });

  grid.attach(&type_box, 0, 0, 2, 1);
  // An Overlay rather than a second widget in the same grid cell: the notebook
  // keeps its size so the window does not jump when the list arrives, and the
  // spinner floats above the (still empty) list rather than replacing it.
  let list_overlay = gtk::Overlay::new();
  list_overlay.set_child(Some(&notebook));
  list_overlay.add_overlay(&loading_box);
  list_overlay.set_vexpand(true);
  grid.attach(&list_overlay, 0, 1, 2, 1);
  grid.attach(&search_entry, 0, 2, 2, 1);
  grid.attach(&mode_box, 0, 3, 2, 1);
  grid.attach(&path_box, 0, 3, 2, 1);
  grid.attach(&method_group, 0, 4, 2, 1);

  let intent: Rc<Cell<ProcIntent>> = Rc::new(Cell::new(ProcIntent::Attach));
  let method: Rc<Cell<InjectMethod>> = Rc::new(Cell::new(InjectMethod::OsApi));
  let path_valid: Rc<Cell<bool>> = Rc::new(Cell::new(false));

  let btn_attach = gtk::Button::with_label(&Strings::ProcBtnAttach.get());

  // Set while an attach/inject is in flight.  It is the one thing besides the
  // selection that gates the button, and it has to live outside `update_sens`
  // itself because that closure is re-run by the list's own events: a selection
  // change or a refresh landing mid-attach would otherwise re-enable the button
  // and let a second attach queue behind the first.
  let attaching: Rc<Cell<bool>> = Rc::new(Cell::new(false));

  // The button's whole presentation -- label and sensitivity -- from the two
  // things that decide it: the selected intent and whether work is in flight.
  // One place owns it so a mode toggle halfway through an attach cannot put the
  // idle label back on a button that is still working, and so no caller has to
  // remember to re-apply the busy state after its own change.  Every site that
  // used to poke `set_sensitive` directly now goes through this.
  let update_sens = {
    let btn_attach = btn_attach.clone();
    let intent = intent.clone();
    let attaching = attaching.clone();
    let tabs = Rc::clone(&tabs);
    let path_valid = path_valid.clone();
    Rc::new(move || {
      let working = attaching.get();
      let label = match (intent.get(), working) {
        (ProcIntent::Attach, false) => Strings::ProcBtnAttach.get(),
        (ProcIntent::Inject, false) => Strings::ProcModeInject.get(),
        (ProcIntent::Attach, true) => Strings::ProcAttaching.get(),
        (ProcIntent::Inject, true) => Strings::ProcInjecting.get(),
      };
      btn_attach.set_label(&label);

      let sel = tabs.borrow().iter().any(|td| td.listbox.selected_row().is_some());
      let ready = match intent.get() {
        ProcIntent::Attach => sel,
        ProcIntent::Inject => sel && path_valid.get(),
      };
      btn_attach.set_sensitive(ready && !working);
    })
  };

  let update_mode_ui: Rc<dyn Fn()> = {
    let mode_box = mode_box.clone();
    let path_box = path_box.clone();
    let method_group = method_group.clone();
    let update_sens = update_sens.clone();
    let intent = intent.clone();
    Rc::new(move || {
      match intent.get() {
        ProcIntent::Attach => {
          mode_box.set_visible(true);
          path_box.set_visible(false);
          method_group.set_visible(false);
        }
        ProcIntent::Inject => {
          mode_box.set_visible(false);
          path_box.set_visible(true);
          method_group.set_visible(true);
        }
      }
      update_sens();
    })
  };

  let update_mode_ui = update_mode_ui.clone();
  let update_sens = update_sens.clone();

  // Enumerate off the UI thread and swap the result in when it lands.
  //
  // Only plain data crosses the thread boundary: a GObject may only be built on
  // the thread that owns its type registration, so the ProcObject wrappers are
  // created on this side after the channel hands the fields over.
  let load_procs: Rc<dyn Fn()> = {
    let model = model.clone();
    let loading_box = loading_box.clone();
    let tabs = Rc::clone(&tabs);
    let update_sens = update_sens.clone();
    Rc::new(move || {
      loading_box.set_visible(true);
      // Drop the selection before asking for the list.  Nothing can be selected
      // while the list is reloading, and a stale selection would leave Attach
      // clickable on a process that may not be in the next snapshot at all.
      // Clearing it, rather than forcing the button insensitive, keeps the
      // owner's own answer the only thing that sets the button: a refresh
      // arriving mid-attach must not lift the in-flight lock.
      //
      // Collected out of the `RefCell` first: `unselect_all` emits
      // `row-selected`, whose handler reads a selection back out of the same
      // list, so the borrow must not still be held while it runs.
      let boxes: Vec<gtk::ListBox> = tabs.borrow().iter().map(|td| td.listbox.clone()).collect();
      for listbox in &boxes {
        listbox.unselect_all();
      }
      update_sens();

      let (tx, rx) = crossbeam::channel::bounded::<Vec<(String, i32, Option<String>, bool, bool)>>(1);
      std::thread::spawn(move || {
        let rows = match black_box::ProcInfo::procs() {
          Ok(procs) => procs.into_iter().map(|p| (p.name, p.id, p.path, p.wine, p.root)).collect(),
          Err(e) => {
            crate::log!("[procwin] process enumeration failed: {e}");
            Vec::new()
          }
        };
        let _ = tx.send(rows);
      });

      let model_t = model.clone();
      let loading_box_t = loading_box.clone();
      let update_sens_t = update_sens.clone();
      kutility::gtk::bridge_channel(rx, std::time::Duration::from_millis(50), move |chmsg| match chmsg {
        ChMsg::Data(rows) => {
          let objs: Vec<gtk::glib::Object> = rows
            .iter()
            .map(|(name, id, path, wine, root)| ProcObject::new(name, *id, path.as_deref(), *wine, *root).upcast())
            .collect();
          model_t.replace_all(&objs);
          loading_box_t.set_visible(false);
          update_sens_t();
          gtk::glib::ControlFlow::Break
        }
        ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => {
          // The thread dropped the sender without producing a result.  Leave
          // the list empty but stop pretending it is still loading.
          loading_box_t.set_visible(false);
          update_sens_t();
          gtk::glib::ControlFlow::Break
        }
      });
    })
  };

  if let Some(b) = type_buttons.get(0) {
    b.set_active(true);
  }
  let t_busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  for (i, tb) in type_buttons.iter().cloned().enumerate() {
    let others: Vec<gtk::ToggleButton> = type_buttons.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| b.clone()).collect();
    let intent = intent.clone();
    let update_mode_ui = update_mode_ui.clone();
    let update_sens = update_sens.clone();
    let busy = t_busy.clone();
    tb.connect_toggled(move |b| {
      if busy.get() {
        return;
      }
      busy.set(true);
      for o in others.iter() {
        o.set_active(false);
      }
      if b.is_active() {
        intent.set(if i == 0 { ProcIntent::Attach } else { ProcIntent::Inject });
        update_mode_ui();
        update_sens();
      } else {
        b.set_active(true);
      }
      busy.set(false);
    });
    type_box.append(&tb);
  }

  if let Some(b) = method_buttons.get(0) {
    b.set_active(true);
  }
  let m_busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
  for (i, tb) in method_buttons.iter().cloned().enumerate() {
    let others: Vec<gtk::ToggleButton> = method_buttons.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| b.clone()).collect();
    let method = method.clone();
    let busy = m_busy.clone();
    tb.connect_toggled(move |b| {
      if busy.get() {
        return;
      }
      busy.set(true);
      for o in others.iter() {
        o.set_active(false);
      }
      if b.is_active() {
        method.set(if i == 0 { InjectMethod::OsApi } else { InjectMethod::ManualMap });
      } else {
        b.set_active(true);
      }
      busy.set(false);
    });
    method_group.append(&tb);
  }

  {
    let path_valid = path_valid.clone();
    let update_sens = update_sens.clone();
    path_entry.connect_changed(move |e| {
      let t = e.text().to_string();
      path_valid.set(!t.trim().is_empty() && std::path::Path::new(&t).is_file());
      update_sens();
    });
  }

  {
    let win_c = win.clone();
    let entry_c = path_entry.clone();
    browse_btn.connect_clicked(move |_| {
      let dialog = gtk::FileDialog::builder().title(&Strings::ProcEntryInjectPath.get()).build();
      let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
      let lib_filter = gtk::FileFilter::new();
      #[cfg(target_os = "windows")]
      lib_filter.add_pattern("*.dll");
      #[cfg(all(unix, not(target_os = "macos")))]
      {
        lib_filter.add_pattern("*.so");
        lib_filter.add_pattern("*.so.*");
      }
      #[cfg(target_os = "macos")]
      lib_filter.add_pattern("*.dylib");
      lib_filter.set_name(Some("Library"));
      let _ = filters.append(&lib_filter);
      let all_filter = gtk::FileFilter::new();
      all_filter.add_pattern("*");
      all_filter.set_name(Some("All files"));
      let _ = filters.append(&all_filter);
      dialog.set_filters(Some(&filters));
      dialog.set_default_filter(Some(&lib_filter));
      let wc = win_c.clone();
      let entry_c2 = entry_c.clone();
      dialog.open(Some(&wc), None::<&gtk::gio::Cancellable>, move |result| {
        if let Ok(file) = result {
          if let Some(p) = file.path() {
            entry_c2.set_text(&p.display().to_string());
          }
        }
      });
    });
  }

  {
    let update_sens = update_sens.clone();
    for td in tabs.borrow().iter() {
      let ups = update_sens.clone();
      td.listbox.connect_row_selected(move |_, _| ups());
    }
    let ups = update_sens.clone();
    notebook.connect_switch_page(move |_, _, _| ups());
  }

  let tabs_attach = Rc::clone(&tabs);
  let mwin_c = mwin.clone();
  let win_c = win.clone();
  let aps_c = aps.clone();
  let intent_c = intent.clone();
  let path_entry_c = path_entry.clone();
  let method_c = method.clone();
  let pending_mode_c = pending_mode.clone();
  let attaching_c = attaching.clone();
  let update_sens_c = update_sens.clone();

  btn_attach.connect_clicked(move |_| {
    let Some(page) = notebook.current_page() else {
      crate::log!("[proc_window] no current page");
      return;
    };
    let td = &tabs_attach.borrow()[page as usize];
    if let Some(row) = td.listbox.selected_row() {
      let idx = row.index();
      if idx >= 0 {
        if let Some(item) = td.filter_model.item(idx as u32) {
          if let Some(p) = item.downcast_ref::<ProcObject>() {
            let pid = p.id();
            if pid > 0 {
              let name = p.name().to_string();
              match intent_c.get() {
                ProcIntent::Attach => {
                  crate::log!("[proc_window] sending Attach task: name={name} pid={pid}");
                  let proc_info = black_box::ProcInfo {
                    proc: black_box::Process::Unix(pid),
                    name: name.clone(),
                    id: pid,
                    path: p.path(),
                    wine: p.wine(),
                    root: p.root(),
                  };
                  let (done_tx, done_rx) = crossbeam::channel::bounded::<bool>(1);
                  // The task is filed before the button is repainted, and the
                  // `AppState` write is scoped so it is released first.  The
                  // worker's attach is split so it never holds that lock across
                  // the target negotiation, so this send returns immediately;
                  // scoping it still keeps the repaint off the lock entirely.
                  {
                    let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Attach(proc_info, Some(done_tx), Some(pending_mode_c.get()), None));
                  }
                  attaching_c.set(true);
                  update_sens_c();

                  let wc = win_c.clone();
                  let aps_n = aps_c.clone();
                  let attaching = attaching_c.clone();
                  let refresh = update_sens_c.clone();
                  kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
                    ChMsg::Data(success) => {
                      // The answer has arrived, so the button goes back to
                      // whatever the selection says -- including while the
                      // confirmation below is up, which is not work in progress.
                      attaching.set(false);
                      refresh();
                      if success {
                        // The confirmation belongs to this window, so it must be
                        // shown before the window goes away: a box needs it mapped
                        // to stay centred over the window the user picked from.
                        let wc_hide = wc.clone();
                        crate::ui::gtk::notify::notify_then(&wc, &aps_n, kutility::UIMessage::new(Strings::ProcMsgTitleAttached.get(), format!("{}{}", &Strings::ProcMsgBodyAttached.get(), &name)), move || wc_hide.set_visible(false));
                      } else {
                        crate::log!("[proc_window] attach reported failure");
                      }
                      gtk::glib::ControlFlow::Break
                    }
                    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
                    ChMsg::Closed => {
                      // The worker dropped the sender without reporting.  There
                      // is no answer coming, so the button must not stay locked
                      // on the grounds that one might be.
                      attaching.set(false);
                      refresh();
                      gtk::glib::ControlFlow::Break
                    }
                  });
                }
                ProcIntent::Inject => {
                  let path = path_entry_c.text().to_string();
                  crate::log!("[proc_window] sending Inject task: name={name} pid={pid} path={path} method={:?}", method_c.get());
                  let (done_tx, done_rx) = crossbeam::channel::bounded::<bool>(1);
                  {
                    let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Inject(pid, path.clone(), method_c.get(), Some(done_tx)));
                  }
                  attaching_c.set(true);
                  update_sens_c();

                  let wc = win_c.clone();
                  let aps_n = aps_c.clone();
                  let pname = name.clone();
                  let attaching = attaching_c.clone();
                  let refresh = update_sens_c.clone();
                  kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
                    ChMsg::Data(success) => {
                      attaching.set(false);
                      refresh();
                      if success {
                        // Same as the attach path: the confirmation is shown
                        // before this window hides, so a box keeps its parent.
                        let wc_hide = wc.clone();
                        crate::ui::gtk::notify::notify_then(&wc, &aps_n, kutility::UIMessage::new(Strings::ProcMsgTitleInjected.get(), format!("{}{} ({})", &Strings::ProcMsgBodyInjected.get(), &pname, path)), move || wc_hide.set_visible(false));
                      } else {
                        crate::log!("[proc_window] inject reported failure");
                        crate::ui::gtk::notify::notify(&wc, &aps_n, kutility::UIMessage::new(Strings::ProcMsgTitleInjectFailed.get(), Strings::ProcMsgBodyInjectFailed.get()));
                      }
                      gtk::glib::ControlFlow::Break
                    }
                    ChMsg::Tick => gtk::glib::ControlFlow::Continue,
                    ChMsg::Closed => {
                      attaching.set(false);
                      refresh();
                      gtk::glib::ControlFlow::Break
                    }
                  });
                }
              }
            } else {
              crate::ui::gtk::notify::notify(&win_c, &aps_c, kutility::UIMessage::new(Strings::ProcMsgTitleInvalidPID.get(), Strings::ProcMsgBodyInvalidPID.get()));
            }
            return;
          }
        }
      }
    }
    crate::ui::gtk::notify::notify(&win_c, &aps_c, kutility::UIMessage::new(Strings::ProcMsgTitleNoSelection.get(), Strings::ProcMsgBodyNoSelection.get()));
  });

  let refresh_btn = gtk::Button::with_label(&Strings::ProcBtnRefresh.get());
  let load_refresh = load_procs.clone();
  refresh_btn.connect_clicked(move |_| {
    load_refresh();
  });

  let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  btn_row.set_homogeneous(true);
  btn_row.set_hexpand(true);
  btn_row.append(&btn_attach);
  btn_row.append(&refresh_btn);
  grid.attach(&btn_row, 0, 5, 2, 1);

  update_mode_ui();
  update_sens();

  // Map the window before asking for the process list, not after.  The user gets
  // an empty list with a spinner to look at straight away instead of a window
  // that has not appeared yet, and a resize/move during the wait stays responsive
  // because the UI thread is not blocked in the enumeration.
  win.present();
  load_procs();
}

pub fn auto_attach(aps: Arc<RwLock<AppState>>) {
  let aalist: Vec<String> = {
    let aps = aps.read();
    if aps.proc_info.is_some() || aps.auto_attach_pending.load(std::sync::atomic::Ordering::Relaxed) || !aps.set.auto_attach {
      return;
    }
    aps.set.favourites.iter().filter(|f| f.autoattach).map(|f| f.name.clone()).collect()
  };
  for aa in &aalist {
    let Ok(procs) = black_box::ProcInfo::by_name(aa) else { continue };
    // The pid is the identity for a refused attach: a favourite whose process
    // cannot be attached is remembered by pid in `cannota`, and only the
    // candidate that survives that check -- and the hand-detach list, which
    // matches on pid and name -- is queued.  Anything else retries a process the
    // user or the worker already turned down.
    let candidate = {
      let aps = aps.read();
      procs.into_iter().find(|p| aps.auto_attach_allows(p))
    };
    let Some(proc_info) = candidate else { continue };
    crate::log!("{proc_info}");
    aps.read().auto_attach_pending.store(true, std::sync::atomic::Ordering::Relaxed);
    if aps.read().tsk.ch.0.send(crate::WorkerTask::AutoAttach(proc_info, None, None)).is_err() {
      aps.read().auto_attach_pending.store(false, std::sync::atomic::Ordering::Relaxed);
      continue;
    }
    // One candidate per poll: the worker clears the flag when the attempt ends,
    // so the next poll can try the next favourite without stacking attaches.
    return;
  }
}

/// Ask the worker to detach, remembering the process so auto-attach leaves it
/// alone for the rest of the session.
///
/// Both manual detach actions -- the main window's menu and the debugger
/// panel's -- come through here, which is what makes "the user detached" and
/// "something detached" different events.  A detach the program performs (the
/// target exited, `Terminate`, `Restart`, shutdown) keeps sending
/// `WorkerTask::Detach` directly and is not recorded: nothing about it says the
/// user wants that process left alone.
///
/// The entry is written before the task is queued, so the 1 Hz auto-attach poll
/// -- which runs on this same thread -- can never observe "nothing attached"
/// before the list knows why.
pub fn detach_by_hand(aps: &Arc<RwLock<AppState>>) {
  let mut aps = aps.write();
  if let Some(pi) = aps.proc_info.clone()
    && !aps.detached_by_hand(&pi)
  {
    aps.detached.push(pi);
  }
  let _ = aps.tsk.ch.0.send(crate::WorkerTask::Detach(None));
}
