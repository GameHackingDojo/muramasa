use crate::ui::gtk::{scroll::{ACTION_CHANNEL, ENTRY_SIZE, EXPAND_CHANNEL, colour_to_string, entry_from_bytes}, strings::Strings, widgets::{lb::virtual_scroll::ListRow, spin::block_spin_wheel}};
use black_box::VType;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod scroll_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::ScrollRowObject)]
  pub struct ScrollRowObject {
    #[property(get, set)]
    id: RefCell<String>,
    #[property(get, set)]
    name: RefCell<String>,
    #[property(get, set)]
    type_name: RefCell<String>,
    #[property(get, set)]
    address: RefCell<String>,
    #[property(get, set)]
    value: RefCell<String>,
    #[property(get, set)]
    colour: RefCell<String>,
    #[property(get, set)]
    flags: RefCell<u32>,
    #[property(get, set)]
    depth: RefCell<u32>,
    #[property(get, set)]
    has_children: RefCell<bool>,
    #[property(get, set)]
    pointer: RefCell<bool>,
    #[property(get, set)]
    offsets: RefCell<String>,
    #[property(get, set)]
    base_address: RefCell<String>,
    /// Dropdown items serialized as `desc\x1Fvalue\x1Fdesc\x1Fvalue…`.
    #[property(get, set)]
    dropdown_items: RefCell<String>,
    /// True while the user is editing the value cell (suppress live updates).
    #[property(get, set)]
    editing: RefCell<bool>,
    /// Flag entry armed state (checkbox checked only after the flag write succeeds).
    #[property(get, set)]
    flag_active: RefCell<bool>,
    /// The configured flag value to compare the live read against.
    #[property(get, set)]
    flag_value: RefCell<String>,
    /// Unix ms when the flag write succeeded (0 = not armed).
    #[property(get, set)]
    flag_armed_at: RefCell<u64>,
    /// Unix ms of the last value-change event (drives the 2s "Activated" display).
    #[property(get, set)]
    flag_activated_at: RefCell<u64>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for ScrollRowObject {
    const NAME: &str = "ScrollRowObject";
    type Type = super::ScrollRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for ScrollRowObject {}
}

gtk::glib::wrapper! {
  pub struct ScrollRowObject(ObjectSubclass<scroll_row_obj::ScrollRowObject>);
}

impl ScrollRowObject {
  pub fn new(id: &str, name: &str, type_name: &str, address: &str, value: &str, colour: &str, flags: u32, depth: u32, has_children: bool, pointer: bool, offsets: &str, base_address: &str) -> Self {
    gtk::glib::Object::builder()
      .property("id", id)
      .property("name", name)
      .property("type_name", type_name)
      .property("address", address)
      .property("value", value)
      .property("colour", colour)
      .property("flags", flags)
      .property("depth", depth)
      .property("has_children", has_children)
      .property("pointer", pointer)
      .property("offsets", offsets)
      .property("base_address", base_address)
      .build()
  }
}

/// Split a serialized `desc\x1Fvalue` list back into pairs.
fn split_dropdown(s: &str) -> Vec<(String, String)> {
  let parts: Vec<&str> = s.split('\x1F').collect();
  let mut out = Vec::with_capacity(parts.len() / 2);
  let mut it = parts.into_iter();
  while let (Some(d), Some(v)) = (it.next(), it.next()) {
    out.push((d.to_string(), v.to_string()));
  }
  out
}

/// Parse a value string as a number (hex when `0x`-prefixed) for fuzzy matching.
fn norm_num(s: &str) -> Option<f64> {
  let t = s.trim();
  if t.is_empty() {
    return None;
  }
  if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) { u64::from_str_radix(h, 16).ok().map(|n| n as f64) } else { t.parse::<f64>().ok() }
}

/// Find the dropdown item whose value matches `value` (exact, then numeric).
fn match_item(items: &[(String, String)], value: &str) -> u32 {
  let v = value.trim();
  for (i, (_, iv)) in items.iter().enumerate() {
    if iv.trim() == v {
      return i as u32;
    }
  }
  if let Some(nv) = norm_num(v) {
    for (i, (_, iv)) in items.iter().enumerate() {
      if norm_num(iv.trim()) == Some(nv) {
        return i as u32;
      }
    }
  }
  u32::MAX
}

fn spin_for(tn: &str) -> gtk::SpinButton {
  let (min, max, digits) = match tn {
    "8-bit" => (0.0, 255.0, 0),
    "16-bit" => (0.0, 65535.0, 0),
    "32-bit" => (0.0, 4294967295.0, 0),
    "64-bit" => (0.0, 18446744073709551615.0, 0),
    "128-bit" => (0.0, 3.402823669209385e38, 0),
    _ => (-1.0e100, 1.0e100, 4),
  };
  let spin = gtk::SpinButton::with_range(min, max, 1.0);
  spin.set_digits(digits);
  spin.set_numeric(true);
  spin.set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
  spin.set_width_chars(12);
  block_spin_wheel(&spin);
  spin
}

fn spin_text(spin: &gtk::SpinButton, tn: &str) -> String {
  // Read the raw typed text first: GtkSpinButton keeps the typed text
  // uncommitted to its internal value until focus-out/Return, so value()
  // would silently drop a freshly typed value on a direct apply (tick).
  let t = spin.text().trim().to_string();
  match tn {
    "8-bit" => t.parse::<u8>().map(|x| x.to_string()).unwrap_or_else(|_| (spin.value() as u8).to_string()),
    "16-bit" => t.parse::<u16>().map(|x| x.to_string()).unwrap_or_else(|_| (spin.value() as u16).to_string()),
    "32-bit" => t.parse::<u32>().map(|x| x.to_string()).unwrap_or_else(|_| (spin.value() as u32).to_string()),
    "64-bit" => t.parse::<u64>().map(|x| x.to_string()).unwrap_or_else(|_| (spin.value() as u64).to_string()),
    "128-bit" => t.parse::<u128>().map(|x| x.to_string()).unwrap_or_else(|_| (spin.value() as u128).to_string()),
    _ => t,
  }
}

/// Current unix time in milliseconds.
pub fn unix_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

/// Render the value cell: "Activated" in accent colour for 2s after a flag
/// value change, otherwise the plain value.
pub fn render_value_label(lbl: &gtk::Label, obj: &ScrollRowObject) {
  let now = unix_ms();
  let act = obj.flag_activated_at();
  if act != 0 && now.saturating_sub(act) < 2000 {
    lbl.set_label(&Strings::RowFlagActivated.get());
    lbl.add_css_class("activated-text");
    return;
  }
  lbl.remove_css_class("activated-text");
  let s = obj.value();
  lbl.set_label(if s.is_empty() { "-" } else { &s });
}

impl ListRow for ScrollRowObject {
  fn from_bytes(data: &[u8], _entry_size: usize) -> std::collections::VecDeque<Self> {
    let mut result = std::collections::VecDeque::new();
    let mut offset = 0;
    while offset + ENTRY_SIZE <= data.len() {
      let entry = entry_from_bytes(&data[offset..offset + ENTRY_SIZE]);
      let id_str = entry.id.to_string();
      let type_name = entry.typ.to_string();
      let addr = entry.address.clone().unwrap_or_default();
      let val = entry.value.clone().unwrap_or_default();
      let colour_str = colour_to_string(entry.colour);
      let depth = data.get(offset + 153).copied().unwrap_or(0) as u32;
      let has_children = data.get(offset + 154).copied().unwrap_or(0) != 0;
      let mut flags = 0u32;
      if entry.typ == VType::Script || entry.typ == VType::None {
        if entry.enabled {
          flags |= 1;
        }
      } else {
        flags |= (entry.overwrite as u32) & 0b11;
      }
      if entry.readonly {
        flags |= 2;
      }
      if entry.hex {
        flags |= 8;
      }
      if entry.signed {
        flags |= 16;
      }
      if entry.pointer {
        flags |= 32;
      }
      if entry.expanded {
        flags |= 64;
      }
      if entry.flag {
        flags |= 128;
      }
      let dbits = data.get(offset + 160).copied().unwrap_or(0);
      if dbits & 1 != 0 {
        flags |= 1 << 8;
      }
      if dbits & 2 != 0 {
        flags |= 1 << 9;
      }
      let offsets_str = entry.offsets.iter().map(|o| format!("{:#X}", o)).collect::<Vec<_>>().join(",");
      result.push_back(Self::new(&id_str, &entry.name, &type_name, &addr, &val, &colour_str, flags, depth, has_children, entry.pointer, &offsets_str, &addr));
      offset += ENTRY_SIZE;
    }
    result
  }

  fn row_key(&self) -> Option<(u64, String)> {
    // Identity for diff-based refreshes: everything rendered from persisted
    // data EXCEPT the live-read props (value, address, dropdown_items,
    // flag_*, editing) which are refreshed in place by the live tick. Rows
    // with an unchanged key keep their widgets (and live values) across a
    // refresh; only added/removed/edited rows get rebuilt.
    let id = self.id().parse::<u64>().ok()?;
    let s = format!("{}|{}|{}|{}|{}|{}|{}|{}|{}", self.name(), self.type_name(), self.colour(), self.flags(), self.depth(), self.has_children(), self.pointer(), self.offsets(), self.base_address(),);
    Some((id, s))
  }

  fn to_row(&self) -> gtk::Widget {
    let consts = &*crate::CONSTS;
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
    vbox.add_css_class("scroll-entry-card");
    vbox.set_margin_top(3);
    vbox.set_margin_bottom(3);
    vbox.set_margin_start(4 + self.depth() as i32 * 20);
    vbox.set_margin_end(16);

    let overwrite_active = self.flags() & 0b11 != 0;
    let entry_id = self.id().parse::<u64>().unwrap_or(0);
    let has_dd = self.flags() & (1 << 8) != 0;
    let dd_desc_only = self.flags() & (1 << 9) != 0;
    let has_flag = self.flags() & 128 != 0;
    let hex_on = self.flags() & 8 != 0;
    let type_name = self.type_name();
    let is_numeric = matches!(type_name.as_str(), "8-bit" | "16-bit" | "32-bit" | "64-bit" | "128-bit" | "float 32-bit" | "float 64-bit");

    // ── Line 1: expand | overwrite | colour dot | name | type ──
    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);

    // Expand/collapse arrow (far left), icon-only
    if self.has_children() {
      let expand_btn = gtk::Button::new();
      expand_btn.add_css_class(&Strings::RowCssFlat.get());
      expand_btn.add_css_class(&Strings::RowCssExpand.get());
      expand_btn.set_valign(gtk::Align::Center);
      let is_expanded = self.flags() & 64 != 0;
      let icon = gtk::Image::from_icon_name(if is_expanded { "pan-down-symbolic" } else { "pan-end-symbolic" });
      icon.set_pixel_size(16);
      expand_btn.set_child(Some(&icon));
      expand_btn.set_tooltip_text(Some(if is_expanded { "Collapse" } else { "Expand" }));
      let eid = entry_id;
      expand_btn.connect_clicked(move |_| {
        if let Some(ref tx) = *EXPAND_CHANNEL.lock().unwrap() {
          let _ = tx.send(eid);
        }
      });
      hbox.append(&expand_btn);
    } else {
      let spacer = gtk::Label::new(Some(&Strings::RowSpacer.get()));
      spacer.set_width_chars(2);
      hbox.append(&spacer);
    }

    // Overwrite enable checkbox (not for none or readonly).
    // For flag entries a ⚐/⚑ button arms the flag: the glyph only turns armed
    // (⚑) if the one-shot flag write succeeds, and the live refresh clears it
    // once the address no longer holds the flag value.
    let is_overwritable = type_name != "none" && (self.flags() & 2) == 0;
    if is_overwritable {
      let overwrite_cb = gtk::CheckButton::new();
      overwrite_cb.set_valign(gtk::Align::Center);
      overwrite_cb.set_active(overwrite_active && !has_flag);
      overwrite_cb.set_tooltip_text(Some("Enable overwriting"));
      if has_flag {
        let flag_btn = gtk::Button::new();
        flag_btn.add_css_class(&Strings::RowCssFlat.get());
        flag_btn.add_css_class("flag-btn");
        flag_btn.add_css_class("edit-btn");
        flag_btn.set_valign(gtk::Align::Center);
        let init_active = self.flag_active();
        let init_label = if init_active { Strings::RowGlyphFlagActive.get() } else { Strings::RowGlyphFlagIdle.get() };
        flag_btn.set_label(&init_label);
        if init_active {
          flag_btn.add_css_class("flag-armed");
        }
        flag_btn.set_tooltip_text(Some("Set address to the configured flag value; auto-clears when the value changes"));
        let obj_c = self.clone();
        flag_btn.connect_clicked(move |_| {
          if obj_c.flag_active() {
            obj_c.set_flag_active(false);
            obj_c.set_flag_armed_at(0);
          } else if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
            let _ = tx.send((entry_id, "flag".into()));
          }
        });
        let obj_n = self.clone();
        let btn_n = flag_btn.clone();
        obj_n.connect_flag_active_notify(move |obj| {
          if obj.flag_active() {
            btn_n.set_label(&Strings::RowGlyphFlagActive.get());
            btn_n.add_css_class("flag-armed");
          } else {
            btn_n.set_label(&Strings::RowGlyphFlagIdle.get());
            btn_n.remove_css_class("flag-armed");
          }
        });
        hbox.append(&flag_btn);
      } else {
        // In-place flags sync: the toggle action handler updates the row
        // object's flags directly (no full listbox rebuild, which would flash
        // every row's value). Mirror that state back onto the checkbox and
        // guard so the programmatic set_active() cannot retrigger `toggled`.
        let cb_busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let cb_busy_tog = cb_busy.clone();
        overwrite_cb.connect_toggled(move |_| {
          if cb_busy_tog.get() {
            return;
          }
          if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
            let _ = tx.send((entry_id, "toggle".into()));
          }
        });
        let cb_busy_flg = cb_busy.clone();
        let cb_sync = overwrite_cb.clone();
        let obj_sync = self.clone();
        obj_sync.connect_flags_notify(move |obj| {
          let active = obj.flags() & 0b11 != 0;
          if cb_sync.is_active() != active {
            cb_busy_flg.set(true);
            cb_sync.set_active(active);
            cb_busy_flg.set(false);
          }
        });
        hbox.append(&overwrite_cb);
      }
    }

    // Colour dot
    let colour_str = self.colour();
    let colour_dot = gtk::DrawingArea::new();
    colour_dot.set_content_width(12);
    colour_dot.set_content_height(12);
    colour_dot.set_valign(gtk::Align::Center);
    colour_dot.set_tooltip_text(Some("Entry colour"));
    let colour_clone = colour_str.clone();
    colour_dot.set_draw_func(move |_area, cr, _w, _h| {
      if let Ok(c) = u32::from_str_radix(colour_clone.trim_start_matches('#'), 16) {
        let r = ((c >> 24) & 0xFF) as f64 / 255.0;
        let g = ((c >> 16) & 0xFF) as f64 / 255.0;
        let b = ((c >> 8) & 0xFF) as f64 / 255.0;
        let a = (c & 0xFF) as f64 / 255.0;
        cr.set_source_rgba(r, g, b, a);
        cr.arc(6.0, 6.0, 5.0, 0.0, 2.0 * std::f64::consts::PI);
        cr.fill().unwrap();
      }
    });
    hbox.append(&colour_dot);

    // Name (clipped, tooltip shows full name)
    let name_clip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    name_clip.add_css_class("name-clip");
    let name_label = gtk::Label::new(Some(&self.name()));
    name_label.set_xalign(0.0);
    name_label.set_max_width_chars(20);
    name_label.add_css_class(&Strings::RowCssHeading.get());
    name_label.set_tooltip_text(Some(&self.name()));
    name_clip.append(&name_label);
    hbox.append(&name_clip);

    let is_script = type_name == "script";

    // Type label (hidden for "none" type entries)
    let type_label = gtk::Label::new(Some(&type_name));
    type_label.add_css_class(&Strings::RowCssDim.get());
    type_label.set_xalign(0.0);
    type_label.set_margin_start(consts.ipad);
    type_label.set_visible(type_name != "none");
    hbox.append(&type_label);

    // Script rows skip the address/value block entirely, so the right-hand end
    // of line 1 is free.  This puts the editor opener on the row itself: until
    // now the only way to reach a script was the right-click menu, which is a
    // lot of ceremony for something you do every time you touch one.
    //
    // After the type label, not before it.  The label says what the row *is*
    // and the button is an action on it, so the row reads
    // "name - script - [pencil]" and the eye lands on the verb last, having
    // been told what it acts on.  The button was the other way round, which
    // read as the row's own type being the button.
    if is_script {
      let edit_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
      edit_slot.set_hexpand(true);

      let edit_btn = gtk::Button::new();
      edit_btn.add_css_class(&Strings::RowCssFlat.get());
      edit_btn.add_css_class("flag-btn");
      edit_btn.add_css_class("edit-btn");
      edit_btn.set_valign(gtk::Align::Center);
      let edit_icon = gtk::Label::new(Some(&Strings::RowGlyphEdit.get()));
      edit_icon.add_css_class(&Strings::RowCssHeading.get());
      // Turns the pencil so its tip sits in the bottom-left corner, the way a
      // held pencil does. See the rule in dnd.rs for why the glyph cannot simply
      // be swapped for one that is drawn that way already.
      edit_icon.add_css_class("edit-glyph");
      edit_btn.set_child(Some(&edit_icon));
      edit_btn.set_tooltip_text(Some(&Strings::RowTooltipEditScript.get()));
      // Same "edit" action the context menu sends, so both routes land in the
      // one handler and there is only one definition of what opening a script
      // means.
      edit_btn.connect_clicked(move |_| {
        if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
          let _ = tx.send((entry_id, "edit".into()));
        }
      });
      edit_slot.append(&edit_btn);
      hbox.append(&edit_slot);
    }

    vbox.append(&hbox);

    // Non-script entries with content get address/value on same line.
    let a = self.address();
    let v = self.value();
    if !is_script && (has_dd || is_numeric || !a.is_empty() || !v.is_empty()) {
      let addr_val = gtk::Label::new(Some(&a));
      addr_val.set_xalign(0.0);
      addr_val.set_margin_start(consts.ipad);
      addr_val.add_css_class("dbg-mono");
      hbox.append(&addr_val);

      self.connect_address_notify(move |obj| {
        addr_val.set_label(&obj.address());
      });

      let use_dd = has_dd;
      // Floats stay a plain text entry: a spin button renders a small magnitude
      // like 3.1e-44 as 0.0000, and an untouched Enter would write 0 back.
      let is_float = matches!(type_name.as_str(), "float 32-bit" | "float 64-bit");

      if use_dd || is_numeric && !hex_on || hex_on || matches!(type_name.as_str(), "string" | "byte array") {
        // Editor widget: spinner for plain integers, text entry otherwise.
        let (editor, apply_read, seed, select_all, wire_activate): (gtk::Widget, Rc<dyn Fn() -> String>, Rc<dyn Fn(&str)>, Rc<dyn Fn()>, Rc<dyn Fn(Rc<dyn Fn()>, Rc<Cell<bool>>)>) = if is_numeric && !hex_on && !use_dd && !is_float {
          let spin = spin_for(&type_name);
          spin.set_hexpand(true);
          let tn = type_name.clone();
          let read = Rc::new({
            let s = spin.clone();
            let t = tn.clone();
            move || spin_text(&s, &t)
          });
          let seed = Rc::new({
            let s = spin.clone();
            let t = tn.clone();
            move |txt: &str| {
              let parsed: Option<f64> = match t.as_str() {
                "8-bit" => txt.parse::<u8>().ok().map(|x| x as f64),
                "16-bit" => txt.parse::<u16>().ok().map(|x| x as f64),
                "32-bit" => txt.parse::<u32>().ok().map(|x| x as f64),
                "64-bit" => txt.parse::<u64>().ok().map(|x| x as f64),
                "128-bit" => txt.parse::<u128>().ok().map(|x| x as f64),
                _ => txt.parse::<f64>().ok(),
              };
              if let Some(p) = parsed {
                s.set_value(p);
              }
            }
          });
          let select_all = Rc::new({
            let s = spin.clone();
            move || s.select_region(0, -1)
          });
          let spin_w = spin.clone();
          let wire_activate = Rc::new(move |apply: Rc<dyn Fn()>, committed: Rc<Cell<bool>>| {
            let s = spin_w.clone();
            let act_committed = committed.clone();
            let act_apply = apply.clone();
            s.connect_activate(move |_| {
              act_committed.set(true);
              act_apply();
            });
            // GtkSpinButton suppresses ::activate while the text was just
            // edited, and the internal entry consumes that first Return before
            // bubbling. Catch Return in CAPTURE phase (runs before the entry
            // sees it) so a single Enter press applies.
            let kc = gtk::EventControllerKey::new();
            kc.set_propagation_phase(gtk::PropagationPhase::Capture);
            let kc_committed = committed.clone();
            let kc_apply = apply.clone();
            kc.connect_key_pressed(move |_, keyval, _keycode, _state| {
              if keyval == gtk::gdk::Key::Return || keyval == gtk::gdk::Key::KP_Enter || keyval == gtk::gdk::Key::ISO_Enter {
                kc_committed.set(true);
                kc_apply();
                gtk::glib::Propagation::Stop
              } else {
                gtk::glib::Propagation::Proceed
              }
            });
            s.add_controller(kc);
          });
          (spin.upcast::<gtk::Widget>(), read, seed, select_all, wire_activate)
        } else {
          let entry = gtk::Entry::new();
          entry.set_hexpand(true);
          let read = Rc::new({
            let e = entry.clone();
            move || e.text().to_string()
          });
          let seed = Rc::new({
            let e = entry.clone();
            move |txt: &str| e.set_text(txt)
          });
          let select_all = Rc::new({
            let e = entry.clone();
            move || e.select_region(0, -1)
          });
          let entry_w = entry.clone();
          let wire_activate = Rc::new(move |apply: Rc<dyn Fn()>, committed: Rc<Cell<bool>>| {
            let e = entry_w.clone();
            e.connect_activate(move |_| {
              committed.set(true);
              apply();
            });
          });
          (entry.upcast::<gtk::Widget>(), read, seed, select_all, wire_activate)
        };

        let slot = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
        slot.set_hexpand(true);
        slot.set_halign(gtk::Align::Start);
        slot.set_valign(gtk::Align::Center);
        hbox.append(&slot);

        // Resting content: [dropdown][manual-btn] for dropdown entries, else [value label].
        let mut resting: Vec<gtk::Widget> = Vec::new();
        let mut inline_label: Option<gtk::Label> = None;
        let mut manual_btn: Option<gtk::Button> = None;

        if use_dd {
          let empty: Vec<&str> = Vec::new();
          let string_list = gtk::StringList::new(&empty);
          let dd = gtk::DropDown::new(Some(string_list), None::<&gtk::Expression>);
          dd.set_enable_search(true);
          dd.set_hexpand(true);
          dd.set_halign(gtk::Align::Start);
          dd.set_valign(gtk::Align::Center);
          dd.set_tooltip_text(Some("Select a preset value"));

          let items: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
          let applying: Rc<Cell<bool>> = Rc::new(Cell::new(false));
          let custom_idx: Rc<Cell<Option<u32>>> = Rc::new(Cell::new(None));
          let last_labels: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
          let obj = self.clone();

          let dd_desc_only = dd_desc_only;
          let dd_sync = dd.clone();
          let obj_sync = obj.clone();
          let items_sync = items.clone();
          let applying_sync = applying.clone();
          let custom_sync = custom_idx.clone();
          let last_sync = last_labels.clone();
          let sync: Rc<dyn Fn()> = Rc::new(move || {
            let parsed = split_dropdown(&obj_sync.dropdown_items());
            *items_sync.borrow_mut() = parsed.clone();
            let value = obj_sync.value();
            let idx = match_item(&parsed, &value);
            let mut labels: Vec<String> = parsed.iter().map(|(d, v)| if dd_desc_only { d.clone() } else { format!("{d} = {v}") }).collect();
            let mut target = idx;
            custom_sync.set(None);
            if idx == u32::MAX && !value.is_empty() {
              labels.push(value);
              target = (labels.len() - 1) as u32;
              custom_sync.set(Some(target));
            }
            applying_sync.set(true);
            if *last_sync.borrow() != labels {
              let sl = gtk::StringList::new(&labels.iter().map(|s| s.as_str()).collect::<Vec<_>>());
              dd_sync.set_model(Some(&sl));
              *last_sync.borrow_mut() = labels;
            }
            dd_sync.set_selected(target);
            applying_sync.set(false);
          });

          let sync_items = sync.clone();
          let obj_items = obj.clone();
          obj_items.connect_dropdown_items_notify(move |_obj| sync_items());

          let sync_val = sync.clone();
          let obj_val = obj.clone();
          obj_val.connect_value_notify(move |_obj| sync_val());

          let items_click = items.clone();
          let applying_click = applying.clone();
          let custom_click = custom_idx.clone();
          let eid = entry_id;
          dd.connect_selected_notify(move |dd| {
            if applying_click.get() {
              return;
            }
            let sel = dd.selected();
            if sel == u32::MAX {
              return;
            }
            if custom_click.get() == Some(sel) {
              return;
            }
            if let Some((_, value)) = items_click.borrow().get(sel as usize) {
              if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
                let _ = tx.send((eid, format!("setval:{value}")));
              }
            }
          });

          let manual = gtk::Button::with_label(&Strings::RowGlyphManual.get());
          manual.add_css_class("flat");
          manual.add_css_class("flag-btn");
          manual.add_css_class("edit-btn");
          manual.set_valign(gtk::Align::Center);
          manual.set_tooltip_text(Some("Enter value manually"));

          slot.append(&dd);
          slot.append(&manual);
          resting.push(dd.upcast::<gtk::Widget>());
          resting.push(manual.clone().upcast::<gtk::Widget>());
          manual_btn = Some(manual);
        } else {
          let val_label = gtk::Label::new(Some(if v.is_empty() { "-" } else { &v }));
          val_label.set_xalign(0.0);
          val_label.set_hexpand(true);
          val_label.add_css_class("dbg-mono");
          val_label.add_css_class(&Strings::RowCssValueEdit.get());
          val_label.set_can_target(true);
          val_label.set_cursor_from_name(Some("pointer"));
          slot.append(&val_label);
          resting.push(val_label.clone().upcast::<gtk::Widget>());
          inline_label = Some(val_label);
        }

        let tick = gtk::Button::with_label(&Strings::RowGlyphOk.get());
        tick.add_css_class("flat");
        tick.add_css_class("flag-btn");
        tick.add_css_class("edit-btn");
        tick.set_valign(gtk::Align::Center);
        tick.set_tooltip_text(Some("Apply"));

        let cancel = gtk::Button::with_label(&Strings::RowGlyphCancel.get());
        cancel.add_css_class("flat");
        cancel.add_css_class("flag-btn");
        cancel.add_css_class("edit-btn");
        cancel.set_valign(gtk::Align::Center);
        cancel.set_tooltip_text(Some("Cancel"));

        // Pressing these must not steal focus from the editor: the focus-leave
        // handler cancels the edit (and detaches these buttons) before the
        // click's release can apply the value.
        tick.set_focus_on_click(false);
        cancel.set_focus_on_click(false);

        let editor_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
        editor_box.set_hexpand(true);
        editor_box.set_halign(gtk::Align::Start);
        editor_box.append(&editor);
        editor_box.append(&tick);
        editor_box.append(&cancel);

        let obj = self.clone();
        let eid = entry_id;
        let last: Rc<RefCell<String>> = Rc::new(RefCell::new(v.clone()));
        let committed: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let resting: Rc<Vec<gtk::Widget>> = Rc::new(resting);

        let end_edit = {
          let slot = slot.clone();
          let resting = resting.clone();
          let obj = obj.clone();
          move || {
            while let Some(child) = slot.first_child() {
              slot.remove(&child);
            }
            for w in resting.iter() {
              slot.append(w);
            }
            obj.set_editing(false);
          }
        };

        let apply: Rc<dyn Fn()> = Rc::new({
          let apply_read = apply_read.clone();
          let last = last.clone();
          let end_edit = end_edit.clone();
          let obj_apply = obj.clone();
          move || {
            let s = apply_read();
            let changed = *last.borrow() != s;
            if changed {
              *last.borrow_mut() = s.clone();
              if let Some(ref tx) = *ACTION_CHANNEL.lock().unwrap() {
                let _ = tx.send((eid, format!("setval:{s}")));
              }
            }
            end_edit();
            if changed {
              // Show the new value right away (after editing is cleared the
              // value notify re-renders the label); the async action handler
              // confirms/persists the same value immediately after.
              obj_apply.set_value(s);
            }
          }
        });

        let begin_edit = {
          let editor_box = editor_box.clone();
          let obj = obj.clone();
          let committed = committed.clone();
          let seed = seed.clone();
          let select_all = select_all.clone();
          let editor = editor.clone();
          let slot = slot.clone();
          move || {
            committed.set(false);
            seed(&obj.value());
            select_all();
            while let Some(child) = slot.first_child() {
              slot.remove(&child);
            }
            slot.append(&editor_box);
            obj.set_editing(true);
            editor.grab_focus();
          }
        };

        if let Some(btn) = manual_btn {
          let begin_click = begin_edit.clone();
          btn.connect_clicked(move |_| begin_click());
        } else if let Some(ref lbl) = inline_label {
          let gesture = gtk::GestureClick::new();
          let begin_click = begin_edit.clone();
          gesture.connect_released(move |_g, _n, _x, _y| begin_click());
          lbl.add_controller(gesture);
        }

        wire_activate(apply.clone(), committed.clone());

        let tick_click = tick.clone();
        let committed_click = committed.clone();
        let apply_click = apply.clone();
        tick_click.connect_clicked(move |_| {
          committed_click.set(true);
          apply_click();
        });

        let cancel_click = cancel.clone();
        let end_edit_cancel = end_edit.clone();
        cancel_click.connect_clicked(move |_| end_edit_cancel());

        let fc = gtk::EventControllerFocus::new();
        let committed_leave = committed.clone();
        let end_edit_leave = end_edit.clone();
        fc.connect_leave(move |_| {
          let committed = committed_leave.clone();
          let end_edit = end_edit_leave.clone();
          gtk::glib::source::idle_add_local_full(gtk::glib::Priority::LOW, move || {
            if !committed.get() {
              end_edit();
            }
            gtk::glib::ControlFlow::Break
          });
        });
        editor.add_controller(fc);

        if let Some(lbl) = inline_label.clone() {
          let obj_upd = self.clone();
          let lbl_v = lbl.clone();
          obj_upd.connect_value_notify(move |obj| {
            if obj.editing() {
              return;
            }
            render_value_label(&lbl_v, obj);
          });
          let obj_act = self.clone();
          let lbl_a = lbl.clone();
          obj_act.connect_flag_activated_at_notify(move |obj| {
            if obj.flag_activated_at() != 0 {
              let obj_t = obj.clone();
              gtk::glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
                if unix_ms().saturating_sub(obj_t.flag_activated_at()) >= 2000 {
                  obj_t.set_flag_activated_at(0);
                }
                gtk::glib::ControlFlow::Break
              });
            }
            if obj.editing() {
              return;
            }
            render_value_label(&lbl_a, obj);
          });
        }
      } else {
        let val_val = gtk::Label::new(Some(if v.is_empty() { "-" } else { &v }));
        val_val.set_xalign(0.0);
        val_val.set_hexpand(true);
        val_val.set_halign(gtk::Align::Start);
        val_val.add_css_class("dbg-mono");
        hbox.append(&val_val);

        let val_v = val_val.clone();
        self.connect_value_notify(move |obj| render_value_label(&val_v, obj));
        let val_a = val_val.clone();
        self.connect_flag_activated_at_notify(move |obj| {
          if obj.flag_activated_at() != 0 {
            let obj_t = obj.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
              if unix_ms().saturating_sub(obj_t.flag_activated_at()) >= 2000 {
                obj_t.set_flag_activated_at(0);
              }
              gtk::glib::ControlFlow::Break
            });
          }
          render_value_label(&val_a, obj);
        });
      }
    }

    // Drag source
    let entry_id_str = self.id();
    let payload = {
      let id = entry_id_str.clone();
      move || id.clone()
    };
    let drag_id = entry_id_str.parse::<u64>().unwrap_or(0);
    let label = move || {
      let grabbed = crate::ui::gtk::scroll::dnd::drag_count_for(drag_id);
      if grabbed == 1 { Strings::GrabbedOne.get() } else { format!("{} {}", grabbed, Strings::RowsPlural.get()) }
    };
    crate::ui::gtk::widgets::dnd::DragSpec::new(gtk::gdk::DragAction::MOVE, payload, label)
      .source_class(Strings::DndCssSource.get())
      .on_begin(crate::ui::gtk::scroll::dnd::begin_drag)
      .on_end(crate::ui::gtk::scroll::cancel_preview)
      .install(&vbox);

    vbox.upcast::<gtk::Widget>()
  }
}
