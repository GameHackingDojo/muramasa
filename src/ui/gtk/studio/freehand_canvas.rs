use gtk::cairo::Context;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::RefCell;
use std::rc::Rc;
use black_box::studio::{ShapeKind, TOOLS, make_shape, shape_bounds, tool_kind};

use super::Ctx;
use super::paint;

#[derive(Clone, Debug)]
struct Stroke {
  tool: u32,
  start: (f64, f64),
  last: (f64, f64),
  points: Vec<(f32, f32)>,
}

pub fn attach(area: &gtk::DrawingArea, ctx: &Ctx) {
  let stroke: Rc<RefCell<Option<Stroke>>> = Rc::new(RefCell::new(None));

  {
    let c = ctx.clone();
    let s = stroke.clone();
    area.set_draw_func(move |_, cr, w, h| draw(&c, cr, w, h, &s));
  }

  {
    let gesture = gtk::GestureDrag::new();
    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    let c = ctx.clone();
    let s = stroke.clone();
    gesture.connect_drag_begin(move |g, x, y| {
      if let Some(area) = g.widget().and_downcast::<gtk::DrawingArea>() {
        area.grab_focus();
      }
      let tool = c.state.borrow().tool;
      *s.borrow_mut() = Some(Stroke {
        tool,
        start: (x, y),
        last: (x, y),
        points: vec![(x as f32, y as f32)],
      });
      c.queue_draw();
    });

    let c = ctx.clone();
    let s = stroke.clone();
    gesture.connect_drag_update(move |_, dx, dy| {
      let mut slot = s.borrow_mut();
      if let Some(stroke) = slot.as_mut() {
        let p = (stroke.start.0 + dx, stroke.start.1 + dy);
        let moved = (p.0 - stroke.last.0).hypot(p.1 - stroke.last.1);
        stroke.last = p;
        if tool_kind(stroke.tool) == ShapeKind::Pen && moved > 1.5 {
          stroke.points.push((p.0 as f32, p.1 as f32));
        }
      }
      drop(slot);
      c.queue_draw();
    });

    let c = ctx.clone();
    let s = stroke.clone();
    gesture.connect_drag_end(move |_, _ox, _oy| {
      let finished = s.borrow_mut().take();
      let Some(stroke) = finished else { return };
      let kind = tool_kind(stroke.tool);
      match kind {
        ShapeKind::Erase => {
          c.state.borrow_mut().remove_last_shape();
        }
        ShapeKind::Text => {
          c.state.borrow_mut().push_stroke(ShapeKind::Text, &[(stroke.start.0 as f32, stroke.start.1 as f32)], "Text");
        }
        ShapeKind::Pen => {
          let points = if stroke.points.is_empty() { vec![(stroke.start.0 as f32, stroke.start.1 as f32)] } else { stroke.points };
          c.state.borrow_mut().push_stroke(ShapeKind::Pen, &points, "");
        }
        _ => {
          let pts = [
            (stroke.start.0 as f32, stroke.start.1 as f32),
            (stroke.last.0 as f32, stroke.last.1 as f32),
          ];
          if (stroke.start.0 - stroke.last.0).hypot(stroke.start.1 - stroke.last.1) < 2.0 {
            return;
          }
          c.state.borrow_mut().push_stroke(kind, &pts, "");
        }
      }
      c.refresh();
      c.rebuild_inspector();
    });
    area.add_controller(gesture);
  }

  {
    let key = gtk::EventControllerKey::new();
    let c = ctx.clone();
    key.connect_key_pressed(move |_, key, _, _| match key {
      gtk::gdk::Key::Delete | gtk::gdk::Key::BackSpace => {
        c.delete_selected();
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::z => {
        c.state.borrow_mut().undo();
        c.refresh();
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::y => {
        c.state.borrow_mut().redo();
        c.refresh();
        gtk::glib::Propagation::Stop
      }
      _ => gtk::glib::Propagation::Proceed,
    });
    area.add_controller(key);
  }
}

fn draw(ctx: &Ctx, cr: &Context, w: i32, h: i32, stroke: &Rc<RefCell<Option<Stroke>>>) {
  let _ = cr.set_source_rgba(0.10, 0.11, 0.13, 1.0);
  let _ = cr.paint();
  draw_grid(cr, w as f64, h as f64);

  let s = ctx.state.borrow();
  for (i, shape) in s.doc.shapes.iter().enumerate() {
    paint::shape(cr, shape);
    if s.selected == Some(i) {
      if let Some((x0, y0, x1, y1)) = shape_bounds(shape) {
        let pad = (shape.width as f64 * 0.5 + 4.0).max(4.0);
        paint::dashed_rect(cr, x0 as f64 - pad, y0 as f64 - pad, (x1 - x0) as f64 + pad * 2.0, (y1 - y0) as f64 + pad * 2.0);
      }
    }
  }

  if let Some(st) = stroke.borrow().as_ref() {
    let points: Vec<(f32, f32)> = if tool_kind(st.tool) == ShapeKind::Pen && st.points.len() > 1 {
      st.points.clone()
    } else {
      vec![(st.start.0 as f32, st.start.1 as f32), (st.last.0 as f32, st.last.1 as f32)]
    };
    let preview = make_shape(tool_kind(st.tool), s.color, s.width, &points, if tool_kind(st.tool) == ShapeKind::Text { "Text" } else { "" });
    paint::shape(cr, &preview);
  }

  if s.doc.shapes.is_empty() && stroke.borrow().is_none() {
    paint::text(
      cr,
      28.0,
      48.0,
      15.0,
      [0.55, 0.58, 0.64, 0.9],
      "Pick a freehand tool on the left, then drag on the canvas",
    );
  }

  let tool = TOOLS.get(s.tool as usize).map(|t| t.0).unwrap_or("Pen");
  paint::text(cr, 14.0, h as f64 - 14.0, 11.0, [0.55, 0.58, 0.64, 0.8], &format!("{tool} · {} shapes", s.doc.shapes.len()));
}

fn draw_grid(cr: &Context, w: f64, h: f64) {
  let step = 32.0;
  let _ = cr.set_line_width(1.0);
  let _ = cr.set_source_rgba(1.0, 1.0, 1.0, 0.035);
  let mut x = 0.0;
  while x < w {
    let _ = cr.move_to(x, 0.0);
    let _ = cr.line_to(x, h);
    x += step;
  }
  let mut y = 0.0;
  while y < h {
    let _ = cr.move_to(0.0, y);
    let _ = cr.line_to(w, y);
    y += step;
  }
  let _ = cr.stroke();
}
