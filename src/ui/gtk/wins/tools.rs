use crate::ui::gtk::{strings::Strings, toolkit::{self, TileMode, Tool, ToolContext, TOOL_SEARCH_NAME}, widgets::dnd::{self as dnd_widget, DropHighlight}};
use gtk::prelude::*;
use gtk4 as gtk;
use kutility::MarginAll;
use std::{cell::RefCell, rc::Rc};

const TOOLS_SCROLL_MIN_HEIGHT: i32 = 320;
const TOOLS_SCROLL_PALETTE_HEIGHT: i32 = 600;
const TOOLS_WINDOW_HEIGHT: i32 = 520;

thread_local! {
  /// Keeps the Tools button's tooltip in step with the window, including a
  /// hide from the window manager, which the button itself never hears about.
  static TOOLS_ON_VISIBLE: RefCell<Option<Rc<dyn Fn(bool)>>> = const { RefCell::new(None) };
}

/// Tell the button that owns [`TOOLS`] whether its window is up.
fn notify_tools_visible(shown: bool) {
  TOOLS_ON_VISIBLE.with(|slot| {
    if let Some(on_visible) = slot.borrow().as_ref() { on_visible(shown); }
  });
}

pub(crate) fn tools_visible() -> bool {
  toolkit::singleton_window_handle(Tool::Tools).is_some_and(|win| win.is_visible())
}

struct ToolSection {
  label: gtk::Label,
  flow: gtk::FlowBox,
  entries: Vec<(String, gtk::Button)>,
}

fn category(root: &gtk::Box, title: &str) -> (gtk::Label, gtk::FlowBox) {
  let gap = crate::CONSTS.ipad;
  let label = gtk::Label::new(None);
  label.set_markup(&format!("<b>{title}</b>"));
  label.set_xalign(0.0);
  label.set_margin_top(gap / 2);
  root.append(&label);
  let flow = gtk::FlowBox::new();
  flow.set_selection_mode(gtk::SelectionMode::None);
  flow.set_homogeneous(true);
  flow.set_column_spacing(gap as u32);
  flow.set_row_spacing(gap as u32);
  flow.set_max_children_per_line(3);
  flow.set_min_children_per_line(3);
  flow.set_hexpand(true);
  flow.set_valign(gtk::Align::Start);
  root.append(&flow);
  (label, flow)
}

fn set_tile_visible(button: &gtk::Button, visible: bool) {
  if let Some(child) = button.parent().and_then(|parent| parent.downcast::<gtk::FlowBoxChild>().ok()) {
    child.set_visible(visible);
  } else {
    button.set_visible(visible);
  }
}

fn filter_tools(sections: &[ToolSection], empty: &gtk::Label, text: &str) {
  let query = text.trim().to_lowercase();
  if query.is_empty() {
    for section in sections {
      section.label.set_visible(true);
      section.flow.set_visible(true);
      for (_, button) in &section.entries {
        set_tile_visible(button, true);
      }
    }
    empty.set_visible(false);
    return;
  }

  let mut any = false;
  for section in sections {
    let mut matches = 0;
    for (needle, button) in &section.entries {
      let show = needle.contains(&query);
      set_tile_visible(button, show);
      if show {
        matches += 1;
      }
    }
    section.label.set_visible(matches > 0);
    section.flow.set_visible(matches > 0);
    any |= matches > 0;
  }
  empty.set_visible(!any);
}

fn tools_scroller(child: &impl IsA<gtk::Widget>, max_height: i32) -> gtk::ScrolledWindow {
  let scroll = gtk::ScrolledWindow::new();
  scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
  scroll.set_vscrollbar_policy(gtk::PolicyType::Automatic);
  scroll.set_min_content_height(TOOLS_SCROLL_MIN_HEIGHT);
  scroll.set_max_content_height(max_height);
  scroll.set_child(Some(child));
  scroll
}

pub(crate) fn tools_grid(ctx: &ToolContext, mode: TileMode) -> gtk::Box {
  let root = gtk::Box::new(gtk::Orientation::Vertical, crate::CONSTS.ipad);
  let search = gtk::SearchEntry::new();
  search.set_widget_name(TOOL_SEARCH_NAME);
  search.set_placeholder_text(Some(&Strings::ToolsSearchPh.get()));
  search.set_tooltip_text(Some(&Strings::ToolsSearchTip.get()));
  search.set_hexpand(true);
  search.connect_map(|entry| {
    let entry_c = entry.clone();
    gtk::glib::idle_add_local_once(move || {
      let _ = entry_c.grab_focus();
    });
  });
  root.append(&search);

  let mut sections = Vec::new();
  for name in ["Target", "Debugger", "Utilities", "Studio", "Application"] {
    let (label, flow) = category(&root, name);
    let mut entries = Vec::new();
    for tool in Tool::ALL {
      if tool.category() == Some(name) {
        let button = toolkit::tile(&flow, tool, ctx, mode);
        let needle = format!("{} {} {}", tool.label(), tool.id(), name).to_lowercase();
        entries.push((needle, button));
      }
    }
    sections.push(ToolSection { label, flow, entries });
  }

  let empty = gtk::Label::new(Some(&Strings::ToolsNoMatches.get()));
  empty.set_xalign(0.0);
  empty.add_css_class("dim-label");
  empty.set_visible(false);
  root.append(&empty);

  let sections = Rc::new(sections);
  let empty_c = empty.clone();
  search.connect_search_changed(move |entry| filter_tools(&sections, &empty_c, &entry.text()));
  root
}

pub fn tools_palette_ui(ctx: &ToolContext) -> gtk::Box {
  let css = gtk::CssProvider::new();
  css.load_from_string(
    ".tool-edit-palette { \
       background-color: alpha(var(--bg-secondary), 0.98); \
       border: 1px solid alpha(var(--fg-main), 0.16); \
       border-radius: 12px; \
       padding: 12px; \
       box-shadow: 0 4px 18px alpha(#000, 0.4); \
     }",
  );
  if let Some(display) = gtk::gdk::Display::default() {
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
  }

  let consts = crate::CONSTS.clone();
  let palette = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  palette.add_css_class("tool-edit-palette");
  palette.set_halign(gtk::Align::End);
  palette.set_valign(gtk::Align::Center);
  palette.set_margin_end(consts.margin);
  palette.set_width_request(560);
  palette.set_visible(false);

  let hint = gtk::Label::new(Some(&Strings::PanelDropToRemove.get()));
  hint.set_xalign(0.0);
  hint.add_css_class(&Strings::RowCssDim.get());
  palette.append(&hint);

  let scroll = tools_scroller(&tools_grid(ctx, TileMode::Palette), TOOLS_SCROLL_PALETTE_HEIGHT);
  palette.append(&scroll);

  toolkit::register_edit_ui({
    let palette_c = palette.clone();
    Rc::new(move |editing| palette_c.set_visible(editing))
  });

  dnd_widget::ensure_css();
  let target = gtk::DropTarget::new(gtk::glib::Type::STRING, gtk::gdk::DragAction::MOVE);
  let highlight = Rc::new(DropHighlight::new());
  let clear: Rc<dyn Fn()> = {
    let highlight = highlight.clone();
    Rc::new(move || highlight.clear())
  };

  {
    let highlight = highlight.clone();
    let clear = clear.clone();
    let palette_c = palette.clone();
    target.connect_motion(move |_, _, _| {
      clear();
      let class = Strings::DndCssOnto.get();
      highlight.set(&palette_c, &[class.as_str()]);
      gtk::gdk::DragAction::MOVE
    });
  }

  {
    let clear = clear.clone();
    target.connect_leave(move |_| clear());
  }

  {
    let clear = clear.clone();
    let ctx_c = ctx.clone();
    target.connect_drop(move |_, value, _, _| {
      clear();
      if !toolkit::is_editing_layout() {
        return false;
      }
      let Some(tool) = toolkit::tool_from_payload(value) else { return false };
      if !tool.is_removable() {
        return false;
      }
      toolkit::remove_tool(&ctx_c, tool.id());
      true
    });
  }

  palette.add_controller(target);
  palette
}

fn tools_window_child(ctx: &ToolContext) -> gtk::ScrolledWindow {
  let root = tools_grid(ctx, TileMode::Launch);
  root.set_margin_all(crate::CONSTS.margin);
  let scroll = tools_scroller(&root, TOOLS_WINDOW_HEIGHT);
  scroll.set_hexpand(true);
  scroll.set_vexpand(true);
  scroll
}

pub fn toggle_tools_win(ctx: &ToolContext, on_visible: Rc<dyn Fn(bool)>) {
  TOOLS_ON_VISIBLE.with(|slot| *slot.borrow_mut() = Some(on_visible));
  if let Some(win) = toolkit::singleton_window_handle(Tool::Tools) {
    if win.is_visible() {
      win.close();
    } else {
      win.present();
    }
    return;
  }

  let win = gtk::ApplicationWindow::builder().transient_for(&ctx.mwin).modal(false).resizable(false).title(Tool::Tools.label()).default_width(560).default_height(TOOLS_WINDOW_HEIGHT).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));
  win.set_child(Some(&tools_window_child(ctx)));
  toolkit::register_singleton_window_with(
    Tool::Tools,
    &win,
    Rc::new(|| notify_tools_visible(true)),
    Rc::new(|| notify_tools_visible(false)),
  );
  win.present();
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ui::gtk::test_support::run_gtk;
  use parking_lot::RwLock;
  use std::sync::Arc;

  #[test]
  fn the_tools_window_content_is_bounded_and_scrollable() {
    run_gtk(|| {
      let ctx = ToolContext {
        mwin: gtk::ApplicationWindow::builder().build(),
        aps: Arc::new(RwLock::new(crate::AppState::default())),
        scanner: gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
        scroll: gtk::Box::new(gtk::Orientation::Vertical, 0),
        dbg: gtk::Box::new(gtk::Orientation::Vertical, 0),
        script_eng: gtk::ApplicationWindow::builder().build(),
        css_provider: gtk::CssProvider::new(),
        dbg_font_css: gtk::CssProvider::new(),
        ed_font_css: gtk::CssProvider::new(),
        ui_font_css: gtk::CssProvider::new(),
      };
      let scroll = tools_window_child(&ctx);
      assert_eq!(scroll.min_content_height(), TOOLS_SCROLL_MIN_HEIGHT);
      assert_eq!(scroll.max_content_height(), TOOLS_WINDOW_HEIGHT);
      assert_eq!(scroll.vscrollbar_policy(), gtk::PolicyType::Automatic);
      assert!(scroll.child().is_some());
    });
  }
}
