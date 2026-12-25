use crate::AppState;
use crate::ui::gtk::{modes, strings::Strings};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::{Cell, RefCell}, rc::Rc, sync::Arc};

/// The mode glyph in the header.  A little larger than the window-control
/// icons, so the three pictograms stay legible at this size.
const MODE_ICON_SZ: i32 = 20;

/// Put the mode on display: its glyph, plus the name in the tooltip and in the
/// accessible label.  Startup, the tick and a switch all land here, so the
/// mapping from mode to what is shown exists once.
fn show_mode(btn: &gtk::Button, stack: &gtk::Stack, mode: black_box::OperationMode) {
  let tip = format!("{}: {}", Strings::SetLblBackend.get(), mode);
  stack.set_visible_child_name(&mode.to_string());
  btn.set_tooltip_text(Some(&tip));
  btn.update_property(&[gtk::accessible::Property::Label(&tip)]);
}

fn colour_stat(status: black_box::ProcessStatus) -> gtk::gdk::RGBA {
  match status {
    black_box::ProcessStatus::Running => gtk::gdk::RGBA::new(0.0, 0.8, 0.0, 1.0),
    black_box::ProcessStatus::Paused => gtk::gdk::RGBA::new(0.8, 0.5, 0.0, 1.0),
    black_box::ProcessStatus::Dead => gtk::gdk::RGBA::new(0.8, 0.0, 0.0, 1.0),
  }
}

fn get_proc_name(proc_info: Option<black_box::ProcInfo>) -> String { if let Some(pi) = proc_info { pi.name } else { Strings::HpEmptyInfo.get() } }
fn get_proc_id(proc_info: Option<black_box::ProcInfo>) -> String { if let Some(pi) = proc_info { pi.id.to_string() } else { Strings::HpEmptyInfo.get() } }
fn get_proc_path(proc_info: Option<black_box::ProcInfo>) -> String { if let Some(pi) = proc_info { pi.path.unwrap_or(Strings::HpEmptyInfo.get()).to_string() } else { Strings::HpEmptyInfo.get() } }
#[cfg(not(target_os = "windows"))]
fn get_proc_wine(proc_info: Option<black_box::ProcInfo>) -> String { if let Some(pi) = proc_info { pi.wine.to_string() } else { Strings::HpEmptyInfo.get() } }
fn get_proc_privilege(proc_info: Option<black_box::ProcInfo>) -> String { if let Some(pi) = proc_info { pi.root.to_string() } else { Strings::HpEmptyInfo.get() } }

/// A popover opened by `anchor`, parented to `win` instead of to the anchor.
///
/// A popover is a widget-tree child of whatever it is parented to, and the theme
/// turns every `image` below a hovered button accent-coloured
/// (`look_&_feel.css`, `button:hover … image`).  Parenting a popover to its
/// anchor therefore made hovering the button tint the whole menu, or every copy
/// icon in it; the window is a neutral parent.  The popover is pointed at the
/// anchor's rect on each open, so the arrow still lands on the button.
///
/// `on_open` runs before the popup is shown, for popovers whose contents depend
/// on the state at the moment they open.
fn button_popover(win: &gtk::ApplicationWindow, anchor: &gtk::Button, has_arrow: bool, on_open: impl Fn(&gtk::Popover) + 'static) -> gtk::Popover {
  let pop = gtk::Popover::new();
  pop.set_autohide(true);
  pop.set_has_arrow(has_arrow);
  pop.set_parent(win);
  let win_c = win.clone();
  let anchor_c = anchor.clone();
  let pop_c = pop.clone();
  anchor.connect_clicked(move |_| {
    if pop_c.is_visible() {
      pop_c.popdown();
      return;
    }
    on_open(&pop_c);
    if let Some(b) = anchor_c.compute_bounds(&win_c) {
      pop_c.set_pointing_to(Some(&gtk::gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, b.height() as i32)));
    }
    pop_c.popup();
  });
  pop
}

/// Add the status bar to the window's header bar: the target on the left, the
/// operation mode and the details button on the right.  It lives in the header
/// rather than in a band of its own so the panes get back the height that band
/// would have taken; the title stays centred between the two clusters.
pub fn status_bar_ui(header: &gtk::HeaderBar, mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>) {
  let consts = crate::CONSTS.clone();

  let content_left = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  content_left.set_margin_start(consts.ipad / 2);
  content_left.set_valign(gtk::Align::Center);

  let colour_stat_rc: Rc<RefCell<gtk::gdk::RGBA>> = Rc::new(RefCell::new(gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 1.0)));
  let proc_stat_cir = kutility::GTKutility::coloured_circle(consts.ipad, colour_stat_rc.clone());
  proc_stat_cir.set_cursor_from_name(Some("pointer"));
  {
    let aps_click = aps.clone();
    let mwin_click = mwin.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    gesture.connect_released(move |_, _, _, _| {
      let has_target = aps_click.read().proc_info.is_some();
      let action = if has_target {
        match aps_click.read().process_status.load(std::sync::atomic::Ordering::Relaxed) {
          crate::PS_PAUSED => "dbg.run",
          _ => "dbg.pause",
        }
      } else {
        "win.attach"
      };
      if let Err(e) = gtk::prelude::WidgetExt::activate_action(&mwin_click, action, None::<&gtk::glib::Variant>) {
        crate::log!("[status] activate {action} failed: {e}");
      }
    });
    proc_stat_cir.add_controller(gesture);
  }
  content_left.append(&proc_stat_cir);

  content_left.append(&gtk::Separator::new(gtk::Orientation::Vertical));

  // Bounded: a long process name must not push the title out of the header.
  let lbl_proc = gtk::Label::new(Some(&get_proc_name(aps.read().proc_info.clone())));
  lbl_proc.set_ellipsize(gtk::pango::EllipsizeMode::End);
  lbl_proc.set_max_width_chars(32);
  content_left.append(&lbl_proc);

  header.pack_start(&content_left);

  // Right side content: operation mode, then the details button.  The mode is
  // drawn, not written: the glyph says which backend is in play, and its
  // tooltip/label carry the name for anyone who needs it in words.
  let content_right = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  content_right.set_margin_end(consts.ipad / 2);
  content_right.set_valign(gtk::Align::Center);

  let mode_stack = gtk::Stack::new();
  for mode in modes::ALL {
    mode_stack.add_named(&modes::image(mode, MODE_ICON_SZ), Some(&mode.to_string()));
  }
  // The glyph is an ordinary button, not a flat one: a flat button's hover
  // comes from the stock theme rather than this one, so a flat glyph would be
  // the only button in the header that lights up on a different tint.  The
  // stack child means GtkButton cannot infer `image-button` either, which is
  // why the mode glyph is styled by the button rules it shares with the rest.
  let btn_mode = gtk::Button::new();
  btn_mode.set_child(Some(&mode_stack));
  btn_mode.set_cursor_from_name(Some("pointer"));
  let initial_mode = black_box::operation_mode();
  show_mode(&btn_mode, &mode_stack, initial_mode);
  content_right.append(&btn_mode);

  // Clicking the glyph offers the available modes, so switching does not require a
  // trip to the settings window.  The rows are rebuilt on every open: the check
  // then always marks the mode that is actually in force.
  //
  // The rows are ordinary buttons, deliberately without `flat`: a flat button's
  // hover comes from the stock theme rather than this one, so it would be the
  // only highlight in the app that lands on a different tint.
  let mode_rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
  let mode_pop = {
    let aps_c = aps.clone();
    let btn_c = btn_mode.clone();
    let rows_c = mode_rows.clone();
    button_popover(mwin, &btn_mode, true, move |pop| {
      while let Some(child) = rows_c.first_child() {
        rows_c.remove(&child);
      }
      let current = black_box::operation_mode();
      for mode in modes::ALL {
        let row = gtk::Button::new();
        let content = modes::labelled(mode, 16, false);
        if mode == current {
          content.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        row.set_child(Some(&content));

        let aps_r = aps_c.clone();
        let btn_r = btn_c.clone();
        let pop_r = pop.clone();
        row.connect_clicked(move |_| {
          pop_r.popdown();
          let win = btn_r.root().and_then(|r| r.downcast::<gtk::Window>().ok());
          btn_r.set_sensitive(false);
          let btn_done = btn_r.clone();
          modes::request_switch(win.as_ref(), &aps_r, mode, move |_| btn_done.set_sensitive(true));
        });
        rows_c.append(&row);
      }
    })
  };
  mode_pop.set_child(Some(&mode_rows));

  // let proc_stat = gtk::Label::new(Some("-"));
  // content_left.append(&proc_stat);

  // Add an info button at the end of the status bar
  let btn_info = gtk::Button::new();
  btn_info.set_icon_name("dialog-information-symbolic");
  btn_info.set_tooltip_text(Some(&Strings::HpTooltipMoreDetails.get()));
  btn_info.set_cursor_from_name(Some("pointer"));
  content_right.append(&btn_info);

  // Create popover for extra information
  let popover = button_popover(mwin, &btn_info, true, |_| {});

  header.pack_end(&content_right);

  let notebook = gtk::Notebook::new();
  popover.set_child(Some(&notebook));

  // Create content for popover
  let popover_muramasa = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  popover_muramasa.set_margin_all(consts.margin);

  // Create content for popover
  let popover_target = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  popover_target.set_margin_all(consts.margin);

  notebook.append_page(&popover_target, Some(&gtk::Label::new(Some(&Strings::HpTabTargetProcess.get()))));
  notebook.append_page(&popover_muramasa, Some(&gtk::Label::new(Some(&Strings::HpTabMuramasa.get()))));

  // let lbl_extra_info = gtk::Label::new(None);
  // lbl_extra_info.set_markup("<b>Process Details</b>");
  // popover_target.append(&lbl_extra_info);

  // Helper function to create a row with label and copy button
  let create_info_row = || -> (gtk::Box, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);

    let lbl = gtk::Label::new(Some(&Strings::HpEmptyInfo.get()));
    lbl.set_halign(gtk::Align::Start);
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);

    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    lbl.set_max_width_chars(30);
    lbl.set_width_chars(20);

    let btn_copy = gtk::Button::new();
    btn_copy.set_icon_name("edit-copy-symbolic");
    btn_copy.set_tooltip_text(Some(&Strings::HpTooltipCopyClipboard.get()));
    btn_copy.add_css_class("flat");

    let lbl_c = lbl.clone();
    btn_copy.connect_clicked(move |_| {
      kutility::gtk::GTKutility::copy_text(lbl_c.text());
    });

    row.append(&lbl);
    row.append(&btn_copy);

    (row, lbl)
  };

  // Add info rows with copy buttons and store labels
  let (row_dbg, lbl_dbg) = create_info_row();
  popover_muramasa.append(&row_dbg);

  let (row_scroll_path, lbl_scroll_path) = create_info_row();
  popover_muramasa.append(&row_scroll_path);

  // Add info rows with copy buttons and store labels
  let (row_name, lbl_name) = create_info_row();
  popover_target.append(&row_name);

  let (row_pid, lbl_pid) = create_info_row();
  popover_target.append(&row_pid);

  let (row_path, lbl_path) = create_info_row();
  popover_target.append(&row_path);

  #[allow(unused_variables)]
  let (row_wine, lbl_wine) = create_info_row();
  popover_target.append(&row_wine);
  // Wine only exists as a concept where a Wine layer can be underneath us, i.e.
  // Linux and macOS.  On Windows there is nothing for the probe to find, so the
  // row could only ever read "Wine: false" -- a line of noise in the details
  // popover.  Drop the row entirely rather than show a dead field.
  #[cfg(not(target_os = "windows"))]
  row_wine.set_visible(true);
  #[cfg(target_os = "windows")]
  row_wine.set_visible(false);

  let (row_privilege, lbl_privilege) = create_info_row();
  popover_target.append(&row_privilege);

  // popover.set_child(Some(&popover_content));

  let aps_c = aps.clone();
  let lbl_proc_c = lbl_proc.clone();
  let mode_stack_c = mode_stack.clone();
  let btn_mode_c = btn_mode.clone();
  let proc_stat_cir_c = proc_stat_cir.clone();
  let mode_shown: Rc<Cell<black_box::OperationMode>> = Rc::new(Cell::new(initial_mode));

  gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
    let proc_info = aps_c.read().proc_info.clone();

    {
      let proc_name = get_proc_name(proc_info.clone());
      lbl_proc_c.set_text(&proc_name);
    }

    // The mode can change between attaches, so redraw only when it does.
    let mode = black_box::operation_mode();
    if mode_shown.get() != mode {
      mode_shown.set(mode);
      show_mode(&btn_mode_c, &mode_stack_c, mode);
    }

    // Update process status indicator from the cached atomic.
    use std::sync::atomic::Ordering;
    let ps = match aps_c.read().process_status.load(Ordering::Relaxed) {
      1 => black_box::ProcessStatus::Running,
      2 => black_box::ProcessStatus::Paused,
      _ => black_box::ProcessStatus::Dead,
    };
    *colour_stat_rc.borrow_mut() = colour_stat(ps);
    proc_stat_cir.queue_draw();
    let tip = if proc_info.is_none() {
      "Attach to process"
    } else if matches!(ps, black_box::ProcessStatus::Paused) {
      "Resume target"
    } else {
      "Pause target"
    };
    proc_stat_cir_c.set_tooltip_text(Some(tip));
    proc_stat_cir_c.update_property(&[gtk::accessible::Property::Label(tip)]);

    // Update popover content dynamically - these are the actual label references
    let txt_dbg = format!("{}{}", Strings::HpLblDebugPrivilege.get(), black_box::is_privileged(None).unwrap_or_default());
    lbl_dbg.set_text(&txt_dbg);
    lbl_dbg.set_tooltip_text(Some(&txt_dbg));

    let scroll_path = aps_c.read().set.last_scroll_path.clone().unwrap_or_else(|| Strings::HpEmptyInfo.get());
    let txt_scroll_path = format!("{}{}", Strings::HpLblScrollPath.get(), scroll_path);
    lbl_scroll_path.set_text(&txt_scroll_path);
    lbl_scroll_path.set_tooltip_text(Some(&txt_scroll_path));

    // Update popover content dynamically - these are the actual label references
    let txt_name = format!("{}{}", Strings::HpLblName.get(), get_proc_name(proc_info.clone()));
    lbl_name.set_text(&txt_name);
    lbl_name.set_tooltip_text(Some(&txt_name));

    let txt_pid = &format!("{}{}", Strings::HpLblPID.get(), get_proc_id(proc_info.clone()));
    lbl_pid.set_text(&txt_pid);
    lbl_pid.set_tooltip_text(Some(&txt_pid));

    let txt_path = format!("{}{}", Strings::HpLblPath.get(), get_proc_path(proc_info.clone()));
    lbl_path.set_text(&txt_path);
    lbl_path.set_tooltip_text(Some(&txt_path));

    // Skipped on Windows for the same reason the row itself is hidden there.
    #[cfg(not(target_os = "windows"))]
    {
      let txt_wine = format!("{}{}", Strings::HpLblWine.get(), get_proc_wine(proc_info.clone()));
      lbl_wine.set_text(&txt_wine);
      lbl_wine.set_tooltip_text(Some(&txt_wine));
    }

    let txt_privilege = format!("{}{}", Strings::HpLblPrivileged.get(), get_proc_privilege(proc_info.clone()));
    lbl_privilege.set_text(&txt_privilege);
    lbl_privilege.set_tooltip_text(Some(&txt_privilege));

    gtk::glib::ControlFlow::Continue
  });
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  /// The dot activates a window action from a widget, so the name must carry
  /// the `win.` group prefix; an unqualified name silently finds nothing.
  #[test]
  fn status_dot_action_uses_the_window_group() {
    run_gtk(|| {
      let mwin = gtk::ApplicationWindow::builder().build();
      let called = Rc::new(Cell::new(false));
      let action = gtk::gio::SimpleAction::new("attach", None);
      let called_c = called.clone();
      action.connect_activate(move |_, _| called_c.set(true));
      mwin.add_action(&action);

      let child = gtk::Button::builder().build();
      mwin.set_child(Some(&child));

      assert!(gtk::prelude::WidgetExt::activate_action(&child, "attach", None::<&gtk::glib::Variant>).is_err());
      assert!(!called.get());
      assert!(gtk::prelude::WidgetExt::activate_action(&child, "win.attach", None::<&gtk::glib::Variant>).is_ok());
      assert!(called.get());
    });
  }
}
