use crate::ui::gtk::dbg::utils::{addr_from_row, strip_markup};
use gtk4::{self as gtk, glib, prelude::*};

pub(super) fn stack_row_key(item: &glib::Object) -> Option<u64> {
  item.downcast_ref::<gtk::StringObject>()
    .and_then(|s| addr_from_row(&strip_markup(&s.string())))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::dbg::utils::{addr_color, color_span};
  use crate::ui::gtk::test_support::run_gtk;
  use crate::ui::gtk::wins::set::SyntaxColors;

  #[test]
  fn stack_row_address_is_read_from_marked_up_text() {
    run_gtk(|| {
      let cols = SyntaxColors::default();
      let text = format!("{}  {}", addr_color(&format!("{:<20}", "0x1234"), &cols), color_span("DEADBEEF", &cols.stack_value));
      let obj = gtk::StringObject::new(&text).upcast::<glib::Object>();
      assert_eq!(stack_row_key(&obj), Some(0x1234));
    });
  }
}
