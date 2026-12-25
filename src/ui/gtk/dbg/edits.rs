use crate::AppState;
use crate::ui::gtk::strings::Strings;
use black_box::{Accessor, MemoryEdit};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::sync::Arc;

pub(super) fn show_edit_history(d: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  let consts = crate::CONSTS.clone();
  let edits = d.read().memory_edits().to_vec();

  let win = gtk::Window::builder()
    .title(&Strings::MsgTitleEditHistory.get())
    .transient_for(mw)
    .modal(true)
    .default_width(600)
    .default_height(400)
    .build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);

  if edits.is_empty() {
    let lbl = gtk::Label::new(Some("No edits recorded."));
    vbox.append(&lbl);
  } else {
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_overlay_scrolling(false);
    scrolled.set_vexpand(true);
    let list = gtk::ListBox::new();
    let aps_c = aps.clone();
    let win_c = win.clone();
    for (i, edit) in edits.iter().enumerate() {
      let row = edit_history_row(i, edit, d, &aps_c, mw, &win_c);
      list.append(&row);
    }
    scrolled.set_child(Some(&list));
    vbox.append(&scrolled);
  }

  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  close_btn.connect_clicked({ let w = win.clone(); move |_| w.close() });
  vbox.append(&close_btn);

  win.set_child(Some(&vbox));
  win.present();
}

fn edit_history_row(index: usize, edit: &MemoryEdit, d: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow, win: &gtk::Window) -> gtk::Box {
  let consts = crate::CONSTS.clone();
  let orig_str = edit.original_bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
  let new_str = edit.new_bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");

  let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  let lbl = gtk::Label::new(Some(&format!("#{}  {:#X}  [{}] → [{}]", index, edit.address, orig_str, new_str)));
  lbl.set_xalign(0.0);
  lbl.set_margin_start(consts.ipad);
  lbl.set_hexpand(true);
  row.append(&lbl);

  let undo_btn = gtk::Button::with_label("Undo");
  undo_btn.set_margin_end(consts.ipad);
  let d_c = d.clone();
  let mw_c = mw.clone();
  let aps_c = aps.clone();
  let win_c = win.clone();
  undo_btn.connect_clicked(move |_| {
    let edit = d_c.write().remove_memory_edit(index);
    match edit {
      Some(edit) => {
        let r = if let Some(ref h) = aps_c.read().dbg_handle {
          h.write_memory(edit.address, edit.original_bytes)
        } else {
          d_c.write().write_bytes(edit.address, &edit.original_bytes)
        };
        match r {
          Ok(_) => win_c.close(),
          Err(e) => {
            crate::ui::gtk::notify::notify(
              &win_c,
              &aps_c,
              kutility::UIMessage::new(Strings::MsgTitleError.get(), e.to_string()),
            );
          }
        }
      }
      None => {
        crate::ui::gtk::notify::notify(
          &win_c,
          &aps_c,
          kutility::UIMessage::new(Strings::MsgTitleError.get(), "Invalid edit index"),
        );
      }
    }
  });
  row.append(&undo_btn);

  row
}
