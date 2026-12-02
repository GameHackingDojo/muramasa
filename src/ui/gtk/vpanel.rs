use crate::ui::gtk::{strings::Strings, toolkit::{self, Tool, ToolContext}};
use gtk4::{self as gtk, gio::prelude::ListModelExt, glib::prelude::Cast, prelude::*};
use kutility::MarginAll;
use std::rc::Rc;

const PANEL_WIDTH: i32 = 50;

enum FocusKind {
  None,
  ToolSearch,
  OtherText,
}

fn focus_kind(root: &gtk::Widget) -> FocusKind {
  let mut widget = root.focus_child();
  while let Some(current) = widget {
    if current.widget_name().as_str() == toolkit::TOOL_SEARCH_NAME {
      return FocusKind::ToolSearch;
    }
    if current.downcast_ref::<gtk::Entry>().is_some() || current.downcast_ref::<gtk::TextView>().is_some() {
      return FocusKind::OtherText;
    }
    widget = current.focus_child();
  }
  FocusKind::None
}

pub fn vpanel_ui(ctx: &ToolContext) -> gtk::Box {
  let consts = crate::CONSTS.clone();
  let rail = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  rail.set_widget_name(toolkit::RAIL_NAME);

  let top = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  top.set_margin_all(consts.ipad);
  top.set_homogeneous(false);
  top.set_hexpand(false);

  let middle = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  middle.set_margin_all(consts.ipad);
  middle.set_vexpand(true);
  middle.set_valign(gtk::Align::Center);
  middle.set_homogeneous(false);
  middle.set_hexpand(false);

  let bottom = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  bottom.set_margin_all(consts.ipad);
  bottom.set_homogeneous(false);
  bottom.set_hexpand(false);

  let rebuild: Rc<dyn Fn()> = {
    let top_c = top.clone();
    let middle_c = middle.clone();
    let bottom_c = bottom.clone();
    let ctx_c = ctx.clone();
    let size = consts.ico_sz;
    Rc::new(move || {
      for zone in [&top_c, &middle_c, &bottom_c] {
        let items = zone.observe_children();
        while let Some(child) = items.item(0).and_then(|item| item.downcast::<gtk::Widget>().ok()) {
          zone.remove(&child);
        }
      }
      let layout = toolkit::displayed_layout(&ctx_c.aps.read().set);
      for (zone, ids) in [(&top_c, &layout.top), (&middle_c, &layout.middle), (&bottom_c, &layout.bottom)] {
        for id in ids {
          if let Some(tool) = Tool::from_id(id) {
            zone.append(&toolkit::rail_button(tool, &ctx_c, size));
          }
        }
      }
    })
  };
  rebuild();
  toolkit::register_layout_rebuild(rebuild);

  toolkit::install_panel_menu(&rail, ctx);
  toolkit::install_drop_target(&top, 0, ctx);
  toolkit::install_drop_target(&middle, 1, ctx);
  toolkit::install_drop_target(&bottom, 2, ctx);

  rail.append(&top);
  rail.append(&middle);
  rail.append(&bottom);
  rail
}

pub fn layout_controls_ui(ctx: &ToolContext) -> gtk::Box {
  let css = gtk::CssProvider::new();
  css.load_from_string(
    ".panel-edit-controls { \
       background-color: alpha(var(--bg-secondary), 0.96); \
       border: 1px solid alpha(var(--fg-main), 0.12); \
       border-radius: 10px; \
       padding: 4px; \
       box-shadow: 0 2px 10px alpha(#000, 0.35); \
     }",
  );
  if let Some(display) = gtk::gdk::Display::default() {
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
  }

  let consts = crate::CONSTS.clone();
  let controls = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 3);
  controls.add_css_class("panel-edit-controls");
  controls.set_halign(gtk::Align::Start);
  controls.set_valign(gtk::Align::Center);
  controls.set_margin_start(PANEL_WIDTH + consts.ipad / 2);
  controls.set_visible(false);

  let cancel = gtk::Button::builder()
    .icon_name("window-close-symbolic")
    .tooltip_text(&Strings::PanelEditCancelTip.get())
    .css_classes(["circular", "destructive-action"])
    .build();
  {
    let ctx_c = ctx.clone();
    cancel.connect_clicked(move |_| toolkit::cancel_layout_edit(&ctx_c));
  }

  let apply = gtk::Button::builder()
    .icon_name("object-select-symbolic")
    .tooltip_text(&Strings::PanelEditApplyTip.get())
    .css_classes(["circular", "suggested-action"])
    .build();
  {
    let ctx_c = ctx.clone();
    apply.connect_clicked(move |_| toolkit::commit_layout_edit(&ctx_c));
  }

  controls.append(&cancel);
  controls.append(&apply);

  toolkit::register_edit_ui({
    let controls_c = controls.clone();
    Rc::new(move |editing| controls_c.set_visible(editing))
  });

  let key_ctrl = gtk::EventControllerKey::new();
  let ctx_c = ctx.clone();
  key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
    if !toolkit::is_editing_layout() {
      return gtk::glib::Propagation::Proceed;
    }
    if matches!(focus_kind(ctx_c.mwin.upcast_ref::<gtk::Widget>()), FocusKind::OtherText) {
      return gtk::glib::Propagation::Proceed;
    }
    match keyval {
      gtk::gdk::Key::Escape => {
        toolkit::cancel_layout_edit(&ctx_c);
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::ISO_Enter => {
        toolkit::commit_layout_edit(&ctx_c);
        gtk::glib::Propagation::Stop
      }
      _ => gtk::glib::Propagation::Proceed,
    }
  });
  ctx.mwin.add_controller(key_ctrl);

  controls
}
