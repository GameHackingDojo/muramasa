use gtk::cairo::Context;
use gtk::prelude::*;
use gtk4 as gtk;

use super::Ctx;
use super::paint;

const BASE_W: f64 = black_box::overlay::STUDIO_BASE_W as f64;
const BASE_H: f64 = black_box::overlay::STUDIO_BASE_H as f64;

pub fn attach(area: &gtk::DrawingArea, ctx: &Ctx) {
  let c = ctx.clone();
  area.set_draw_func(move |_, cr, w, h| draw(&c, cr, w, h));
}

fn draw(ctx: &Ctx, cr: &Context, w: i32, h: i32) {
  let (w, h) = (w as f64, h as f64);
  let _ = cr.set_source_rgba(0.06, 0.065, 0.08, 1.0);
  let _ = cr.paint();

  let scale = ((w - 40.0) / BASE_W).min((h - 60.0) / BASE_H).clamp(0.05, 1.0);
  let (vw, vh) = (BASE_W * scale, BASE_H * scale);
  let ox = (w - vw) * 0.5;
  let oy = (h - vh) * 0.5;

  let _ = cr.rectangle(ox, oy, vw, vh);
  let _ = cr.set_source_rgba(0.10, 0.12, 0.145, 1.0);
  let _ = cr.fill_preserve();
  let _ = cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
  let _ = cr.set_line_width(1.0);
  let _ = cr.stroke();

  let _ = cr.save();
  let _ = cr.translate(ox, oy);
  let _ = cr.scale(scale, scale);
  let _ = cr.rectangle(0.0, 0.0, BASE_W, BASE_H);
  let _ = cr.clip();

  let (count, truncated) = {
    let s = ctx.state.borrow();
    for shape in s.output_shapes() {
      paint::shape(cr, shape);
    }
    (s.output_shapes().len(), s.compiled().truncated)
  };
  let _ = cr.restore();

  let label = if truncated {
    format!("1920×1080 · {count} shapes (truncated)")
  } else {
    format!("1920×1080 · {count} shapes")
  };
  paint::text(cr, ox, (oy - 10.0).max(14.0), 12.0, [0.62, 0.65, 0.72, 0.9], &label);
}
