use gtk::prelude::*;
use gtk4::{self as gtk};

/// Show the settings dialog as a child of `parent_win`.
///
/// `parent_win` must already be realized (shown) by your main UI.
pub fn test_ui(window: &gtk::ApplicationWindow, wid: &impl WidgetExt) {
  let win = gtk::ApplicationWindow::builder().transient_for(window).modal(true).resizable(true).title(obfstr::obfstr!("Test win")).default_width(800).default_height(600).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  win.set_child(Some(wid));

  win.present();
}
