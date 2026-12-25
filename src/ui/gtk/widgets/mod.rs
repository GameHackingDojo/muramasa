pub(crate) mod dnd;
pub(crate) mod lb;
pub(crate) mod panel_toggle;
pub(crate) mod spin;

use gtk4::{self as gtk, prelude::*};

pub(crate) fn app_header() -> gtk::HeaderBar {
  gtk::HeaderBar::builder().show_title_buttons(true).build()
}

pub(crate) fn app_header_with_title(title: &impl IsA<gtk::Widget>) -> gtk::HeaderBar {
  let header = app_header();
  header.set_title_widget(Some(title));
  header
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;

  #[test]
  fn app_header_uses_native_title_buttons() {
    run_gtk(|| {
      assert!(app_header().shows_title_buttons());
      assert!(app_header_with_title(&gtk::Label::new(Some("Title"))).shows_title_buttons());
    });
  }
}
