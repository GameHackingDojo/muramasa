use gtk4::prelude::*;
use gtk4 as gtk;
use gtk4_themes::{CustomTheme, Themes};
use std::{cell::RefCell, rc::Rc, sync::Once};

const CSS: &str = "
*:not(decoration):not(window):drop(active) {
  border-color: transparent;
  box-shadow: none;
  caret-color: transparent;
  outline: none;
}
button.drag-hover,
listboxrow.drag-hover,
box.drag-hover {
  background-color: alpha(var(--accent, @accent_color), 0.20);
}
listboxrow.drag-onto {
  background-color: alpha(var(--accent, @accent_color), 0.28);
}
button.drag-source,
box.drag-source {
  opacity: 0.55;
}
listbox.dnd-preview-dim {
  opacity: 0.18;
}
button.drag-hover,
listboxrow.drag-hover,
box.drag-hover,
button.drag-above,
listboxrow.drag-above,
button.drag-below,
listboxrow.drag-below,
listboxrow.drag-onto,
listbox.dnd-preview-dim {
  transition: background-color 120ms ease, box-shadow 120ms ease, opacity 120ms ease;
}
button.drag-above,
listboxrow.drag-above {
  box-shadow: inset 0 3px 0 0 var(--accent, @accent_color);
}
button.drag-below,
listboxrow.drag-below {
  box-shadow: inset 0 -3px 0 0 var(--accent, @accent_color);
}
listboxrow.drag-onto {
  box-shadow: inset 3px 0 0 0 var(--accent, @accent_color);
}";

const ICON_OFFSET: (i32, i32) = (16, 16);
const HOTSPOT_X: i32 = 32;
const HOTSPOT_Y: i32 = 24;
const BADGE_HEIGHT: i32 = 28;

#[derive(Clone, Default)]
struct DragPalette {
  accent: String,
  accent_fg: String,
}

struct GrabIcon {
  paintable: gtk::gdk::Paintable,
  hotspot_x: i32,
  hotspot_y: i32,
}

thread_local! {
  static PALETTE: RefCell<Option<DragPalette>> = RefCell::new(None);
}

static INSTALLED: Once = Once::new();

pub(crate) fn ensure_css() {
  INSTALLED.call_once(|| {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    if let Some(display) = gtk::gdk::Display::default() {
      gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
  });
}

pub(crate) fn set_theme_palette(theme: Themes, dark: bool, custom: Option<&CustomTheme>) {
  let builtin = CustomTheme::from_theme(theme).ok();
  let palette = if theme == Themes::Custom { custom } else { builtin.as_ref() }.map(|theme| {
    let colours = theme.palette(dark);
    DragPalette { accent: colours.accent.clone(), accent_fg: colours.accent_fg.clone() }
  });
  PALETTE.with(|slot| *slot.borrow_mut() = palette);
}

pub(crate) fn payload(value: &gtk::glib::Value) -> Option<String> {
  value.get::<String>().ok()
}

fn colour(value: Option<&str>, fallback: gtk::gdk::RGBA) -> String {
  let parsed = value.and_then(|value| gtk::gdk::RGBA::parse(value).ok()).unwrap_or(fallback);
  format!("rgb({:.0},{:.0},{:.0})", parsed.red() * 255.0, parsed.green() * 255.0, parsed.blue() * 255.0)
}

fn grab_icon(label: &str, offset: (i32, i32)) -> Option<GrabIcon> {
  let palette = PALETTE.with(|slot| slot.borrow().clone());
  let probe = gtk::Label::new(None);
  let context = probe.style_context();
  let fallback_accent = context.lookup_color("accent_color").unwrap_or_else(|| gtk::gdk::RGBA::new(0.30, 0.60, 1.0, 1.0));
  let fallback_fg = context.lookup_color("theme_selected_fg_color").unwrap_or_else(|| gtk::gdk::RGBA::new(1.0, 1.0, 1.0, 1.0));
  let accent = colour(palette.as_ref().map(|p| p.accent.as_str()), fallback_accent);
  let foreground = colour(palette.as_ref().map(|p| p.accent_fg.as_str()), fallback_fg);
  let badge_width = (label.chars().count() as i32 * 8 + 28).clamp(72, 240);
  let x = (HOTSPOT_X + offset.0).max(0);
  let y = (HOTSPOT_Y + offset.1).max(0);
  let width = x + badge_width + 8;
  let height = y + BADGE_HEIGHT + 8;
  let escaped = label.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
  let svg = format!(
    "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}'>\
       <rect x='{x}' y='{y}' width='{badge_width}' height='{BADGE_HEIGHT}' rx='6' fill='{accent}'/>\
       <text x='{}' y='{}' text-anchor='middle' font-family='sans-serif' font-size='12' font-weight='bold' fill='{foreground}'>{escaped}</text>\
     </svg>",
    x + badge_width / 2,
    y + 18,
  );

  let loader = gtk::gdk_pixbuf::PixbufLoader::new();
  loader.write(svg.as_bytes()).ok()?;
  loader.close().ok()?;
  let pixbuf = loader.pixbuf()?;
  let bytes = gtk::glib::Bytes::from(pixbuf.read_pixel_bytes().as_ref());
  let texture = gtk::gdk::MemoryTexture::new(pixbuf.width(), pixbuf.height(), gtk::gdk::MemoryFormat::R8g8b8a8, &bytes, pixbuf.rowstride() as usize);
  Some(GrabIcon { paintable: texture.upcast(), hotspot_x: HOTSPOT_X, hotspot_y: HOTSPOT_Y })
}

pub(crate) struct DragSpec {
  action: gtk::gdk::DragAction,
  payload: Rc<dyn Fn() -> String>,
  label: Rc<dyn Fn() -> String>,
  icon_offset: (i32, i32),
  enabled: Option<Rc<dyn Fn() -> bool>>,
  source_class: Option<String>,
  on_begin: Option<Rc<dyn Fn()>>,
  on_end: Option<Rc<dyn Fn()>>,
}

impl DragSpec {
  pub(crate) fn new<P, L>(action: gtk::gdk::DragAction, payload: P, label: L) -> Self
  where
    P: Fn() -> String + 'static,
    L: Fn() -> String + 'static,
  {
    Self { action, payload: Rc::new(payload), label: Rc::new(label), icon_offset: ICON_OFFSET, enabled: None, source_class: None, on_begin: None, on_end: None }
  }

  pub(crate) fn icon_offset(mut self, x: i32, y: i32) -> Self {
    self.icon_offset = (x, y);
    self
  }

  pub(crate) fn enabled_when(mut self, enabled: impl Fn() -> bool + 'static) -> Self {
    self.enabled = Some(Rc::new(enabled));
    self
  }

  pub(crate) fn source_class(mut self, class: impl Into<String>) -> Self {
    self.source_class = Some(class.into());
    self
  }

  pub(crate) fn on_begin(mut self, callback: impl Fn() + 'static) -> Self {
    self.on_begin = Some(Rc::new(callback));
    self
  }

  pub(crate) fn on_end(mut self, callback: impl Fn() + 'static) -> Self {
    self.on_end = Some(Rc::new(callback));
    self
  }

  pub(crate) fn install<W>(self, widget: &W)
  where
    W: IsA<gtk::Widget> + Clone,
  {
    ensure_css();
    let drag = gtk::DragSource::new();
    drag.set_actions(self.action);

    let payload = self.payload.clone();
    let label = self.label.clone();
    let icon_offset = self.icon_offset;
    let enabled = self.enabled.clone();
    drag.connect_prepare(move |source, _, _| {
      if enabled.as_ref().is_some_and(|enabled| !enabled()) {
        return None;
      }
      let text = payload();
      if let Some(icon) = grab_icon(&label(), icon_offset) {
        source.set_icon(Some(&icon.paintable), icon.hotspot_x, icon.hotspot_y);
      }
      Some(gtk::gdk::ContentProvider::for_value(&text.to_value()))
    });

    let target = widget.clone().upcast::<gtk::Widget>();
    if let Some(class) = self.source_class {
      let on = target.clone();
      let on_class = class.clone();
      drag.connect_drag_begin(move |_, _| on.add_css_class(&on_class));
      let off = target;
      drag.connect_drag_end(move |_, _, _| off.remove_css_class(&class));
    } else {
      drop(target);
    }
    if let Some(callback) = self.on_begin {
      drag.connect_drag_begin(move |_, _| callback());
    }
    if let Some(callback) = self.on_end {
      drag.connect_drag_end(move |_, _, _| callback());
    }
    widget.add_controller(drag);
  }
}

#[derive(Default)]
pub(crate) struct DropHighlight {
  highlighted: RefCell<Option<(gtk::Widget, Vec<String>)>>,
}

impl DropHighlight {
  pub(crate) fn new() -> Self {
    Self::default()
  }

  pub(crate) fn set<W>(&self, widget: &W, classes: &[&str])
  where
    W: IsA<gtk::Widget>,
  {
    self.clear();
    let widget = widget.upcast_ref::<gtk::Widget>();
    for class in classes {
      widget.add_css_class(class);
    }
    let classes = classes.iter().map(|class| class.to_string()).collect();
    *self.highlighted.borrow_mut() = Some((widget.clone(), classes));
  }

  pub(crate) fn clear(&self) {
    if let Some((widget, classes)) = self.highlighted.borrow_mut().take() {
      for class in classes {
        widget.remove_css_class(&class);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use gtk4::gdk::prelude::*;

  #[test]
  fn the_highlight_uses_the_theme_accent_and_suppresses_the_native_ring() {
    assert!(CSS.contains("var(--accent, @accent_color)"));
    assert!(!CSS.contains("@accent_bg_color"));
    assert!(CSS.contains("inset 0 3px 0 0"));
    assert!(CSS.contains("inset 0 -3px 0 0"));
    assert!(!CSS.contains("inset 0 0 0 1px"), "no hairline surrounding the whole target");
    assert!(CSS.contains("*:not(decoration):not(window):drop(active)"));
    assert!(CSS.contains("box-shadow: none"));
    assert!(CSS.contains("border-color: transparent"));
    assert!(CSS.contains("outline: none"));
    assert!(CSS.contains("caret-color: transparent"));
    assert!(CSS.contains("button.drag-source"));
    assert!(CSS.contains("opacity: 0.55"));
    assert!(CSS.contains("listbox.dnd-preview-dim"));
    assert!(CSS.contains("opacity: 0.18"));
    assert!(CSS.contains("transition: background-color 120ms ease, box-shadow 120ms ease, opacity 120ms ease"));
    assert!(CSS.contains("listboxrow.drag-onto"));
  }

  #[test]
  fn the_provider_loads_in_a_gtk_context() {
    crate::ui::gtk::test_support::run_gtk(|| ensure_css());
  }

  #[test]
  fn the_grab_icon_uses_the_active_theme_palette() {
    crate::ui::gtk::test_support::run_gtk(|| {
      set_theme_palette(Themes::Arctic, false, None);
      let palette = PALETTE.with(|slot| slot.borrow().clone().expect("a built-in palette"));
      assert_eq!(palette.accent, "#2979ff");
      assert_eq!(palette.accent_fg, "#ffffff");
      let icon = grab_icon("3 rows", ICON_OFFSET).expect("the grab icon is paintable");
      assert!(icon.paintable.intrinsic_width() > 0);
      assert!(icon.paintable.intrinsic_height() > 0);
    });
  }

  #[test]
  fn the_grab_badge_is_offset_from_the_cursor_hotspot() {
    crate::ui::gtk::test_support::run_gtk(|| {
      set_theme_palette(Themes::Arctic, false, None);
      let icon = grab_icon("3 rows", ICON_OFFSET).expect("the grab icon is paintable");
      assert_eq!((icon.hotspot_x, icon.hotspot_y), (HOTSPOT_X, HOTSPOT_Y));
      assert!(icon.paintable.intrinsic_width() > 72, "the canvas has transparent padding");
      assert!(icon.paintable.intrinsic_height() > 28, "the canvas has transparent padding");
      let left = grab_icon("3 rows", (-16, -16)).expect("a left/top offset is paintable");
      assert_eq!((left.hotspot_x, left.hotspot_y), (HOTSPOT_X, HOTSPOT_Y));
      assert!(left.paintable.intrinsic_width() > 72);
    });
  }

  #[test]
  fn string_payloads_are_read_by_drop_targets() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let value = "muramasa-tool:settings".to_value();
      assert_eq!(payload(&value).as_deref(), Some("muramasa-tool:settings"));
    });
  }

  #[test]
  fn the_drop_highlight_removes_only_its_own_class() {
    crate::ui::gtk::test_support::run_gtk(|| {
      let button = gtk::Button::new();
      let highlight = DropHighlight::new();
      highlight.set(&button, &["drag-above"]);
      assert!(button.has_css_class("drag-above"));
      highlight.clear();
      assert!(!button.has_css_class("drag-above"));
    });
  }
}
