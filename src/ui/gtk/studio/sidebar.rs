use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::ui::gtk::widgets::dnd::DragSpec;
use gtk::prelude::*;
use gtk4 as gtk;
use black_box::studio::graph::{NODE_DEFS, NodeDef, categories};
use black_box::studio::{Page, TOOLS};

use super::{Ctx, paint, rgba_to_u32, u32_to_rgba};

pub const NODE_DRAG_PREFIX: &str = "muramasa-studio-node:";
const MIN_WIDTH: i32 = 160;
const DEFAULT_WIDTH: i32 = 200;

struct NodeEntry {
  button: gtk::Button,
  needle: String,
}

struct NodeCategory {
  name: &'static str,
  expander: gtk::Expander,
  entries: Vec<NodeEntry>,
}

#[derive(Clone)]
pub struct Sidebar {
  paned: gtk::glib::WeakRef<gtk::Paned>,
  panel: gtk::Box,
  pages: gtk::Stack,
  position: Rc<Cell<i32>>,
}

pub fn build(ctx: &Ctx) -> (Sidebar, gtk::Paned) {
  let pages = gtk::Stack::new();
  pages.set_transition_type(gtk::StackTransitionType::Crossfade);
  pages.set_transition_duration(120);
  pages.set_vexpand(true);
  pages.set_hexpand(true);
  pages.add_named(&build_nodes_page(ctx), Some("nodes"));
  pages.add_named(&build_freehand_page(ctx), Some("freehand"));
  pages.set_visible_child_name("nodes");

  let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
  panel.set_size_request(MIN_WIDTH, -1);
  panel.set_vexpand(true);
  panel.append(&pages);

  let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
  paned.set_start_child(Some(&panel));
  paned.set_position(DEFAULT_WIDTH);
  paned.set_resize_start_child(false);
  paned.set_shrink_start_child(false);
  paned.set_wide_handle(true);
  paned.set_vexpand(true);
  paned.set_hexpand(true);

  let sidebar = Sidebar {
    paned: paned.downgrade(),
    panel: panel.clone(),
    pages,
    position: Rc::new(Cell::new(DEFAULT_WIDTH)),
  };
  (sidebar, paned)
}

impl Sidebar {
  pub fn show_page(&self, name: &str) {
    if name == "preview" {
      if self.panel.is_visible() {
        if let Some(paned) = self.paned.upgrade() {
          let position = paned.position();
          if position > 0 {
            self.position.set(position);
          }
          self.panel.set_visible(false);
          if let Some(handle) = paned_handle(&paned) {
            handle.set_visible(false);
          }
        } else {
          self.panel.set_visible(false);
        }
      }
      return;
    }

    if !self.panel.is_visible() {
      self.panel.set_visible(true);
      if let Some(paned) = self.paned.upgrade() {
        if let Some(handle) = paned_handle(&paned) {
          handle.set_visible(true);
        }
        paned.set_position(self.position.get());
      }
    }
    self.pages.set_visible_child_name(if name == "freehand" { "freehand" } else { "nodes" });
  }
}

fn paned_handle(paned: &gtk::Paned) -> Option<gtk::Widget> {
  let handle = paned.start_child()?.next_sibling()?;
  (handle.css_name() == "separator").then_some(handle)
}

fn build_nodes_page(ctx: &Ctx) -> gtk::Box {
  let page = gtk::Box::new(gtk::Orientation::Vertical, 6);
  page.set_margin_top(8);
  page.set_margin_bottom(8);
  page.set_margin_start(8);
  page.set_margin_end(8);
  page.set_vexpand(true);

  let heading = gtk::Label::new(Some("Nodes"));
  heading.set_xalign(0.0);
  heading.add_css_class("heading");
  page.append(&heading);

  let search = gtk::SearchEntry::new();
  search.set_placeholder_text(Some("Search nodes"));
  search.set_hexpand(true);
  search.set_tooltip_text(Some("Search by name, category, kind, or port"));
  page.append(&search);

  let hint = gtk::Label::new(Some("Click to add · drag onto the canvas"));
  hint.set_xalign(0.0);
  hint.set_wrap(true);
  hint.add_css_class("dim-label");
  hint.add_css_class("caption");
  page.append(&hint);

  let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
  let scroll = gtk::ScrolledWindow::builder()
    .hscrollbar_policy(gtk::PolicyType::Never)
    .vscrollbar_policy(gtk::PolicyType::Automatic)
    .vexpand(true)
    .child(&list)
    .build();
  page.append(&scroll);

  let mut catalog: Vec<NodeCategory> = Vec::new();
  for category in categories() {
    let defs: Vec<&NodeDef> = NODE_DEFS.iter().filter(|d| d.category == category).collect();
    if defs.is_empty() {
      continue;
    }
    let expander = gtk::Expander::new(Some(category));
    expander.set_expanded(true);
    expander.set_margin_top(4);
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 1);
    rows.set_margin_start(4);
    let mut entries = Vec::new();
    for def in defs {
      let (button, needle) = node_entry(ctx, def);
      rows.append(&button);
      entries.push(NodeEntry { button, needle });
    }
    expander.set_child(Some(&rows));
    list.append(&expander);
    catalog.push(NodeCategory { name: category, expander, entries });
  }

  let empty = gtk::Label::new(Some("No nodes match your search."));
  empty.set_xalign(0.0);
  empty.set_wrap(true);
  empty.add_css_class("dim-label");
  empty.set_margin_top(8);
  empty.set_margin_start(4);
  empty.set_visible(false);
  list.append(&empty);

  let catalog = Rc::new(catalog);
  let saved: Rc<RefCell<Option<HashMap<&'static str, bool>>>> = Rc::new(RefCell::new(None));
  let catalog_c = catalog.clone();
  let saved_c = saved.clone();
  let empty_c = empty.clone();
  search.connect_search_changed(move |entry| {
    filter_nodes(&catalog_c, &saved_c, &empty_c, &entry.text());
  });

  page
}

fn node_entry(ctx: &Ctx, def: &NodeDef) -> (gtk::Button, String) {
  let display = def.title.strip_prefix("Draw ").unwrap_or(def.title);
  let button = gtk::Button::new();
  button.add_css_class("flat");
  button.set_tooltip_text(Some(&format!(
    "{} · {} · click to add, or drag onto the canvas",
    def.title, def.category
  )));

  let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let dot = gtk::DrawingArea::new();
  dot.set_content_width(8);
  dot.set_content_height(8);
  dot.set_valign(gtk::Align::Center);
  let [r, g, b] = paint::category_colour(def.kind);
  dot.set_draw_func(move |_, cr, w, h| {
    let radius = ((w.min(h) as f64 - 1.0) * 0.5).max(0.0);
    let _ = cr.arc(w as f64 * 0.5, h as f64 * 0.5, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.set_source_rgba(r as f64, g as f64, b as f64, 1.0);
    let _ = cr.fill();
  });
  row.append(&dot);

  let label = gtk::Label::new(Some(display));
  label.set_xalign(0.0);
  label.set_hexpand(true);
  label.set_ellipsize(gtk::pango::EllipsizeMode::End);
  row.append(&label);
  button.set_child(Some(&row));

  let c = ctx.clone();
  let kind = def.kind;
  button.connect_clicked(move |_| c.add_node_from_palette(kind));

  let payload = format!("{NODE_DRAG_PREFIX}{}", def.kind);
  let label = def.title.to_string();
  DragSpec::new(gtk::gdk::DragAction::COPY, move || payload.clone(), move || label.clone()).install(&button);

  let ports = def
    .inputs
    .iter()
    .chain(def.outputs.iter())
    .map(|(name, _)| *name)
    .collect::<Vec<_>>()
    .join(" ");
  let needle = format!("{} {} {} {}", def.title, def.category, def.kind, ports).to_lowercase();
  (button, needle)
}

fn filter_nodes(
  catalog: &[NodeCategory],
  saved: &RefCell<Option<HashMap<&'static str, bool>>>,
  empty: &gtk::Label,
  text: &str,
) {
  let query = text.trim().to_lowercase();
  if query.is_empty() {
    if let Some(previous) = saved.borrow_mut().take() {
      for category in catalog {
        category.expander.set_expanded(previous.get(category.name).copied().unwrap_or(true));
      }
    }
    for category in catalog {
      category.expander.set_visible(true);
      for entry in &category.entries {
        entry.button.set_visible(true);
      }
    }
    empty.set_visible(false);
    return;
  }

  if saved.borrow().is_none() {
    let previous = catalog.iter().map(|c| (c.name, c.expander.is_expanded())).collect();
    *saved.borrow_mut() = Some(previous);
  }

  let mut any = false;
  for category in catalog {
    let mut matches = 0;
    for entry in &category.entries {
      let show = entry.needle.contains(&query);
      entry.button.set_visible(show);
      if show {
        matches += 1;
      }
    }
    category.expander.set_visible(matches > 0);
    if matches > 0 {
      category.expander.set_expanded(true);
      any = true;
    }
  }
  empty.set_visible(!any);
}

fn build_freehand_page(ctx: &Ctx) -> gtk::ScrolledWindow {
  let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
  page.set_margin_top(8);
  page.set_margin_bottom(8);
  page.set_margin_start(8);
  page.set_margin_end(8);

  let heading = gtk::Label::new(Some("Freehand"));
  heading.set_xalign(0.0);
  heading.add_css_class("heading");
  page.append(&heading);

  let tools_label = gtk::Label::new(Some("Tools"));
  tools_label.set_xalign(0.0);
  tools_label.add_css_class("dim-label");
  page.append(&tools_label);

  let tools = gtk::Box::new(gtk::Orientation::Vertical, 2);
  let mut group: Option<gtk::ToggleButton> = None;
  let current = (ctx.state.borrow().tool as usize).min(TOOLS.len().saturating_sub(1));
  for (i, (name, _)) in TOOLS.iter().enumerate() {
    let button = gtk::ToggleButton::new();
    button.add_css_class("flat");
    button.set_halign(gtk::Align::Fill);
    button.set_tooltip_text(Some(name));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if let Some(icon) = tool_icon(name) {
      let image = gtk::Image::from_icon_name(icon);
      image.set_pixel_size(16);
      row.append(&image);
    }
    let label = gtk::Label::new(Some(*name));
    label.set_xalign(0.0);
    row.append(&label);
    button.set_child(Some(&row));
    if let Some(master) = &group {
      button.set_group(Some(master));
    } else {
      group = Some(button.clone());
    }
    if i == current {
      button.set_active(true);
    }
    let c = ctx.clone();
    button.connect_clicked(move |button| {
      if !button.is_active() {
        return;
      }
      if c.state.borrow().page != Page::Freehand {
        c.set_page(Page::Freehand);
      }
      c.state.borrow_mut().tool = i as u32;
    });
    tools.append(&button);
  }
  page.append(&tools);

  page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  let colour_label = gtk::Label::new(Some("Colour"));
  colour_label.set_xalign(0.0);
  colour_label.add_css_class("dim-label");
  page.append(&colour_label);
  let dialog = gtk::ColorDialog::builder().with_alpha(true).build();
  let colour = gtk::ColorDialogButton::new(Some(dialog));
  colour.set_rgba(&u32_to_rgba(ctx.state.borrow().color));
  colour.set_halign(gtk::Align::Start);
  colour.set_tooltip_text(Some("Freehand colour"));
  let c = ctx.clone();
  colour.connect_rgba_notify(move |button| {
    c.state.borrow_mut().color = rgba_to_u32(&button.rgba());
    c.refresh();
  });
  page.append(&colour);

  let width_head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let width_label = gtk::Label::new(Some("Stroke width"));
  width_label.set_xalign(0.0);
  width_label.set_hexpand(true);
  width_label.add_css_class("dim-label");
  width_head.append(&width_label);
  let width_value = gtk::Label::new(Some(&format!("{:.0} px", ctx.state.borrow().width)));
  width_value.add_css_class("dim-label");
  width_head.append(&width_value);
  page.append(&width_head);

  let width = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 32.0, 1.0);
  width.set_value(ctx.state.borrow().width as f64);
  width.set_draw_value(false);
  width.set_hexpand(true);
  width.set_tooltip_text(Some("Stroke width in pixels"));
  let c = ctx.clone();
  let value_label = width_value.clone();
  width.connect_value_changed(move |scale| {
    c.state.borrow_mut().width = scale.value() as f32;
    value_label.set_text(&format!("{:.0} px", scale.value()));
  });
  page.append(&width);

  gtk::ScrolledWindow::builder()
    .hscrollbar_policy(gtk::PolicyType::Never)
    .vscrollbar_policy(gtk::PolicyType::Automatic)
    .vexpand(true)
    .child(&page)
    .build()
}

fn tool_icon(name: &str) -> Option<&'static str> {
  match name {
    "Pen" => Some("edit-symbolic"),
    "Line" => Some("path-join-symbolic"),
    "Arrow" => Some("go-next-symbolic"),
    "Rect" => Some("image-crop-symbolic"),
    "Ellipse" => Some("media-optical-symbolic"),
    "Highlight" => Some("format-underline-symbolic"),
    "Text" => Some("insert-text-symbolic"),
    "Erase" => Some("edit-clear-symbolic"),
    _ => None,
  }
}
