use std::collections::HashSet;

use crate::ui::gtk::widgets::dnd;
use gtk::cairo::Context;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::RefCell;
use std::rc::Rc;
use black_box::studio::graph::{Node, NodeId, PortId, PortType};
use black_box::studio::Layer;

use super::Ctx;
use super::layout::{self, HEADER_H, Hit, PORT_R};
use super::paint;

#[derive(Clone, Debug)]
enum Drag {
  None,
  Pan {
    start_pan: [f32; 2],
  },
  Move {
    nodes: Vec<(NodeId, [f32; 2])>,
  },
  Layer {
    nodes: Vec<(NodeId, [f32; 2])>,
  },
  Link {
    from: (NodeId, PortId),
    start: (f64, f64),
    cursor: [f32; 2],
  },
}

pub fn attach(area: &gtk::DrawingArea, ctx: &Ctx) {
  let drag = Rc::new(RefCell::new(Drag::None));
  let pointer = Rc::new(RefCell::new((0.0f64, 0.0f64)));

  {
    let c = ctx.clone();
    let d = drag.clone();
    area.set_draw_func(move |a, cr, w, h| draw(&c, a, cr, w, h, &d));
  }

  {
    let motion = gtk::EventControllerMotion::new();
    let p = pointer.clone();
    motion.connect_motion(move |_, x, y| {
      *p.borrow_mut() = (x, y);
    });
    area.add_controller(motion);
  }

  {
    let gesture = gtk::GestureDrag::new();
    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    let c = ctx.clone();
    let d = drag.clone();
    let p = pointer.clone();
    gesture.connect_drag_begin(move |g, x, y| {
      *p.borrow_mut() = (x, y);
      if let Some(area) = g.widget().and_downcast::<gtk::DrawingArea>() {
        area.grab_focus();
      }
      let mods = g.current_event_state();
      let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
      let alt = mods.contains(gtk::gdk::ModifierType::ALT_MASK);
      let next = {
        let mut s = c.state.borrow_mut();
        let pan = s.graph.pan;
        let zoom = s.graph.zoom;
        let visible: HashSet<NodeId> = s.visible_nodes().map(|n| n.id).collect();
        match layout::hit(&s.graph, (x, y), pan, zoom, |n| visible.contains(&n.id)) {
          Some(Hit::Port(id, port, true)) => {
            if s.is_node_editable(id) {
              s.select_only(Some(id));
              Drag::Link {
                from: (id, port),
                start: (x, y),
                cursor: layout::to_graph((x, y), pan, zoom),
              }
            } else {
              Drag::None
            }
          }
          Some(Hit::Node(id)) => {
            if ctrl {
              s.toggle_selected(id);
            } else if !s.is_selected(id) {
              s.select_only(Some(id));
            }
            let nodes: Vec<(NodeId, [f32; 2])> = s
              .selected_nodes
              .iter()
              .filter_map(|id| {
                if s.is_node_editable(*id) {
                  s.node(*id).map(|n| (*id, n.pos))
                } else {
                  None
                }
              })
              .collect();
            if nodes.is_empty() {
              Drag::None
            } else {
              Drag::Move { nodes }
            }
          }
          _ => {
            let layer = if alt {
              s.active_layer.filter(|id| s.is_layer_editable(*id) && s.layer_visible(*id))
            } else {
              None
            };
            match layer {
              Some(layer) => {
                let nodes = s.graph.nodes.iter().filter(|n| n.layer_id == layer).map(|n| (n.id, n.pos)).collect();
                Drag::Layer { nodes }
              }
              None => {
                if !ctrl {
                  s.clear_selection();
                }
                Drag::Pan { start_pan: pan }
              }
            }
          }
        }
      };
      *d.borrow_mut() = next;
      c.rebuild_inspector();
      c.queue_draw();
    });

    let c = ctx.clone();
    let d = drag.clone();
    gesture.connect_drag_update(move |_, dx, dy| {
      let current = d.borrow().clone();
      match current {
        Drag::Pan { start_pan, .. } => {
          c.state.borrow_mut().graph.pan = [start_pan[0] + dx as f32, start_pan[1] + dy as f32];
          c.queue_draw();
        }
        Drag::Move { nodes } => {
          let zoom = c.state.borrow().graph.zoom;
          let targets: Vec<(NodeId, [f32; 2])> = nodes
            .iter()
            .map(|(id, start)| (*id, [start[0] + dx as f32 / zoom, start[1] + dy as f32 / zoom]))
            .collect();
          c.state.borrow_mut().move_nodes(&targets);
          c.queue_draw();
        }
        Drag::Layer { nodes } => {
          let zoom = c.state.borrow().graph.zoom;
          let targets: Vec<(NodeId, [f32; 2])> = nodes
            .iter()
            .map(|(id, start)| (*id, [start[0] + dx as f32 / zoom, start[1] + dy as f32 / zoom]))
            .collect();
          c.state.borrow_mut().move_nodes(&targets);
          c.queue_draw();
        }
        Drag::Link { from, start, .. } => {
          let (pan, zoom) = {
            let s = c.state.borrow();
            (s.graph.pan, s.graph.zoom)
          };
          *d.borrow_mut() = Drag::Link {
            from,
            start,
            cursor: layout::to_graph((start.0 + dx, start.1 + dy), pan, zoom),
          };
          c.queue_draw();
        }
        Drag::None => {}
      }
    });

    let c = ctx.clone();
    let d = drag.clone();
    gesture.connect_drag_end(move |_, ox, oy| {
      let d = std::mem::replace(&mut *d.borrow_mut(), Drag::None);
      if let Drag::Link { from, start, .. } = d {
        let target = {
          let s = c.state.borrow();
          let visible: HashSet<NodeId> = s.visible_nodes().map(|n| n.id).collect();
          layout::hit_input(&s.graph, (start.0 + ox, start.1 + oy), s.graph.pan, s.graph.zoom, |n| {
            visible.contains(&n.id)
          })
        };
        if let Some((node, port)) = target {
          let ok = c.state.borrow_mut().connect(from, (node, port));
          if !ok {
            c.status_message("Ports must belong to the same unlocked layer");
          }
          c.refresh();
          c.rebuild_inspector();
        } else {
          c.queue_draw();
        }
      } else {
        c.queue_draw();
      }
    });
    area.add_controller(gesture);
  }

  {
    let target = gtk::DropTarget::new(gtk::glib::Type::STRING, gtk::gdk::DragAction::COPY);
    let c = ctx.clone();
    target.connect_drop(move |_, value, x, y| {
      let Some(payload) = dnd::payload(value) else { return false };
      let Some(kind) = payload.strip_prefix(super::sidebar::NODE_DRAG_PREFIX) else { return false };
      let pos = {
        let s = c.state.borrow();
        layout::to_graph((x, y), s.graph.pan, s.graph.zoom)
      };
      c.add_node_at(kind, pos)
    });
    area.add_controller(target);
  }

  {
    let key = gtk::EventControllerKey::new();
    let c = ctx.clone();
    key.connect_key_pressed(move |_, key, _, _| match key {
      gtk::gdk::Key::Delete | gtk::gdk::Key::BackSpace => {
        c.delete_selected();
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::f | gtk::gdk::Key::F => {
        c.fit_graph();
        gtk::glib::Propagation::Stop
      }
      _ => gtk::glib::Propagation::Proceed,
    });
    area.add_controller(key);
  }

  {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let c = ctx.clone();
    let p = pointer.clone();
    scroll.connect_scroll(move |_, _dx, dy| {
      let (mx, my) = *p.borrow();
      {
        let mut s = c.state.borrow_mut();
        let old = s.graph.zoom;
        let factor = if dy < 0.0 { 1.12 } else { 0.89 };
        let new = (old * factor).clamp(0.3, 2.5);
        let gx = (mx - s.graph.pan[0] as f64) / old as f64;
        let gy = (my - s.graph.pan[1] as f64) / old as f64;
        s.graph.zoom = new;
        s.graph.pan = [(mx - gx * new as f64) as f32, (my - gy * new as f64) as f32];
      }
      c.queue_draw();
      gtk::glib::Propagation::Stop
    });
    area.add_controller(scroll);
  }
}

fn draw(ctx: &Ctx, _area: &gtk::DrawingArea, cr: &Context, w: i32, h: i32, drag: &Rc<RefCell<Drag>>) {
  let _ = cr.set_source_rgba(0.07, 0.08, 0.10, 1.0);
  let _ = cr.paint();

  let s = ctx.state.borrow();
  let pan = s.graph.pan;
  let zoom = s.graph.zoom;

  draw_grid(cr, w as f64, h as f64, pan, zoom);

  for link in &s.graph.links {
    if let (Some(from), Some(to)) = (s.graph.node(link.from_node), s.graph.node(link.to_node)) {
      if !s.layer_visible(from.layer_id) {
        continue;
      }
      let p0 = layout::port_pos(from, false, link.from_port as usize, pan, zoom);
      let p1 = layout::port_pos(to, true, link.to_port as usize, pan, zoom);
      let colour = from.outputs.get(link.from_port as usize).map(|p| port_colour(p.ty)).unwrap_or([0.6, 0.65, 0.75]);
      link_curve(cr, p0, p1, colour, 2.0);
    }
  }

  if let Drag::Link { from, cursor, .. } = &*drag.borrow() {
    if let Some(node) = s.graph.node(from.0) {
      if let Some(layer) = s.layer(node.layer_id) {
        let p0 = layout::port_pos(node, false, from.1 as usize, pan, zoom);
        let p1 = (
          cursor[0] as f64 * zoom as f64 + pan[0] as f64,
          cursor[1] as f64 * zoom as f64 + pan[1] as f64,
        );
        let c = paint::colour(layer.color);
        link_curve(cr, p0, p1, [c[0], c[1], c[2]], 2.0);
        let _ = cr.arc(p1.0, p1.1, 5.0, 0.0, std::f64::consts::TAU);
        let _ = cr.set_source_rgba(0.85, 0.85, 0.55, 0.9);
        let _ = cr.fill();
      }
    }
  }

  let mut visible = 0;
  for node in s.visible_nodes() {
    visible += 1;
    draw_node(cr, node, s.layer(node.layer_id), pan, zoom, s.is_selected(node.id));
  }

  if s.graph.nodes.is_empty() {
    paint::text(cr, 28.0, 48.0, 15.0, [0.55, 0.58, 0.64, 0.9], "Add nodes from the library on the left");
    paint::text(cr, 28.0, 72.0, 12.0, [0.45, 0.48, 0.54, 0.8], "Click to add, drag to place, then connect output ports to input ports");
  } else if visible == 0 {
    paint::text(cr, 28.0, 48.0, 15.0, [0.55, 0.58, 0.64, 0.9], "Every layer is hidden");
    paint::text(cr, 28.0, 72.0, 12.0, [0.45, 0.48, 0.54, 0.8], "Use the eye toggle in the Layers panel to show one");
  }
}

fn draw_grid(cr: &Context, w: f64, h: f64, pan: [f32; 2], zoom: f32) {
  let step = 44.0 * zoom as f64;
  let ox = pan[0] as f64 % step;
  let oy = pan[1] as f64 % step;
  let _ = cr.set_line_width(1.0);
  let _ = cr.set_source_rgba(1.0, 1.0, 1.0, 0.035);
  let mut x = ox;
  while x < w {
    let _ = cr.move_to(x, 0.0);
    let _ = cr.line_to(x, h);
    x += step;
  }
  let mut y = oy;
  while y < h {
    let _ = cr.move_to(0.0, y);
    let _ = cr.line_to(w, y);
    y += step;
  }
  let _ = cr.stroke();
}

fn link_curve(cr: &Context, a: (f64, f64), b: (f64, f64), colour: [f32; 3], width: f64) {
  let bend = ((b.0 - a.0).abs() * 0.5).max(40.0);
  let _ = cr.move_to(a.0, a.1);
  let _ = cr.curve_to(a.0 + bend, a.1, b.0 - bend, b.1, b.0, b.1);
  let _ = cr.set_source_rgba(colour[0] as f64, colour[1] as f64, colour[2] as f64, 0.85);
  let _ = cr.set_line_width(width);
  let _ = cr.stroke();
}

fn draw_node(cr: &Context, node: &Node, layer: Option<&Layer>, pan: [f32; 2], zoom: f32, selected: bool) {
  let (x, y, w, h) = layout::node_rect(node, pan, zoom);
  let z = zoom as f64;
  let accent = layer.map(|l| paint::colour(l.color));
  let enabled = layer.map_or(true, |l| l.enabled);
  let dim = if enabled { 1.0 } else { 0.5 };

  paint::rounded_rect(cr, x, y, w, h, 8.0 * z);
  let _ = cr.set_source_rgba(0.13, 0.145, 0.175, 0.98);
  let _ = cr.fill_preserve();
  let _ = cr.set_source_rgba(0.04, 0.045, 0.06, 1.0);
  let _ = cr.set_line_width(1.0);
  let _ = cr.stroke();

  if let Some(colour) = accent {
    paint::rounded_rect(cr, x + 0.75, y + 0.75, w - 1.5, h - 1.5, 7.5 * z);
    let _ = cr.set_source_rgba(colour[0] as f64, colour[1] as f64, colour[2] as f64, if enabled { 0.75 } else { 0.35 });
    let _ = cr.set_line_width(1.4);
    let _ = cr.stroke();
  }

  let base = paint::category_colour(&node.kind);
  paint::rounded_rect(cr, x, y, w, HEADER_H * z, 8.0 * z);
  let _ = cr.set_source_rgba(base[0] as f64 * dim, base[1] as f64 * dim, base[2] as f64 * dim, 1.0);
  let _ = cr.fill();
  let _ = cr.rectangle(x, y + HEADER_H * z - 8.0 * z, w, 8.0 * z);
  let _ = cr.fill();

  let _ = cr.save();
  let _ = cr.rectangle(x, y, w, h);
  let _ = cr.clip();

  let text_alpha = if enabled { 0.96 } else { 0.55 };
  let _ = cr.save();
  let _ = cr.rectangle(x, y, (w - 26.0 * z).max(0.0), HEADER_H * z);
  let _ = cr.clip();
  paint::text(cr, x + 10.0 * z, y + HEADER_H * 0.66 * z, 12.0 * z, [1.0, 1.0, 1.0, text_alpha], &node.title);
  let _ = cr.restore();

  let label_size = 10.5 * z;
  let label_alpha = if enabled { 0.9 } else { 0.5 };
  for (i, port) in node.inputs.iter().enumerate() {
    let (px, py) = layout::port_pos(node, true, i, pan, zoom);
    port_dot(cr, px, py, port.ty);
    paint::text(cr, px + 10.0 * z, py + label_size * 0.35, label_size, [0.78, 0.81, 0.87, label_alpha], &port.name);
  }
  for (i, port) in node.outputs.iter().enumerate() {
    let (px, py) = layout::port_pos(node, false, i, pan, zoom);
    port_dot(cr, px, py, port.ty);
    let _ = cr.set_font_size(label_size);
    let tw = cr.text_extents(&port.name).map(|e| e.width()).unwrap_or(0.0);
    paint::text(
      cr,
      px - 10.0 * z - tw,
      py + label_size * 0.35,
      label_size,
      [0.78, 0.81, 0.87, label_alpha],
      &port.name,
    );
  }

  let _ = cr.restore();

  if let Some(colour) = accent {
    let cx = x + w - 13.0 * z;
    let cy = y + HEADER_H * 0.5 * z;
    let _ = cr.arc(cx, cy, 4.2 * z, 0.0, std::f64::consts::TAU);
    let _ = cr.set_source_rgba(colour[0] as f64, colour[1] as f64, colour[2] as f64, if enabled { 1.0 } else { 0.45 });
    let _ = cr.fill_preserve();
    let _ = cr.set_source_rgba(0.05, 0.05, 0.07, 0.9);
    let _ = cr.set_line_width(1.0);
    let _ = cr.stroke();
  }

  if selected {
    paint::rounded_rect(cr, x - 1.0, y - 1.0, w + 2.0, h + 2.0, 9.0 * z);
    let _ = cr.set_source_rgba(0.98, 0.75, 0.30, 0.95);
    let _ = cr.set_line_width(2.0);
    let _ = cr.stroke();
  }
}

fn port_dot(cr: &Context, x: f64, y: f64, ty: PortType) {
  let c = port_colour(ty);
  let _ = cr.arc(x, y, PORT_R, 0.0, std::f64::consts::TAU);
  let _ = cr.set_source_rgba(c[0] as f64, c[1] as f64, c[2] as f64, 1.0);
  let _ = cr.fill_preserve();
  let _ = cr.set_source_rgba(0.05, 0.05, 0.07, 1.0);
  let _ = cr.set_line_width(1.2);
  let _ = cr.stroke();
}

fn port_colour(ty: PortType) -> [f32; 3] {
  match ty {
    PortType::Float => [0.55, 0.68, 0.85],
    PortType::Int => [0.45, 0.75, 0.75],
    PortType::Bool => [0.72, 0.50, 0.85],
    PortType::Color => [0.90, 0.60, 0.25],
    PortType::Vec2 => [0.85, 0.55, 0.70],
    PortType::Vec3 => [0.90, 0.45, 0.62],
    PortType::Address => [0.55, 0.80, 0.95],
    PortType::Series => [0.35, 0.85, 0.85],
    PortType::Matrix => [0.70, 0.60, 0.95],
    PortType::Viewport => [0.95, 0.75, 0.45],
    PortType::Shape => [0.40, 0.78, 0.45],
    PortType::Text => [0.88, 0.82, 0.40],
    PortType::Any => [0.80, 0.80, 0.84],
  }
}
