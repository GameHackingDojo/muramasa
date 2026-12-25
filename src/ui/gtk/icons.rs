use gtk4 as gtk;
use gtk4::prelude::*;

const WINE_FLAT: &[u8] = include_bytes!("../../../res/icons/wine_(flat).svg");

/// Install an embedded SVG as a symbolic icon and return it as an image.
///
/// A symbolic icon is a mask the theme paints with its foreground colour, so
/// the asset itself carries no colour and follows light and dark themes.  It is
/// written into a per-user icon theme that is added to the search path once;
/// a failure to write falls back to a themed symbolic icon rather than to a
/// hardcoded colour.
pub(crate) fn symbolic(name: &str, svg: &[u8], size: i32) -> gtk::Image {
  let image = if kutility::gtk::GTKutility::install_symbolic_icon(name, svg, crate::cache::cache_root().join("icons")) {
    gtk::Image::from_icon_name(name)
  } else {
    gtk::Image::from_icon_name("application-x-executable-symbolic")
  };
  image.set_pixel_size(size);
  image
}

pub(crate) fn themed(name: &str, svg: &[u8], size: i32) -> gtk::Image {
  let image = symbolic(name, svg, size);
  image.add_css_class("theme-icon");
  image
}

pub(crate) fn wine() -> gtk::Image { symbolic("muramasa-wine-symbolic", WINE_FLAT, 16) }

fn app_logo_image(size: i32) -> Option<gtk::Image> {
  let render_size = size.max(1).saturating_mul(8);
  let loader = gtk::gdk_pixbuf::PixbufLoader::new();
  loader.set_size(render_size, render_size);
  loader.write(crate::ICON_BYTES).ok()?;
  loader.close().ok()?;
  let pixbuf = loader.pixbuf()?;
  let bytes = gtk::glib::Bytes::from(pixbuf.read_pixel_bytes().as_ref());
  let texture = gtk::gdk::MemoryTexture::new(pixbuf.width(), pixbuf.height(), gtk::gdk::MemoryFormat::R8g8b8a8, &bytes, pixbuf.rowstride() as usize);
  Some(gtk::Image::from_paintable(Some(&texture.upcast::<gtk::gdk::Texture>())))
}

pub(crate) fn app_logo(size: i32) -> gtk::Image {
  let size = size.max(1);
  let image = app_logo_image(size).unwrap_or_else(|| gtk::Image::from_icon_name("image-missing-symbolic"));
  image.set_pixel_size(size);
  image
}
