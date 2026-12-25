use gtk4 as gtk;

use gtk::cairo::Context;
use black_box::studio::{OverlayShape, ShapeKind};

pub fn colour(v: u32) -> [f32; 4] {
  let [r, g, b, a] = v.to_le_bytes();
  [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0]
}

pub fn category_colour(kind: &str) -> [f32; 3] {
  match kind.split('/').next().unwrap_or("") {
    "input" => [0.20, 0.42, 0.72],
    "address" => [0.18, 0.56, 0.68],
    "entity" => [0.22, 0.62, 0.56],
    "memory" => [0.24, 0.48, 0.72],
    "camera" => [0.55, 0.38, 0.72],
    "world" => [0.50, 0.58, 0.30],
    "project" => [0.72, 0.50, 0.22],
    "text" => [0.72, 0.62, 0.22],
    "logic" => [0.46, 0.31, 0.68],
    "math" => [0.15, 0.53, 0.53],
    "color" => [0.76, 0.46, 0.15],
    "draw" => [0.22, 0.55, 0.31],
    _ => [0.34, 0.35, 0.39],
  }
}

pub fn set(cr: &Context, c: [f32; 4]) {
  let _ = cr.set_source_rgba(c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64);
}

pub fn text(cr: &Context, x: f64, y: f64, size: f64, colour: [f32; 4], s: &str) {
  let _ = cr.set_font_size(size);
  set(cr, colour);
  let _ = cr.move_to(x, y);
  let _ = cr.show_text(s);
}

pub fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
  use std::f64::consts::{FRAC_PI_2, PI};
  let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
  cr.new_path();
  let _ = cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
  let _ = cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
  let _ = cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
  let _ = cr.arc(x + r, y + r, r, PI, 1.5 * PI);
  let _ = cr.close_path();
}

pub fn dashed_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64) {
  cr.new_path();
  let _ = cr.rectangle(x, y, w, h);
  let _ = cr.set_dash(&[5.0, 4.0], 0.0);
  set(cr, [1.0, 0.75, 0.30, 0.9]);
  let _ = cr.set_line_width(1.5);
  let _ = cr.stroke();
  let _ = cr.set_dash(&[], 0.0);
}

pub fn shape(cr: &Context, shape: &OverlayShape) {
  let c = colour(shape.color);
  let width = (shape.width as f64).max(1.0);
  let n = (shape.point_count as usize).min(shape.points.len());
  if n == 0 {
    return;
  }
  let p = |i: usize| (shape.points[i].x as f64, shape.points[i].y as f64);
  let kind = shape.kind;

  if kind == ShapeKind::Pen as u32 {
    let _ = cr.set_line_width(width);
    set(cr, c);
    let _ = cr.move_to(p(0).0, p(0).1);
    for i in 1..n {
      let _ = cr.line_to(p(i).0, p(i).1);
    }
    if n == 1 {
      let _ = cr.arc(p(0).0, p(0).1, width * 0.5, 0.0, std::f64::consts::TAU);
      let _ = cr.fill();
    } else {
      let _ = cr.stroke();
    }
  } else if kind == ShapeKind::Line as u32 && n >= 2 {
    let _ = cr.set_line_width(width);
    set(cr, c);
    let _ = cr.move_to(p(0).0, p(0).1);
    let _ = cr.line_to(p(1).0, p(1).1);
    let _ = cr.stroke();
  } else if kind == ShapeKind::Arrow as u32 && n >= 2 {
    let (x1, y1) = p(0);
    let (x2, y2) = p(1);
    let _ = cr.set_line_width(width);
    set(cr, c);
    let _ = cr.move_to(x1, y1);
    let _ = cr.line_to(x2, y2);
    let _ = cr.stroke();
    let len = (x2 - x1).hypot(y2 - y1);
    if len > 1.0 {
      let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
      let size = (6.0 + width * 1.5).min(len);
      let (lx, ly) = (x2 - ux * size - uy * size * 0.6, y2 - uy * size + ux * size * 0.6);
      let (rx, ry) = (x2 - ux * size + uy * size * 0.6, y2 - uy * size - ux * size * 0.6);
      cr.new_path();
      let _ = cr.move_to(x2, y2);
      let _ = cr.line_to(lx, ly);
      let _ = cr.line_to(rx, ry);
      let _ = cr.close_path();
      let _ = cr.fill();
    }
  } else if kind == ShapeKind::Rect as u32 && n >= 2 {
    let (x0, y0) = p(0);
    let (x1, y1) = p(1);
    let (rx, ry) = (x0.min(x1), y0.min(y1));
    let (rw, rh) = ((x1 - x0).abs(), (y1 - y0).abs());
    if shape.flags & 1 != 0 {
      set(cr, c);
      let _ = cr.rectangle(rx, ry, rw, rh);
      let _ = cr.fill();
    } else {
      let _ = cr.set_line_width(width);
      set(cr, c);
      let _ = cr.rectangle(rx, ry, rw, rh);
      let _ = cr.stroke();
    }
  } else if kind == ShapeKind::Highlight as u32 && n >= 2 {
    let (x0, y0) = p(0);
    let (x1, y1) = p(1);
    let (rx, ry) = (x0.min(x1), y0.min(y1));
    set(cr, [c[0], c[1], c[2], c[3] * 0.35]);
    let _ = cr.rectangle(rx, ry, (x1 - x0).abs(), (y1 - y0).abs());
    let _ = cr.fill();
  } else if kind == ShapeKind::Ellipse as u32 && n >= 2 {
    let (x0, y0) = p(0);
    let (x1, y1) = p(1);
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let (rx, ry) = ((x1 - x0).abs() * 0.5, (y1 - y0).abs() * 0.5);
    let _ = cr.save();
    let _ = cr.translate(cx, cy);
    let _ = cr.scale(rx.max(0.01), ry.max(0.01));
    let _ = cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
    let _ = cr.restore();
    let _ = cr.set_line_width(width);
    set(cr, c);
    let _ = cr.stroke();
  } else if kind == ShapeKind::Text as u32 {
    let raw = String::from_utf8_lossy(&shape.text);
    let label = raw.trim_end_matches('\0');
    let size = if shape.width > 1.0 { shape.width as f64 } else { 14.0 };
    text(cr, p(0).0, p(0).1, size, c, label);
  } else if kind == ShapeKind::Erase as u32 {
    let _ = cr.set_line_width(width);
    set(cr, [1.0, 0.35, 0.35, 0.8]);
    let _ = cr.arc(p(0).0, p(0).1, 6.0, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
  }
}
