use std::path::PathBuf;

#[cfg(target_os = "windows")]
use gtk4 as gtk;

static FONT_ARCHIVE: &[u8] = include_bytes!("../res/fonts/fonts.tar.zst");

/// Directory the bundled fonts are extracted to.
///
/// On Windows GTK does not use fontconfig (Pango talks to DirectWrite), so this
/// is only a stable place to keep the files before handing them to Pango via
/// [`register_with_pango`]. On Unix the same directory is fed to fontconfig.
pub fn font_cache_dir() -> PathBuf { crate::cache::cache_root().join("fonts") }

pub fn init_fonts() {
  let dir = font_cache_dir();
  match kutility::fonts::extract_bundle(FONT_ARCHIVE, &dir, ".extracted") {
    Ok(true) => crate::log!("[fonts] extracted to {}", dir.display()),
    Ok(false) => {}
    Err(e) => {
      crate::log!("[fonts] extraction failed: {e}");
      return;
    }
  }

  #[cfg(not(target_os = "windows"))]
  if let Ok(config_dir) = kutility::FileDir::config_dir() {
    if let Err(e) = kutility::fonts::register_with_fontconfig(&dir, config_dir.join("fontconfig").join("conf.d"), "90-muramasa.conf") {
      crate::log!("[fonts] fontconfig registration failed: {e}");
    }
  }
}

/// Register the bundled fonts with the Pango font map GTK is actually using.
///
/// On Windows GTK uses Pango's DirectWrite backend (`PangoCairoWin32FontMap`),
/// which ignores fontconfig entirely, so fontconfig registration alone never
/// makes the bundled "Ubuntu Sans" family selectable. `pango_font_map_add_font_file`
/// adds the files to that map for the lifetime of the process, which is what
/// lets the configured CSS `font-family: "Ubuntu Sans"` (and the symbol glyphs
/// it does not itself contain) resolve the way they do on Linux.
#[cfg(target_os = "windows")]
pub fn register_with_pango(widget: &impl gtk::prelude::IsA<gtk::Widget>) {
  if let Err(e) = kutility::fonts::register_with_pango(widget, font_cache_dir()) {
    crate::log!("[fonts] {e}");
  }
}
