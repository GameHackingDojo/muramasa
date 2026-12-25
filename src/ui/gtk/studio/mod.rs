use crate::AppState;
use crate::ui::gtk::overlay;
use gtk::prelude::*;
use gtk4 as gtk;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use black_box::studio::graph::shape_kind_name;
use black_box::studio::{Page, StudioState};

mod freehand_canvas;
mod graph_canvas;
mod inspector;
mod layout;
mod live;
mod paint;
mod preview_canvas;
mod sidebar;

#[derive(Clone)]
pub(crate) struct Ctx {
  pub state: Rc<RefCell<StudioState>>,
  pub aps: Arc<RwLock<AppState>>,
  pub status: gtk::glib::WeakRef<gtk::Label>,
  pub hint: gtk::glib::WeakRef<gtk::Label>,
  pub output: gtk::glib::WeakRef<gtk::ListBox>,
  pub layers: gtk::glib::WeakRef<gtk::ListBox>,
  pub layers_frame: gtk::glib::WeakRef<gtk::Frame>,
  pub layer_guard: Rc<Cell<bool>>,
  pub inspector: gtk::glib::WeakRef<gtk::Box>,
  pub graph: gtk::glib::WeakRef<gtk::DrawingArea>,
  pub freehand: gtk::glib::WeakRef<gtk::DrawingArea>,
  pub preview: gtk::glib::WeakRef<gtk::DrawingArea>,
  pub stack: gtk::glib::WeakRef<gtk::Stack>,
  /// The header bar's show-in-target switch, kept in step with the config so a
  /// hotkey press and a click cannot leave it showing the other one's state.
  pub show_in_target: gtk::glib::WeakRef<gtk::Switch>,
  pub actions: gtk::glib::WeakRef<gtk::gio::SimpleActionGroup>,
}

impl Ctx {
  pub fn refresh_layers(&self) {
    let Some(list) = self.layers.upgrade() else { return };
    self.layer_guard.set(true);
    while let Some(child) = list.first_child() {
      list.remove(&child);
    }
    let (layers, active, isolated) = {
      let s = self.state.borrow();
      (s.layers.clone(), s.active_layer, s.isolated_layer)
    };
    for layer in &layers {
      let id = layer.id;
      let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
      row.set_margin_top(1);
      row.set_margin_bottom(1);
      row.set_margin_start(4);
      row.set_margin_end(4);
      row.set_valign(gtk::Align::Center);

      let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
      let swatch = gtk::ColorDialogButton::new(Some(dialog));
      swatch.set_rgba(&u32_to_rgba(layer.color | 0xFF00_0000));
      swatch.set_size_request(20, 20);
      swatch.set_valign(gtk::Align::Center);
      swatch.set_tooltip_text(Some("Layer colour"));
      swatch.add_css_class("flat");
      swatch.set_sensitive(!layer.locked);
      let c = self.clone();
      swatch.connect_rgba_notify(move |b| {
        if !c.state.borrow_mut().set_layer_color(id, rgba_to_u32(&b.rgba())) {
          c.status_message("Layer is locked");
          return;
        }
        refresh_soon(&c);
      });
      row.append(&swatch);

      let label = gtk::Label::new(Some(&layer.name));
      label.set_xalign(0.0);
      label.set_hexpand(true);
      label.set_ellipsize(gtk::pango::EllipsizeMode::End);
      if layer.locked || layer.hidden || !layer.enabled {
        label.add_css_class("dim-label");
      }
      row.append(&label);

      let c = self.clone();
      let isolate = icon_toggle("zoom-fit-best-symbolic", "Show only this layer", isolated == Some(id));
      isolate.connect_toggled(move |b| {
        if !b.is_active() && c.state.borrow().isolated_layer != Some(id) {
          return;
        }
        c.state.borrow_mut().toggle_isolate(id);
        refresh_soon(&c);
      });
      row.append(&isolate);

      let c = self.clone();
      let eye_icon = if layer.hidden { "view-conceal-symbolic" } else { "view-reveal-symbolic" };
      let eye = icon_toggle(eye_icon, "Hide this layer in the editor", layer.hidden);
      eye.connect_toggled(move |b| {
        c.state.borrow_mut().set_layer_hidden(id, b.is_active());
        refresh_soon(&c);
      });
      row.append(&eye);

      let c = self.clone();
      let power_icon = if layer.enabled { "media-playback-start-symbolic" } else { "media-playback-pause-symbolic" };
      let power = icon_toggle(power_icon, "Enable the layer's effect in the target", !layer.enabled);
      power.connect_toggled(move |b| {
        c.state.borrow_mut().set_layer_enabled(id, !b.is_active());
        refresh_soon(&c);
      });
      row.append(&power);

      let c = self.clone();
      let lock_icon = if layer.locked { "changes-prevent-symbolic" } else { "changes-allow-symbolic" };
      let lock = icon_toggle(lock_icon, "Lock the layer against edits", layer.locked);
      lock.connect_toggled(move |b| {
        c.state.borrow_mut().set_layer_locked(id, b.is_active());
        refresh_soon(&c);
      });
      row.append(&lock);

      let del = gtk::Button::from_icon_name("user-trash-symbolic");
      del.add_css_class("flat");
      del.set_valign(gtk::Align::Center);
      del.set_size_request(20, 20);
      del.set_tooltip_text(Some("Delete this layer and its nodes"));
      del.set_sensitive(!layer.locked);
      let c = self.clone();
      del.connect_clicked(move |_| {
        if !c.state.borrow_mut().remove_layer(id) {
          c.status_message("Unlock the layer before deleting it");
          return;
        }
        refresh_soon(&c);
      });
      row.append(&del);

      let item = gtk::ListBoxRow::new();
      item.set_widget_name(&id.to_string());
      item.set_child(Some(&row));
      item.set_height_request(24);
      item.set_tooltip_text(Some(&format!("{} — double-click to select its nodes", layer.name)));
      list.append(&item);
      if active == Some(id) {
        list.select_row(Some(&item));
      }
    }
    self.layer_guard.set(false);
  }

  pub fn live_refresh(&self) {
    if self.aps.read().d.is_none() {
      return;
    }
    let shapes = {
      let mut s = self.state.borrow_mut();
      s.refresh();
      s.output_shapes().to_vec()
    };
    overlay::push_studio(&self.aps, Some(&shapes));
    if let Some(area) = self.preview.upgrade() {
      area.queue_draw();
    }
  }

  pub fn refresh(&self) {
    let (nodes, links, shapes, errors, truncated, can_undo, can_redo, has_content, selected, active, isolated) = {
      let s = self.state.borrow();
      (
        s.node_count(),
        s.link_count(),
        s.output_shapes().len(),
        s.compiled().errors.len(),
        s.compiled().truncated,
        s.can_undo(),
        s.can_redo(),
        s.has_content(),
        s.selected_nodes.len(),
        s.active_layer.and_then(|id| s.layer(id)).map(|l| l.name.clone()),
        s.isolated_layer,
      )
    };
    if let Some(label) = self.status.upgrade() {
      let mut text = format!("{nodes} nodes · {links} links · {shapes} shapes");
      if let Some(name) = active {
        text.push_str(&format!(" · layer {name}"));
      }
      if isolated.is_some() {
        text.push_str(" · isolated");
      }
      if selected > 0 {
        text.push_str(&format!(" · {selected} selected"));
      }
      if truncated {
        text.push_str(" · truncated to the ABI shape limit");
      }
      if errors > 0 {
        text.push_str(&format!(" · {errors} error(s)"));
      }
      label.set_text(&text);
    }
    if let Some(hint) = self.hint.upgrade() {
      let on = self.aps.read().set.studio_show_in_target;
      if on {
        hint.set_text("Inject the graphics module to see drawings in the target.");
      } else {
        hint.set_text("Turn On to draw this document in the target.");
      }
    }
    if let Some(actions) = self.actions.upgrade() {
      if let Some(a) = actions.lookup_action("undo").and_downcast::<gtk::gio::SimpleAction>() {
        a.set_enabled(can_undo);
      }
      if let Some(a) = actions.lookup_action("redo").and_downcast::<gtk::gio::SimpleAction>() {
        a.set_enabled(can_redo);
      }
      if let Some(a) = actions.lookup_action("save").and_downcast::<gtk::gio::SimpleAction>() {
        a.set_enabled(has_content);
      }
    }
    if let Some(frame) = self.layers_frame.upgrade() {
      frame.set_visible(self.state.borrow().page == Page::Graph);
    }
    if let Some(list) = self.output.upgrade() {
      while let Some(child) = list.first_child() {
        list.remove(&child);
      }
      let s = self.state.borrow();
      for (i, shape) in s.output_shapes().iter().enumerate() {
        let p0 = shape.points.first().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
        let row = gtk::Label::new(Some(&format!(
          "{i}: {} ({:.0}, {:.0})",
          shape_kind_name(shape.kind),
          p0.0,
          p0.1
        )));
        row.set_xalign(0.0);
        row.add_css_class("dim-label");
        list.append(&row);
      }
    }
    self.queue_draw();
    if let Some(switch) = self.show_in_target.upgrade() {
      let on = self.aps.read().set.studio_show_in_target;
      if switch.is_active() != on {
        switch.set_active(on);
      }
    }
    // Published through the overlay module's single owner, which also applies the
    // user's show-in-target gate -- the studio does not keep a second copy of it.
    let shapes: Vec<black_box::studio::OverlayShape> = self.state.borrow().output_shapes().to_vec();
    overlay::push_studio(&self.aps, Some(&shapes));
  }

  pub fn queue_draw(&self) {
    if let Some(area) = self.graph.upgrade() {
      area.queue_draw();
    }
    if let Some(area) = self.freehand.upgrade() {
      area.queue_draw();
    }
    if let Some(area) = self.preview.upgrade() {
      area.queue_draw();
    }
  }

  pub fn select_node(&self, id: Option<black_box::studio::graph::NodeId>) {
    self.state.borrow_mut().select_only(id);
    self.rebuild_inspector();
    self.queue_draw();
  }

  pub fn rebuild_inspector(&self) {
    inspector::rebuild(self);
  }

  pub fn add_node_from_palette(&self, kind: &str) {
    let center = self
      .graph
      .upgrade()
      .map(|area| (area.width() as f64 * 0.5, area.height() as f64 * 0.5))
      .unwrap_or((420.0, 300.0));
    let pos = {
      let s = self.state.borrow();
      layout::to_graph(center, s.graph.pan, s.graph.zoom)
    };
    self.add_node_at(kind, [pos[0] - 60.0, pos[1] - 30.0]);
  }

  pub fn add_node_at(&self, kind: &str, pos: [f32; 2]) -> bool {
    let added = self.state.borrow_mut().add_node(kind, pos);
    let Some(id) = added else {
      self.status_message("Unlock the active layer before adding nodes");
      return false;
    };
    self.rebuild_inspector();
    self.refresh();
    let hidden = {
      let s = self.state.borrow();
      s.node_layer(id).is_some_and(|layer| !s.layer_visible(layer))
    };
    if hidden {
      self.status_message("Node added to a hidden layer — show it in the Layers panel");
    }
    true
  }

  fn fit_bounds(&self, bounds: Option<[f32; 4]>) {
    let Some(area) = self.graph.upgrade() else { return };
    let (w, h) = (area.width() as f64, area.height() as f64);
    if w < 1.0 || h < 1.0 {
      return;
    }
    let fitted = layout::fit(bounds, w, h);
    if let Some((pan, zoom)) = fitted {
      let mut s = self.state.borrow_mut();
      s.graph.pan = pan;
      s.graph.zoom = zoom;
      drop(s);
      self.queue_draw();
    } else if self.state.borrow().graph.nodes.is_empty() {
      self.status_message("Add nodes before fitting the view");
    } else {
      self.status_message("Every layer is hidden: show one to fit the view");
    }
  }

  pub fn fit_graph(&self) {
    let bounds = self.state.borrow().visible_bounds();
    self.fit_bounds(bounds);
  }

  pub fn fit_layer(&self, layer_id: u64) {
    let bounds = {
      let s = self.state.borrow();
      let mut nodes = s.graph.nodes.iter().filter(|node| node.layer_id == layer_id);
      let Some(first) = nodes.next() else { return };
      let mut bounds = [first.pos[0], first.pos[1], first.pos[0], first.pos[1]];
      for node in nodes {
        bounds[0] = bounds[0].min(node.pos[0]);
        bounds[1] = bounds[1].min(node.pos[1]);
        bounds[2] = bounds[2].max(node.pos[0]);
        bounds[3] = bounds[3].max(node.pos[1]);
      }
      Some(bounds)
    };
    self.fit_bounds(bounds);
  }

  pub fn delete_selected(&self) {
    let page = self.state.borrow().page;
    match page {
      Page::Graph => {
        let before = self.state.borrow().selected_nodes.len();
        self.state.borrow_mut().remove_selected_nodes();
        let removed = self.state.borrow().selected_nodes.len() != before;
        if removed {
          self.select_node(None);
        } else if before > 0 {
          self.status_message("Nothing deleted: the selected nodes are in a locked layer");
        }
      }
      Page::Freehand => {
        self.state.borrow_mut().remove_selected_shape();
        self.rebuild_inspector();
      }
    }
    self.refresh();
  }

  pub fn clear_page(&self) {
    let page = self.state.borrow().page;
    match page {
      Page::Graph => self.state.borrow_mut().clear_graph(),
      Page::Freehand => self.state.borrow_mut().clear_shapes(),
    }
    self.select_node(None);
    self.refresh();
  }

  pub fn set_page(&self, page: Page) {
    self.state.borrow_mut().apply(black_box::studio::StudioOp::SetPage(page));
    if let Some(stack) = self.stack.upgrade() {
      let name = match page {
        Page::Graph => "graph",
        Page::Freehand => "freehand",
      };
      stack.set_visible_child_name(name);
    }
    self.rebuild_inspector();
    self.refresh();
  }
}

thread_local! {
  /// The studio's one document.
  ///
  /// Thread-local because `StudioState` is driven from GTK callbacks and handed
  /// to the canvases by `Rc`; a `static` would need a lock for no gain.  One
  /// owner rather than one per window: reopening Studio, or opening a second
  /// window, must show and publish the document the user already built instead
  /// of resetting it to the demo and overwriting what the target is drawing.
  static STUDIO_DOC: Rc<RefCell<StudioState>> = Rc::new(RefCell::new(StudioState::demo()));
}

thread_local! {
  static LIVE_TIMER: RefCell<Option<gtk::glib::SourceId>> = const { RefCell::new(None) };
}

fn document() -> Rc<RefCell<StudioState>> {
  STUDIO_DOC.with(Rc::clone)
}

pub fn studio_win(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::DrawingStudio) { return; }

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mwin)
    .modal(false)
    .resizable(true)
    .title("Studio")
    .default_width(1280)
    .default_height(820)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::DrawingStudio, &win);

  let state = document();

  let graph_canvas = gtk::DrawingArea::new();
  graph_canvas.set_hexpand(true);
  graph_canvas.set_vexpand(true);
  graph_canvas.set_focusable(true);
  graph_canvas.set_tooltip_text(Some(
    "Drag to pan · scroll to zoom · Ctrl+click to add to the selection · Alt+drag to move the active layer · F fits · Delete removes",
  ));
  graph_canvas.set_cursor_from_name(Some("default"));

  let freehand_canvas = gtk::DrawingArea::new();
  freehand_canvas.set_hexpand(true);
  freehand_canvas.set_vexpand(true);
  freehand_canvas.set_focusable(true);
  freehand_canvas.set_cursor_from_name(Some("crosshair"));

  let preview_canvas = gtk::DrawingArea::new();
  preview_canvas.set_hexpand(true);
  preview_canvas.set_vexpand(true);

  let stack = gtk::Stack::new();
  stack.set_transition_type(gtk::StackTransitionType::Crossfade);
  stack.add_titled(&graph_canvas, Some("graph"), Page::Graph.label());
  stack.add_titled(&preview_canvas, Some("preview"), "Preview");
  stack.add_titled(&freehand_canvas, Some("freehand"), Page::Freehand.label());
  stack.set_hexpand(true);
  stack.set_vexpand(true);

  let inspector = gtk::Box::new(gtk::Orientation::Vertical, 8);
  inspector.set_margin_top(10);
  inspector.set_margin_bottom(10);
  inspector.set_margin_start(10);
  inspector.set_margin_end(10);
  let inspector_scroll = gtk::ScrolledWindow::builder()
    .hscrollbar_policy(gtk::PolicyType::Never)
    .vexpand(true)
    .child(&inspector)
    .build();
  inspector_scroll.set_width_request(300);

  let output = gtk::ListBox::new();
  output.set_selection_mode(gtk::SelectionMode::None);
  let output_scroll = gtk::ScrolledWindow::builder()
    .hscrollbar_policy(gtk::PolicyType::Never)
    .height_request(120)
    .child(&output)
    .build();
  let output_frame = gtk::Frame::new(Some("Output shapes"));
  output_frame.set_child(Some(&output_scroll));

  let status = gtk::Label::new(None);
  status.set_xalign(0.0);
  status.add_css_class("dim-label");
  status.set_margin_top(2);
  status.set_margin_bottom(0);
  status.set_margin_start(10);
  status.set_margin_end(10);

  let hint = gtk::Label::new(Some("Inject the graphics module to see drawings in the target."));

  hint.set_xalign(0.0);
  hint.add_css_class("dim-label");
  hint.set_margin_top(0);
  hint.set_margin_bottom(4);
  hint.set_margin_start(10);
  hint.set_margin_end(10);

  let show = gtk::Switch::new();

  let mut ctx = Ctx {
    state: state.clone(),
    aps: aps.clone(),
    status: status.downgrade(),
    hint: hint.downgrade(),
    output: output.downgrade(),
    layers: gtk::glib::WeakRef::default(),
    layers_frame: gtk::glib::WeakRef::default(),
    layer_guard: Rc::new(Cell::new(false)),
    inspector: inspector.downgrade(),
    graph: graph_canvas.downgrade(),
    freehand: freehand_canvas.downgrade(),
    preview: preview_canvas.downgrade(),
    stack: stack.downgrade(),
    show_in_target: show.downgrade(),
    actions: gtk::glib::WeakRef::default(),
  };

  {
    let mut s = ctx.state.borrow_mut();
    s.ctx.source = Some(Arc::new(live::StudioMemory::new(ctx.aps.clone())));
  }

  let layers_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
  layers_box.set_margin_top(4);
  layers_box.set_margin_bottom(4);
  layers_box.set_margin_start(6);
  layers_box.set_margin_end(6);
  let layers_list_widget = gtk::ListBox::new();
  layers_list_widget.set_selection_mode(gtk::SelectionMode::Single);
  layers_list_widget.set_activate_on_single_click(false);
  ctx.layers = layers_list_widget.downgrade();
  let layers_scroll = gtk::ScrolledWindow::builder()
    .hscrollbar_policy(gtk::PolicyType::Never)
    .vscrollbar_policy(gtk::PolicyType::Automatic)
    .propagate_natural_height(true)
    .min_content_height(56)
    .max_content_height(220)
    .child(&layers_list_widget)
    .build();
  let layers_ctrl = gtk::Box::new(gtk::Orientation::Horizontal, 2);
  let add_layer = gtk::Button::from_icon_name("list-add-symbolic");
  add_layer.add_css_class("flat");
  add_layer.set_tooltip_text(Some("Add a layer"));
  let add_preset = gtk::MenuButton::new();
  add_preset.set_icon_name("starred-symbolic");
  add_preset.add_css_class("flat");
  add_preset.set_tooltip_text(Some("Add a layer from a preset"));
  {
    let menu = gtk::gio::Menu::new();
    let actions = gtk::gio::SimpleActionGroup::new();
    for (id, label) in black_box::studio::presets::list_presets() {
      let action_name = format!("preset.{id}");
      menu.append(Some(label), Some(&action_name));
      let c = ctx.clone();
      let a = gtk::gio::SimpleAction::new(id, None);
      a.connect_activate(move |_, _| add_preset_layer(&c, label, id));
      actions.add_action(&a);
    }
    add_preset.insert_action_group("preset", Some(&actions));
    add_preset.set_menu_model(Some(&menu));
  }
  let layers_menu = gtk::MenuButton::new();
  layers_menu.set_icon_name("open-menu-symbolic");
  layers_menu.add_css_class("flat");
  layers_menu.set_tooltip_text(Some("Layer commands"));
  {
    let c = ctx.clone();
    add_layer.connect_clicked(move |_| {
      let name = next_layer_name(&c);
      add_named_layer(&c, &name);
    });
  }
  {
    let menu = gtk::gio::Menu::new();
    menu.append(Some("Hide all layers"), Some("layers.hide_all"));
    menu.append(Some("Show all layers"), Some("layers.show_all"));
    menu.append(Some("Disable all layers"), Some("layers.disable_all"));
    menu.append(Some("Enable all layers"), Some("layers.enable_all"));
    menu.append(Some("Unlock all layers"), Some("layers.unlock_all"));
    let ag = gtk::gio::SimpleActionGroup::new();
    let c = ctx.clone();
    let a = gtk::gio::SimpleAction::new("hide_all", None);
    a.connect_activate(move |_, _| {
      c.state.borrow_mut().set_all_hidden(true);
      c.refresh();
      c.refresh_layers();
      c.rebuild_inspector();
    });
    ag.add_action(&a);
    let c = ctx.clone();
    let a = gtk::gio::SimpleAction::new("show_all", None);
    a.connect_activate(move |_, _| {
      c.state.borrow_mut().set_all_hidden(false);
      c.refresh();
      c.refresh_layers();
      c.rebuild_inspector();
    });
    ag.add_action(&a);
    let c = ctx.clone();
    let a = gtk::gio::SimpleAction::new("disable_all", None);
    a.connect_activate(move |_, _| {
      c.state.borrow_mut().set_all_enabled(false);
      c.refresh();
      c.refresh_layers();
    });
    ag.add_action(&a);
    let c = ctx.clone();
    let a = gtk::gio::SimpleAction::new("enable_all", None);
    a.connect_activate(move |_, _| {
      c.state.borrow_mut().set_all_enabled(true);
      c.refresh();
      c.refresh_layers();
    });
    ag.add_action(&a);
    let c = ctx.clone();
    let a = gtk::gio::SimpleAction::new("unlock_all", None);
    a.connect_activate(move |_, _| {
      c.state.borrow_mut().unlock_all();
      c.refresh();
      c.refresh_layers();
      c.rebuild_inspector();
    });
    ag.add_action(&a);
    layers_menu.insert_action_group("layers", Some(&ag));
    layers_menu.set_menu_model(Some(&menu));
  }
  {
    let c = ctx.clone();
    layers_list_widget.connect_row_selected(move |_, row| {
      if c.layer_guard.get() {
        return;
      }
      let Some(row) = row else { return };
      let Ok(id) = row.widget_name().parse::<u64>() else { return };
      c.state.borrow_mut().set_active_layer(Some(id));
      c.rebuild_inspector();
      c.queue_draw();
    });
  }
  {
    let c = ctx.clone();
    layers_list_widget.connect_row_activated(move |_, row| {
      let Ok(id) = row.widget_name().parse::<u64>() else { return };
      {
        let mut s = c.state.borrow_mut();
        s.set_active_layer(Some(id));
        if s.layer_visible(id) {
          s.select_layer_nodes(id);
        } else {
          s.clear_selection();
        }
      }
      c.rebuild_inspector();
      c.queue_draw();
      let c = c.clone();
      gtk::glib::idle_add_local_once(move || c.refresh());
    });
  }
  layers_ctrl.append(&add_layer);
  layers_ctrl.append(&add_preset);
  layers_ctrl.append(&layers_menu);
  layers_box.append(&layers_scroll);
  layers_box.append(&layers_ctrl);
  let layers_frame = gtk::Frame::new(Some("Layers"));
  layers_frame.set_child(Some(&layers_box));
  ctx.layers_frame = layers_frame.downgrade();

  graph_canvas::attach(&graph_canvas, &ctx);
  freehand_canvas::attach(&freehand_canvas, &ctx);
  preview_canvas::attach(&preview_canvas, &ctx);

  show.set_active(ctx.aps.read().set.studio_show_in_target);
  show.set_valign(gtk::Align::Center);
  show.set_tooltip_text(Some("Draw this document in the target. Requires the graphics module to be injected."));
  {
    let c = ctx.clone();
    show.connect_active_notify(move |s| {
      let on = s.is_active();
      if c.aps.read().set.studio_show_in_target == on {
        return;
      }
      crate::ui::gtk::overlay::set_studio_show(&c.aps, on);
    });
  }

  let action_group = gtk::gio::SimpleActionGroup::new();
  let c = ctx.clone();
  let a_undo = gtk::gio::SimpleAction::new("undo", None);
  a_undo.set_enabled(false);
  a_undo.connect_activate(move |_, _| {
    c.state.borrow_mut().undo();
    c.refresh();
  });
  action_group.add_action(&a_undo);
  let c = ctx.clone();
  let a_redo = gtk::gio::SimpleAction::new("redo", None);
  a_redo.set_enabled(false);
  a_redo.connect_activate(move |_, _| {
    c.state.borrow_mut().redo();
    c.refresh();
  });
  action_group.add_action(&a_redo);
  let c = ctx.clone();
  let a_clear = gtk::gio::SimpleAction::new("clear", None);
  a_clear.connect_activate(move |_, _| c.clear_page());
  action_group.add_action(&a_clear);
  let c = ctx.clone();
  let a_del = gtk::gio::SimpleAction::new("delete", None);
  a_del.connect_activate(move |_, _| c.delete_selected());
  action_group.add_action(&a_del);
  let c = ctx.clone();
  let a_fit = gtk::gio::SimpleAction::new("fit", None);
  a_fit.connect_activate(move |_, _| c.fit_graph());
  action_group.add_action(&a_fit);
  let c = ctx.clone();
  let win_c = win.clone();
  let a_save = gtk::gio::SimpleAction::new("save", None);
  a_save.set_enabled(false);
  a_save.connect_activate(move |_, _| {
    let dialog = gtk::FileDialog::builder().title("Save node graph").initial_name("studio.json").build();
    let c = c.clone();
    let win_c = win_c.clone();
    dialog.save(Some(&win_c), None::<&gtk::gio::Cancellable>, move |res| {
      if let Ok(file) = res {
        if let Some(path) = file.path() {
          let failed = c.state.borrow().save_graph(&path).is_err();
          if failed {
            c.status_message("Could not write the graph file");
          } else {
            c.status_message(&format!("Saved {}", path.display()));
          }
          c.refresh();
        }
      }
    });
  });
  action_group.add_action(&a_save);
  let c = ctx.clone();
  let win_c = win.clone();
  let a_load = gtk::gio::SimpleAction::new("load", None);
  a_load.connect_activate(move |_, _| {
    let dialog = gtk::FileDialog::builder().title("Load node graph").build();
    let c = c.clone();
    let win_c = win_c.clone();
    dialog.open(Some(&win_c), None::<&gtk::gio::Cancellable>, move |res| {
      if let Ok(file) = res {
        if let Some(path) = file.path() {
          let loaded = c.state.borrow_mut().load_graph(&path).unwrap_or(false);
          c.select_node(None);
          c.refresh();
          c.refresh_layers();
          if !loaded {
            c.status_message("Could not parse the graph file");
          }
        }
      }
    });
  });
  action_group.add_action(&a_load);

  win.insert_action_group("studio", Some(&action_group));

  ctx.actions = action_group.downgrade();

  let page_switch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  page_switch.add_css_class("linked");
  let graph_page = page_button("view-grid-symbolic", "Node graph");
  let preview_page = page_button("image-x-generic-symbolic", "Preview");
  let freehand_page = page_button("document-edit-symbolic", "Freehand");
  preview_page.set_group(Some(&graph_page));
  freehand_page.set_group(Some(&graph_page));
  page_switch.append(&graph_page);
  page_switch.append(&preview_page);
  page_switch.append(&freehand_page);
  let pages = [("graph", graph_page.clone()), ("preview", preview_page.clone()), ("freehand", freehand_page.clone())];
  for (name, button) in &pages {
    let stack = stack.downgrade();
    let name = name.to_string();
    button.connect_toggled(move |b| {
      if b.is_active() {
        if let Some(stack) = stack.upgrade() {
          stack.set_visible_child_name(&name);
        }
      }
    });
  }
  let initial_page = if ctx.state.borrow().page == Page::Freehand { "freehand" } else { "graph" };
  stack.set_visible_child_name(initial_page);
  match initial_page {
    "freehand" => freehand_page.set_active(true),
    _ => graph_page.set_active(true),
  }

  let header = crate::ui::gtk::widgets::app_header_with_title(&page_switch);
  let header_start = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  header_start.append(&header_button("edit-undo-symbolic", "Undo", "studio.undo"));
  header_start.append(&header_button("edit-redo-symbolic", "Redo", "studio.redo"));
  header_start.append(&header_button("document-save-symbolic", "Save", "studio.save"));
  header_start.append(&header_button("document-open-symbolic", "Open", "studio.load"));
  header.pack_start(&header_start);
  let header_end = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  header_end.append(&header_button("zoom-fit-best-symbolic", "Fit", "studio.fit"));
  header_end.append(&header_button("edit-clear-symbolic", "Clear", "studio.clear"));
  header_end.append(&header_button("user-trash-symbolic", "Delete", "studio.delete"));
  header_end.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  header_end.append(&show);
  header.pack_end(&header_end);
  win.set_titlebar(Some(&header));

  let (sidebar, paned) = sidebar::build(&ctx);

  let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  body.set_vexpand(true);
  body.set_hexpand(true);

  let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
  side.set_hexpand(false);
  side.append(&layers_frame);
  side.append(&inspector_scroll);
  side.append(&output_frame);
  side.append(&status);
  side.append(&hint);

  body.append(&stack);
  body.append(&side);

  paned.set_end_child(Some(&body));
  win.set_child(Some(&paned));
  sidebar.show_page(initial_page);

  let c = ctx.clone();
  let sidebar_ui = sidebar.clone();
  stack.connect_visible_child_name_notify(move |s| {
    let name = s.visible_child_name();
    sidebar_ui.show_page(name.as_deref().unwrap_or("graph"));
    for (page_name, button) in &pages {
      button.set_active(name.as_deref() == Some(*page_name));
    }
    let page = match name.as_deref() {
      Some("freehand") => Page::Freehand,
      Some("preview") => return,
      _ => Page::Graph,
    };
    if c.state.borrow().page != page {
      c.set_page(page);
    }
  });

  ctx.refresh_layers();
  ctx.rebuild_inspector();
  ctx.refresh();
  start_live_timer(&ctx, &win);
  win.present();
}

fn start_live_timer(ctx: &Ctx, win: &gtk::ApplicationWindow) {
  use std::time::{Duration, Instant};
  let weak = win.downgrade();
  let c = ctx.clone();
  let last = Rc::new(Cell::new(Instant::now() - Duration::from_secs(1)));
  let source = gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
    if weak.upgrade().is_none() {
      LIVE_TIMER.with(|slot| *slot.borrow_mut() = None);
      return gtk::glib::ControlFlow::Break;
    }
    let rate = c.aps.read().set.refresh_rate;
    if rate > 0 && last.get().elapsed() >= Duration::from_millis(rate) {
      last.set(Instant::now());
      c.live_refresh();
    }
    gtk::glib::ControlFlow::Continue
  });
  LIVE_TIMER.with(|slot| {
    if let Some(old) = slot.borrow_mut().replace(source) {
      old.remove();
    }
  });
}

impl Ctx {
  pub fn status_message(&self, text: &str) {
    if let Some(label) = self.status.upgrade() {
      label.set_text(text);
    }
  }
}

fn refresh_soon(ctx: &Ctx) {
  let c = ctx.clone();
  gtk::glib::idle_add_local_once(move || {
    c.refresh();
    c.refresh_layers();
    c.rebuild_inspector();
  });
}

fn next_layer_name(ctx: &Ctx) -> String {
  let s = ctx.state.borrow();
  let mut n = s.layers.len() + 1;
  while s.layers.iter().any(|l| l.name == format!("Layer {n}")) {
    n += 1;
  }
  format!("Layer {n}")
}

fn add_named_layer(ctx: &Ctx, name: &str) {
  {
    let mut s = ctx.state.borrow_mut();
    let id = s.add_layer(name);
    s.set_active_layer(Some(id));
  }
  ctx.refresh();
  ctx.refresh_layers();
  ctx.rebuild_inspector();
}

fn add_preset_layer(ctx: &Ctx, name: &str, preset: &str) {
  let id = {
    let mut s = ctx.state.borrow_mut();
    let id = s.add_layer(name);
    s.set_active_layer(Some(id));
    black_box::studio::presets::apply_preset(&mut s, preset);
    layout::arrange_layer(&mut s, id);
    id
  };
  ctx.refresh();
  ctx.refresh_layers();
  ctx.rebuild_inspector();
  ctx.fit_layer(id);
}

fn header_button(icon: &str, tooltip: &str, action: &str) -> gtk::Button {
  let button = gtk::Button::new();
  button.set_icon_name(icon);
  button.add_css_class("flat");
  button.set_valign(gtk::Align::Center);
  button.set_tooltip_text(Some(tooltip));
  button.set_action_name(Some(action));
  button
}

fn page_button(icon: &str, tooltip: &str) -> gtk::ToggleButton {
  let button = gtk::ToggleButton::new();
  button.set_icon_name(icon);
  button.add_css_class("flat");
  button.set_valign(gtk::Align::Center);
  button.set_tooltip_text(Some(tooltip));
  button
}

fn icon_toggle(icon: &str, tooltip: &str, active: bool) -> gtk::ToggleButton {
  let button = gtk::ToggleButton::new();
  button.set_icon_name(icon);
  button.add_css_class("flat");
  button.set_valign(gtk::Align::Center);
  button.set_halign(gtk::Align::Center);
  button.set_size_request(20, 20);
  button.set_tooltip_text(Some(tooltip));
  button.set_active(active);
  button
}

pub(crate) fn rgba_to_u32(c: &gtk::gdk::RGBA) -> u32 {
  let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
  u32::from_le_bytes([to(c.red()), to(c.green()), to(c.blue()), to(c.alpha())])
}

pub(crate) fn u32_to_rgba(v: u32) -> gtk::gdk::RGBA {
  let [r, g, b, a] = v.to_le_bytes();
  gtk::gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0)
}