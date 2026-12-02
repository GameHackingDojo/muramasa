use gtk4::{self as gtk, prelude::*};

pub fn make_panel_toggle(pane: &gtk::Paned, target: &gtk::Widget) -> gtk::ToggleButton {
  let toggle = gtk::ToggleButton::new();
  toggle.set_valign(gtk::Align::Fill);
  toggle.add_css_class("flat");
  toggle.add_css_class("toggle-narrow");
  let arrow_lbl = gtk::Label::new(Some("▶"));
  arrow_lbl.add_css_class("arrow-sm");
  toggle.set_child(Some(&arrow_lbl));
  let target = target.clone();
  let pane_c = pane.clone();
  toggle.connect_toggled(move |btn| {
    let visible = !btn.is_active();
    target.set_visible(visible);
    if let Some(child) = btn.child() {
      if let Ok(lbl) = child.downcast::<gtk::Label>() {
        lbl.set_label(if visible { "▶" } else { "◀" });
      }
    }
    if !visible {
      pane_c.set_position(pane_c.width());
    } else {
      pane_c.set_position((pane_c.width() as f32 * 0.7) as i32);
    }
  });
  toggle
}
