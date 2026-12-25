use crate::{AppState, ui::gtk::{hotkeys, modes, script::engine::{setup_css_highlighting, update_tag_colors}, scroll, strings::Strings, theme_files::THEME_FILES, widgets::spin::block_spin_wheel, wins::process::FavProc}};
use black_box::{DisasmSyntax, OperationMode};
use gtk4::{self as gtk, gio::prelude::ListModelExt, prelude::*};
use gtk4_themes::{validate_css_colour, CustomTheme, Themes};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::{cell::{Cell, RefCell}, rc::Rc, sync::Arc};

use kutility::colour::{blend, contrast_ratio, dim, ensure_contrast, hex_fmt, hex_parse, hsl_to_rgb, lighten, relative_luminance, rgb_to_hsl, rotate_hue, saturate};

// ── Syntax scheme ───────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotificationMode {
  MsgBox,
  Toast,
}

impl Default for NotificationMode {
  fn default() -> Self { Self::Toast }
}

impl NotificationMode {
  pub fn list() -> &'static [&'static str] { &["Message Box", "Toast"] }
  pub fn from_index(i: u32) -> Self {
    match i {
      0 => Self::MsgBox,
      _ => Self::Toast,
    }
  }
  pub fn to_index(self) -> u32 {
    match self {
      Self::MsgBox => 0,
      Self::Toast => 1,
    }
  }
}

/// What to do when the worker detects that the attached target has crashed or
/// otherwise died.  A question is only raised in `Ask`; the other two act
/// without a dialog so an unattended session never blocks on a prompt.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum CrashCleanupMode {
  Ask,
  AutoTerminate,
  Disabled,
}

impl Default for CrashCleanupMode {
  fn default() -> Self { Self::Ask }
}

impl CrashCleanupMode {
  pub fn list() -> &'static [&'static str] { &["Ask", "Auto-terminate", "Disabled"] }
  pub fn from_index(i: u32) -> Self {
    match i {
      0 => Self::Ask,
      1 => Self::AutoTerminate,
      _ => Self::Disabled,
    }
  }
  pub fn to_index(self) -> u32 {
    match self {
      Self::Ask => 0,
      Self::AutoTerminate => 1,
      Self::Disabled => 2,
    }
  }
}

/// The in-target overlay's colour theme.
///
/// The names are the user's; [`Self::id`] is the `OVERLAY_THEME_*` value that
/// crosses into the shared region, and it is the overlay -- not this list --
/// that owns the palette behind it.  A theme added to the overlay needs no
/// change here beyond its name: an id this build does not know falls back to
/// dark in the overlay itself.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayTheme {
  #[default]
  Dark,
  Light,
  Midnight,
  Blood,
  Terminal,
  Amber,
}

impl OverlayTheme {
  pub fn list() -> &'static [&'static str] { &["Dark", "Light", "Midnight", "Blood", "Terminal", "Amber"] }
  pub fn from_index(i: u32) -> Self {
    match i {
      0 => Self::Dark,
      1 => Self::Light,
      2 => Self::Midnight,
      3 => Self::Blood,
      4 => Self::Terminal,
      _ => Self::Amber,
    }
  }
  pub fn to_index(self) -> u32 {
    match self {
      Self::Dark => 0,
      Self::Light => 1,
      Self::Midnight => 2,
      Self::Blood => 3,
      Self::Terminal => 4,
      Self::Amber => 5,
    }
  }
  /// The wire id the overlay resolves its palette by.
  pub fn id(self) -> u32 {
    use black_box::overlay as ov;
    match self {
      Self::Dark => ov::OVERLAY_THEME_DARK,
      Self::Light => ov::OVERLAY_THEME_LIGHT,
      Self::Midnight => ov::OVERLAY_THEME_MIDNIGHT,
      Self::Blood => ov::OVERLAY_THEME_BLOOD,
      Self::Terminal => ov::OVERLAY_THEME_TERMINAL,
      Self::Amber => ov::OVERLAY_THEME_AMBER,
    }
  }
}

/// The pointer shape the in-target overlay draws.
///
/// Same shape as [`OverlayTheme`] and for the same reasons: the names are the
/// user's, [`Self::id`] is the `OVERLAY_CURSOR_*` value that crosses into the
/// shared region, and the drawing behind it belongs to the overlay -- so a
/// shape added there needs only its name here, and an id this build does not
/// know is drawn by the overlay as its arrow.
///
/// The variant list is in the picker's order, but [`Self::id`] is what would
/// have to agree with the ABI: reordering these must not repoint a stored
/// setting, which is why the mapping is by name rather than by position.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayCursorStyle {
  #[default]
  Arrow,
  TextInput,
  Hand,
  ResizeAll,
  ResizeNS,
  ResizeEW,
  ResizeNESW,
  ResizeNWSE,
  NotAllowed,
  Crosshair,
  Dot,
  SolidArrow,
}

impl OverlayCursorStyle {
  /// Every shape, in the order the picker shows them: ImGui's own first, since
  /// they are the ones that need no drawing, then the ones the overlay draws.
  pub const ALL: [Self; 12] = [Self::Arrow, Self::TextInput, Self::Hand, Self::ResizeAll, Self::ResizeNS, Self::ResizeEW, Self::ResizeNESW, Self::ResizeNWSE, Self::NotAllowed, Self::Crosshair, Self::Dot, Self::SolidArrow];

  pub fn list() -> &'static [&'static str] { &["Arrow", "Text", "Hand", "Resize all", "Resize NS", "Resize EW", "Resize NESW", "Resize NWSE", "Not allowed", "Crosshair", "Dot", "Solid arrow"] }

  pub fn to_index(self) -> u32 { Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as u32 }

  pub fn from_index(i: u32) -> Self { Self::ALL.get(i as usize).copied().unwrap_or_default() }

  /// The wire id the overlay resolves its shape by.
  pub fn id(self) -> u32 {
    use black_box::overlay as ov;
    match self {
      Self::Arrow => ov::OVERLAY_CURSOR_ARROW,
      Self::TextInput => ov::OVERLAY_CURSOR_TEXT_INPUT,
      Self::Hand => ov::OVERLAY_CURSOR_HAND,
      Self::ResizeAll => ov::OVERLAY_CURSOR_RESIZE_ALL,
      Self::ResizeNS => ov::OVERLAY_CURSOR_RESIZE_NS,
      Self::ResizeEW => ov::OVERLAY_CURSOR_RESIZE_EW,
      Self::ResizeNESW => ov::OVERLAY_CURSOR_RESIZE_NESW,
      Self::ResizeNWSE => ov::OVERLAY_CURSOR_RESIZE_NWSE,
      Self::NotAllowed => ov::OVERLAY_CURSOR_NOT_ALLOWED,
      Self::Crosshair => ov::OVERLAY_CURSOR_CROSSHAIR,
      Self::Dot => ov::OVERLAY_CURSOR_DOT,
      Self::SolidArrow => ov::OVERLAY_CURSOR_SOLID_ARROW,
    }
  }

  /// The shape an id names, or `None` for one this build does not know.
  ///
  /// `None` rather than a default, unlike [`Self::from_index`]: this reads an
  /// id the *overlay* chose, and the caller's job is to leave the stored
  /// setting alone rather than to overwrite it with a guess.
  pub fn from_id(id: u32) -> Option<Self> { Self::ALL.into_iter().find(|s| s.id() == id) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, strum_macros::VariantNames, strum_macros::FromRepr)]
pub enum SyntaxScheme {
  #[default]
  GHD,
  MidNightNavy,
  CrimsonDusk,
  Forest,
  AmberTerminal,
  Arctic,
  Sand,
  SlateOcean,
  RoseQuartz,
  MossStone,
  VioletDusk,
  CopperAsh,
  IceSteel,
  Ember,
  TealFog,
  Adwaita,
  Custom,
}

pub use black_box::AddrDisplay;

/// The key colours that define a theme's palette.
#[allow(dead_code)]
struct Palette {
  bg: &'static str,
  fg_main: &'static str,
  fg_sec: &'static str,
  accent: &'static str,
}

impl SyntaxScheme {
  fn from_theme(theme: Themes) -> Self {
    match theme {
      Themes::System | Themes::Adwaita => SyntaxScheme::Adwaita,
      Themes::GHD => SyntaxScheme::GHD,
      Themes::MidNightNavy => SyntaxScheme::MidNightNavy,
      Themes::CrimsonDusk => SyntaxScheme::CrimsonDusk,
      Themes::Forest => SyntaxScheme::Forest,
      Themes::AmberTerminal => SyntaxScheme::AmberTerminal,
      Themes::Arctic => SyntaxScheme::Arctic,
      Themes::Sand => SyntaxScheme::Sand,
      Themes::SlateOcean => SyntaxScheme::SlateOcean,
      Themes::RoseQuartz => SyntaxScheme::RoseQuartz,
      Themes::MossStone => SyntaxScheme::MossStone,
      Themes::VioletDusk => SyntaxScheme::VioletDusk,
      Themes::CopperAsh => SyntaxScheme::CopperAsh,
      Themes::IceSteel => SyntaxScheme::IceSteel,
      Themes::Ember => SyntaxScheme::Ember,
      Themes::TealFog => SyntaxScheme::TealFog,
      Themes::Custom => SyntaxScheme::Custom,
    }
  }

  /// Returns the key colours for the named scheme (dark variant).
  fn palette(&self) -> Palette {
    match self {
      SyntaxScheme::GHD => Palette { bg: "#10141a", fg_main: "#dce8f5", fg_sec: "#6878a0", accent: "#4a8acc" },
      SyntaxScheme::MidNightNavy => Palette { bg: "#111422", fg_main: "#e8eaf0", fg_sec: "#8a90a0", accent: "#5b8cff" },
      SyntaxScheme::CrimsonDusk => Palette { bg: "#1a1014", fg_main: "#f0e0e0", fg_sec: "#a08080", accent: "#c0392b" },
      SyntaxScheme::Forest => Palette { bg: "#111a14", fg_main: "#d8ecd8", fg_sec: "#7a9e7a", accent: "#4caf50" },
      SyntaxScheme::AmberTerminal => Palette { bg: "#0d0d00", fg_main: "#ffbf00", fg_sec: "#997a00", accent: "#ffbf00" },
      SyntaxScheme::Arctic => Palette { bg: "#141c28", fg_main: "#dde8f8", fg_sec: "#7a90b8", accent: "#4d94ff" },
      SyntaxScheme::Sand => Palette { bg: "#1a1510", fg_main: "#f0e8d8", fg_sec: "#a89070", accent: "#e0904a" },
      SyntaxScheme::SlateOcean => Palette { bg: "#0f1a22", fg_main: "#d8eaf5", fg_sec: "#6a90a8", accent: "#2aa8cc" },
      SyntaxScheme::RoseQuartz => Palette { bg: "#1e1015", fg_main: "#f5e0e8", fg_sec: "#b07880", accent: "#e0607a" },
      SyntaxScheme::MossStone => Palette { bg: "#151810", fg_main: "#e8ecd8", fg_sec: "#909870", accent: "#a0b83a" },
      SyntaxScheme::VioletDusk => Palette { bg: "#120e1e", fg_main: "#ede8ff", fg_sec: "#9878c0", accent: "#a066ff" },
      SyntaxScheme::CopperAsh => Palette { bg: "#1a1614", fg_main: "#f0e8e0", fg_sec: "#a08878", accent: "#d0743a" },
      SyntaxScheme::IceSteel => Palette { bg: "#10141a", fg_main: "#dce8f5", fg_sec: "#6878a0", accent: "#4a8acc" },
      SyntaxScheme::Ember => Palette { bg: "#1a1008", fg_main: "#f5e0d0", fg_sec: "#b07858", accent: "#f06030" },
      SyntaxScheme::TealFog => Palette { bg: "#0c1a18", fg_main: "#d8f0ee", fg_sec: "#60a098", accent: "#20b8a8" },
      SyntaxScheme::Adwaita => Palette { bg: "#1e1e1e", fg_main: "#e0e0e0", fg_sec: "#888888", accent: "#3584e4" },
      SyntaxScheme::Custom => Palette { bg: "#1e1e1e", fg_main: "", fg_sec: "", accent: "" }, // unused
    }
  }

  /// Returns the key colours for the named scheme (light variant), mirroring
  /// the light `:root` block of the matching gtk4_themes stylesheet.
  fn light_palette(&self) -> Palette {
    match self {
      SyntaxScheme::GHD => Palette { bg: "#eaeef2", fg_main: "#141820", fg_sec: "#732633", accent: "#8c182c" },
      SyntaxScheme::MidNightNavy => Palette { bg: "#dde2ee", fg_main: "#111422", fg_sec: "#3a4060", accent: "#3a6aee" },
      SyntaxScheme::CrimsonDusk => Palette { bg: "#eedada", fg_main: "#1a0a0e", fg_sec: "#6a3040", accent: "#a02020" },
      SyntaxScheme::Forest => Palette { bg: "#d8ead8", fg_main: "#0e1a0e", fg_sec: "#3a5a3a", accent: "#2e7d32" },
      SyntaxScheme::AmberTerminal => Palette { bg: "#f5f0d8", fg_main: "#1a1500", fg_sec: "#7a6000", accent: "#c08000" },
      SyntaxScheme::Arctic => Palette { bg: "#eef2f7", fg_main: "#1a2233", fg_sec: "#5a6a88", accent: "#2979ff" },
      SyntaxScheme::Sand => Palette { bg: "#f5f0e8", fg_main: "#2c2015", fg_sec: "#7a6050", accent: "#c07840" },
      SyntaxScheme::SlateOcean => Palette { bg: "#e8eef5", fg_main: "#0f1f2c", fg_sec: "#4a6880", accent: "#1a7a9a" },
      SyntaxScheme::RoseQuartz => Palette { bg: "#f8eeee", fg_main: "#2c1018", fg_sec: "#804050", accent: "#c04468" },
      SyntaxScheme::MossStone => Palette { bg: "#eeeee0", fg_main: "#1e2010", fg_sec: "#5a6040", accent: "#7a8c2a" },
      SyntaxScheme::VioletDusk => Palette { bg: "#ede8f5", fg_main: "#1a1028", fg_sec: "#5a3a80", accent: "#7c3aed" },
      SyntaxScheme::CopperAsh => Palette { bg: "#f0ece8", fg_main: "#201816", fg_sec: "#6a5048", accent: "#b05c30" },
      SyntaxScheme::IceSteel => Palette { bg: "#eaeef2", fg_main: "#141820", fg_sec: "#485870", accent: "#3a6a9a" },
      SyntaxScheme::Ember => Palette { bg: "#f5ece0", fg_main: "#201008", fg_sec: "#784030", accent: "#d04010" },
      SyntaxScheme::TealFog => Palette { bg: "#e8f2f0", fg_main: "#0e2020", fg_sec: "#3a6860", accent: "#1a9080" },
      SyntaxScheme::Adwaita => Palette { bg: "#f6f5f4", fg_main: "#1e1e1e", fg_sec: "#5e5e5e", accent: "#3584e4" },
      SyntaxScheme::Custom => Palette { bg: "#f6f5f4", fg_main: "", fg_sec: "", accent: "" }, // unused
    }
  }

  /// Build a full SyntaxColors from the scheme's palette using
  /// hue rotation, saturation boosting, and dimming.
  ///
  /// `dark` selects the interface mode the colours are rendered against.  In
  /// light mode every highlight keeps its hue but is darkened just enough to
  /// stay readable, and neutral text follows the theme's light foreground
  /// instead of the dark-theme grey.
  pub fn colors(&self, dark: bool) -> SyntaxColors {
    if let SyntaxScheme::Custom = self {
      return SyntaxColors::default();
    }

    let mut colors = self.dark_colors();
    if dark {
      return colors;
    }

    let p = self.light_palette();
    colors.default_text = p.fg_main.into();
    colors.hex_cell = p.fg_main.into();
    colors.stack_value = p.fg_main.into();
    colors.reg_other = p.fg_main.into();
    colors.reg_rsp_rbp = p.fg_main.into();
    colors.ascii_non_printable = blend(p.fg_main, p.bg, 0.45);
    for field in [
      &mut colors.mnemonic,
      &mut colors.register,
      &mut colors.number,
      &mut colors.directive,
      &mut colors.label,
      &mut colors.address,
      &mut colors.hex_cell_changed,
      &mut colors.ascii_printable,
      &mut colors.reg_rip,
      &mut colors.reg_rsp_rbp,
      &mut colors.reg_eflags,
      &mut colors.reg_fs_gs,
    ] {
      *field = ensure_contrast(field, p.bg, 4.5);
    }
    colors.ascii_non_printable = ensure_contrast(&colors.ascii_non_printable, p.bg, 3.0);
    colors
  }

  fn dark_colors(&self) -> SyntaxColors {
    // GHD uses a hand‑picked palette inspired by the theme's dark colours.
    if let SyntaxScheme::GHD = self {
      let fn_red = "#B03366";
      let l_purple = "#9470DB";
      let op_purple = "#c586c0";
      let d_yellow = "#E5B020";
      let blue = "#569CD6";
      let l_blue = "#4FC1FF";
      let pun_sh = "#7080A0";
      let white = "#A9B1D6";
      let l_white = "#C0CAF5";
      let grey = "#505A80";
      return SyntaxColors {
        mnemonic: fn_red.into(),
        register: l_purple.into(),
        number: d_yellow.into(),
        directive: op_purple.into(),
        label: l_blue.into(),
        default_text: white.into(),
        address: pun_sh.into(),
        hex_cell: white.into(),
        hex_cell_changed: "#B03366".into(),
        ascii_printable: l_white.into(),
        ascii_non_printable: grey.into(),
        stack_value: white.into(),
        reg_rip: fn_red.into(),
        reg_rsp_rbp: white.into(),
        reg_eflags: op_purple.into(),
        reg_fs_gs: blue.into(),
        reg_other: white.into(),
      };
    }

    let p = self.palette();
    let a = p.accent;
    // Boost accent saturation for syntax highlighting
    let a_sat = saturate(a, 1.4);
    // Slightly brighter version of accent for mnemonic/address
    let bright = lighten(&a_sat, 0.05);

    SyntaxColors {
      mnemonic: bright.clone(),
      register: rotate_hue(a, 45.0),
      number: rotate_hue(a, 110.0),
      directive: rotate_hue(a, -40.0),
      label: rotate_hue(a, 170.0),
      default_text: p.fg_main.into(),
      address: bright.clone(),
      hex_cell: p.fg_main.into(),
      hex_cell_changed: rotate_hue(a, -40.0),
      ascii_printable: rotate_hue(a, 110.0),
      ascii_non_printable: dim(p.fg_main, 0.45),
      stack_value: p.fg_main.into(),
      reg_rip: bright.clone(),
      reg_rsp_rbp: rotate_hue(a, 45.0),
      reg_eflags: rotate_hue(a, -40.0),
      reg_fs_gs: rotate_hue(a, 130.0),
      reg_other: p.fg_main.into(),
    }
  }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SyntaxColors {
  pub mnemonic: String,
  pub register: String,
  pub number: String,
  pub directive: String,
  pub label: String,
  pub default_text: String,
  pub address: String,
  pub hex_cell: String,
  pub hex_cell_changed: String,
  pub ascii_printable: String,
  pub ascii_non_printable: String,
  pub stack_value: String,
  pub reg_rip: String,
  pub reg_rsp_rbp: String,
  pub reg_eflags: String,
  pub reg_fs_gs: String,
  pub reg_other: String,
}

impl Default for SyntaxColors {
  fn default() -> Self {
    Self {
      mnemonic: "#569CD6".into(),
      register: "#DCDCAA".into(),
      number: "#B5CEA8".into(),
      directive: "#C586C0".into(),
      label: "#4EC9B0".into(),
      default_text: "#D4D4D4".into(),
      address: "#569CD6".into(),
      hex_cell: "#D4D4D4".into(),
      hex_cell_changed: "#F44747".into(),
      ascii_printable: "#B5CEA8".into(),
      ascii_non_printable: "#6A6A6A".into(),
      stack_value: "#D4D4D4".into(),
      reg_rip: "#569CD6".into(),
      reg_rsp_rbp: "#DCDCAA".into(),
      reg_eflags: "#C586C0".into(),
      reg_fs_gs: "#6A9955".into(),
      reg_other: "#D4D4D4".into(),
    }
  }
}

pub(crate) fn syntax_colors_if_changed(aps: &Arc<RwLock<AppState>>, seen: &SyntaxColors) -> Option<SyntaxColors> {
  let live = aps.read().set.syntax_colors.clone();
  if &live == seen { None } else { Some(live) }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct EditorSyntaxColors {
  pub keyword: String,
  pub builtin: String,
  pub type_: String,
  pub comment: String,
  pub string: String,
  pub number: String,
  pub section: String,
  pub directive: String,
}

impl EditorSyntaxColors {
  pub fn from_theme(name: &str) -> Self {
    match name {
      "Tokyo Night" => Self {
        keyword: "#89DDFF".into(),
        builtin: "#FFCB6B".into(),
        type_: "#FF5370".into(),
        comment: "#546E7A".into(),
        string: "#C3E88D".into(),
        number: "#F78C6C".into(),
        section: "#89DDFF".into(),
        directive: "#89DDFF".into(),
      },
      "VS Code Dark" => Self {
        keyword: "#569CD6".into(),
        builtin: "#DCDCAA".into(),
        type_: "#4EC9B0".into(),
        comment: "#6A9955".into(),
        string: "#CE9178".into(),
        number: "#B5CEA8".into(),
        section: "#C586C0".into(),
        directive: "#DCDCAA".into(),
      },
      "Monokai" => Self {
        keyword: "#F92672".into(),
        builtin: "#AE81FF".into(),
        type_: "#66D9EF".into(),
        comment: "#75715E".into(),
        string: "#E6DB74".into(),
        number: "#AE81FF".into(),
        section: "#F92672".into(),
        directive: "#A6E22E".into(),
      },
      "GHD" => Self {
        keyword: "#B03366".into(),
        builtin: "#569CD6".into(),
        type_: "#4FC1FF".into(),
        comment: "#505A80".into(),
        string: "#9470DB".into(),
        number: "#E5B020".into(),
        section: "#7080A0".into(),
        directive: "#C586C0".into(),
      },
      _ => Self::default(),
    }
  }

  pub const THEMES: &[&str] = &["Tokyo Night", "VS Code Dark", "Monokai", "Custom", "GHD"];
}

impl Default for EditorSyntaxColors {
  fn default() -> Self {
    Self {
      keyword: "#B03366".into(),
      builtin: "#569CD6".into(),
      type_: "#4FC1FF".into(),
      comment: "#505A80".into(),
      string: "#9470DB".into(),
      number: "#E5B020".into(),
      section: "#7080A0".into(),
      directive: "#C586C0".into(),
    }
  }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EditorConfig {
  pub binary: String,
  pub args: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AppSettings {
  /// Who a generated script credits in its header, or empty for "no preference".
  /// Read through [`Self::author_name`] rather than directly, so that the
  /// default is applied in one place instead of at every use.
  pub author: String,
  pub theme: Themes,
  #[serde(default)]
  pub active_custom_theme: Option<String>,
  pub dark_mode: bool,
  pub se_debug_privilage: bool,
  pub refresh_rate: u64, // ms, 0 = disabled
  pub freeze_rate: u64,  // ms, 0 = disabled
  pub scroll_step: u64,  // instructions / rows per wheel tick
  pub syntax: DisasmSyntax,
  pub favourites: Vec<FavProc>,
  pub auto_attach: bool,
  pub pause_on_attach: bool,
  #[serde(default)]
  pub syntax_match_theme: bool,
  #[serde(default)]
  pub syntax_scheme: SyntaxScheme,
  pub syntax_colors: SyntaxColors,
  pub editor: Option<EditorConfig>,
  #[serde(default)]
  pub debugger_font: String,
  #[serde(default)]
  pub editor_font: String,
  #[serde(default)]
  pub ui_font: String,
  #[serde(default)]
  pub editor_syntax_colors: EditorSyntaxColors,
  #[serde(default)]
  pub editor_syntax_theme: String,
  #[serde(default)]
  pub fill_nops: bool,
  #[serde(default)]
  pub resolve_symbols_on_attach: bool,
  /// Whether to inject the overlay automatically once a target is attached and
  /// its graphics stack has loaded.  Off by default: the overlay is on demand,
  /// and an automatic inject that guesses wrong is a surprise in the target.
  #[serde(default)]
  pub overlay_on_attach: bool,
  /// The in-target overlay's panel opacity, in percent of fully opaque.
  ///
  /// It scales the panel's *backgrounds* -- body, frames, buttons, tabs,
  /// hairlines -- and leaves its text and check marks opaque, so the setting
  /// answers "how much of the target can I see behind this" rather than "how hard
  /// is this to read".  Clamped to the overlay's own floor on the way out, so a
  /// hand-edited config cannot produce a panel that has vanished.
  #[serde(default = "default_overlay_opacity")]
  pub overlay_opacity: f64,
  /// Which colour theme the in-target overlay draws its panel in.
  #[serde(default)]
  pub overlay_theme: OverlayTheme,
  /// Whether the in-target overlay draws the pointer as part of its own frame.
  ///
  /// Off by default, and unlike the other overlay settings this one is also
  /// writable from the overlay's own toolbar: the field is the single owner of
  /// the value, and the toolbar's edit is routed back here through the command
  /// ring so the two views of it cannot drift apart.
  #[serde(default = "default_false")]
  pub overlay_draw_cursor: bool,
  /// Which shape the overlay draws its pointer in, read only while
  /// `overlay_draw_cursor` is set.
  #[serde(default)]
  pub overlay_cursor_style: OverlayCursorStyle,
  /// Whether an overlay-published hotkey is withheld from the target.
  ///
  /// The overlay sits inside the target's input path, so it is the only source
  /// that can see a key the target's own display never gets.  Consuming that
  /// press by default is what makes a hotkey a hotkey rather than a key the
  /// target also reacts to; the option exists for rows bound to keys the target
  /// needs, where letting the press through is the point.
  #[serde(default = "default_true")]
  pub overlay_consume_hotkeys: bool,
  /// Whether the studio's compiled document is drawn over the attached process.
  ///
  /// A gate of its own, separate from the panel's show/hide and from
  /// `overlay_draw_cursor`: the studio is content the user placed over the target,
  /// so it survives the panel being put away and is not affected by the pointer
  /// setting.  Published to the overlay as `studio_enabled`.
  #[serde(default = "default_true", alias = "studio_show_in_game")]
  pub studio_show_in_target: bool,
  #[serde(default)]
  pub notification_mode: NotificationMode,
  #[serde(default = "default_notification_duration")]
  pub notification_duration: f64,
  /// How to react when the attached target is detected dead.  See
  /// [`CrashCleanupMode`]; default `Ask` keeps the old interactive behaviour.
  #[serde(default)]
  pub crash_cleanup: CrashCleanupMode,
  #[serde(default)]
  pub addr_display: AddrDisplay,
  #[serde(default)]
  pub addr_display_fallback: AddrDisplay,
  /// Maximum rows an unselected xref route may cover. A selected xref is drawn
  /// across its full distance instead.
  #[serde(default = "default_xref_route_limit")]
  pub xref_route_limit: usize,
  #[serde(default)]
  pub restore_scanner_tabs: bool,
  #[serde(default)]
  pub pause_by_default: bool,
  #[serde(default)]
  pub restore_last_scroll: bool,
  #[serde(default)]
  pub last_scroll_path: Option<String>,
  #[serde(default)]
  pub deactivate_scripts_on_exit: bool,
  #[serde(default = "default_proc_tab")]
  pub proc_default_tab: u32,
  #[serde(default = "default_struct_compare_ptr_read_size")]
  pub struct_compare_ptr_read_size: usize,
  #[serde(default)]
  pub operation_mode: OperationMode,
  #[serde(default = "default_true")]
  pub log_to_file: bool,
  /// Which logging modules differ from their compiled-in default, keyed by
  /// `logcat::Module::key`.  Only deviations are stored, so a module added by a
  /// later build picks up its own default instead of inheriting whatever this
  /// build happened to ship.  Read it through `crate::logcat` rather than
  /// touching the mask directly.
  #[serde(default)]
  pub log_modules: std::collections::BTreeMap<String, bool>,
  /// Which hotkey backend to use; a `hotkeys::BackendKind` id.  Switching this
  /// needs a restart, because backends own OS resources for the session.
  #[serde(default = "default_hotkey_backend")]
  pub hotkey_backend: String,
  /// Poll interval for the X11 polling backend, in milliseconds.
  #[serde(default = "default_hotkey_poll_ms")]
  pub hotkey_poll_ms: u32,
  /// App-level hotkeys, one entry per bound function.
  #[serde(default)]
  pub global_hotkeys: Vec<GlobalHotkey>,
  /// Ordered side-panel layout, keyed by the three visual zones.  `None` means
  /// the user has never customised it, so the compiled-in defaults apply.
  #[serde(default)]
  pub side_panel: Option<PanelLayout>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelLayout {
  #[serde(default)]
  pub top: Vec<String>,
  #[serde(default)]
  pub middle: Vec<String>,
  #[serde(default)]
  pub bottom: Vec<String>,
}

/// One app-level hotkey binding: which function fires, and on which combo.
/// An empty `combo` means "this function has no hotkey".
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GlobalHotkey {
  /// `hotkeys::GlobalRow` id — a `GlobalFn` id such as `"stop_scan"`, or a scan
  /// verb such as `"rescan_between"`.
  pub function: String,
  /// Canonical combo, e.g. `"Control+Shift+F1"`.
  #[serde(default)]
  pub combo: String,
}

pub const SETTINGS_EXPORT_FORMAT: &str = "muramasa-settings-v1";

pub const SETTINGS_EXPORT_GROUPS: [&str; 10] = [
  "general",
  "appearance",
  "attach",
  "debugger",
  "scanner-scroll",
  "graphics",
  "editor",
  "hotkeys",
  "process",
  "advanced",
];

const SETTINGS_EXPORT_FIELDS: [(&str, &[&str]); 10] = [
  ("general", &["author", "refresh_rate", "freeze_rate", "scroll_step", "notification_mode", "notification_duration", "crash_cleanup", "log_to_file"]),
  ("appearance", &["theme", "active_custom_theme", "dark_mode", "debugger_font", "editor_font", "ui_font", "side_panel"]),
  ("attach", &["se_debug_privilage", "auto_attach", "pause_on_attach", "resolve_symbols_on_attach", "pause_by_default", "operation_mode"]),
  ("debugger", &["syntax", "syntax_match_theme", "syntax_scheme", "syntax_colors", "fill_nops", "addr_display", "addr_display_fallback", "xref_route_limit"]),
  ("scanner-scroll", &["restore_scanner_tabs", "restore_last_scroll", "last_scroll_path"]),
  ("graphics", &["overlay_on_attach", "overlay_opacity", "overlay_theme", "overlay_draw_cursor", "overlay_cursor_style", "overlay_consume_hotkeys", "studio_show_in_target"]),
  ("editor", &["editor", "editor_syntax_colors", "editor_syntax_theme"]),
  ("hotkeys", &["hotkey_backend", "hotkey_poll_ms", "global_hotkeys"]),
  ("process", &["favourites", "proc_default_tab"]),
  ("advanced", &["deactivate_scripts_on_exit", "struct_compare_ptr_read_size", "log_modules"]),
];

#[derive(Clone, Copy, Debug)]
pub struct SettingsExportSelection {
  groups: [bool; SETTINGS_EXPORT_GROUPS.len()],
}

impl Default for SettingsExportSelection {
  fn default() -> Self { Self::all() }
}

impl SettingsExportSelection {
  pub fn all() -> Self { Self { groups: [true; SETTINGS_EXPORT_GROUPS.len()] } }

  pub fn none() -> Self { Self { groups: [false; SETTINGS_EXPORT_GROUPS.len()] } }

  pub fn set(&mut self, group: &str, selected: bool) {
    if let Some(index) = SETTINGS_EXPORT_GROUPS.iter().position(|g| *g == group) {
      self.groups[index] = selected;
    }
  }

  pub fn group_names(&self) -> Vec<String> {
    SETTINGS_EXPORT_GROUPS
      .iter()
      .zip(self.groups)
      .filter_map(|(group, selected)| selected.then(|| group.to_string()))
      .collect()
  }

  fn contains(&self, group: &str) -> bool {
    SETTINGS_EXPORT_GROUPS.iter().position(|g| *g == group).and_then(|i| self.groups.get(i).copied()).unwrap_or(false)
  }
}

pub fn settings_export_group_label(group: &str) -> String {
  match group {
    "general" => Strings::SetTabGeneral.get(),
    "appearance" => Strings::SetTabAppearance.get(),
    "attach" => Strings::SetTabAttach.get(),
    "debugger" => Strings::SetTabDebugger.get(),
    "scanner-scroll" => Strings::SetTabScannerScroll.get(),
    "graphics" => Strings::SetTabGraphics.get(),
    "editor" => Strings::SetTabEditor.get(),
    "hotkeys" => Strings::SetTabHotkeys.get(),
    "process" => Strings::SetTabProcess.get(),
    "advanced" => Strings::SetTabAdvanced.get(),
    _ => group.to_string(),
  }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SettingsExportBundle {
  format: String,
  groups: Vec<String>,
  settings: serde_json::Value,
}

impl SettingsExportBundle {
  fn new(settings: &AppSettings, selection: &SettingsExportSelection) -> Result<Self, Box<dyn std::error::Error>> {
    let mut full = serde_json::to_value(settings)?;
    let source = full.as_object_mut().ok_or("Settings are not a JSON object")?;
    let mut chosen = serde_json::Map::new();
    for (group, fields) in SETTINGS_EXPORT_FIELDS {
      if !selection.contains(group) {
        continue;
      }
      for field in fields {
        if let Some(value) = source.remove(*field) {
          chosen.insert(field.to_string(), value);
        }
      }
    }
    if chosen.contains_key("theme") {
      sanitise_export_settings(&mut chosen);
    }
    Ok(Self { format: SETTINGS_EXPORT_FORMAT.into(), groups: selection.group_names(), settings: serde_json::Value::Object(chosen) })
  }

  fn overlay(self, base: &AppSettings) -> Result<AppSettings, Box<dyn std::error::Error>> {
    if self.format != SETTINGS_EXPORT_FORMAT {
      return Err(format!("Unsupported settings export format {:?}", self.format).into());
    }
    let patch = self.settings.as_object().ok_or("Settings export is not a JSON object")?;
    let mut merged = serde_json::to_value(base)?;
    let target = merged.as_object_mut().ok_or("Settings are not a JSON object")?;
    for group in &self.groups {
      let Some((_, fields)) = SETTINGS_EXPORT_FIELDS.iter().find(|(name, _)| name == group) else {
        return Err(format!("Unknown settings group {group}").into());
      };
      for field in *fields {
        if let Some(value) = patch.get(*field) {
          target.insert(field.to_string(), value.clone());
        }
      }
    }
    sanitise_export_settings(target);
    let mut settings: AppSettings = serde_json::from_value(merged)?;
    finish_import(settings)
  }
}

fn sanitise_export_settings(settings: &mut serde_json::Map<String, serde_json::Value>) {
  if settings.get("theme").and_then(|value| value.as_str()) == Some("Custom") {
    settings.insert("theme".into(), serde_json::Value::String("GHD".into()));
    settings.insert("active_custom_theme".into(), serde_json::Value::Null);
  }
}

fn finish_import(mut settings: AppSettings) -> Result<AppSettings, Box<dyn std::error::Error>> {
  if !modes::available(settings.operation_mode) {
    crate::log!("[settings] operation mode {:?} is not available yet; using External", settings.operation_mode);
    settings.operation_mode = OperationMode::External;
  }
  Ok(settings)
}

impl Default for AppSettings {
  fn default() -> Self {
    Self {
      theme: Themes::GHD,
      active_custom_theme: None,
      author: String::new(),
      dark_mode: true,
      se_debug_privilage: false,
      refresh_rate: 200,
      freeze_rate: 200,
      scroll_step: 3,
      syntax: DisasmSyntax::GHD,
      favourites: Vec::new(),
      auto_attach: false,
      pause_on_attach: false,
      syntax_match_theme: true,
      syntax_scheme: SyntaxScheme::default(),
      syntax_colors: SyntaxScheme::default().colors(true),
      editor: None,
      debugger_font: "Ubuntu Sans Mono".into(),
      editor_font: "Ubuntu Sans Mono".into(),
      ui_font: "Ubuntu Sans".into(),
      editor_syntax_colors: EditorSyntaxColors::default(),
      editor_syntax_theme: "GHD".into(),
      fill_nops: false,
      resolve_symbols_on_attach: false,
      overlay_on_attach: false,
      overlay_opacity: default_overlay_opacity(),
      overlay_theme: OverlayTheme::default(),
      overlay_draw_cursor: false,
      overlay_cursor_style: OverlayCursorStyle::default(),
      overlay_consume_hotkeys: true,
      studio_show_in_target: true,
      notification_mode: NotificationMode::default(),
      notification_duration: default_notification_duration(),
      crash_cleanup: CrashCleanupMode::default(),
      addr_display: AddrDisplay::default(),
      addr_display_fallback: AddrDisplay::Module,
      xref_route_limit: default_xref_route_limit(),
      restore_scanner_tabs: false,
      pause_by_default: false,
      restore_last_scroll: true,
      last_scroll_path: None,
      deactivate_scripts_on_exit: false,
      proc_default_tab: default_proc_tab(),
      struct_compare_ptr_read_size: default_struct_compare_ptr_read_size(),
      operation_mode: OperationMode::default(),
      log_to_file: true,
      log_modules: std::collections::BTreeMap::new(),
      hotkey_backend: default_hotkey_backend(),
      hotkey_poll_ms: default_hotkey_poll_ms(),
      global_hotkeys: Vec::new(),
      side_panel: None,
    }
  }
}

const fn default_true() -> bool { true }
const fn default_false() -> bool { false }
/// Grabbing is the historical default on X11; it is instant, and on a
/// compositor where it cannot work the backend falls back to in-app with a log
/// line.  Windows defaults to system-wide `RegisterHotKey` instead.
fn default_hotkey_backend() -> String { hotkeys::BackendKind::platform_default().id().to_string() }
const fn default_hotkey_poll_ms() -> u32 { 50 }
const fn default_notification_duration() -> f64 { 3.0 }
/// Fully opaque: a user who has never moved the slider sees the panel exactly
/// as it is drawn by default, rather than at some pre-tuned translucency that
/// would read as "the overlay broke" over a bright scene.
const fn default_overlay_opacity() -> f64 { 100.0 }
const fn default_proc_tab() -> u32 { 1 }
const fn default_struct_compare_ptr_read_size() -> usize { 1000 }
const fn default_xref_route_limit() -> usize { 40 }

impl AppSettings {
  /// The name a generated script is credited to.
  ///
  /// What the user typed, and this program's own authors when they have not typed
  /// anything. The default is deliberately *not* stored in the field: a blank
  /// field is a statement ("no preference"), so it has to survive a round trip
  /// through the config file without being quietly filled in -- and the
  /// substitution has to happen here, at the one place that knows both answers,
  /// rather than in a widget that would bake today's default into the file.
  pub fn author_name(&self) -> String {
    let typed = self.author.trim();
    if typed.is_empty() { format!("{} - {}", crate::CONSTS.author_ghd, crate::CONSTS.author_ken) } else { typed.to_string() }
  }

  /// Write this configuration to the app's canonical config file.
  pub fn export(&self) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let path = crate::CONSTS.conf_file.clone();
    self.export_to(&path)?;
    Ok(path)
  }

  /// Write this configuration to `path`.
  ///
  /// The one serializer for both the live config and a user-chosen export file,
  /// so the two can never drift into different formats.
  pub fn export_to(&self, path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)?;
    }
    let ron_string = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).map_err(|e| format!("Failed to serialize settings to RON, error: {}", e))?;
    std::fs::write(path, ron_string).map_err(|e| format!("Failed to write settings to {:?}, error: {}", path, e))?;
    Ok(())
  }

  pub fn export_settings_to(&self, path: &std::path::Path, selection: &SettingsExportSelection) -> Result<(), Box<dyn std::error::Error>> {
    let bundle = SettingsExportBundle::new(self, selection)?;
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)?;
    }
    let ron_string = ron::ser::to_string_pretty(&bundle, ron::ser::PrettyConfig::default()).map_err(|e| format!("Failed to serialize settings export to RON, error: {e}"))?;
    std::fs::write(path, ron_string).map_err(|e| format!("Failed to write settings export to {:?}, error: {e}", path))?;
    Ok(())
  }

  /// Switch the operation mode for this session and persist the choice.
  ///
  /// The three effects -- stored setting, global dispatch, config file -- are
  /// always wanted together, and two UI sites offer the switch (the settings
  /// dropdown and the header's mode glyph), so they are one owner here rather
  /// than a sequence each site repeats.
  pub fn set_operation_mode(&mut self, mode: OperationMode) {
    self.operation_mode = mode;
    black_box::set_operation_mode(Some(mode));
    let _ = self.export();
  }

  /// Read the app's canonical config file.
  pub fn import() -> Result<Self, Box<dyn std::error::Error>> { Self::import_from(&crate::CONSTS.conf_file) }

  /// Read a full configuration from `path`.
  pub fn import_from(path: &std::path::Path) -> Result<Self, Box<dyn std::error::Error>> {
    let file_content = Self::read_settings_file(path)?;
    let settings: Self = ron::from_str(&file_content).map_err(|e| {
      crate::log!("[settings] config import failed, falling back to defaults ({e}); user must re-pick operation mode");
      format!("Failed to parse RON from {:?}, error: {}", path, e)
    })?;
    finish_import(settings)
  }

  /// Read a user-chosen settings file, overlaying only the groups it contains.
  pub fn import_export_from(path: &std::path::Path, base: &Self) -> Result<Self, Box<dyn std::error::Error>> {
    let file_content = Self::read_settings_file(path)?;
    if let Ok(bundle) = ron::from_str::<SettingsExportBundle>(&file_content) {
      return bundle.overlay(base);
    }
    let settings: Self = ron::from_str(&file_content).map_err(|e| {
      crate::log!("[settings] config import failed, falling back to defaults ({e}); user must re-pick operation mode");
      format!("Failed to parse RON from {:?}, error: {}", path, e)
    })?;
    finish_import(settings)
  }

  fn read_settings_file(path: &std::path::Path) -> Result<String, Box<dyn std::error::Error>> {
    if !path.exists() {
      return Err(format!("Settings file {:?} does not exist", path).into());
    }
    std::fs::read_to_string(path).map_err(|e| format!("Failed to read settings from {:?}, error: {}", path, e).into())
  }
}

/// The text half of a settings row: title, plus a subtitle when the help text
/// is short enough to read under it. Longer explanations stay in the tooltip so
/// one row cannot turn a whole group into a paragraph.
fn row_text(title: &str, tip: Option<&str>) -> gtk::Box {
  let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
  text.set_hexpand(true);
  text.set_valign(gtk::Align::Center);
  let lbl = gtk::Label::new(Some(title));
  lbl.set_xalign(0.0);
  lbl.set_wrap(true);
  text.append(&lbl);
  if let Some(tip) = tip.filter(|t| t.chars().count() <= 80) {
    let sub = gtk::Label::new(Some(tip));
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    sub.add_css_class("caption");
    sub.add_css_class("dim-label");
    text.append(&sub);
  }
  text
}

/// One row of the settings window: title on the left, control on the right.
/// Every page builds its rows through this one owner, so alignment and spacing
/// cannot drift between pages.
fn settings_row(title: &str, tip: Option<&str>, control: &impl IsA<gtk::Widget>) -> gtk::ListBoxRow {
  let consts = crate::CONSTS.clone();
  let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  row.append(&row_text(title, tip));
  row.append(control);
  let lb_row = settings_widget_row(&row);
  if let Some(tip) = tip { lb_row.set_tooltip_text(Some(tip)); }
  lb_row
}

/// A row whose content is the widget itself rather than a title/control pair:
/// button strips, embedded lists, and anything else that fills its row.
fn settings_widget_row(control: &impl IsA<gtk::Widget>) -> gtk::ListBoxRow {
  let row = gtk::ListBoxRow::new();
  row.set_child(Some(control));
  row.set_activatable(false);
  row.set_selectable(false);
  row
}

/// A [`settings_row`] whose control is a switch: the shape every boolean
/// setting takes, because every one of them takes effect the moment it is
/// flipped. `on_toggle` is the only part that differs between them.
fn switch_row(title: &str, tip: Option<&str>, active: bool, on_toggle: impl Fn(bool) + 'static) -> gtk::ListBoxRow {
  let sw = gtk::Switch::new();
  sw.set_active(active);
  sw.connect_active_notify(move |sw| on_toggle(sw.is_active()));
  settings_row(title, tip, &sw)
}

/// One page's worth of content: the big page title, then groups of rows.
///
/// A page is a sequence of cards. `section` closes the current card and opens
/// the next one under its heading; `row` always lands in the current card, so
/// a page cannot accidentally leave a lone row outside the group it belongs to.
/// `finish` closes the last card and yields the widget the stack owns.
struct SettingsPage {
  root: gtk::Box,
  card: gtk::ListBox,
  rows: bool,
}

impl SettingsPage {
  fn new(title: &str) -> Self {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_margin_top(14);
    root.set_margin_bottom(18);
    root.set_margin_start(24);
    root.set_margin_end(24);
    let title_lbl = gtk::Label::new(Some(title));
    title_lbl.set_xalign(0.0);
    title_lbl.add_css_class("title-2");
    title_lbl.set_margin_bottom(12);
    root.append(&title_lbl);
    Self { root, card: Self::card(), rows: false }
  }

  fn card() -> gtk::ListBox {
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    list.set_margin_bottom(10);
    list
  }

  fn flush(&mut self) {
    if self.rows {
      let card = std::mem::replace(&mut self.card, Self::card());
      self.root.append(&card);
      self.rows = false;
    }
  }

  fn section(&mut self, title: &str) { self.section_with(title, None::<&gtk::Widget>); }

  /// A section whose heading carries an action, for groups whose list is
  /// operated on as a whole (the Remove buttons of the process lists).
  fn section_with<W: IsA<gtk::Widget>>(&mut self, title: &str, action: Option<&W>) {
    self.flush();
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.set_margin_top(6);
    head.set_margin_bottom(6);
    let lbl = gtk::Label::new(Some(title));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    lbl.add_css_class("heading");
    head.append(&lbl);
    if let Some(action) = action {
      let w = action.upcast_ref::<gtk::Widget>();
      w.set_valign(gtk::Align::Center);
      head.append(w);
    }
    self.root.append(&head);
  }

  fn row(&mut self, row: &gtk::ListBoxRow) {
    self.card.append(row);
    self.rows = true;
  }

  fn widget(&mut self, w: &impl IsA<gtk::Widget>) {
    self.flush();
    self.root.append(w);
  }

  /// A card holding one full-width control that has no title of its own:
  /// button strips, embedded lists, colour grids.
  fn widget_card(&mut self, w: &impl IsA<gtk::Widget>) {
    self.flush();
    let card = Self::card();
    card.append(&settings_widget_row(w));
    self.root.append(&card);
  }

  fn note(&mut self, text: &str) {
    self.flush();
    let lbl = gtk::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_margin_top(6);
    lbl.set_margin_start(2);
    lbl.add_css_class("caption");
    lbl.add_css_class("dim-label");
    self.root.append(&lbl);
  }

  fn finish(mut self) -> gtk::Box {
    self.flush();
    self.root
  }
}

/// The settings window's chrome: navigation list on the left, pages on the
/// right.
///
/// A page and its navigation row are added by the same call, so the two can
/// never disagree about what exists. Selection is the only way the stack
/// changes: the navigation list ignores the wheel, which leaves wheel over it
/// scrolling the list instead of switching pages.
struct SettingsShell {
  root: gtk::Box,
  nav: gtk::ListBox,
  stack: gtk::Stack,
  ids: Rc<RefCell<Vec<&'static str>>>,
}

impl SettingsShell {
  fn new() -> Self {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);

    let nav = gtk::ListBox::new();
    nav.set_selection_mode(gtk::SelectionMode::Single);
    nav.set_activate_on_single_click(true);
    nav.set_valign(gtk::Align::Start);
    nav.add_css_class("navigation-sidebar");

    let side = gtk::ScrolledWindow::new();
    side.set_hscrollbar_policy(gtk::PolicyType::Never);
    side.set_vscrollbar_policy(gtk::PolicyType::Automatic);
    side.set_width_request(210);
    side.add_css_class("settings-sidebar");
    side.set_child(Some(&nav));

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    root.append(&side);
    root.append(&stack);

    let ids: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    {
      let ids = ids.clone();
      let stack = stack.clone();
      nav.connect_row_selected(move |_, row| {
        let Some(row) = row else { return };
        if let Some(id) = ids.borrow().get(row.index() as usize) {
          stack.set_visible_child_name(id);
        }
      });
    }

    Self { root, nav, stack, ids }
  }

  fn add(&self, id: &'static str, title: &str, page: &impl IsA<gtk::Widget>) {
    let row = gtk::ListBoxRow::new();
    let lbl = gtk::Label::new(Some(title));
    lbl.set_xalign(0.0);
    row.set_child(Some(&lbl));
    self.nav.append(&row);
    self.ids.borrow_mut().push(id);
    self.stack.add_named(page, Some(id));
  }

  fn select_first(&self) {
    if let Some(row) = self.nav.row_at_index(0) {
      self.nav.select_row(Some(&row));
    }
  }

  fn finish(self) -> gtk::Box { self.root }
}

/// One scrollable page of the settings stack.
///
/// The window is resizable, so a page has to survive being shown in less space
/// than its rows need: the vertical scrollbar keeps every row reachable, and
/// `propagate-natural-height` is what lets the stack's natural size -- and so
/// the height the window opens at -- follow the page rather than the viewport.
fn settings_scroll(content: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
  let sw = gtk::ScrolledWindow::new();
  sw.set_hscrollbar_policy(gtk::PolicyType::Never);
  sw.set_vscrollbar_policy(gtk::PolicyType::Automatic);
  sw.set_propagate_natural_height(true);
  sw.set_hexpand(true);
  sw.set_vexpand(true);
  sw.set_child(Some(content));
  sw
}

/// The inner list of a bounded colour grid: rows keep the settings spacing but
/// the enclosing card, not this list, draws the border.
fn settings_sublist() -> gtk::ListBox {
  let list = gtk::ListBox::new();
  list.set_selection_mode(gtk::SelectionMode::None);
  list.add_css_class("settings-sublist");
  list
}

/// The remove action of the process sublists: a bin icon in the section
/// heading, carrying the action as its tooltip now that there is no text.
fn remove_entry_button() -> gtk::Button {
  let btn = gtk::Button::from_icon_name("user-trash-symbolic");
  btn.set_tooltip_text(Some(&Strings::SetBtnRemove.get()));
  btn
}

/// The scrolling frame around a syntax-colour grid.  The Debugger and Editor
/// pages show the same kind of list, so its bounds -- low enough that the
/// whole page fits the window it opens in, high enough to show a useful
/// stretch of colours when the window is taller -- are stated once.
fn colour_grid_scroll(list: &gtk::ListBox) -> gtk::ScrolledWindow {
  let sw = gtk::ScrolledWindow::new();
  sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
  sw.set_min_content_height(140);
  sw.set_max_content_height(240);
  sw.set_propagate_natural_height(true);
  sw.set_child(Some(list));
  sw
}

/// The scrolling frame around one of the process lists, bounded so both
/// lists fit on the Process page at the size the window opens at.
fn process_list_scroll(list: &gtk::ListBox) -> gtk::ScrolledWindow {
  let sw = gtk::ScrolledWindow::new();
  sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
  sw.set_min_content_height(120);
  sw.set_max_content_height(200);
  sw.set_propagate_natural_height(true);
  sw.set_child(Some(list));
  sw
}

/// The height the settings window opens at: roomy enough for the pages whose
/// rows fit on one screen, and short enough that the window still reads as a
/// window rather than a surface.  A longer page scrolls within itself.
const SETTINGS_OPEN_HEIGHT: i32 = 750;

/// Give every dropdown in the settings window one width.
///
/// A `GtkDropDown` sizes itself to its selected item, so no two of them agree
/// and a longer item can only be picked into a control too narrow to show it.
/// The one width that fits them all is the widest item any of them can select:
/// each item is measured with the dropdown's own pango layout, plus the chrome
/// around the text, which the selected item's own measurement yields.  They
/// also stop expanding into leftover row space, which would otherwise push
/// each past that width by a different amount.
///
/// This runs from the window's realize, which sits before the first draw and
/// before the size the window opens at is settled, so the widths are in place
/// before anything is seen.  The open size is taken after they are: wider rows
/// can wrap their titles a line more, and the tallest page is only measurable
/// once every page's rows have their final width.
///
/// The height is the natural height of the tallest page, but never more than
/// [`SETTINGS_OPEN_HEIGHT`]: the window should sit on the desktop rather than
/// fill it, and a page with more rows than that scrolls, which is what the
/// per-page scroller is for.  It still never exceeds the smallest monitor, so
/// the target cannot make the window taller than the screen it appears on.
fn unify_dropdown_widths(win: &gtk::ApplicationWindow) {
  let mut dds = Vec::new();
  collect_dropdowns(win.upcast_ref::<gtk::Widget>(), &mut dds);
  let mut uniform = 0;
  for dd in &dds {
    let Some(list) = dd.model().and_then(|m| m.downcast_ref::<gtk::StringList>().cloned()) else { continue };
    let items: Vec<String> = (0..list.n_items()).filter_map(|i| list.string(i).map(|s| s.to_string())).collect();
    if items.is_empty() { continue; }
    let sel = dd.selected_item().and_then(|i| i.downcast_ref::<gtk::StringObject>().map(|s| s.string().to_string())).unwrap_or_else(|| items[0].clone());
    let chrome = dd.measure(gtk::Orientation::Horizontal, -1).1 - dd.create_pango_layout(Some(sel.as_str())).pixel_size().0;
    for s in &items {
      uniform = uniform.max(chrome + dd.create_pango_layout(Some(s.as_str())).pixel_size().0);
    }
  }
  for dd in &dds {
    dd.set_hexpand(false);
    dd.set_width_request(uniform);
  }
  let full = win.measure(gtk::Orientation::Horizontal, -1).1;
  win.set_default_width(full);
  let nat = win.measure(gtk::Orientation::Vertical, full).1;
  let mons = WidgetExt::display(win).monitors();
  let cap = (0..mons.n_items())
    .filter_map(|i| mons.item(i).and_then(|m| m.downcast::<gtk::gdk::Monitor>().ok()))
    .map(|m| m.geometry().height())
    .min()
    .unwrap_or(i32::MAX) - 100;
  win.set_default_height(nat.min(SETTINGS_OPEN_HEIGHT).min(cap));
}

/// Depth-first walk for every dropdown under a widget.
fn collect_dropdowns(w: &gtk::Widget, out: &mut Vec<gtk::DropDown>) {
  if let Some(dd) = w.downcast_ref::<gtk::DropDown>() {
    out.push(dd.clone());
  }
  let mut child = w.first_child();
  while let Some(c) = child {
    collect_dropdowns(&c, out);
    child = c.next_sibling();
  }
}

fn mk_font_picker(label: &str, initial: &str, aps: Arc<RwLock<AppState>>, provider: &gtk::CssProvider, selector: &'static str, mono: bool, field: fn(&mut AppSettings) -> &mut String) -> gtk::ListBoxRow {
  let presets: [&str; 5] = ["Default (system)", "Ubuntu Sans Mono", "Ubuntu Sans", "monospace", "Custom\u{2026}"];
  let CUSTOM_IDX: usize = 4;
  let sel = if initial.is_empty() { 0 } else { presets.iter().position(|p| *p == initial).unwrap_or(CUSTOM_IDX) };
  let aps_c = aps.clone();

  let dd = gtk::DropDown::from_strings(&presets);
  dd.set_selected(sel as u32);

  let entry = gtk::Entry::new();
  entry.set_placeholder_text(Some("Font family name"));
  if sel == CUSTOM_IDX {
    entry.set_text(initial);
  }
  entry.set_visible(sel == CUSTOM_IDX);

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
  vbox.append(&dd);
  vbox.append(&entry);

  fn set_font(aps: &Arc<RwLock<AppState>>, provider: &gtk::CssProvider, selector: &str, mono: bool, font: &str, field: fn(&mut AppSettings) -> &mut String) {
    let v = font.trim().to_string();
    apply_font_css(provider, selector, &v, mono);
    *field(&mut aps.write().set) = v;
    let _ = aps.read().set.export();
  }

  {
    let aps = aps_c.clone();
    let provider_w = send_wrapper::SendWrapper::new(provider.clone());
    let entry_c = entry.clone();
    dd.connect_selected_notify(move |dd_| {
      let sel = dd_.selected() as usize;
      let is_custom = sel == CUSTOM_IDX;
      entry_c.set_visible(is_custom);
      if !is_custom {
        entry_c.set_text("");
        // "Default (system)" stores empty string; other presets store as-is.
        let val = if presets[sel] == "Default (system)" { "" } else { presets[sel] };
        set_font(&aps, &provider_w, selector, mono, val, field);
      } else {
        let txt = entry_c.text().to_string();
        if !txt.is_empty() {
          set_font(&aps, &provider_w, selector, mono, &txt, field);
        }
      }
    });
  }

  {
    let aps = aps_c.clone();
    let provider_w = send_wrapper::SendWrapper::new(provider.clone());
    let dd_c = dd.clone();
    entry.connect_changed(move |e| {
      let txt = e.text().to_string();
      if !txt.is_empty() && dd_c.selected() != CUSTOM_IDX as u32 {
        dd_c.set_selected(CUSTOM_IDX as u32);
      }
      if dd_c.selected() == CUSTOM_IDX as u32 && !txt.is_empty() {
        set_font(&aps, &provider_w, selector, mono, &txt, field);
      }
    });
  }

  settings_row(label, None, &vbox)
}

fn current_custom_theme(aps: &Arc<RwLock<AppState>>) -> CustomTheme {
  let name = aps.read().set.active_custom_theme.clone();
  name.and_then(|name| THEME_FILES.read().get(&name).cloned()).unwrap_or_default()
}

fn apply_appearance(aps: &Arc<RwLock<AppState>>, css_provider: &send_wrapper::SendWrapper<gtk::CssProvider>) {
  let (theme, dark, recompute_syntax) = {
    let guard = aps.read();
    (guard.set.theme, guard.set.dark_mode, guard.set.syntax_match_theme && guard.set.syntax_scheme != SyntaxScheme::Custom)
  };
  let custom = current_custom_theme(aps);
  theme.set_with_custom(css_provider, Some(Themes::scheme_from_bool(dark)), &custom);
  if recompute_syntax {
    let mut guard = aps.write();
    guard.set.syntax_colors = guard.set.syntax_scheme.colors(dark);
  }
  let _ = aps.read().refresh.ch.0.send(());
}

fn ensure_custom_active(aps: &Arc<RwLock<AppState>>, name: &str) {
  let mut guard = aps.write();
  guard.set.theme = Themes::Custom;
  guard.set.active_custom_theme = Some(name.to_string());
  if guard.set.syntax_match_theme {
    guard.set.syntax_scheme = SyntaxScheme::Custom;
  }
}

fn ensure_custom_theme(aps: &Arc<RwLock<AppState>>) -> String {
  let active = aps.read().set.active_custom_theme.clone();
  if let Some(name) = active {
    if THEME_FILES.read().get(&name).is_some() {
      return name;
    }
  }
  if let Some(name) = THEME_FILES.read().names().first().cloned() {
    return name;
  }
  match THEME_FILES.write().create_from_theme("Custom", CustomTheme::default()) {
    Ok(name) => name,
    Err(e) => {
      crate::log!("[themes] could not create the default custom theme: {e}");
      "Custom".into()
    }
  }
}

fn built_in_theme_list() -> Vec<Themes> {
  (0..Themes::list().len())
    .filter_map(Themes::from_repr)
    .filter(|theme| !matches!(theme, Themes::System | Themes::Adwaita | Themes::Custom))
    .collect()
}

#[derive(Clone)]
struct ThemeEditor {
  aps: Arc<RwLock<AppState>>,
  provider: Rc<send_wrapper::SendWrapper<gtk::CssProvider>>,
  win: gtk::ApplicationWindow,
  entries: Rc<RefCell<Vec<(&'static str, gtk::Entry)>>>,
  source: gtk::TextView,
  status: gtk::Label,
  active_dd: gtk::DropDown,
  theme_dd: Rc<RefCell<Option<gtk::DropDown>>>,
  syncing: Rc<Cell<bool>>,
}

impl ThemeEditor {
  fn name(&self) -> String { self.aps.read().set.active_custom_theme.clone().unwrap_or_else(|| "Custom".into()) }

  fn dark(&self) -> bool { self.aps.read().set.dark_mode }

  fn set_status(&self, message: &str, error: bool) {
    self.status.set_label(message);
    if error {
      self.status.add_css_class("error");
    } else {
      self.status.remove_css_class("error");
    }
  }

  fn cache(&self, theme: &CustomTheme) { THEME_FILES.write().cache(&self.name(), theme); }

  fn select_custom(&self) {
    let name = self.name();
    ensure_custom_active(&self.aps, &name);
    if let Some(dd) = self.theme_dd.borrow().as_ref() {
      if dd.selected() != Themes::Custom as u32 {
        dd.set_selected(Themes::Custom as u32);
      }
    }
  }

  fn refresh_entries(&self, theme: &CustomTheme) {
    self.syncing.set(true);
    let dark = self.dark();
    for (var, entry) in self.entries.borrow().iter() {
      entry.set_text(theme.palette(dark).get(var));
      entry.remove_css_class("error");
    }
    self.syncing.set(false);
  }

  fn refresh_source(&self, theme: &CustomTheme) {
    self.syncing.set(true);
    self.source.buffer().set_text(&theme.palette_css());
    self.syncing.set(false);
  }

  fn refresh_active_dropdown(&self) {
    self.syncing.set(true);
    let names = THEME_FILES.read().names();
    let labels = names.iter().map(String::as_str).collect::<Vec<&str>>();
    self.active_dd.set_model(Some(&gtk::StringList::new(&labels)));
    if names.is_empty() {
      self.syncing.set(false);
      return;
    }
    let active = self.aps.read().set.active_custom_theme.clone();
    let index = names.iter().position(|name| Some(name) == active.as_ref()).unwrap_or(0);
    self.active_dd.set_selected(index as u32);
    self.syncing.set(false);
  }

  fn refresh(&self) {
    let theme = current_custom_theme(&self.aps);
    self.refresh_entries(&theme);
    self.refresh_source(&theme);
    self.refresh_active_dropdown();
    self.set_status("", false);
  }

  fn apply_loaded(&self, theme: CustomTheme) {
    self.cache(&theme);
    self.select_custom();
    apply_appearance(&self.aps, &self.provider);
    self.refresh_entries(&theme);
    self.refresh_source(&theme);
    self.set_status(&Strings::SetThemeUnsaved.get(), false);
  }

  fn save(&self) {
    let name = self.name();
    let theme = current_custom_theme(&self.aps);
    match THEME_FILES.write().replace(&name, &theme) {
      Ok(()) => {
        self.refresh_active_dropdown();
        self.set_status(&Strings::SetThemeSaved.get(), false);
      }
      Err(e) => self.set_status(&e, true),
    }
  }
}

fn theme_colour_row(editor: ThemeEditor, label: &str, var: &'static str) -> gtk::ListBoxRow {
  let entry = gtk::Entry::new();
  entry.set_hexpand(true);
  let swatch = gtk::Box::new(gtk::Orientation::Vertical, 0);
  swatch.add_css_class("theme-swatch");
  swatch.add_css_class(var);
  let control = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  control.append(&entry);
  control.append(&swatch);
  editor.entries.borrow_mut().push((var, entry.clone()));

  {
    let editor = editor.clone();
    let entry_c = entry.clone();
    entry.connect_changed(move |_| {
      if editor.syncing.get() {
        return;
      }
      let value = entry_c.text().to_string();
      if let Err(e) = validate_css_colour(&value) {
        entry_c.add_css_class("error");
        editor.set_status(&e.to_string(), true);
        return;
      }
      let mut theme = current_custom_theme(&editor.aps);
      if let Err(e) = theme.palette_mut(editor.dark()).set(var, value) {
        entry_c.add_css_class("error");
        editor.set_status(&e.to_string(), true);
        return;
      }
      entry_c.remove_css_class("error");
      editor.cache(&theme);
      editor.select_custom();
      apply_appearance(&editor.aps, &editor.provider);
      editor.syncing.set(true);
      editor.source.buffer().set_text(&theme.palette_css());
      editor.syncing.set(false);
      editor.set_status(&Strings::SetThemeUnsaved.get(), false);
    });
  }

  {
    let editor = editor.clone();
    entry.connect_activate(move |_| editor.save());
  }

  settings_row(label, Some(var), &control)
}

pub fn settings_win(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>, css_provider: &gtk::CssProvider, dbg_font_css: &gtk::CssProvider, ed_font_css: &gtk::CssProvider, ui_font_css: &gtk::CssProvider) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Settings) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).modal(true).resizable(true).title(&Strings::SetTitle.get()).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Settings, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let shell = SettingsShell::new();

  let scheme_dd_handle: Rc<RefCell<Option<gtk::DropDown>>> = Default::default();
  let css_tag_table: Rc<RefCell<Option<gtk::TextTagTable>>> = Rc::default();

  // ── General page ──
  {
    let mut page = SettingsPage::new(&Strings::SetTabGeneral.get());
    let export_selection = Rc::new(RefCell::new(SettingsExportSelection::all()));

    // ── Behaviour ──
    page.section("Behaviour");

    // Refresh rate spinner
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.refresh_rate as f64, 0.0, 10000.0, 50.0, 500.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.connect_value_changed(move |s| {
        aps_c.write().set.refresh_rate = s.value() as u64;
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row(&Strings::SetLblRefreshRate.get(), None, &spin));
    }

    // Freeze rate spinner
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.freeze_rate as f64, 0.0, 10000.0, 50.0, 500.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.connect_value_changed(move |s| {
        aps_c.write().set.freeze_rate = s.value() as u64;
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row(&Strings::SetLblFreezeRate.get(), None, &spin));
    }

    // Scroll step spinner
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.scroll_step as f64, 1.0, 100.0, 1.0, 10.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.connect_value_changed(move |s| {
        aps_c.write().set.scroll_step = s.value() as u64;
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row(&Strings::SetLblScrollStep.get(), None, &spin));
    }

    // ── Notifications ──
    page.section("Notifications");

    // Notification style and toast duration share one control: the duration is
    // only meaningful for the toast style, so it rides in the same row.
    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(NotificationMode::list());
      dd.set_selected(aps_c.read().set.notification_mode.to_index());
      let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 4);
      let adj = gtk::Adjustment::new(aps_c.read().set.notification_duration, 0.5, 10.0, 0.5, 0.5, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 0.0, 1);
      spin.set_width_chars(4);
      block_spin_wheel(&spin);
      spin.set_tooltip_text(Some("Toast duration in seconds"));
      let sec_lbl = gtk::Label::new(Some("sec"));
      let visible_on_toast = NotificationMode::from_index(dd.selected()) == NotificationMode::Toast;
      spin.set_visible(visible_on_toast);
      sec_lbl.set_visible(visible_on_toast);
      hbox.append(&dd);
      hbox.append(&spin);
      hbox.append(&sec_lbl);
      dd.connect_selected_notify({
        let aps_c = aps_c.clone();
        let spin = spin.clone();
        let sec_lbl = sec_lbl.clone();
        move |dd| {
          aps_c.write().set.notification_mode = NotificationMode::from_index(dd.selected());
          let _ = aps_c.read().set.export();
          let show = NotificationMode::from_index(dd.selected()) == NotificationMode::Toast;
          spin.set_visible(show);
          sec_lbl.set_visible(show);
        }
      });
      spin.connect_value_changed({
        let aps_c = aps_c.clone();
        move |s| {
          aps_c.write().set.notification_duration = s.value();
          let _ = aps_c.read().set.export();
        }
      });
      page.row(&settings_row("Notification style", None, &hbox));
    }

    // ── Logging ──
    page.section("Logging");

    // Log output to file (takes effect immediately for the current
    // session; the session log file is kept in the config dir, newest 10)
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.log_to_file;
      page.row(&switch_row("Log output to file", Some("Keep a per-session log file in the config dir (newest 10 kept). All console output is captured, including lines whose logging module is switched off in the Debug Log window."), active, move |v| {
        aps_c.write().set.log_to_file = v;
        crate::set_log_file_enabled(v);
        let _ = aps_c.read().set.export();
      }));
    }

    // ── Script credit ──
    page.section("Script credit");

    // The name generated scripts are credited to. A text box rather than a
    // dropdown because there is no list to choose from: the only two values
    // anybody wants are "the project's authors" (blank) and their own name.
    {
      let aps_c = aps.clone();
      let entry = gtk::Entry::new();
      entry.set_hexpand(true);
      entry.set_text(&aps_c.read().set.author);
      entry.set_placeholder_text(Some(&aps_c.read().set.author_name()));
      entry.set_tooltip_text(Some(&Strings::SetTipAuthor.get()));
      entry.connect_changed(move |e| {
        let text = e.text().to_string();
        {
          let mut guard = aps_c.write();
          if guard.set.author == text {
            return;
          }
          guard.set.author = text;
        }
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row(&Strings::SetLblAuthor.get(), None, &entry));
    }

    page.section("Files");

    // The two folders the user has to be able to reach. Both are here rather
    // than buried in a menu because "where do I put the plugin I just
    // downloaded" is a question the app can answer in one click, and a question
    // answered in one click is worth more than a paragraph in a readme.
    //
    // They open the folder rather than a file picker pointed at it, on purpose:
    // the next action is a drag and drop or a paste, and a file dialog gets in
    // the way of that.
    {
      let win_c = win.clone();
      let aps_f = aps.clone();
      let hbox = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
      hbox.set_homogeneous(true);
      hbox.set_hexpand(true);

      let cfg_btn = gtk::Button::with_label(&Strings::SetBtnOpenConfig.get());
      cfg_btn.set_hexpand(true);
      cfg_btn.set_tooltip_text(Some(&Strings::SetTipOpenConfig.get()));
      {
        let win_b = win_c.clone();
        let aps_b = aps_f.clone();
        cfg_btn.connect_clicked(move |_| {
          let dir = crate::CONSTS.conf_dir.clone();
          if let Err(msg) = kutility::gtk::GTKutility::open_folder(&dir) {
            crate::ui::gtk::notify::notify(&win_b, &aps_b, kutility::UIMessage::new("Folder", msg));
          }
        });
      }
      hbox.append(&cfg_btn);

      let plg_btn = gtk::Button::with_label(&Strings::SetBtnOpenPlugins.get());
      plg_btn.set_hexpand(true);
      plg_btn.set_tooltip_text(Some(&Strings::SetTipOpenPlugins.get()));
      {
        let win_b = win_c.clone();
        let aps_b = aps_f.clone();
        plg_btn.connect_clicked(move |_| {
          let dir = crate::CONSTS.plugins_dir.clone();
          if let Err(msg) = kutility::gtk::GTKutility::open_folder(&dir) {
            crate::ui::gtk::notify::notify(&win_b, &aps_b, kutility::UIMessage::new("Folder", msg));
          }
        });
      }
      hbox.append(&plg_btn);

      page.widget_card(&hbox);
    }

    page.section(&Strings::SetExportGroups.get());
    {
      let group_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
      let grid = gtk::Grid::builder().column_spacing(consts.ipad).row_spacing(4).build();
      for (i, group) in SETTINGS_EXPORT_GROUPS.iter().enumerate() {
        let check = gtk::CheckButton::with_label(&settings_export_group_label(group));
        check.set_active(true);
        let selection = export_selection.clone();
        let group = *group;
        check.connect_toggled(move |button| selection.borrow_mut().set(group, button.is_active()));
        grid.attach(&check, (i % 2) as i32, (i / 2) as i32, 1, 1);
      }
      group_box.append(&grid);

      let controls = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
      let all_btn = gtk::Button::with_label(&Strings::SetBtnExportAll.get());
      let selection = export_selection.clone();
      all_btn.connect_clicked(move |_| *selection.borrow_mut() = SettingsExportSelection::all());
      let none_btn = gtk::Button::with_label(&Strings::SetBtnExportNone.get());
      let selection = export_selection.clone();
      none_btn.connect_clicked(move |_| *selection.borrow_mut() = SettingsExportSelection::none());
      controls.append(&all_btn);
      controls.append(&none_btn);
      group_box.append(&controls);

      let tip = gtk::Label::new(Some(&Strings::SetExportTip.get()));
      tip.set_xalign(0.0);
      tip.set_wrap(true);
      tip.add_css_class("caption");
      tip.add_css_class("dim-label");
      group_box.append(&tip);
      page.widget_card(&group_box);
    }

    {
      let aps_c = aps.clone();
      let win_c = win.clone();
      let css_provider_w = Rc::new(send_wrapper::SendWrapper::new(css_provider.clone()));
      let dbg_font_css_w = Rc::new(send_wrapper::SendWrapper::new(dbg_font_css.clone()));
      let ed_font_css_w = Rc::new(send_wrapper::SendWrapper::new(ed_font_css.clone()));
      let ui_font_css_w = Rc::new(send_wrapper::SendWrapper::new(ui_font_css.clone()));

      let actions = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
      actions.set_homogeneous(true);
      actions.set_hexpand(true);

      // Import and export are the same file format as the live config, because
      // they go through the same two owners (`import_from` / `export_to`); the
      // only difference is which path they name.
      let import_btn = gtk::Button::with_label(&Strings::SetBtnImport.get());
      import_btn.set_tooltip_text(Some(&Strings::SetTipImport.get()));
      {
        let aps_c2 = aps_c.clone();
        let win_c2 = win_c.clone();
        let css_provider_w2 = css_provider_w.clone();
        let dbg_font_css_w2 = dbg_font_css_w.clone();
        let ed_font_css_w2 = ed_font_css_w.clone();
        let ui_font_css_w2 = ui_font_css_w.clone();
        import_btn.connect_clicked(move |_| {
          let dialog = gtk::FileDialog::builder().title(&Strings::SetImportTitle.get()).build();
          let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
          let conf_filter = gtk::FileFilter::new();
          conf_filter.add_pattern("*.conf");
          conf_filter.add_pattern("*.ron");
          conf_filter.set_name(Some(&Strings::SetSettingsFilter.get()));
          let _ = filters.append(&conf_filter);
          let all_filter = gtk::FileFilter::new();
          all_filter.add_pattern("*");
          all_filter.set_name(Some(&Strings::SetAllFilesFilter.get()));
          let _ = filters.append(&all_filter);
          dialog.set_filters(Some(&filters));
          dialog.set_default_filter(Some(&conf_filter));
          let aps_c3 = aps_c2.clone();
          let win_c3 = win_c2.clone();
          let css_provider_w3 = css_provider_w2.clone();
          let dbg_font_css_w3 = dbg_font_css_w2.clone();
          let ed_font_css_w3 = ed_font_css_w2.clone();
          let ui_font_css_w3 = ui_font_css_w2.clone();
          dialog.open(Some(&win_c2), None::<&gtk::gio::Cancellable>, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else {
              crate::log!("[settings] import ignored: the chosen location has no local path");
              return;
            };
            let base = aps_c3.read().set.clone();
            match AppSettings::import_export_from(&path, &base) {
              Ok(set) => {
                apply_live(&aps_c3, set, &css_provider_w3, &dbg_font_css_w3, &ed_font_css_w3, &ui_font_css_w3);
                crate::log!("[settings] imported {}", path.display());
                win_c3.close();
              }
              Err(e) => {
                crate::log!("[settings] import failed: {e}");
                crate::ui::gtk::notify::notify(&win_c3, &aps_c3, kutility::UIMessage::new(Strings::SetImportFailed.get(), e.to_string()));
              }
            }
          });
        });
      }
      actions.append(&import_btn);

      let export_btn = gtk::Button::with_label(&Strings::SetBtnExport.get());
      export_btn.set_tooltip_text(Some(&Strings::SetTipExport.get()));
      {
        let aps_c2 = aps_c.clone();
        let win_c2 = win_c.clone();
        export_btn.connect_clicked(move |_| {
          let dialog = gtk::FileDialog::builder().title(&Strings::SetExportTitle.get()).initial_name("muramasa.conf").build();
          let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
          let conf_filter = gtk::FileFilter::new();
          conf_filter.add_pattern("*.conf");
          conf_filter.set_name(Some(&Strings::SetSettingsFilter.get()));
          let _ = filters.append(&conf_filter);
          dialog.set_filters(Some(&filters));
          dialog.set_default_filter(Some(&conf_filter));
          // The in-memory config is the live one: every widget on these pages
          // writes through to it as it changes, so exporting it is exporting
          // what the user is looking at rather than what was last loaded.  It is
          // read at save time, not when the dialog opened, so a setting changed
          // while the picker was up is still in the file.
          let aps_c3 = aps_c2.clone();
          let win_c3 = win_c2.clone();
          let selection_c = export_selection.clone();
          dialog.save(Some(&win_c2), None::<&gtk::gio::Cancellable>, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else {
              crate::log!("[settings] export ignored: the chosen location has no local path");
              return;
            };
            let set = aps_c3.read().set.clone();
            match set.export_settings_to(&path, &selection_c.borrow()) {
              Ok(()) => crate::log!("[settings] exported {}", path.display()),
              Err(e) => {
                crate::log!("[settings] export failed: {e}");
                crate::ui::gtk::notify::notify(&win_c3, &aps_c3, kutility::UIMessage::new(Strings::SetExportFailed.get(), e.to_string()));
              }
            }
          });
        });
      }
      actions.append(&export_btn);
      page.widget_card(&actions);

      let btn = gtk::Button::with_label(&Strings::SetBtnReset.get());
      btn.add_css_class("destructive-action");
      btn.set_hexpand(true);
      btn.connect_clicked(move |_| {
        // The button labels go through the strings table like every other word
        // the user can read. Hardcoding "Cancel" and "Reset" here left the only
        // two un-obfuscated strings in the app sitting on the one control that
        // can wipe the user's configuration.
        let cancel_lbl = Strings::DlgBtnCancel.get();
        let reset_lbl = Strings::SetResetConfirmDo.get();
        let dlg = gtk::AlertDialog::builder().modal(true).message(&Strings::SetResetConfirm.get()).buttons([cancel_lbl.as_str(), reset_lbl.as_str()]).default_button(1).cancel_button(0).build();
        let aps_c2 = aps_c.clone();
        let win_c2 = win_c.clone();
        let css_provider_w2 = css_provider_w.clone();
        let dbg_font_css_w2 = dbg_font_css_w.clone();
        let ed_font_css_w2 = ed_font_css_w.clone();
        let ui_font_css_w2 = ui_font_css_w.clone();
        dlg.choose(Some(&win_c), None::<&gtk::gio::Cancellable>, move |res| {
          if res == Ok(1) {
            apply_live(&aps_c2, AppSettings::default(), &css_provider_w2, &dbg_font_css_w2, &ed_font_css_w2, &ui_font_css_w2);
            win_c2.close();
          }
        });
      });
      page.widget_card(&btn);
    }

    page.note("Import and reset replace the running configuration and close this window; export writes only the checked settings groups. Custom theme CSS is exported separately from Appearance.");

    shell.add("general", &Strings::SetTabGeneral.get(), &settings_scroll(&page.finish()));
  }

  {
    let mut page = SettingsPage::new(&Strings::SetTabAppearance.get());
    let editor_handle: Rc<RefCell<Option<ThemeEditor>>> = Rc::default();
    let theme_dd_handle: Rc<RefCell<Option<gtk::DropDown>>> = Rc::default();

    page.section(&Strings::SetThemeAppearance.get());
    {
      let aps_c = aps.clone();
      let provider = Rc::new(send_wrapper::SendWrapper::new(css_provider.clone()));
      let editor_handle_c = editor_handle.clone();
      let active = aps_c.read().set.dark_mode;
      page.row(&switch_row(&Strings::SetCbDarkMode.get(), None, active, move |v| {
        {
          let mut guard = aps_c.write();
          guard.set.dark_mode = v;
          if guard.set.syntax_match_theme && guard.set.syntax_scheme != SyntaxScheme::Custom {
            guard.set.syntax_colors = guard.set.syntax_scheme.colors(v);
          }
        }
        apply_appearance(&aps_c, &provider);
        let _ = aps_c.read().set.export();
        if let Some(editor) = editor_handle_c.borrow().as_ref() {
          editor.refresh();
        }
      }));
    }
    {
      let aps_c = aps.clone();
      let provider = Rc::new(send_wrapper::SendWrapper::new(css_provider.clone()));
      let editor_handle_c = editor_handle.clone();
      let theme_dd = gtk::DropDown::builder().model(&gtk::StringList::new(&Themes::list().iter().map(|s| s.as_str()).collect::<Vec<&str>>())).selected(aps_c.read().set.theme as u32).build();
      *theme_dd_handle.borrow_mut() = Some(theme_dd.clone());
      theme_dd.connect_selected_notify({
        let aps_c = aps_c.clone();
        let provider = provider.clone();
        move |dd| {
          let theme = Themes::from_repr(dd.selected() as usize).unwrap_or_default();
          if aps_c.read().set.theme == theme {
            return;
          }
          let name = if theme == Themes::Custom { Some(ensure_custom_theme(&aps_c)) } else { None };
          {
            let mut guard = aps_c.write();
            guard.set.theme = theme;
            guard.set.active_custom_theme = name;
            if guard.set.syntax_match_theme {
              guard.set.syntax_scheme = SyntaxScheme::from_theme(theme);
              if theme != Themes::Custom {
                guard.set.syntax_colors = guard.set.syntax_scheme.colors(guard.set.dark_mode);
              }
            }
          }
          apply_appearance(&aps_c, &provider);
          let _ = aps_c.read().set.export();
          if let Some(editor) = editor_handle_c.borrow().as_ref() {
            editor.refresh();
          }
        }
      });
      page.row(&settings_row(&Strings::SetLblTheme.get(), None, &theme_dd));
    }

    page.section(&Strings::SetThemeFonts.get());
    page.row(&mk_font_picker(&Strings::SetLblUiFont.get(), &aps.read().set.ui_font, aps.clone(), ui_font_css, "window", false, |s: &mut AppSettings| &mut s.ui_font));
    page.row(&mk_font_picker(&Strings::SetLblDbgFont.get(), &aps.read().set.debugger_font, aps.clone(), dbg_font_css, ".dbg-mono", true, |s: &mut AppSettings| &mut s.debugger_font));
    page.row(&mk_font_picker(&Strings::SetLblEdFont.get(), &aps.read().set.editor_font, aps.clone(), ed_font_css, ".ed-mono", true, |s: &mut AppSettings| &mut s.editor_font));

    page.section(&Strings::SetThemeCustom.get());
    ensure_custom_theme(&aps);
    let names = THEME_FILES.read().names();
    let labels = names.iter().map(String::as_str).collect::<Vec<&str>>();
    let active_dd = gtk::DropDown::from_strings(&labels);
    page.row(&settings_row(&Strings::SetLblActiveTheme.get(), None, &active_dd));

    let source_themes = built_in_theme_list();
    let source_labels = source_themes.iter().map(ToString::to_string).collect::<Vec<String>>();
    let source_dd = gtk::DropDown::from_strings(&source_labels.iter().map(String::as_str).collect::<Vec<&str>>());
    source_dd.set_selected(source_themes.iter().position(|t| *t == Themes::GHD).unwrap_or(0) as u32);
    let copy_btn = gtk::Button::with_label(&Strings::SetBtnCopyTheme.get());
    {
      let sources = source_themes.clone();
      let source_dd_c = source_dd.clone();
      let editor_handle_c = editor_handle.clone();
      copy_btn.connect_clicked(move |_| {
        let theme = sources.get(source_dd_c.selected() as usize).copied().unwrap_or(Themes::GHD);
        let Some(editor) = editor_handle_c.borrow().as_ref().cloned() else { return };
        match CustomTheme::from_theme(theme) {
          Ok(theme) => editor.apply_loaded(theme),
          Err(e) => editor.set_status(&e.to_string(), true),
        }
      });
    }
    let source_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
    source_box.append(&source_dd);
    source_box.append(&copy_btn);
    page.row(&settings_row(&Strings::SetLblSourceTheme.get(), Some(&Strings::SetTipSourceTheme.get()), &source_box));

    let status = gtk::Label::new(Some(""));
    status.set_xalign(0.0);
    let source = gtk::TextView::new();
    source.add_css_class("ed-mono");
    source.set_wrap_mode(gtk::WrapMode::None);
    source.set_top_margin(8);
    source.set_bottom_margin(8);
    source.set_left_margin(8);
    source.set_right_margin(8);
    setup_css_highlighting(&source.buffer(), &aps.read().set.editor_syntax_colors);
    *css_tag_table.borrow_mut() = Some(source.buffer().tag_table());
    let editor = ThemeEditor {
      aps: aps.clone(),
      provider: Rc::new(send_wrapper::SendWrapper::new(css_provider.clone())),
      win: win.clone(),
      entries: Rc::default(),
      source: source.clone(),
      status: status.clone(),
      active_dd: active_dd.clone(),
      theme_dd: theme_dd_handle.clone(),
      syncing: Rc::default(),
    };
    *editor_handle.borrow_mut() = Some(editor.clone());

    let colour_rows: [(&str, &'static str); 11] = [
      (&Strings::SetThemeBgMain.get(), "bg-main"),
      (&Strings::SetThemeBgSecondary.get(), "bg-secondary"),
      (&Strings::SetThemeFgMain.get(), "fg-main"),
      (&Strings::SetThemeFgSecondary.get(), "fg-secondary"),
      (&Strings::SetThemeAccent.get(), "accent"),
      (&Strings::SetThemeAccentFg.get(), "accent-fg"),
      (&Strings::SetThemeDanger.get(), "danger"),
      (&Strings::SetThemeBorder.get(), "border"),
      (&Strings::SetThemeBgDisabled.get(), "bg-disabled"),
      (&Strings::SetThemeFgDisabled.get(), "fg-disabled"),
      (&Strings::SetThemeIconColor.get(), "icon-color"),
    ];
    for (label, var) in colour_rows {
      page.row(&theme_colour_row(editor.clone(), label, var));
    }

    {
      let editor_c = editor.clone();
      let names_c = names.clone();
      active_dd.connect_selected_notify(move |dd| {
        if editor_c.syncing.get() {
          return;
        }
        let Some(name) = names_c.get(dd.selected() as usize).cloned() else { return };
        if editor_c.aps.read().set.theme == Themes::Custom && editor_c.aps.read().set.active_custom_theme.as_ref() == Some(&name) {
          return;
        }
        ensure_custom_active(&editor_c.aps, &name);
        apply_appearance(&editor_c.aps, &editor_c.provider);
        let _ = editor_c.aps.read().set.export();
        let theme = current_custom_theme(&editor_c.aps);
        editor_c.refresh_entries(&theme);
        editor_c.refresh_source(&theme);
        editor_c.set_status("", false);
      });
    }

    {
      let editor_c = editor.clone();
      source.buffer().connect_changed(move |buffer| {
        if editor_c.syncing.get() {
          return;
        }
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        match CustomTheme::from_css(&text).and_then(|theme| theme.validate().map(|_| theme)) {
          Ok(theme) => {
            editor_c.cache(&theme);
            editor_c.select_custom();
            apply_appearance(&editor_c.aps, &editor_c.provider);
            editor_c.refresh_entries(&theme);
            editor_c.set_status(&Strings::SetThemeUnsaved.get(), false);
          }
          Err(e) => editor_c.set_status(&e.to_string(), true),
        }
      });
    }

    page.widget_card(&source);
    page.widget_card(&status);

    let save_btn = gtk::Button::with_label(&Strings::SetBtnSaveTheme.get());
    {
      let editor_c = editor.clone();
      save_btn.connect_clicked(move |_| editor_c.save());
    }

    let import_btn = gtk::Button::with_label(&Strings::SetBtnImportTheme.get());
    {
      let editor_c = editor.clone();
      let win_c = win.clone();
      import_btn.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title(&Strings::SetImportThemeTitle.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let css_filter = gtk::FileFilter::new();
        css_filter.add_pattern("*.css");
        css_filter.set_name(Some(&Strings::SetThemeFilter.get()));
        let _ = filters.append(&css_filter);
        let all_filter = gtk::FileFilter::new();
        all_filter.add_pattern("*");
        all_filter.set_name(Some(&Strings::SetAllFilesFilter.get()));
        let _ = filters.append(&all_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&css_filter));
        let editor_c2 = editor_c.clone();
        dialog.open(Some(&win_c), None::<&gtk::gio::Cancellable>, move |res| {
          let Ok(file) = res else { return };
          let Some(path) = file.path() else { return };
          match THEME_FILES.write().import(&path) {
            Ok(name) => {
              ensure_custom_active(&editor_c2.aps, &name);
              apply_appearance(&editor_c2.aps, &editor_c2.provider);
              let _ = editor_c2.aps.read().set.export();
              editor_c2.refresh();
            }
            Err(e) => crate::ui::gtk::notify::notify(&editor_c2.win, &editor_c2.aps, kutility::UIMessage::new(Strings::SetImportThemeFailed.get(), e)),
          }
        });
      });
    }

    let export_btn = gtk::Button::with_label(&Strings::SetBtnExportTheme.get());
    {
      let editor_c = editor.clone();
      let win_c = win.clone();
      export_btn.connect_clicked(move |_| {
        let name = editor_c.name();
        let dialog = gtk::FileDialog::builder().title(&Strings::SetExportThemeTitle.get()).initial_name(format!("{name}.css")).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let css_filter = gtk::FileFilter::new();
        css_filter.add_pattern("*.css");
        css_filter.set_name(Some(&Strings::SetThemeFilter.get()));
        let _ = filters.append(&css_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&css_filter));
        let editor_c2 = editor_c.clone();
        dialog.save(Some(&win_c), None::<&gtk::gio::Cancellable>, move |res| {
          let Ok(file) = res else { return };
          let Some(path) = file.path() else { return };
          match THEME_FILES.read().export(&name, &path) {
            Ok(()) => crate::log!("[themes] exported {}", path.display()),
            Err(e) => crate::ui::gtk::notify::notify(&editor_c2.win, &editor_c2.aps, kutility::UIMessage::new(Strings::SetExportThemeFailed.get(), e)),
          }
        });
      });
    }

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
    actions.set_homogeneous(true);
    actions.set_hexpand(true);
    actions.append(&save_btn);
    actions.append(&import_btn);
    actions.append(&export_btn);
    page.widget_card(&actions);
    page.note(&Strings::SetThemeNote.get());

    editor.refresh();
    shell.add("appearance", &Strings::SetTabAppearance.get(), &settings_scroll(&page.finish()));
  }

  // ── Attach page ──
  //
  // Everything that governs how the next attach behaves: which mechanism it
  // uses, and what is done to the target on the way in.
  {
    let mut page = SettingsPage::new(&Strings::SetTabAttach.get());

    // Operation-mode dropdown.  It goes through the same owner as the
    // header's glyph, so a change made here asks the same question and
    // reconnects through the new mode just as the header does.
    {
      let mode_names: Vec<String> = modes::ALL.iter().map(|m| m.to_string()).collect();
      let dd = gtk::DropDown::from_strings(&mode_names.iter().map(String::as_str).collect::<Vec<_>>());
      dd.set_selected(modes::index(aps.read().set.operation_mode));
      dd.connect_selected_notify({
        let aps_c = aps.clone();
        let win_c = win.clone();
        let dd_c = dd.clone();
        move |dd| {
          let Some(mode) = modes::ALL.get(dd.selected() as usize).copied() else { return };
          let dd_revert = dd_c.clone();
          let aps_r = aps_c.clone();
          modes::request_switch(Some(win_c.upcast_ref()), &aps_c, mode, move |applied| {
            // A cancelled switch leaves the dropdown showing the mode that is
            // actually in force.
            if !applied {
              dd_revert.set_selected(modes::index(aps_r.read().set.operation_mode));
            }
          });
        }
      });
      page.row(&settings_row(&Strings::SetLblBackend.get(), None, &dd));
    }

    // Auto Attach switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.auto_attach;
      page.row(&switch_row(&Strings::SetCbAutoAttach.get(), None, active, move |v| {
        aps_c.write().set.auto_attach = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // Pause on attach switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.pause_on_attach;
      page.row(&switch_row(&Strings::SetCbPauseOnAttach.get(), None, active, move |v| {
        aps_c.write().set.pause_on_attach = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // Resolve symbols on attach switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.resolve_symbols_on_attach;
      page.row(&switch_row("Resolve native symbols on attach", None, active, move |v| {
        aps_c.write().set.resolve_symbols_on_attach = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // Inject graphics module on attach switch.
    //
    // Off by default and deliberately so: injection is on demand, and an
    // automatic one that guesses the wrong render backend is a surprise in a
    // target the user did not ask to modify.  When on, the worker waits for the
    // graphics stack (see `overlay_host::graphics_ready`) before mapping.
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.overlay_on_attach;
      page.row(&switch_row("Inject graphics module on attach", Some("When a target is attached and its graphics stack is up, map the graphics module (hooks/present + overlay + studio drawing) automatically. Off by default; the Overlay menu injects on demand."), active, move |v| {
        aps_c.write().set.overlay_on_attach = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // ── Crash cleanup ──
    //
    // What to do once the worker notices the target died.  `Ask` raises a box
    // offering to end the stale process; the two non-interactive modes act on
    // their own so an unattended session never waits on a dialog.
    page.section("Crash cleanup");
    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(CrashCleanupMode::list());
      dd.set_selected(aps_c.read().set.crash_cleanup.to_index());
      dd.connect_selected_notify(move |dd| {
        let mode = CrashCleanupMode::from_index(dd.selected());
        aps_c.write().set.crash_cleanup = mode;
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row(
        "When the target crashes",
        Some("Ask offers to terminate the dead target; Auto-terminate ends it silently; Disabled only detaches."),
        &dd,
      ));
    }
    page.note("The operation mode governs every read, write, breakpoint, pause and register access of the session. \"Don't ask for this PID again\" lasts for this session only.");

    shell.add("attach", &Strings::SetTabAttach.get(), &settings_scroll(&page.finish()));
  }

  // ── Debugger page ──
  {
    let mut page = SettingsPage::new(&Strings::SetTabDebugger.get());

    page.section("Disassembly");

    // Disassembly syntax dropdown
    {
      let aps_c = aps.clone();
      let syntax_dd = gtk::DropDown::from_strings(&DisasmSyntax::list().iter().map(|s| s.as_str()).collect::<Vec<&str>>());
      syntax_dd.set_selected(aps_c.read().set.syntax as u32);
      syntax_dd.connect_selected_notify(move |dd| {
        let v = match dd.selected() {
          0 => DisasmSyntax::GHD,
          1 => DisasmSyntax::Intel,
          2 => DisasmSyntax::Gas,
          3 => DisasmSyntax::Nasm,
          _ => DisasmSyntax::default(),
        };
        aps_c.write().set.syntax = v;
        let _ = aps_c.read().set.export();
        // Push the new syntax to the live Accessor(s) so the disassembly pane
        // picks it up without a restart.  The pane renders from the shared
        // Accessor (AppState.d) and the ptrace handle, so both are updated.
        if let Some(d) = aps_c.read().d.clone() {
          d.write().set_syntax(v);
        }
        if let Some(h) = aps_c.read().dbg_handle.clone() {
          let _ = h.set_syntax(v);
        }
      });
      page.row(&settings_row(&Strings::SetLblDisasmSyntax.get(), None, &syntax_dd));
    }

    // Address display mode dropdown
    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(AddrDisplay::list());
      dd.set_selected(aps_c.read().set.addr_display.to_index());
      dd.connect_selected_notify(move |dd| {
        aps_c.write().set.addr_display = AddrDisplay::from_index(dd.selected());
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row("Address display", None, &dd));
    }

    // Address display fallback dropdown
    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(AddrDisplay::list());
      dd.set_selected(aps_c.read().set.addr_display_fallback.to_index());
      dd.connect_selected_notify(move |dd| {
        aps_c.write().set.addr_display_fallback = AddrDisplay::from_index(dd.selected());
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row("Address fallback", None, &dd));
    }

    // Xref route limit spinner
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.xref_route_limit as f64, 1.0, 1000.0, 1.0, 10.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.set_tooltip_text(Some("Maximum rows an unselected xref route spans; a selected xref spans the full view"));
      spin.connect_value_changed(move |s| {
        aps_c.write().set.xref_route_limit = s.value().max(1.0) as usize;
        let _ = aps_c.read().set.export();
        crate::ui::gtk::dbg::reload_xref_gutters();
      });
      page.row(&settings_row("Xref route limit", Some("Unselected xref lines stop after this many rows"), &spin));
    }

    // Syntax scheme dropdown
    {
      let aps_c = aps.clone();
      let scheme_names: Vec<&str> = ["GHD", "MidNightNavy", "CrimsonDusk", "Forest", "AmberTerminal", "Arctic", "Sand", "SlateOcean", "RoseQuartz", "MossStone", "VioletDusk", "CopperAsh", "IceSteel", "Ember", "TealFog", "Adwaita", "Custom"].to_vec();
      let scheme_dd = gtk::DropDown::builder().model(&gtk::StringList::new(&scheme_names)).selected(aps_c.read().set.syntax_scheme as u32).build();
      scheme_dd.set_sensitive(!aps_c.read().set.syntax_match_theme);
      *scheme_dd_handle.borrow_mut() = Some(scheme_dd.clone());

      // Colour grid built once; buttons stored so we can update them
      let colour_specs: [(&String, fn(&SyntaxColors) -> &str, fn(&mut SyntaxColors) -> &mut String); 17] = [
        (&Strings::SetColorMnemonic.get(), |s| &s.mnemonic, |s| &mut s.mnemonic),
        (&Strings::SetColorRegister.get(), |s| &s.register, |s| &mut s.register),
        (&Strings::SetColorNumber.get(), |s| &s.number, |s| &mut s.number),
        (&Strings::SetColorDirective.get(), |s| &s.directive, |s| &mut s.directive),
        (&Strings::SetColorLabel.get(), |s| &s.label, |s| &mut s.label),
        (&Strings::SetColorDefaultText.get(), |s| &s.default_text, |s| &mut s.default_text),
        (&Strings::SetColorAddress.get(), |s| &s.address, |s| &mut s.address),
        (&Strings::SetColorHexCell.get(), |s| &s.hex_cell, |s| &mut s.hex_cell),
        (&Strings::SetColorHexCellChanged.get(), |s| &s.hex_cell_changed, |s| &mut s.hex_cell_changed),
        (&Strings::SetColorAsciiPrintable.get(), |s| &s.ascii_printable, |s| &mut s.ascii_printable),
        (&Strings::SetColorAsciiNonPrintable.get(), |s| &s.ascii_non_printable, |s| &mut s.ascii_non_printable),
        (&Strings::SetColorStackValue.get(), |s| &s.stack_value, |s| &mut s.stack_value),
        (&Strings::SetColorRIP.get(), |s| &s.reg_rip, |s| &mut s.reg_rip),
        (&Strings::SetColorRSPRBP.get(), |s| &s.reg_rsp_rbp, |s| &mut s.reg_rsp_rbp),
        (&Strings::SetColorEFLAGS.get(), |s| &s.reg_eflags, |s| &mut s.reg_eflags),
        (&Strings::SetColorFSGS.get(), |s| &s.reg_fs_gs, |s| &mut s.reg_fs_gs),
        (&Strings::SetColorOther.get(), |s| &s.reg_other, |s| &mut s.reg_other),
      ];

      let colour_rows = settings_sublist();

      // Guard flag: prevents connect_rgba_notify from switching to Custom
      // when we're programmatically applying a scheme via set_rgba.
      let applying_scheme: Arc<parking_lot::Mutex<bool>> = Arc::new(parking_lot::Mutex::new(false));

      let mut buttons_local: Vec<gtk::ColorDialogButton> = Vec::new();
      let mut getters_local: Vec<fn(&SyntaxColors) -> &str> = Vec::new();

      let color_dialog = gtk::ColorDialog::new();

      for &(name, get, set) in colour_specs.iter() {
        getters_local.push(get);

        let hex = get(&aps.read().set.syntax_colors).to_string();
        let rgba = gtk::gdk::RGBA::parse(&hex).unwrap();
        let btn = gtk::ColorDialogButton::builder().rgba(&rgba).dialog(&color_dialog).build();

        let aps_c = aps.clone();
        let scheme_dd_c = scheme_dd.clone();
        let applying_c = applying_scheme.clone();
        btn.connect_rgba_notify(move |b| {
          if *applying_c.lock() {
            return;
          } // bulk‑apply, skip auto‑switch
          let hex = kutility::colour::Rgb::from_rgba(&b.rgba()).to_hex();
          let was_custom;
          {
            let mut aps = aps_c.write();
            was_custom = aps.set.syntax_scheme == SyntaxScheme::Custom;
            if !was_custom {
              aps.set.syntax_scheme = SyntaxScheme::Custom;
            }
            *set(&mut aps.set.syntax_colors) = hex;
            let _ = aps.set.export();
          } // write lock released
          let _ = aps_c.read().refresh.ch.0.send(());
          if !was_custom {
            scheme_dd_c.set_selected(SyntaxScheme::Custom as u32);
          }
        });

        buttons_local.push(btn.clone());
        colour_rows.append(&settings_row(name, None, &btn));
      }

      // Move button references into scheme handler via SendWrapper
      let buttons_sw = send_wrapper::SendWrapper::new(buttons_local);
      let getters_sw = send_wrapper::SendWrapper::new(getters_local);
      let aps_c2 = aps.clone();
      scheme_dd.connect_notify(Some("selected"), move |dd, _| {
        let scheme = SyntaxScheme::from_repr(dd.selected() as usize).unwrap_or_default();
        let colors;
        {
          let mut aps = aps_c2.write();
          aps.set.syntax_scheme = scheme;
          if scheme != SyntaxScheme::Custom {
            colors = Some(scheme.colors(aps.set.dark_mode));
            aps.set.syntax_colors = colors.as_ref().unwrap().clone();
          } else {
            colors = None;
          }
          let _ = aps.set.export();
        } // write lock released before set_rgba
        if let Some(colors) = colors {
          *applying_scheme.lock() = true;
          for (i, btn) in buttons_sw.iter().enumerate() {
            let hex = getters_sw[i](&colors);
            if let Ok(rgba) = gtk::gdk::RGBA::parse(hex) {
              btn.set_rgba(&rgba);
            }
          }
          *applying_scheme.lock() = false;
        }
        let _ = aps_c2.read().refresh.ch.0.send(());
      });

      // Match syntax to theme switch row
      page.section("Syntax colours");
      {
        let aps_c = aps.clone();
        let scheme_dd_h = scheme_dd_handle.clone();
        let active = aps_c.read().set.syntax_match_theme;

        page.row(&switch_row(&Strings::SetCbSyntaxMatchTheme.get(), None, active, move |v| {
          let mut aps = aps_c.write();
          aps.set.syntax_match_theme = v;
          if v {
            let theme = aps.set.theme;
            let scheme = SyntaxScheme::from_theme(theme);
            aps.set.syntax_scheme = scheme;
            aps.set.syntax_colors = scheme.colors(aps.set.dark_mode);
          }
          let _ = aps.set.export();
          drop(aps);
          let _ = aps_c.read().refresh.ch.0.send(());
          if let Some(dd) = scheme_dd_h.borrow().as_ref() {
            dd.set_sensitive(!v);
          }
        }));
      }

      page.row(&settings_row(&Strings::SetLblSyntaxScheme.get(), None, &scheme_dd));

      let sw = colour_grid_scroll(&colour_rows);
      page.widget_card(&sw);
    }

    shell.add("debugger", &Strings::SetTabDebugger.get(), &settings_scroll(&page.finish()));
  }

  // ── Scanner & Scroll page ──
  //
  // What the scanner and the disassembly scroll restore on restart, and how
  // the scanner treats a running target by default.  Two sections because they
  // are two panels; one page because two options each is not a page's worth.
  {
    let mut page = SettingsPage::new(&Strings::SetTabScannerScroll.get());

    // ── Scanner ──
    page.section("Scanner");

    // Restore scanner tabs on restart switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.restore_scanner_tabs;
      page.row(&switch_row(&Strings::SetCbRestoreTabs.get(), None, active, move |v| {
        aps_c.write().set.restore_scanner_tabs = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // Pause target while scanning by default switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.pause_by_default;
      page.row(&switch_row(&Strings::SetCbPauseDefault.get(), Some(&Strings::SetTipPauseDefault.get()), active, move |v| {
        aps_c.write().set.pause_by_default = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // ── Scroll ──
    page.section("Scroll");

    // Restore last scroll on restart switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.restore_last_scroll;
      page.row(&switch_row(&Strings::SetCbRestoreScroll.get(), None, active, move |v| {
        aps_c.write().set.restore_last_scroll = v;
        let _ = aps_c.read().set.export();
      }));
    }

    // Deactivate active scripts on exit switch
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.deactivate_scripts_on_exit;
      page.row(&switch_row(&Strings::SetCbDeactivateScripts.get(), Some(&Strings::SetTipDeactivateScripts.get()), active, move |v| {
        aps_c.write().set.deactivate_scripts_on_exit = v;
        let _ = aps_c.read().set.export();
      }));
    }

    shell.add("scanner-scroll", &Strings::SetTabScannerScroll.get(), &settings_scroll(&page.finish()));
  }

  // ── Graphics page ──
  //
  // What Muramasa draws inside a target once the graphics module is injected:
  // the overlay's panel -- whether it is up, how opaque it is, which colours it
  // is drawn in, and the pointer it draws -- and the studio's shapes.  These
  // are the settings a user changes while a target is running, which is what
  // keeps them out of General.
  {
    let mut page = SettingsPage::new(&Strings::SetTabGraphics.get());

    page.section("Overlay");

    // Whether the overlay's panel is up in the target.
    //
    // This is not a setting the config owns: the overlay's on-screen state is
    // a fact of the region, which its own keys change without asking the host,
    // so the switch mirrors it rather than writing it.  A flip runs the click
    // toggle -- the one path without the cross-press guard, since a click here
    // has no second report to reconcile with, unlike the hotkey's press.
    {
      let aps_c = aps.clone();
      let sw = gtk::Switch::new();
      let injected = aps_c.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed);
      // Nothing injected means no region to ask or to bring up, so the switch
      // starts off and greyed; the poll below lifts both when an attach does.
      sw.set_sensitive(injected);
      sw.set_active(injected && black_box::overlay::is_shown());
      let handler = {
        let aps_c = aps_c.clone();
        sw.connect_active_notify(move |_| {
          if !aps_c.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed) {
            return;
          }
          let _ = crate::ui::gtk::overlay::toggle_shown(&aps_c);
        })
      };
      page.row(&settings_row("Show overlay", Some("Bring the overlay's panel up in the target, or put it away. Requires the graphics module to be injected."), &sw));

      // Keep the switch on the truth: the overlay comes and goes by its own
      // keys as well, so the poll resyncs it.  The resync is signal-blocked --
      // it is a display update, not a toggle -- and the weak reference ends
      // the poll with the window instead of keeping the switch alive past its
      // close.
      let sw_weak = sw.downgrade();
      let aps_p = aps_c.clone();
      gtk::glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
        let Some(sw) = sw_weak.upgrade() else { return gtk::glib::ControlFlow::Break };
        let injected = aps_p.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed);
        sw.set_sensitive(injected);
        let shown = injected && black_box::overlay::is_shown();
        if sw.is_active() != shown {
          sw.block_signal(&handler);
          sw.set_active(shown);
          sw.unblock_signal(&handler);
        }
        gtk::glib::ControlFlow::Continue
      });
    }

    // The overlay's appearance: how opaque its panel is, and which colours it
    // is drawn in.  Published straight to the target on every change, which is
    // the whole point of the pair: both are things the user moves while the
    // target is running, and a change that needed a re-inject would not be worth
    // having.  With nothing injected the write is a no-op -- the settings are
    // saved either way, and the next tick or the next show publishes them.
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.overlay_opacity, 30.0, 100.0, 5.0, 10.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 0.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.set_tooltip_text(Some("Percent of fully opaque (30-100)"));
      spin.connect_value_changed(move |s| {
        aps_c.write().set.overlay_opacity = s.value();
        let _ = aps_c.read().set.export();
        crate::ui::gtk::overlay::push_appearance(&aps_c);
      });
      page.row(&settings_row("Overlay opacity", Some("Transparency of the overlay panel. Only its backgrounds fade; text and check marks stay readable."), &spin));
    }

    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(OverlayTheme::list());
      dd.set_selected(aps_c.read().set.overlay_theme.to_index());
      dd.connect_selected_notify(move |dd| {
        aps_c.write().set.overlay_theme = OverlayTheme::from_index(dd.selected());
        let _ = aps_c.read().set.export();
        crate::ui::gtk::overlay::push_appearance(&aps_c);
      });
      page.row(&settings_row("Overlay theme", Some("Colour theme the overlay panel is drawn in"), &dd));
    }

    // The pointer the overlay draws, and its shape.
    //
    // The switch and the picker are bound to the same two settings the
    // overlay's own toolbar writes, so the toolbar's edit lands on these
    // widgets the next time this window opens -- the config is the single owner
    // of the value, and both surfaces are views of it.
    {
      let aps_c = aps.clone();
      let dd = gtk::DropDown::from_strings(OverlayCursorStyle::list());
      dd.set_selected(aps_c.read().set.overlay_cursor_style.to_index());
      dd.set_tooltip_text(Some("Shape the overlay draws the pointer in"));
      // Greyed out with the switch, like the overlay's own picker: a shape
      // chosen while nothing is drawn would look like it had no effect.
      dd.set_sensitive(aps_c.read().set.overlay_draw_cursor);
      {
        let dd_c = dd.clone();
        let aps_c2 = aps_c.clone();
        page.row(&switch_row("Draw cursor", Some("Draw the pointer as part of the overlay. Useful when the target hides its own cursor, or when the compositor's pointer does not show over the target."), aps_c.read().set.overlay_draw_cursor, move |on| {
          dd_c.set_sensitive(on);
          aps_c2.write().set.overlay_draw_cursor = on;
          let _ = aps_c2.read().set.export();
          crate::ui::gtk::overlay::push_appearance(&aps_c2);
        }));
      }
      dd.connect_selected_notify(move |dd| {
        aps_c.write().set.overlay_cursor_style = OverlayCursorStyle::from_index(dd.selected());
        let _ = aps_c.read().set.export();
        crate::ui::gtk::overlay::push_appearance(&aps_c);
      });
      page.row(&settings_row("Cursor style", None, &dd));
    }

    page.section("Studio");

    // Whether the studio's shapes are drawn in the target.
    //
    // The config owns the value, and this row writes it through the same owner
    // the studio window's switch and the hotkey use, so every surface agrees.
    // It stays sensitive with nothing injected, like the studio's own switch:
    // the publish is a no-op until a region exists, and the next one retries.
    {
      let aps_c = aps.clone();
      let active = aps_c.read().set.studio_show_in_target;
      page.row(&switch_row("Show studio output", Some("Draw the studio's shapes in the target. Requires the graphics module to be injected."), active, move |on| {
        crate::ui::gtk::overlay::set_studio_show(&aps_c, on);
      }));
    }

    shell.add("graphics", &Strings::SetTabGraphics.get(), &settings_scroll(&page.finish()));
  }

  // ── Editor page ──
  {
    let mut page = SettingsPage::new(&Strings::SetTabEditor.get());

    page.section("Syntax colours");

    {
      let es_aps = aps.clone();

      // Theme dropdown
      let theme_list: Vec<&str> = EditorSyntaxColors::THEMES.to_vec();
      let theme_dd = gtk::DropDown::builder().model(&gtk::StringList::new(&theme_list)).selected(EditorSyntaxColors::THEMES.iter().position(|t| **t == es_aps.read().set.editor_syntax_theme).unwrap_or(4) as u32).build();
      page.row(&settings_row(&Strings::SetLblEdSyntaxTheme.get(), None, &theme_dd));

      // Guard flag: prevents connect_rgba_notify from switching to Custom
      // when we're programmatically applying a scheme via set_rgba.
      let applying_ed_scheme: Arc<parking_lot::Mutex<bool>> = Arc::new(parking_lot::Mutex::new(false));

      // Colour rows
      let colour_rows = settings_sublist();

      let es_specs: [(&str, fn(&EditorSyntaxColors) -> &str, fn(&mut EditorSyntaxColors) -> &mut String); 8] = [
        (&Strings::SetEdColorKeyword.get(), |s| &s.keyword, |s| &mut s.keyword),
        (&Strings::SetEdColorBuiltin.get(), |s| &s.builtin, |s| &mut s.builtin),
        (&Strings::SetEdColorType.get(), |s| &s.type_, |s| &mut s.type_),
        (&Strings::SetEdColorComment.get(), |s| &s.comment, |s| &mut s.comment),
        (&Strings::SetEdColorString.get(), |s| &s.string, |s| &mut s.string),
        (&Strings::SetEdColorNumber.get(), |s| &s.number, |s| &mut s.number),
        (&Strings::SetEdColorSection.get(), |s| &s.section, |s| &mut s.section),
        (&Strings::SetEdColorDirective.get(), |s| &s.directive, |s| &mut s.directive),
      ];

      let color_dialog = gtk::ColorDialog::new();
      let mut buttons = Vec::new();
      let mut getters = Vec::new();

      for &(name, get, set) in es_specs.iter() {
        getters.push(get);

        let hex = get(&es_aps.read().set.editor_syntax_colors).to_string();
        let rgba = gtk::gdk::RGBA::parse(&hex).unwrap();
        let btn = gtk::ColorDialogButton::builder().rgba(&rgba).dialog(&color_dialog).build();

        let aps_c = es_aps.clone();
        let theme_dd_c = theme_dd.clone();
        let applying_c = applying_ed_scheme.clone();
        let css_table_c = css_tag_table.clone();
        btn.connect_rgba_notify(move |b| {
          if *applying_c.lock() {
            return;
          } // bulk‑apply, skip auto‑switch
          let hex = kutility::colour::Rgb::from_rgba(&b.rgba()).to_hex();
          {
            let mut aps = aps_c.write();
            *set(&mut aps.set.editor_syntax_colors) = hex;
            aps.set.editor_syntax_theme = "Custom".into();
            let _ = aps.set.export();
          }
          if let Some(table) = css_table_c.borrow().as_ref() {
            update_tag_colors(table, &aps_c.read().set.editor_syntax_colors);
          }
          theme_dd_c.set_selected(3); // Custom
        });

        buttons.push(btn.clone());
        colour_rows.append(&settings_row(name, None, &btn));
      }

      let buttons_sw = send_wrapper::SendWrapper::new(buttons);
      let getters_sw = send_wrapper::SendWrapper::new(getters);
      let aps_c2 = es_aps.clone();
      let css_table_c = send_wrapper::SendWrapper::new(css_tag_table.clone());
      theme_dd.connect_notify(Some("selected"), move |dd, _| {
        let sel = dd.selected() as usize;
        if sel == 3 {
          return;
        } // Custom — no auto-fill
        let name = EditorSyntaxColors::THEMES[sel];
        let colors = EditorSyntaxColors::from_theme(name);
        {
          let mut aps = aps_c2.write();
          aps.set.editor_syntax_colors = colors.clone();
          aps.set.editor_syntax_theme = name.to_string();
          let _ = aps.set.export();
        }
        if let Some(table) = css_table_c.borrow().as_ref() {
          update_tag_colors(table, &aps_c2.read().set.editor_syntax_colors);
        }
        *applying_ed_scheme.lock() = true;
        for (i, btn) in buttons_sw.iter().enumerate() {
          let hex = getters_sw[i](&colors);
          if let Ok(rgba) = gtk::gdk::RGBA::parse(hex) {
            btn.set_rgba(&rgba);
          }
        }
        *applying_ed_scheme.lock() = false;
      });

      let sw = colour_grid_scroll(&colour_rows);
      page.widget_card(&sw);
    }

    // ── External editor ──
    page.section("External editor");
    {
      let aps_c = aps.clone();
      let editor_binaries = ["code", "zed", "helix", "vim", "nvim", "subl", "notepad++"];
      let preset_args_list = ["--wait", "--wait", "", "", "", "-n -w", ""];

      let stored = aps_c.read().set.editor.clone();
      let initial_sel = stored.as_ref().map_or(7, |e| editor_binaries.iter().position(|b| *b == e.binary).unwrap_or(7));

      let editor_model = gtk::StringList::new(&[&Strings::SetDdEditorVSC.get(), &Strings::SetDdEditorZed.get(), &Strings::SetDdEditorHelix.get(), &Strings::SetDdEditorVim.get(), &Strings::SetDdEditorNvim.get(), &Strings::SetDdEditorSublime.get(), &Strings::SetDdEditorNpp.get(), &Strings::SetDdEditorCustom.get()]);
      let editor_dd = gtk::DropDown::new(Some(editor_model.clone()), None::<&gtk::Expression>);
      editor_dd.set_selected(initial_sel as u32);
      page.row(&settings_row(&Strings::SetLblExternalEditor.get(), None, &editor_dd));

      let path_entry = gtk::Entry::new();
      path_entry.set_hexpand(true);
      path_entry.set_placeholder_text(Some(&Strings::SetPhCustomEditor.get()));
      if let Some(ref cfg) = stored {
        path_entry.set_text(&cfg.binary);
      }
      page.row(&settings_row("Path", None, &path_entry));

      let initial_is_custom = initial_sel == 7;
      let initial_args = stored.as_ref().map_or(String::new(), |c| c.args.clone());
      let args_entry = gtk::Entry::new();
      args_entry.set_hexpand(true);
      args_entry.set_placeholder_text(Some(&Strings::SetPhEditorArgs.get()));
      args_entry.set_text(&initial_args);
      args_entry.set_editable(initial_is_custom);
      args_entry.set_sensitive(initial_is_custom);
      page.row(&settings_row("Args", None, &args_entry));

      let save_editor = move |aps_s: &Arc<RwLock<AppState>>, binary: &str, args: &str| {
        let mut w = aps_s.write();
        w.set.editor = if binary.is_empty() { None } else { Some(EditorConfig { binary: binary.to_string(), args: args.to_string() }) };
        let _ = w.set.export();
      };

      let pe = path_entry.clone();
      let ae = args_entry.clone();
      let aps_dd = aps.clone();
      let bins = editor_binaries.clone();
      let pargs = preset_args_list.clone();
      editor_dd.connect_selected_notify(move |dd| {
        let sel = dd.selected() as usize;
        let is_custom = sel == 7;
        ae.set_editable(is_custom);
        ae.set_sensitive(is_custom);
        if sel < bins.len() {
          let binary = bins[sel];
          let args = pargs[sel];
          pe.set_text(binary);
          ae.set_text(args);
          save_editor(&aps_dd, binary, args);
        }
      });

      let aps_path = aps.clone();
      let ae_path = args_entry.clone();
      path_entry.connect_changed(move |e| {
        let binary = e.text().to_string();
        let args = ae_path.text().to_string();
        save_editor(&aps_path, &binary, &args);
      });

      let aps_args = aps.clone();
      let pe_args = path_entry.clone();
      args_entry.connect_changed(move |e| {
        let args = e.text().to_string();
        let binary = pe_args.text().to_string();
        save_editor(&aps_args, &binary, &args);
      });
    }

    shell.add("editor", &Strings::SetTabEditor.get(), &settings_scroll(&page.finish()));
  }

  // ── Hotkeys page ──
  //
  // Two things live here: the list of *app-level* functions a hotkey can
  // trigger, and the backend that listens for hotkeys.  Per-entry hotkeys are
  // not here — each entry owns its own hotkeys, edited in the entry dialog.
  {
    let mut page = SettingsPage::new(&Strings::SetTabHotkeys.get());

    // ── Backend ──
    let backend_dd = gtk::DropDown::builder().model(&gtk::StringList::new(&hotkeys::BackendKind::ALL.iter().map(|b| b.label()).collect::<Vec<&str>>())).build();
    #[cfg(target_os = "windows")]
    backend_dd.set_tooltip_text(Some("How Muramasa listens for hotkeys. In-app only fires while the main window is focused. Windows global registers system-wide hotkeys with the OS, so they fire even when Muramasa is in the background. Takes effect after a restart."));
    #[cfg(not(target_os = "windows"))]
    backend_dd.set_tooltip_text(Some(&Strings::SetHkBackendTip.get()));
    let saved_backend = aps.read().set.hotkey_backend.clone();
    // Resolve to the backend that actually runs, so the dropdown reflects the
    // platform fallback rather than a stale id persisted on another OS.
    let effective_backend = hotkeys::resolve_backend(&saved_backend);
    backend_dd.set_selected(hotkeys::BackendKind::ALL.iter().position(|b| *b == effective_backend).unwrap_or(0) as u32);
    page.row(&settings_row(Strings::SetHkBackend.get().trim_end_matches(':'), None, &backend_dd));

    let poll_spin = gtk::SpinButton::with_range(15.0, 500.0, 5.0);
    poll_spin.set_value(aps.read().set.hotkey_poll_ms as f64);
    poll_spin.set_tooltip_text(Some(&Strings::SetHkPollTip.get()));
    block_spin_wheel(&poll_spin);
    let poll_row = settings_row(&Strings::SetHkPollMs.get(), None, &poll_spin);
    page.row(&poll_row);

    // Where an overlay-published row stands on the key it fires: withheld from
    // the target, or passed through after the row runs.  The overlay is inside
    // the target's input path, so this is the one place the choice exists.
    // Unlike the backend and the poll interval above, this one applies at once.
    {
      let aps_cb = aps.clone();
      page.row(&switch_row(&Strings::SetHkConsume.get(), Some(&Strings::SetHkConsumeTip.get()), aps.read().set.overlay_consume_hotkeys, move |v| {
        {
          let mut w = aps_cb.write();
          w.set.overlay_consume_hotkeys = v;
          let _ = w.set.export();
        }
        // The table carries the flag, so a change has to reach an overlay that
        // is already up -- the next press is what makes it matter.
        hotkeys::set_overlay_consume(v);
      }));
    }

    page.note(&format!("Active backend on this system: {}.", scroll::hotkey_backend_name()));
    page.note(&Strings::SetHkRestart.get());

    // The interval only means anything to the polling backend, so it is greyed
    // out under the others.  `selected_notify` only fires on a change, hence the
    // explicit initial state.
    let poll_sensitive = effective_backend == hotkeys::BackendKind::X11Poll;
    poll_row.set_sensitive(poll_sensitive);
    {
      let aps_dd = aps.clone();
      let poll_row_c = poll_row.clone();
      backend_dd.connect_selected_notify(move |dd| {
        let Some(backend) = hotkeys::BackendKind::ALL.get(dd.selected() as usize) else { return };
        {
          let mut w = aps_dd.write();
          w.set.hotkey_backend = backend.id().to_string();
          let _ = w.set.export();
        }
        let relevant = *backend == hotkeys::BackendKind::X11Poll;
        poll_row_c.set_sensitive(relevant);
      });
    }
    {
      let aps_sp = aps.clone();
      poll_spin.connect_value_changed(move |sp| {
        let mut w = aps_sp.write();
        w.set.hotkey_poll_ms = sp.value() as u32;
        let _ = w.set.export();
      });
    }

    // ── App-level functions ──
    page.section(&Strings::SetHkFunctions.get());

    let list = fn_rows_list();
    let list_scroll = gtk::ScrolledWindow::new();
    list_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    list_scroll.set_min_content_height(200);
    list_scroll.set_max_content_height(300);
    list_scroll.set_propagate_natural_height(true);
    list_scroll.add_css_class("boxed-list-scroll");
    list_scroll.set_margin_bottom(12);
    list_scroll.set_child(Some(&list));
    page.widget(&list_scroll);

    for id in [Strings::SetHkScanNote, Strings::SetHkEntryNote] {
      page.note(&id.get());
    }

    // Rows refresh themselves from here on: a rebuild would destroy the button
    // that triggered it, and GTK's focus fallback would then scroll the list.
    fill_fn_rows(&list, &aps, &win);

    shell.add("hotkeys", &Strings::SetTabHotkeys.get(), &settings_scroll(&page.finish()));
  }

  // ── Process page ──
  {
    let mut page = SettingsPage::new(&Strings::SetTabProcess.get());

    let rebuild_list = |listbox: &gtk::ListBox, items: &[FavProc]| {
      let model = gtk::StringList::new(&[]);
      for fp in items {
        model.append(&fp.name);
      }
      listbox.bind_model(Some(&model), move |item| {
        let row = gtk::ListBoxRow::new();
        let obj = item.downcast_ref::<gtk::StringObject>().unwrap();
        let lbl = gtk::Label::new(Some(&obj.string()));
        lbl.set_xalign(0.0);
        lbl.set_margin_start(6);
        row.set_child(Some(&lbl));
        row.upcast::<gtk::Widget>()
      });
    };

    // ── Favourites (all FavProcs) ──
    {
      let flb = gtk::ListBox::new();
      flb.set_selection_mode(gtk::SelectionMode::Single);
      flb.add_css_class("settings-sublist");
      rebuild_list(&flb, &aps.read().set.favourites);

      let aps_c = aps.clone();
      let flb_c = flb.clone();
      let rm = remove_entry_button();
      rm.connect_clicked(move |_| {
        if let Some(row) = flb_c.selected_row() {
          let idx = row.index() as usize;
          if idx < aps_c.read().set.favourites.len() {
            aps_c.write().set.favourites.remove(idx);
            let _ = aps_c.read().set.export();
            rebuild_list(&flb_c, &aps_c.read().set.favourites);
          }
        }
      });
      page.section_with(&Strings::SetSubtabFavourites.get(), Some(&rm));

      let sw = process_list_scroll(&flb);
      page.widget_card(&sw);
    }

    // ── Auto attach (FavProcs with autoattach=true) ──
    {
      let alb = gtk::ListBox::new();
      alb.set_selection_mode(gtk::SelectionMode::Single);
      alb.add_css_class("settings-sublist");
      {
        let aa_list: Vec<FavProc> = aps.read().set.favourites.iter().filter(|f| f.autoattach).cloned().collect();
        rebuild_list(&alb, &aa_list);
      }

      let aps_c = aps.clone();
      let alb_c = alb.clone();
      let rm = remove_entry_button();
      rm.connect_clicked(move |_| {
        if let Some(row) = alb_c.selected_row() {
          let idx = row.index() as usize;
          let aps_r = aps_c.read();
          let aa_names: Vec<String> = aps_r.set.favourites.iter().filter(|f| f.autoattach).map(|f| f.name.clone()).collect();
          if idx < aa_names.len() {
            let target = aa_names[idx].clone();
            drop(aps_r);
            let mut aps_w = aps_c.write();
            if let Some(entry) = aps_w.set.favourites.iter_mut().find(|f| f.name == target) {
              entry.autoattach = false;
            }
            let _ = aps_w.set.export();
            drop(aps_w);
            let aa_new: Vec<FavProc> = aps_c.read().set.favourites.iter().filter(|f| f.autoattach).cloned().collect();
            rebuild_list(&alb_c, &aa_new);
          }
        }
      });
      page.section_with(&Strings::SetSubtabAutoAttach.get(), Some(&rm));

      let sw = process_list_scroll(&alb);
      page.widget_card(&sw);
    }

    // ── Default process-window tab option ──
    page.section("Window");
    {
      let mut tab_opts: Vec<String> = vec![Strings::ProcTabAll.get(), Strings::ProcTabUser.get(), Strings::ProcTabSystem.get(), Strings::ProcTabFavourite.get(), Strings::ProcTabAutoAttach.get()];
      #[cfg(unix)]
      tab_opts.push(Strings::ProcTabWine.get());

      let aps_c = aps.clone();
      let dd = gtk::DropDown::builder().model(&gtk::StringList::new(&tab_opts.iter().map(|s| s.as_str()).collect::<Vec<&str>>())).selected(aps_c.read().set.proc_default_tab).build();
      dd.connect_notify(Some("selected"), move |dd, _| {
        aps_c.write().set.proc_default_tab = dd.selected();
        aps_c.read().set.export().unwrap();
      });

      page.row(&settings_row(&Strings::SetLblProcDefaultTab.get(), None, &dd));
    }

    page.note("Removing an auto-attach entry turns its auto-attach off; it stays in Favourites.");

    shell.add("process", &Strings::SetTabProcess.get(), &settings_scroll(&page.finish()));
  }

  {
    let mut page = SettingsPage::new(&Strings::SetTabAssistant.get());
    page.widget(&crate::ui::gtk::wins::assistant_config::assistant_config_page(
      &crate::ui::gtk::wins::assistant_config::provider_dir(),
      Rc::new(|| {}),
    ));
    page.note("Assistant settings are saved automatically to assistant.conf. Changes apply to the next/new chat; an active conversation is not rewritten.");
    shell.add("assistant", &Strings::SetTabAssistant.get(), &settings_scroll(&page.finish()));
  }

  // ── Advanced page ──
  //
  // Settings whose mechanism is the point: they assume the reader knows what
  // the feature behind them does.  Anything that has no natural home among the
  // pages above lands here rather than in a wrong one.
  {
    let mut page = SettingsPage::new(&Strings::SetTabAdvanced.get());

    // Struct compare read size spinner: how many bytes each address column of
    // the struct compare tool starts with.
    {
      let aps_c = aps.clone();
      let adj = gtk::Adjustment::new(aps_c.read().set.struct_compare_ptr_read_size as f64, 1.0, 65536.0, 1.0, 64.0, 0.0);
      let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
      spin.set_width_chars(6);
      block_spin_wheel(&spin);
      spin.connect_value_changed(move |s| {
        aps_c.write().set.struct_compare_ptr_read_size = s.value() as usize;
        let _ = aps_c.read().set.export();
      });
      page.row(&settings_row("Struct compare read size", Some("Bytes each address column starts with in the struct compare tool."), &spin));
    }

    page.note("Both take effect on the next attach.");

    shell.add("advanced", &Strings::SetTabAdvanced.get(), &settings_scroll(&page.finish()));
  }

  shell.select_first();
  win.set_child(Some(&shell.finish()));

  win.connect_realize(move |win| unify_dropdown_widths(win));

  win.present();
}

/// Put a configuration in effect everywhere, without a restart.
///
/// Both the reset button and a settings import need exactly this: replace the
/// stored config, then re-apply every subsystem that cached something from it.
/// One owner keeps the two from applying different halves -- an import that
/// changed the theme but left the debugger font, or a reset that forgot the
/// hotkeys, would both look like the setting "did not take".
///
/// The hotkey *backend* is deliberately not restarted here: it owns its worker
/// thread and is built once at startup, which is why the settings page says a
/// backend change needs a restart.  The bindings themselves are data, so
/// applying them live is free and does take effect.
pub(crate) fn apply_live(aps: &Arc<RwLock<AppState>>, mut set: AppSettings, css_provider: &gtk::CssProvider, dbg_font_css: &gtk::CssProvider, ed_font_css: &gtk::CssProvider, ui_font_css: &gtk::CssProvider) {
  black_box::set_operation_mode(Some(set.operation_mode));
  if set.syntax_scheme != SyntaxScheme::Custom {
    set.syntax_colors = set.syntax_scheme.colors(set.dark_mode);
  }
  let custom = set.active_custom_theme.clone().and_then(|name| THEME_FILES.read().get(&name).cloned());
  if set.theme == Themes::Custom && custom.is_none() {
    set.theme = Themes::GHD;
    set.active_custom_theme = None;
  }
  let theme = set.theme;
  set.theme = theme.set_with_custom(css_provider, Some(Themes::scheme_from_bool(set.dark_mode)), custom.as_ref().unwrap_or(&CustomTheme::default()));
  crate::ui::gtk::widgets::dnd::set_theme_palette(theme, set.dark_mode, (theme == Themes::Custom).then_some(custom.as_ref().unwrap_or(&CustomTheme::default())));
  apply_font_css(dbg_font_css, ".dbg-mono", &set.debugger_font, true);
  apply_font_css(ed_font_css, ".ed-mono", &set.editor_font, true);
  apply_font_css(ui_font_css, "window", &set.ui_font, false);
  aps.write().set = set;
  let binds = global_binds(aps);
  let _ = aps.read().set.export();
  // The log file sink is a side effect of the config rather than a reader of
  // it, so it has to be told explicitly; every other subsystem reads the
  // replaced config when it next looks.
  crate::set_log_file_enabled(aps.read().set.log_to_file);
  hotkeys::set_overlay_consume(aps.read().set.overlay_consume_hotkeys);
  hotkeys::set_global_binds(binds);
  crate::ui::gtk::toolkit::notify_layout_rebuild();
  crate::ui::gtk::overlay::push_appearance(aps);
  let _ = aps.read().refresh.ch.0.send(());
}

/// Load one font override into its CSS provider.
///
/// An empty family is a real value -- "the system font" -- so it clears the
/// provider rather than leaving the previous family in place.
fn apply_font_css(provider: &gtk::CssProvider, selector: &str, family: &str, mono: bool) {
  let family = family.trim();
  let css = if family.is_empty() { String::new() } else { format!("{selector} {{ font-family: {}; }}", crate::ui::gtk::gtk::font_stack(family, mono)) };
  provider.load_from_string(&css);
}

/// Run an app-level function that a hotkey fired.
///
/// Always called on the GTK thread (the hotkey dispatchers are), which is what
/// lets it touch scanner buttons and the main window.  `false` from a scanner
/// action means it did not apply — for example "stop scan" while the panel is
/// in initial mode, i.e. no scan running — which is not an error worth
/// interrupting the user over, so the outcome is only logged.
pub(crate) fn run_global_hotkey(row: hotkeys::GlobalRow, mwin: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  // A scan row runs on the most recent scanner panel, exactly as a per-entry
  // scan hotkey does, and is refused for the same reasons.  It names the
  // comparison and nothing more: the value compared is the panel's current one,
  // which the user sets and keeps up to date, so the two operands are `None` and
  // the panel's boxes are left as they are.
  if let Some((kind, st)) = row.scan() {
    if !crate::ui::gtk::scanner::run_scan_hotkey_at(kind, st, None, None, None) {
      crate::log!("[hotkey] {} ignored (no scanner panel, or that panel cannot offer that scan)", row.label());
    }
    return;
  }
  let hotkeys::GlobalRow::Fn(f) = row else { return };
  match f {
    hotkeys::GlobalFn::StopScan => {
      if !crate::ui::gtk::scanner::stop_scan_hotkey() {
        crate::log!("[hotkey] stop scan ignored (no scan running)");
      }
    }
    hotkeys::GlobalFn::ToggleWindow => {
      if mwin.is_visible() {
        mwin.set_visible(false);
      } else {
        mwin.set_visible(true);
        mwin.present();
      }
    }
    hotkeys::GlobalFn::DbgRun | hotkeys::GlobalFn::DbgPause => {
      if aps.read().proc_info.is_none() {
        crate::log!("[hotkey] {} ignored (no process attached)", f.label());
        return;
      }
      let task = if f == hotkeys::GlobalFn::DbgRun { crate::WorkerTask::Resume } else { crate::WorkerTask::Pause };
      if let Err(e) = aps.read().tsk.ch.0.send(task) {
        crate::log!("[hotkey] {} could not be sent: {e}", f.label());
      }
    }
    hotkeys::GlobalFn::OverlayCapture => {
      // The guarded path: this press may also have reached the overlay itself,
      // which files its own show/hide for the same key, and the two have to
      // settle on one action rather than undo each other.
      match crate::ui::gtk::overlay::toggle_shown_from_hotkey(&aps) {
        Ok(true) => crate::log!("[hotkey] overlay shown"),
        Ok(false) => crate::log!("[hotkey] overlay hidden"),
        Err(e) => crate::log!("[hotkey] overlay not toggled: {e}"),
      }
    }
    hotkeys::GlobalFn::CursorToggle => {
      // Reported either way: this one produces no visible change of its own when
      // the overlay is down or not injected, so the log line is the only way to
      // tell a toggle that landed from one that had nothing to act on.
      let on = crate::ui::gtk::overlay::toggle_cursor(&aps);
      crate::log!("[hotkey] overlay cursor {}", if on { "on" } else { "off" });
    }
    hotkeys::GlobalFn::StudioShapesToggle => {
      let on = crate::ui::gtk::overlay::toggle_studio_show(&aps);
      crate::log!("[hotkey] studio shapes in target {}", if on { "on" } else { "off" });
    }
  }
}

/// The list that holds the app-level function rows.
///
/// It is deliberately not focusable: a click on a row's empty area would
/// otherwise focus the list, and the list is the child of an auto-created
/// `GtkViewport` whose focus handler scrolls the focused widget into view —
/// the whole list — which loses the user's scroll position.
fn fn_rows_list() -> gtk::ListBox {
  let list = gtk::ListBox::new();
  list.set_selection_mode(gtk::SelectionMode::None);
  list.set_focusable(false);
  list.add_css_class("boxed-list");
  list
}

/// Fill the app-level function rows of the Settings → Hotkeys page.
fn fill_fn_rows(list: &gtk::ListBox, aps: &Arc<RwLock<AppState>>, win: &gtk::ApplicationWindow) {
  while let Some(child) = list.first_child() {
    list.remove(&child);
  }
  for row_id in hotkeys::GlobalRow::all() {
    list.append(&fn_row(row_id, aps, win));
  }
}

/// One function row, which refreshes itself in place.
///
/// Rebuilding the whole list destroys the button that triggered the rebuild,
/// and GTK answers that by moving the focus to the first focusable widget in
/// the window — scrolling the list back to the top.  Updating only the combo
/// label and the clear button's visibility leaves the focused widget alive, so
/// the viewport never has a reason to move.
fn fn_row(row_id: hotkeys::GlobalRow, aps: &Arc<RwLock<AppState>>, win: &gtk::ApplicationWindow) -> gtk::ListBoxRow {
  let consts = crate::CONSTS.clone();
  let row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  row.set_margin_top(4);
  row.set_margin_bottom(4);
  row.set_margin_start(8);
  row.set_margin_end(8);

  let name = gtk::Label::new(Some(&row_id.label()));
  name.set_xalign(0.0);
  name.set_hexpand(true);
  row.append(&name);

  let combo_lbl = gtk::Label::new(None);
  combo_lbl.set_width_chars(18);
  combo_lbl.set_xalign(0.0);
  row.append(&combo_lbl);

  // "Set…" opens the capture dialog.  It is non-blocking, so the completion
  // arrives as a callback on a later main-loop iteration.
  let set_btn = gtk::Button::with_label(&Strings::SetHkCapture.get());
  set_btn.set_tooltip_text(Some(&Strings::SetHkCaptureTip.get()));
  row.append(&set_btn);

  let clear_btn = gtk::Button::with_label(&Strings::SetHkClear.get());
  row.append(&clear_btn);

  // A row with no saved entry shows the compiled-in default rather than
  // "unbound": that is the combo the row is actually firing on, and showing
  // anything else would make the clear button mean the opposite of what it
  // looks like.
  let show_combo: Rc<dyn Fn()> = {
    let aps = aps.clone();
    let combo_lbl = combo_lbl.clone();
    let clear_btn = clear_btn.clone();
    Rc::new(move || {
      let combo = aps.read().set.global_hotkeys.iter().find(|g| g.function == row_id.id()).map(|g| g.combo.clone()).unwrap_or_else(|| hotkeys::GlobalRow::default_combo(row_id).to_string());
      combo_lbl.remove_css_class("monospace");
      combo_lbl.remove_css_class("dim-label");
      if combo.is_empty() {
        combo_lbl.set_text(&Strings::SetHkUnbound.get());
        combo_lbl.add_css_class("dim-label");
      } else {
        combo_lbl.set_text(&combo);
        combo_lbl.add_css_class("monospace");
      }
      clear_btn.set_visible(!combo.is_empty());
    })
  };
  show_combo();

  {
    let aps = aps.clone();
    let win = win.clone();
    let show_combo = show_combo.clone();
    set_btn.connect_clicked(move |_| {
      let aps = aps.clone();
      let show_combo = show_combo.clone();
      hotkeys::capture_hotkey(&win, move |combo| {
        if let Some(combo) = combo {
          {
            let mut w = aps.write();
            w.set.global_hotkeys.retain(|g| g.function != row_id.id());
            w.set.global_hotkeys.push(GlobalHotkey { function: row_id.id().to_string(), combo });
            let _ = w.set.export();
          }
          hotkeys::set_global_binds(global_binds(&aps));
        }
        show_combo();
      });
    });
  }

  {
    let aps = aps.clone();
    let set_btn = set_btn.clone();
    let show_combo = show_combo.clone();
    clear_btn.connect_clicked(move |_| {
      {
        let mut w = aps.write();
        // Recorded as an *empty* binding rather than dropped: a missing entry
        // means "never configured" and falls back to the compiled-in default,
        // so removing the row would put the default straight back.
        w.set.global_hotkeys.retain(|g| g.function != row_id.id());
        w.set.global_hotkeys.push(GlobalHotkey { function: row_id.id().to_string(), combo: String::new() });
        let _ = w.set.export();
      }
      hotkeys::set_global_binds(global_binds(&aps));
      set_btn.grab_focus();
      show_combo();
    });
  }

  let lb_row = gtk::ListBoxRow::new();
  lb_row.set_child(Some(&row));
  lb_row.set_activatable(false);
  lb_row
}

/// The live bind table: what the user bound, then the compiled-in default for a
/// row they have never configured, then nothing.
///
/// Built by walking the known rows rather than the saved entries, so an id left
/// behind by an older build cannot resurrect a function that no longer exists.
/// Startup and the Settings page both go through here, so a binding cannot be
/// interpreted one way at launch and another way after an edit.  An entry with
/// an empty combo is the user saying "unbound" and is deliberately *not* the
/// same as a missing entry, which is what keeps the clear button from being
/// undone by the default on the next rebuild.
pub(crate) fn global_binds(aps: &Arc<RwLock<AppState>>) -> Vec<crate::ui::gtk::hotkeys::GlobalBind> {
  let saved = aps.read().set.global_hotkeys.clone();
  crate::ui::gtk::hotkeys::GlobalRow::all()
    .into_iter()
    .filter_map(|row| {
      let combo = match saved.iter().find(|g| g.function == row.id()) {
        Some(g) => g.combo.clone(),
        None => crate::ui::gtk::hotkeys::GlobalRow::default_combo(row).to_string(),
      };
      (!combo.is_empty()).then_some(crate::ui::gtk::hotkeys::GlobalBind { row, combo })
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp_path(tag: &str) -> std::path::PathBuf { std::env::temp_dir().join(format!("muramasa-settings-{}-{tag}.conf", std::process::id())) }

  #[test]
  fn crash_cleanup_modes_roundtrip_and_default_to_ask() {
    assert_eq!(CrashCleanupMode::default(), CrashCleanupMode::Ask);
    let modes = [CrashCleanupMode::Ask, CrashCleanupMode::AutoTerminate, CrashCleanupMode::Disabled];
    assert_eq!(CrashCleanupMode::list().len(), modes.len());
    for (i, mode) in modes.into_iter().enumerate() {
      assert_eq!(mode.to_index(), i as u32);
      assert_eq!(CrashCleanupMode::from_index(i as u32), mode);
    }
    assert_eq!(CrashCleanupMode::from_index(99), CrashCleanupMode::Disabled);
  }

  /// Export and import are the same format, and import has to read back every
  /// field it wrote -- including the ones whose defaults would otherwise hide a
  /// dropped value.
  #[test]
  fn an_exported_file_imports_back_unchanged() {
    let path = temp_path("roundtrip");
    let mut set = AppSettings::default();
    set.author = "A Tester".into();
    set.theme = Themes::Custom;
    set.active_custom_theme = Some("roundtrip".into());
    set.overlay_draw_cursor = true;
    set.overlay_opacity = 42.0;
    set.overlay_consume_hotkeys = false;
    set.hotkey_poll_ms = 123;
    set.xref_route_limit = 77;
    set.global_hotkeys.push(GlobalHotkey { function: "overlay_capture".into(), combo: "Control+Home".into() });
    set.crash_cleanup = CrashCleanupMode::AutoTerminate;

    set.export_to(&path).expect("export writes the chosen path");
    let loaded = AppSettings::import_from(&path).expect("an exported file parses");

    assert_eq!(loaded.author, set.author);
    assert_eq!(loaded.active_custom_theme, set.active_custom_theme);
    assert_eq!(loaded.overlay_draw_cursor, set.overlay_draw_cursor);
    assert_eq!(loaded.overlay_opacity, set.overlay_opacity);
    assert_eq!(loaded.overlay_consume_hotkeys, set.overlay_consume_hotkeys);
    assert_eq!(loaded.hotkey_poll_ms, set.hotkey_poll_ms);
    assert_eq!(loaded.xref_route_limit, set.xref_route_limit);
    assert_eq!(loaded.global_hotkeys.len(), 1);
    assert_eq!(loaded.global_hotkeys[0].combo, "Control+Home");
    assert_eq!(loaded.crash_cleanup, CrashCleanupMode::AutoTerminate);
    let _ = std::fs::remove_file(&path);
  }

  #[test]
  fn a_custom_panel_layout_survives_config_and_appearance_exports() {
    let path = temp_path("panel-layout");
    let mut set = AppSettings::default();
    let layout = PanelLayout {
      top: vec!["processes".into()],
      middle: vec!["debugger".into(), "strings".into()],
      bottom: vec![],
    };
    set.side_panel = Some(layout.clone());

    set.export_to(&path).expect("export writes the chosen path");
    let loaded = AppSettings::import_from(&path).expect("an exported file parses");
    assert_eq!(loaded.side_panel, Some(layout.clone()));

    let mut selection = SettingsExportSelection::none();
    selection.set("appearance", true);
    set.export_settings_to(&path, &selection).expect("a partial export writes the chosen path");
    let imported = AppSettings::import_export_from(&path, &AppSettings::default()).expect("a partial export parses");
    assert_eq!(imported.side_panel, Some(layout));
    let _ = std::fs::remove_file(&path);
  }

  #[test]
  fn a_settings_export_never_includes_a_custom_theme() {
    let path = temp_path("export-no-theme");
    let mut set = AppSettings::default();
    set.theme = Themes::Custom;
    set.active_custom_theme = Some("private".into());

    set.export_settings_to(&path, &SettingsExportSelection::all()).expect("export writes the chosen path");
    let loaded = AppSettings::import_export_from(&path, &AppSettings::default()).expect("an exported file parses");

    assert_eq!(loaded.theme, Themes::GHD);
    assert_eq!(loaded.active_custom_theme, None);
    let text = std::fs::read_to_string(&path).expect("export is readable");
    assert!(!text.contains("--bg-main"));
    assert!(!text.contains("private"));
    let _ = std::fs::remove_file(&path);
  }

  #[test]
  fn a_partial_export_imports_only_the_selected_groups() {
    let path = temp_path("partial");
    let mut source = AppSettings::default();
    source.author = "EXPORT-ME".into();
    source.theme = Themes::AmberTerminal;
    source.dark_mode = false;
    source.ui_font = "Source Font".into();
    source.operation_mode = OperationMode::Kernel;

    let mut base = AppSettings::default();
    base.author = "KEEP-ME".into();
    base.operation_mode = OperationMode::External;

    let mut selection = SettingsExportSelection::none();
    selection.set("appearance", true);
    source.export_settings_to(&path, &selection).expect("a partial export writes the chosen path");
    let loaded = AppSettings::import_export_from(&path, &base).expect("a partial export parses");

    assert_eq!(loaded.author, base.author);
    assert_eq!(loaded.operation_mode, base.operation_mode);
    assert_eq!(loaded.theme, Themes::AmberTerminal);
    assert!(!loaded.dark_mode);
    assert_eq!(loaded.ui_font, "Source Font");
    let text = std::fs::read_to_string(&path).expect("export is readable");
    assert!(!text.contains("EXPORT-ME"));
    let _ = std::fs::remove_file(&path);
  }

  /// Kernel is not offered while its backend is a stub, so a config written by
  /// a build that could select it must not smuggle it back in: import lands on
  /// the mode the app can actually attach with.
  #[test]
  fn a_saved_kernel_mode_imports_as_external() {
    let path = temp_path("kernel");
    let mut set = AppSettings::default();
    set.operation_mode = OperationMode::Kernel;
    set.export_to(&path).expect("export writes the chosen path");

    let loaded = AppSettings::import_from(&path).expect("an exported file parses");

    assert_eq!(loaded.operation_mode, OperationMode::External);
    let _ = std::fs::remove_file(&path);
  }

  /// A path that is not there is an error the dialog can show, never a silent
  /// "defaults" that would look like a successful import of nothing.
  #[test]
  fn importing_a_missing_file_is_an_error() {
    let path = temp_path("missing");
    let _ = std::fs::remove_file(&path);
    assert!(AppSettings::import_from(&path).is_err());
  }

  /// The function list must never take focus itself: it is the child of an
  /// auto-created viewport that scrolls the focused widget into view, so a click
  /// on a row's empty area would otherwise jump the list to the top.
  #[test]
  fn the_function_list_never_takes_focus() {
    use crate::ui::gtk::test_support::run_gtk;
    run_gtk(|| {
      let list = super::fn_rows_list();
      assert!(!list.is_focusable());
    });
  }

  /// Light mode must keep every highlighted token readable on its own theme's
  /// light background instead of reusing the dark-theme foreground.
  #[test]
  fn every_light_scheme_is_readable() {
    use strum::VariantNames;
    for (i, _) in SyntaxScheme::VARIANTS.iter().enumerate() {
      let Some(scheme) = SyntaxScheme::from_repr(i) else { continue };
      if scheme == SyntaxScheme::Custom {
        continue;
      }
      let cols = scheme.colors(false);
      let bg = scheme.light_palette().bg;
      for (name, value) in [
        ("mnemonic", &cols.mnemonic),
        ("register", &cols.register),
        ("number", &cols.number),
        ("directive", &cols.directive),
        ("label", &cols.label),
        ("default_text", &cols.default_text),
        ("address", &cols.address),
        ("hex_cell", &cols.hex_cell),
        ("hex_cell_changed", &cols.hex_cell_changed),
        ("ascii_printable", &cols.ascii_printable),
        ("stack_value", &cols.stack_value),
        ("reg_rip", &cols.reg_rip),
        ("reg_rsp_rbp", &cols.reg_rsp_rbp),
        ("reg_eflags", &cols.reg_eflags),
        ("reg_fs_gs", &cols.reg_fs_gs),
        ("reg_other", &cols.reg_other),
      ] {
        assert!(contrast_ratio(value, bg) >= 4.5, "{scheme:?} {name} {value} on {bg}");
      }
      assert!(contrast_ratio(&cols.ascii_non_printable, bg) >= 3.0, "{scheme:?} ascii_non_printable {} on {bg}", cols.ascii_non_printable);
    }
  }

  /// Light mode changes lightness, not the highlighting itself: the dark GHD
  /// hues stay distinct, and the dark palette is untouched.
  #[test]
  fn light_mode_preserves_the_ghd_highlights() {
    let dark = SyntaxScheme::GHD.colors(true);
    assert_eq!(dark.default_text, "#A9B1D6");
    assert_eq!(dark.mnemonic, "#B03366");

    let light = SyntaxScheme::GHD.colors(false);
    assert_eq!(light.default_text, "#141820");
    assert_eq!(light.mnemonic, "#B03366");
    let highlights = [&light.mnemonic, &light.register, &light.number, &light.directive, &light.label];
    for (i, a) in highlights.iter().enumerate() {
      for b in &highlights[i + 1..] {
        assert_ne!(a, b, "light mode collapsed two highlight hues");
      }
    }
  }
}
