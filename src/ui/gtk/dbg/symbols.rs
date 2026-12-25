use crate::ui::gtk::strings::Strings;
use crate::AppState;
use black_box::{module_groups, ModuleInfo};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub fn show_symbols_dialog(aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::ResolveSymbols) { return; }

  let consts = crate::CONSTS.clone();
  let win = gtk::ApplicationWindow::builder()
    .transient_for(mw)
    .modal(false)
    .default_width(680)
    .default_height(500)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::ResolveSymbols, &win);

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::ModulesResolveTitle.get())));
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  // ── Get modules ──
  let groups = aps
    .read()
    .proc_info
    .as_ref()
    .and_then(|pi| module_groups(pi.proc).ok())
    .unwrap_or_default();
  let native: Vec<ModuleInfo> = groups.native.into_iter().filter(|m| m.path.is_some()).collect();
  let external: Vec<ModuleInfo> = groups.external.into_iter().filter(|m| m.path.is_some()).collect();

  let all_modules: Vec<ModuleInfo> = native.iter().chain(external.iter()).cloned().collect();

  // ── Select All checkbox ──
  let select_all_cb = gtk::CheckButton::with_label("Select All");
  select_all_cb.set_active(true);
  vbox.append(&select_all_cb);

  // ── Scrolled module list ──
  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_overlay_scrolling(false);
  scrolled.set_vexpand(true);
  vbox.append(&scrolled);

  let listbox = gtk::ListBox::new();
  listbox.set_selection_mode(gtk::SelectionMode::None);
  scrolled.set_child(Some(&listbox));

  // Checkboxes container (for toggle all)
  let checkboxes: Rc<RefCell<Vec<gtk::CheckButton>>> = Rc::new(RefCell::new(Vec::new()));

  let add_section = |listbox: &gtk::ListBox, label: &str| {
    let hdr = gtk::Label::new(Some(label));
    hdr.set_xalign(0.0);
    hdr.set_margin_start(8);
    hdr.set_margin_top(4);
    hdr.set_margin_bottom(4);
    hdr.add_css_class("dim-label");
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&hdr));
    row.set_activatable(false);
    row.set_selectable(false);
    listbox.append(&row);
  };

  if !native.is_empty() {
    add_section(&listbox, "Native Modules");
    for m in &native {
      let cb = gtk::CheckButton::with_label(&format!("{}  {:#x}", m.name, m.address));
      cb.set_active(true);
      let row = gtk::ListBoxRow::new();
      row.set_child(Some(&cb));
      listbox.append(&row);
      checkboxes.borrow_mut().push(cb.clone());
    }
  }
  if !external.is_empty() {
    add_section(&listbox, "External Modules");
    for m in &external {
      let cb = gtk::CheckButton::with_label(&format!("{}  {:#x}", m.name, m.address));
      cb.set_active(true);
      let row = gtk::ListBoxRow::new();
      row.set_child(Some(&cb));
      listbox.append(&row);
      checkboxes.borrow_mut().push(cb.clone());
    }
  }

  // Wire select-all to individual checkboxes
  select_all_cb.connect_toggled({
    let checkboxes = checkboxes.clone();
    move |cb| {
      let active = cb.is_active();
      for cb in checkboxes.borrow().iter() {
        cb.set_active(active);
      }
    }
  });
  // When any individual checkbox changes, update select-all state
  {
    let select_all_cb = select_all_cb.clone();
    for cb in checkboxes.borrow().iter() {
      cb.connect_toggled({
        let select_all_cb = select_all_cb.clone();
        let checkboxes = checkboxes.clone();
        move |_| {
          let all = checkboxes.borrow().iter().all(|c| c.is_active());
          select_all_cb.set_active(all);
        }
      });
    }
  }

  // ── Progress bar (hidden until resolve starts) ──
  let progress = gtk::ProgressBar::new();
  progress.set_hexpand(true);
  progress.set_visible(false);
  vbox.append(&progress);

  // ── Resolve / Close button ──
  let btn = gtk::Button::with_label(&Strings::ModulesResolveTitle.get());
  btn.add_css_class("suggested-action");
  header.pack_end(&btn);

  // ── Resolve action ──
  let aps_c = aps.clone();
  let win_c = win.clone();
  let btn_c = btn.clone();
  let progress_c = progress.clone();
  let checkboxes_c = checkboxes.clone();
  let all_modules_c = all_modules.clone();
  btn.connect_clicked(move |b| {
    // If already resolved, close
    if b.label().as_deref() == Some("Close") {
      win_c.close();
      return;
    }

    let selected: Vec<ModuleInfo> = checkboxes_c
      .borrow()
      .iter()
      .zip(all_modules_c.iter())
      .filter(|(cb, _)| cb.is_active())
      .map(|(_, m)| (*m).clone())
      .collect();

    if selected.is_empty() {
      return;
    }

    // Disable button during resolve
    b.set_sensitive(false);
    b.set_label("Resolving...");
    progress_c.set_visible(true);
    progress_c.set_fraction(0.0);

    let host = aps_c.read().script_host.read().clone();
    let btn_c = b.clone();
    let progress_p = progress_c.clone();

    match host {
      Some(h) => {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, usize)>();
        std::thread::spawn(move || {
          let _ = black_box::load_native_symbols_selected(h.as_ref(), &selected, |cur, tot| {
            let _ = tx.send((cur, tot));
          });
        });
        // Poll progress on idle
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
          match rx.try_recv() {
            Ok((cur, tot)) => {
              if tot > 0 {
                progress_p.set_fraction(cur as f64 / tot as f64);
                progress_p.set_text(Some(&format!("{}/{}", cur, tot)));
              }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
              // Done
              progress_p.set_fraction(1.0);
              progress_p.set_text(Some("Done"));
              btn_c.set_sensitive(true);
              btn_c.set_label("Close");
              return gtk::glib::ControlFlow::Break;
            }
            _ => {}
          }
          gtk::glib::ControlFlow::Continue
        });
      }
      None => {
        progress_c.set_text(Some("No host — attach to a process first"));
        b.set_sensitive(true);
        b.set_label("Close");
      }
    }
  });

  win.present();
}
