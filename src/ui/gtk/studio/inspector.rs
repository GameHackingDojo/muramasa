use gtk::prelude::*;
use gtk4 as gtk;
use black_box::studio::graph::{Node, PortType, shape_kind_name};
use black_box::studio::Page;

use crate::ui::gtk::widgets::spin::block_spin_wheel;

use super::{Ctx, rgba_to_u32, u32_to_rgba};

const COMPARE_OPS: [&str; 6] = ["==", "!=", "<", "<=", ">", ">="];

pub fn rebuild(ctx: &Ctx) {
  let Some(panel) = ctx.inspector.upgrade() else { return };
  while let Some(child) = panel.first_child() {
    panel.remove(&child);
  }
  let (page, nodes, selected_shape) = {
    let s = ctx.state.borrow();
    (s.page, s.selected_nodes.clone(), s.selected)
  };
  match page {
    Page::Graph => {
      layer_panel(ctx, &panel);
      panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
      match nodes.len() {
        0 => hint(
          &panel,
          "Select a node to edit its parameters. Ctrl+click adds a node to the selection.",
        ),
        1 => {
          let node = ctx.state.borrow().node(nodes[0]).cloned();
          match node {
            Some(node) => node_panel(ctx, &panel, &node),
            None => hint(&panel, "Select a node to edit its parameters."),
          }
        }
        count => multi_panel(ctx, &panel, count),
      }
    }
    Page::Freehand => shape_panel(ctx, &panel, selected_shape),
  }
}

fn layer_panel(ctx: &Ctx, panel: &gtk::Box) {
  let picked = {
    let s = ctx.state.borrow();
    s.active_layer
      .and_then(|id| s.layer(id))
      .map(|layer| (layer.clone(), s.layer_node_count(layer.id)))
  };
  let Some((layer, count)) = picked else { return };

  let title = gtk::Label::new(Some(&format!("Layer · {}", layer.name)));
  title.set_xalign(0.0);
  title.set_wrap(true);
  title.add_css_class("title-4");
  panel.append(&title);

  let mut facts = format!("{count} nodes");
  if layer.hidden {
    facts.push_str(" · hidden here");
  }
  if !layer.enabled {
    facts.push_str(" · effect off");
  }
  if layer.locked {
    facts.push_str(" · locked");
  }
  dim(panel, &facts);

  let name = gtk::Entry::new();
  name.set_text(&layer.name);
  name.set_placeholder_text(Some("Layer name — press Enter to rename"));
  name.set_sensitive(!layer.locked);
  let id = layer.id;
  let c = ctx.clone();
  name.connect_activate(move |e| {
    if !c.state.borrow_mut().rename_layer(id, &e.text()) {
      c.status_message("Layer is locked");
      return;
    }
    c.refresh();
    c.refresh_layers();
    let c = c.clone();
    gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
  });
  row(panel, "Name", &name);

  let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
  let colour = gtk::ColorDialogButton::new(Some(dialog));
  colour.set_rgba(&u32_to_rgba(layer.color | 0xFF00_0000));
  colour.set_sensitive(!layer.locked);
  let c = ctx.clone();
  colour.connect_rgba_notify(move |b| {
    if !c.state.borrow_mut().set_layer_color(id, rgba_to_u32(&b.rgba())) {
      c.status_message("Layer is locked");
      return;
    }
    c.refresh_layers();
    c.queue_draw();
  });
  row(panel, "Layer colour", &colour);

  let isolate = gtk::CheckButton::with_label("Show only this layer");
  isolate.set_active(ctx.state.borrow().isolated_layer == Some(id));
  let c = ctx.clone();
  isolate.connect_toggled(move |b| {
    if c.state.borrow().is_isolated(id) != b.is_active() {
      c.state.borrow_mut().toggle_isolate(id);
    }
    c.refresh_layers();
    c.queue_draw();
  });
  panel.append(&isolate);

  if let Some(solo) = ctx.state.borrow().isolated_layer {
    if solo != id {
      dim(panel, "Another layer is isolated, so this one is not shown.");
      let show = gtk::Button::with_label("Show every layer");
      show.add_css_class("flat");
      let c = ctx.clone();
      show.connect_clicked(move |_| {
        c.state.borrow_mut().clear_isolate();
        c.refresh_layers();
        c.queue_draw();
        let c = c.clone();
        gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
      });
      panel.append(&show);
    }
  }
}

fn node_panel(ctx: &Ctx, panel: &gtk::Box, node: &Node) {
  let layer = ctx.state.borrow().layer(node.layer_id).cloned();
  let editable = layer.as_ref().is_none_or(|l| !l.locked);
  heading(panel, &node.title);
  dim(panel, &node.kind);
  if let Some(layer) = &layer {
    dim(panel, &format!("Layer · {}", layer.name));
  }
  if !editable {
    dim(panel, "This layer is locked. Unlock it in the Layers panel to edit.");
  }
  panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  match node.kind.as_str() {
    "input/constants" => {
      let values = node.params.numbers.clone();
      for (i, value) in values.iter().enumerate() {
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let spin = gtk::SpinButton::with_range(-1_000_000.0, 1_000_000.0, 1.0);
        spin.set_digits(2);
        spin.set_numeric(true);
        spin.set_hexpand(true);
        spin.set_value(*value);
        spin.set_sensitive(editable);
        block_spin_wheel(&spin);
        let c = ctx.clone();
        let id = node.id;
        spin.connect_value_changed(move |s| {
          c.state.borrow_mut().set_node_number(id, i, s.value());
          c.refresh();
        });
        controls.append(&spin);

        let remove = gtk::Button::from_icon_name("list-remove-symbolic");
        remove.add_css_class("flat");
        remove.set_tooltip_text(Some("Remove this constant"));
        remove.set_sensitive(editable && values.len() > 1);
        let c = ctx.clone();
        let id = node.id;
        remove.connect_clicked(move |_| {
          if !c.state.borrow_mut().remove_constant_output(id, i) {
            return;
          }
          c.refresh();
          let c = c.clone();
          gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
        });
        controls.append(&remove);
        row(panel, &format!("Value {}", i + 1), &controls);
      }

      let add = gtk::Button::with_label("Add constant");
      add.set_sensitive(editable);
      let c = ctx.clone();
      let id = node.id;
      add.connect_clicked(move |_| {
        c.state.borrow_mut().add_constant_output(id);
        c.refresh();
        let c = c.clone();
        gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
      });
      panel.append(&add);
    }
    "logic/compare" => {
      let current = node.params.string(0);
      let idx = COMPARE_OPS.iter().position(|o| *o == current).unwrap_or(5);
      let dd = gtk::DropDown::from_strings(&COMPARE_OPS);
      dd.set_selected(idx as u32);
      dd.set_sensitive(editable);
      let c = ctx.clone();
      let id = node.id;
      dd.connect_selected_notify(move |d| {
        if let Some(op) = COMPARE_OPS.get(d.selected() as usize) {
          c.state.borrow_mut().set_node_string(id, 0, op);
          c.refresh();
        }
      });
      row(panel, "Operator", &dd);
    }
    "draw/text" => {
      let entry = gtk::Entry::new();
      entry.set_text(node.params.string(0));
      entry.set_placeholder_text(Some("Label text"));
      entry.set_sensitive(editable);
      let c = ctx.clone();
      let id = node.id;
      entry.connect_changed(move |e| {
        c.state.borrow_mut().set_node_string(id, 0, &e.text());
        c.refresh();
      });
      row(panel, "Text", &entry);
      hint(panel, "The Text port overrides this fallback when connected.");
    }
    "input/memory" => {
      scalar_type_row(ctx, panel, node.id, 0, node.params.string(0), editable);
      hint(panel, "Live target read. The Address port accepts a raw address or a series; the output is the same shape.");
    }
    "input/register" => hint(panel, "Value is read from the attached process register wired into the Index port."),
    "address/expression" => {
      text_row(ctx, panel, node.id, 0, "Expression", node.params.string(0), "0x1234, module+0x10, symbol+0x20", editable);
      hint(panel, "Resolved through the same address owner as CE: literals, module offsets, symbols, and user/script variables.");
    }
    "address/route" => route_editor(ctx, panel, node, editable),
    "entity/list" => entity_editor(ctx, panel, node, editable),
    "memory/read_field" => {
      scalar_type_row(ctx, panel, node.id, 0, node.params.string(0), editable);
      spin_row(ctx, panel, node.id, 0, "Offset", node.params.number(0, 0.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
      hint(panel, "Reads one field from every address in the incoming series.");
    }
    "memory/read_vector" => {
      scalar_type_row(ctx, panel, node.id, 0, node.params.string(0), editable);
      spin_row(ctx, panel, node.id, 0, "X offset", node.params.number(0, 0.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Y offset", node.params.number(1, 4.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 2, "Z offset", node.params.number(2, 8.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
      hint(panel, "One vector per address. Keep the three offsets separate so one entity iteration feeds every axis.");
    }
    "memory/read_text" => {
      combo_row(
        ctx,
        panel,
        node.id,
        0,
        "Encoding",
        &["UTF-8", "UTF-16 LE", "UTF-16 BE"],
        &["utf8", "utf16le", "utf16be"],
        node.params.string(0),
        editable,
      );
      spin_row(ctx, panel, node.id, 0, "Offset", node.params.number(0, 0.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Maximum length", node.params.number(1, 32.0), 1.0, 4096.0, 1.0, 0, editable);
      hint(panel, "Reads a null-terminated string at each entity address. Text nodes stay aligned with the entity series.");
    }
    "memory/read_matrix" => {
      scalar_type_row(ctx, panel, node.id, 0, node.params.string(0), editable);
      combo_row(ctx, panel, node.id, 1, "Layout", &["Row major", "Column major"], &["row", "column"], node.params.string(1), editable);
      spin_row(ctx, panel, node.id, 0, "Major stride (0 = tight)", node.params.number(0, 0.0), 0.0, 4096.0, 1.0, 0, editable);
      bool_row(ctx, panel, node.id, 0, "Transpose after loading", node.params.bool(0, false), editable);
      hint(panel, "Address comes from the Address port. Stride is the byte gap between consecutive rows (row major) or columns (column major); 0 means 4 × scalar size.");
    }
    "cam/matrix" => camera_editor(ctx, panel, node, editable),
    "cam/viewport" => {
      spin_row(ctx, panel, node.id, 0, "X", node.params.number(0, 0.0), -100_000.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Y", node.params.number(1, 0.0), -100_000.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 2, "Width", node.params.number(2, 1920.0), 1.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 3, "Height", node.params.number(3, 1080.0), 1.0, 100_000.0, 1.0, 0, editable);
      hint(panel, "Target viewport in target pixels. Projection maps it onto Studio's 1920 × 1080 canvas.");
    }
    "world/offset" => {
      spin_row(ctx, panel, node.id, 0, "X", node.params.number(0, 0.0), -1_000_000.0, 1_000_000.0, 0.1, 3, editable);
      spin_row(ctx, panel, node.id, 1, "Y", node.params.number(1, 0.0), -1_000_000.0, 1_000_000.0, 0.1, 3, editable);
      spin_row(ctx, panel, node.id, 2, "Z", node.params.number(2, 0.0), -1_000_000.0, 1_000_000.0, 0.1, 3, editable);
      hint(panel, "Moves every entity point before projection. Use it to put health bars and labels above the entity origin.");
    }
    "project/screen" => {
      spin_row(ctx, panel, node.id, 0, "Near W", node.params.number(0, 0.0001), 0.0, 1_000_000.0, 0.0001, 6, editable);
      spin_row(ctx, panel, node.id, 1, "Reference width", node.params.number(1, 10.0), 0.001, 1_000_000.0, 0.1, 3, editable);
      bool_row(ctx, panel, node.id, 0, "Flip Y", node.params.bool(0, true), editable);
      hint(panel, "Outputs X, Y, Scale and Depth. Scale = reference width ÷ clip W, so overlays shrink with distance.");
    }
    "project/map" => {
      spin_row(ctx, panel, node.id, 0, "Rectangle X", node.params.number(0, 0.0), -100_000.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Rectangle Y", node.params.number(1, 0.0), -100_000.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 2, "Rectangle width", node.params.number(2, 256.0), 1.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 3, "Rectangle height", node.params.number(3, 256.0), 1.0, 100_000.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 4, "Minimum world X", node.params.number(4, -1000.0), -1_000_000_000.0, 1_000_000_000.0, 10.0, 1, editable);
      spin_row(ctx, panel, node.id, 5, "Maximum world X", node.params.number(5, 1000.0), -1_000_000_000.0, 1_000_000_000.0, 10.0, 1, editable);
      spin_row(ctx, panel, node.id, 6, "Minimum world Z", node.params.number(6, -1000.0), -1_000_000_000.0, 1_000_000_000.0, 10.0, 1, editable);
      spin_row(ctx, panel, node.id, 7, "Maximum world Z", node.params.number(7, 1000.0), -1_000_000_000.0, 1_000_000_000.0, 10.0, 1, editable);
      spin_row(ctx, panel, node.id, 8, "Marker margin", node.params.number(8, 4.0), 0.0, 1000.0, 1.0, 0, editable);
      bool_row(ctx, panel, node.id, 0, "Flip Z", node.params.bool(0, false), editable);
      hint(panel, "Normalizes world X/Z into the rectangle. Every finite point is clamped inside the map borders.");
    }
    "draw/marker" => {
      combo_row(
        ctx,
        panel,
        node.id,
        0,
        "Icon style",
        &["Circle", "Square", "Diamond", "Triangle", "Cross"],
        &["circle", "square", "diamond", "triangle", "cross"],
        node.params.string(0),
        editable,
      );
      hint(panel, "One marker node draws every minimap object with this one user-chosen style.");
    }
    "text/format" => {
      text_row(ctx, panel, node.id, 0, "Template", node.params.string(0), "{0}  HP {1}", editable);
      hint(panel, "Inputs 1–4 replace {0}–{3}. The output follows the longest incoming series.");
    }
    "color/rgba" => {
      spin_row(ctx, panel, node.id, 0, "Red", node.params.number(0, 255.0), 0.0, 255.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Green", node.params.number(1, 255.0), 0.0, 255.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 2, "Blue", node.params.number(2, 255.0), 0.0, 255.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 3, "Alpha", node.params.number(3, 255.0), 0.0, 255.0, 1.0, 0, editable);
      hint(panel, "The four ports override these values when connected.");
    }
    "color/hsva" => {
      spin_row(ctx, panel, node.id, 0, "Hue", node.params.number(0, 0.0), 0.0, 360.0, 1.0, 0, editable);
      spin_row(ctx, panel, node.id, 1, "Saturation", node.params.number(1, 1.0), 0.0, 1.0, 0.01, 2, editable);
      spin_row(ctx, panel, node.id, 2, "Value", node.params.number(2, 1.0), 0.0, 1.0, 0.01, 2, editable);
      spin_row(ctx, panel, node.id, 3, "Alpha", node.params.number(3, 1.0), 0.0, 1.0, 0.01, 2, editable);
      hint(panel, "The four ports override these values when connected.");
    }
    _ => {}
  }

  if editable {
    move_picker(ctx, panel, Some(node.layer_id));
  }

  panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  let ports_title = gtk::Label::new(Some("Ports"));
  ports_title.set_xalign(0.0);
  ports_title.add_css_class("heading");
  panel.append(&ports_title);
  if node.inputs.is_empty() && node.outputs.is_empty() {
    dim(panel, "This node has no ports.");
  }
  for port in &node.inputs {
    dim(panel, &format!("in · {} ({})", port.name, port_type_name(port.ty)));
  }
  for port in &node.outputs {
    dim(panel, &format!("out · {} ({})", port.name, port_type_name(port.ty)));
  }

  panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  let delete = gtk::Button::with_label("Delete node");
  delete.add_css_class("destructive-action");
  delete.set_sensitive(editable);
  let c = ctx.clone();
  let id = node.id;
  delete.connect_clicked(move |_| {
    c.state.borrow_mut().remove_node(id);
    let c = c.clone();
    gtk::glib::idle_add_local_once(move || {
      c.select_node(None);
      c.refresh();
    });
  });
  panel.append(&delete);
}

const SCALAR_LABELS: [&str; 10] = ["u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "f32", "f64"];
const SCALAR_VALUES: [&str; 10] = ["u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "f32", "f64"];

fn text_row(ctx: &Ctx, panel: &gtk::Box, id: u64, idx: usize, label: &str, current: &str, placeholder: &str, editable: bool) {
  let entry = gtk::Entry::new();
  entry.set_text(current);
  entry.set_placeholder_text(Some(placeholder));
  entry.set_sensitive(editable);
  let c = ctx.clone();
  entry.connect_changed(move |e| {
    c.state.borrow_mut().set_node_string(id, idx, &e.text());
    c.refresh();
  });
  row(panel, label, &entry);
}

fn spin_row(
  ctx: &Ctx,
  panel: &gtk::Box,
  id: u64,
  idx: usize,
  label: &str,
  value: f64,
  min: f64,
  max: f64,
  step: f64,
  digits: u32,
  editable: bool,
) {
  let spin = gtk::SpinButton::with_range(min, max, step);
  spin.set_digits(digits);
  spin.set_numeric(true);
  spin.set_hexpand(true);
  spin.set_value(value);
  spin.set_sensitive(editable);
  block_spin_wheel(&spin);
  let c = ctx.clone();
  spin.connect_value_changed(move |s| {
    c.state.borrow_mut().set_node_number(id, idx, s.value());
    c.refresh();
  });
  row(panel, label, &spin);
}

fn bool_row(ctx: &Ctx, panel: &gtk::Box, id: u64, idx: usize, label: &str, value: bool, editable: bool) {
  let check = gtk::CheckButton::new();
  check.set_active(value);
  check.set_sensitive(editable);
  let c = ctx.clone();
  check.connect_toggled(move |b| {
    c.state.borrow_mut().set_node_bool(id, idx, b.is_active());
    c.refresh();
  });
  row(panel, label, &check);
}

fn combo_row(
  ctx: &Ctx,
  panel: &gtk::Box,
  id: u64,
  idx: usize,
  label: &str,
  labels: &[&str],
  values: &[&str],
  current: &str,
  editable: bool,
) {
  let selected = values.iter().position(|value| *value == current).unwrap_or(0) as u32;
  let dd = gtk::DropDown::from_strings(labels);
  dd.set_selected(selected);
  dd.set_sensitive(editable);
  let c = ctx.clone();
  let values = values.iter().map(|value| value.to_string()).collect::<Vec<_>>();
  dd.connect_selected_notify(move |d| {
    if let Some(value) = values.get(d.selected() as usize) {
      c.state.borrow_mut().set_node_string(id, idx, value);
      c.refresh();
    }
  });
  row(panel, label, &dd);
}

fn scalar_type_row(ctx: &Ctx, panel: &gtk::Box, id: u64, idx: usize, current: &str, editable: bool) {
  combo_row(ctx, panel, id, idx, "Scalar type", &SCALAR_LABELS, &SCALAR_VALUES, current, editable);
}

fn address_literal_row(ctx: &Ctx, panel: &gtk::Box, id: u64, idx: usize, value: u64, editable: bool) {
  let entry = gtk::Entry::new();
  entry.set_text(&format!("0x{value:X}"));
  entry.set_placeholder_text(Some("0x0"));
  entry.set_sensitive(editable);
  let c = ctx.clone();
  entry.connect_changed(move |e| {
    let text = e.text();
    let value = if text.trim().is_empty() {
      Some(0)
    } else {
      black_box::script_address::parse_plain(&text).ok()
    };
    if let Some(value) = value {
      c.state.borrow_mut().set_node_number(id, idx, value as f64);
      c.refresh();
    }
  });
  row(panel, "Literal address", &entry);
}

fn route_editor(ctx: &Ctx, panel: &gtk::Box, node: &Node, editable: bool) {
  hint(panel, "Each step adds an offset and optionally dereferences a pointer. The same route prefix can feed any number of field reads.");
  let id = node.id;
  let count = node.params.numbers.len();
  for i in 0..count {
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let label = gtk::Label::new(Some(&format!("Step {}", i + 1)));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    top.append(&label);
    let remove = gtk::Button::from_icon_name("list-remove-symbolic");
    remove.add_css_class("flat");
    remove.set_tooltip_text(Some("Remove this route step"));
    remove.set_sensitive(editable && count > 1);
    let c = ctx.clone();
    remove.connect_clicked(move |_| {
      if !c.state.borrow_mut().remove_route_step(id, i) {
        return;
      }
      c.refresh();
      let c = c.clone();
      gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
    });
    top.append(&remove);
    panel.append(&top);
    let offset = node.params.number(i, 0.0);
    spin_row(ctx, panel, id, i, "Offset", offset, -1_000_000_000.0, 1_000_000_000.0, 1.0, 0, editable);
    bool_row(ctx, panel, id, i, "Follow pointer", node.params.bool(i, false), editable);
  }
  let add = gtk::Button::with_label("Add route step");
  add.set_sensitive(editable);
  let c = ctx.clone();
  add.connect_clicked(move |_| {
    c.state.borrow_mut().add_route_step(id);
    c.refresh();
    let c = c.clone();
    gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
  });
  panel.append(&add);
}

fn entity_editor(ctx: &Ctx, panel: &gtk::Box, node: &Node, editable: bool) {
  let id = node.id;
  combo_row(
    ctx,
    panel,
    id,
    0,
    "Layout",
    &["Pointer array", "Inline array", "Linked list"],
    &["pointer", "inline", "linked"],
    node.params.string(0),
    editable,
  );
  spin_row(ctx, panel, id, 0, "First / next offset", node.params.number(0, 0.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
  spin_row(ctx, panel, id, 1, "Array stride", node.params.number(1, 8.0), 1.0, 1_000_000.0, 1.0, 0, editable);
  combo_row(
    ctx,
    panel,
    id,
    1,
    "Limit source",
    &["Literal", "Input port", "Address", "First base + offset"],
    &["literal", "input", "address", "base"],
    node.params.string(1),
    editable,
  );
  spin_row(ctx, panel, id, 2, "Literal limit", node.params.number(2, 64.0), 0.0, 4096.0, 1.0, 0, editable);
  combo_row(ctx, panel, id, 2, "Limit scalar type", &SCALAR_LABELS, &SCALAR_VALUES, node.params.string(2), editable);
  text_row(ctx, panel, id, 3, "Limit address", node.params.string(3), "module+0x10 or symbol+0x8", editable);
  spin_row(ctx, panel, id, 4, "Limit offset", node.params.number(4, 0.0), -1_000_000.0, 1_000_000.0, 1.0, 0, editable);
  spin_row(ctx, panel, id, 3, "Hard cap", node.params.number(3, 256.0), 1.0, 4096.0, 1.0, 0, editable);
  hint(panel, "The Address node wired into Base lists the entities. Pointer and inline arrays walk first offset + stride; linked lists read the next pointer at the first/next offset. One shared iteration feeds every field branch below.");
}

fn camera_editor(ctx: &Ctx, panel: &gtk::Box, node: &Node, editable: bool) {
  let id = node.id;
  combo_row(
    ctx,
    panel,
    id,
    0,
    "Source",
    &["Memory", "Constant"],
    &["memory", "constant"],
    node.params.string(0),
    editable,
  );
  scalar_type_row(ctx, panel, id, 1, node.params.string(1), editable);
  combo_row(ctx, panel, id, 2, "Layout", &["Row major", "Column major"], &["row", "column"], node.params.string(2), editable);
  spin_row(ctx, panel, id, 16, "Major stride (0 = tight)", node.params.number(16, 0.0), 0.0, 4096.0, 1.0, 0, editable);
  bool_row(ctx, panel, id, 0, "Transpose after loading", node.params.bool(0, false), editable);
  text_row(ctx, panel, id, 3, "Address expression", node.params.string(3), "0x1234, module+0x20, symbol+0x8", editable);
  address_literal_row(ctx, panel, id, 17, node.params.number(17, 0.0) as u64, editable);
  hint(panel, "A connected Address port wins. Otherwise the expression is resolved first, then the literal address. Stride is the byte gap between rows (row major) or columns (column major). Source = Constant uses the grid below.");
  matrix_grid(ctx, panel, node, editable);
}

fn matrix_grid(ctx: &Ctx, panel: &gtk::Box, node: &Node, editable: bool) {
  let grid = gtk::Grid::new();
  grid.set_column_spacing(6);
  grid.set_row_spacing(4);
  for row in 0..4 {
    for col in 0..4 {
      let idx = row * 4 + col;
      let label = gtk::Label::new(Some(&format!("m{row}{col}")));
      label.set_xalign(0.0);
      grid.attach(&label, col as i32 * 2, row as i32, 1, 1);
      let spin = gtk::SpinButton::with_range(-1_000_000_000.0, 1_000_000_000.0, 0.001);
      spin.set_digits(6);
      spin.set_numeric(true);
      spin.set_hexpand(true);
      spin.set_value(node.params.number(idx, if idx % 5 == 0 { 1.0 } else { 0.0 }));
      spin.set_sensitive(editable);
      block_spin_wheel(&spin);
      let c = ctx.clone();
      let id = node.id;
      spin.connect_value_changed(move |s| {
        c.state.borrow_mut().set_node_number(id, idx, s.value());
        c.refresh();
      });
      grid.attach(&spin, col as i32 * 2 + 1, row as i32, 1, 1);
    }
  }
  panel.append(&grid);
}

fn multi_panel(ctx: &Ctx, panel: &gtk::Box, count: usize) {
  heading(panel, &format!("{count} nodes selected"));
  let layers = {
    let s = ctx.state.borrow();
    s.selected_nodes.iter().filter_map(|id| s.node_layer(*id)).collect::<std::collections::HashSet<_>>().len()
  };
  if layers == 1 {
    dim(panel, "All in one layer");
  } else {
    dim(panel, &format!("Across {layers} layers"));
  }
  move_picker(ctx, panel, None);
  let delete = gtk::Button::with_label("Delete selected nodes");
  delete.add_css_class("destructive-action");
  let c = ctx.clone();
  delete.connect_clicked(move |_| {
    let c = c.clone();
    gtk::glib::idle_add_local_once(move || c.delete_selected());
  });
  panel.append(&delete);
  hint(panel, "Ctrl+click a node to add or remove it from the selection.");
}

fn move_picker(ctx: &Ctx, panel: &gtk::Box, current: Option<u64>) {
  let (names, ids) = {
    let s = ctx.state.borrow();
    (
      s.layers.iter().map(|l| l.name.clone()).collect::<Vec<_>>(),
      s.layers.iter().map(|l| l.id).collect::<Vec<_>>(),
    )
  };
  if names.is_empty() {
    return;
  }
  let placeholder = current.is_none();
  let mut labels: Vec<&str> = Vec::with_capacity(names.len() + usize::from(placeholder));
  if placeholder {
    labels.push("Move to…");
  }
  labels.extend(names.iter().map(|n| n.as_str()));
  let dd = gtk::DropDown::from_strings(&labels);
  let index = match current.and_then(|id| ids.iter().position(|x| *x == id)) {
    Some(i) => i as u32 + placeholder as u32,
    None => 0,
  };
  dd.set_selected(index);
  let c = ctx.clone();
  dd.connect_selected_notify(move |d| {
    let pick = d.selected() as usize;
    let layer = if placeholder {
      pick.checked_sub(1).and_then(|i| ids.get(i).copied())
    } else {
      ids.get(pick).copied()
    };
    let Some(layer) = layer else { return };
    let moved = c.state.borrow_mut().move_selected_to_layer(layer);
    if moved > 0 {
      c.refresh();
      let c = c.clone();
      gtk::glib::idle_add_local_once(move || c.rebuild_inspector());
    } else if !c.state.borrow().is_layer_editable(layer) {
      c.status_message("Unlock the target layer before moving nodes into it");
    }
  });
  row(panel, "Move selection to", &dd);
}

fn shape_panel(ctx: &Ctx, panel: &gtk::Box, selected: Option<usize>) {
  heading(panel, "Freehand");
  let (count, color, width, shape) = {
    let s = ctx.state.borrow();
    let shape = selected.and_then(|i| s.doc.shapes.get(i).cloned());
    (s.doc.shapes.len(), s.color, s.width, shape)
  };
  dim(panel, &format!("{count} shapes in the document"));
  panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  match (selected, shape) {
    (Some(idx), Some(shape)) => {
      dim(panel, &format!("Shape {idx} · {}", shape_kind_name(shape.kind)));
      dim(panel, &format!("{} points", shape.point_count));

      let dialog = gtk::ColorDialog::builder().with_alpha(true).build();
      let colour = gtk::ColorDialogButton::new(Some(dialog));
      colour.set_rgba(&u32_to_rgba(shape.color));
      let c = ctx.clone();
      colour.connect_rgba_notify(move |b| {
        c.state.borrow_mut().set_shape_color(idx, rgba_to_u32(&b.rgba()));
        c.refresh();
      });
      row(panel, "Colour", &colour);

      let stroke = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 48.0, 1.0);
      stroke.set_value(shape.width.max(1.0) as f64);
      let c = ctx.clone();
      stroke.connect_value_changed(move |s| {
        c.state.borrow_mut().set_shape_width(idx, s.value() as f32);
        c.refresh();
      });
      row(panel, "Width", &stroke);

      let delete = gtk::Button::with_label("Delete shape");
      delete.add_css_class("destructive-action");
      let c = ctx.clone();
      delete.connect_clicked(move |_| {
        c.state.borrow_mut().selected = Some(idx);
        c.delete_selected();
        let c = c.clone();
        gtk::glib::idle_add_local_once(move || {
          c.rebuild_inspector();
          c.refresh();
        });
      });
      panel.append(&delete);
    }
    _ => {
      hint(panel, "Drag on the canvas to draw with the selected tool. Pick a tool on the left.");
      dim(panel, &format!("Current tool colour: #{:08X}", color));
      dim(panel, &format!("Current stroke width: {width:.0}px"));
    }
  }
}

fn row(panel: &gtk::Box, label: &str, widget: &impl IsA<gtk::Widget>) {
  let box_ = gtk::Box::new(gtk::Orientation::Vertical, 2);
  let l = gtk::Label::new(Some(label));
  l.set_xalign(0.0);
  l.add_css_class("dim-label");
  box_.append(&l);
  box_.append(widget);
  panel.append(&box_);
}

fn heading(panel: &gtk::Box, text: &str) {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l.set_wrap(true);
  l.add_css_class("title-4");
  panel.append(&l);
}

fn dim(panel: &gtk::Box, text: &str) {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l.set_wrap(true);
  l.add_css_class("dim-label");
  panel.append(&l);
}

fn hint(panel: &gtk::Box, text: &str) {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l.set_wrap(true);
  panel.append(&l);
}

fn port_type_name(ty: PortType) -> &'static str {
  match ty {
    PortType::Any => "Any",
    PortType::Float => "Float",
    PortType::Int => "Int",
    PortType::Bool => "Bool",
    PortType::Color => "Colour",
    PortType::Vec2 => "Vec2",
    PortType::Vec3 => "Vec3",
    PortType::Address => "Address",
    PortType::Series => "Series",
    PortType::Matrix => "Matrix",
    PortType::Viewport => "Viewport",
    PortType::Shape => "Shape",
    PortType::Text => "Text",
  }
}
