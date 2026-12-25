use crate::AppState;
use crate::ui::gtk::strings::Strings;
use black_box::{Accessor, HexViewType, ValueType};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

fn view_for(mode: u32, size_idx: u32, signed: bool) -> HexViewType {
  if mode == 2 {
    match size_idx {
      0 => HexViewType::F32,
      _ => HexViewType::F64,
    }
  } else {
    match (size_idx, signed) {
      (0, false) => HexViewType::U8,
      (0, true) => HexViewType::I8,
      (1, false) => HexViewType::U16,
      (1, true) => HexViewType::I16,
      (2, false) => HexViewType::U32,
      (2, true) => HexViewType::I32,
      (3, false) => HexViewType::U64,
      (3, true) => HexViewType::I64,
      (4, false) => HexViewType::U128,
      (4, true) => HexViewType::I128,
      _ => HexViewType::U8,
    }
  }
}

/// Parse a decimal integer, or a `0x`-prefixed raw bit pattern, for the
/// selected width.  Range-checked so oversized values are rejected up front.
fn parse_int_value(text: &str, view: HexViewType, endian: black_box::Endian) -> Result<Vec<u8>, String> {
  use black_box::ToBytes;
  let t = text.trim();
  let bits = view.size() * 8;
  if t.starts_with("0x") || t.starts_with("0X") {
    let u = u128::from_str_radix(t[2..].trim(), 16).map_err(|_| format!("'{t}' is not a valid hex integer"))?;
    let hi = if view.size() == 16 { u128::MAX } else { (1u128 << bits) - 1 };
    if u > hi {
      return Err(format!("{t} does not fit {}-bit {}", bits, if view.is_signed() { "signed" } else { "unsigned" }));
    }
    return Ok(u.to_bytes(endian)[..view.size()].to_vec());
  }
  if view.is_signed() {
    let v: i128 = t.parse().map_err(|_| format!("'{t}' is not a valid integer"))?;
    let (lo, hi) = if view.size() == 16 {
      (i128::MIN, i128::MAX)
    } else {
      (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    };
    if v < lo || v > hi {
      return Err(format!("{t} does not fit {bits}-bit signed ({lo}..{hi})"));
    }
    Ok((v as u128).to_bytes(endian)[..view.size()].to_vec())
  } else {
    let v: u128 = t.parse().map_err(|_| format!("'{t}' is not a valid integer"))?;
    let hi = if view.size() == 16 { u128::MAX } else { (1u128 << bits) - 1 };
    if v > hi {
      return Err(format!("{t} does not fit {bits}-bit unsigned (0..{hi})"));
    }
    Ok(v.to_bytes(endian)[..view.size()].to_vec())
  }
}

fn parse_float_value(text: &str, view: HexViewType, endian: black_box::Endian) -> Result<Vec<u8>, String> {
  use black_box::ToBytes;
  let t = text.trim();
  let err = || format!("'{t}' is not a valid float");
  match view {
    HexViewType::F32 => t.parse::<f32>().map(|v| v.to_bytes(endian)).map_err(|_| err()),
    HexViewType::F64 => t.parse::<f64>().map(|v| v.to_bytes(endian)).map_err(|_| err()),
    _ => Err(err()),
  }
}

fn display_current(bytes: &[u8], view: HexViewType, mode: u32, endian: black_box::Endian) -> String {
  if bytes.is_empty() {
    return "??".into();
  }
  let sz = view.size();
  let slice = if bytes.len() >= sz { &bytes[..sz] } else { bytes };
  if mode == 0 {
    kutility::bytes::hex_pretty(slice)
  } else {
    view.format_value_e(slice, endian)
  }
}

fn commit_writes(dbg: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>, writes: &[(usize, Vec<u8>)]) -> Result<usize, String> {
  let mut total = 0;
  for &(addr, ref bytes) in writes {
    let n = bytes.len();
    let result = if let Some(ref h) = aps.read().dbg_handle {
      let original = dbg.read().read_mem(addr, n).unwrap_or_default();
      let result = h.write_memory(addr, bytes.clone());
      if result.is_ok() {
        dbg.write().add_memory_edit(black_box::MemoryEdit { address: addr, original_bytes: original, new_bytes: bytes.clone() });
      }
      result
    } else {
      dbg.write().write_bytes(addr, bytes)
    };
    result.map_err(|e| e.to_string())?;
    total += n;
  }
  Ok(total)
}

pub(super) fn write_value_dialog(dbg: &Arc<RwLock<Accessor>>, addr: u64, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial_mode: u32, initial_size: u32, initial_signed: bool) {
  let title = format!("Write to {:#X}", addr);
  let win = gtk::Window::builder().title(&title).transient_for(mw).modal(true).default_width(430).default_height(-1).build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  // CSS for the one-liner entry (matches Write-asm / Edit Register dialogs).
  let css = gtk::CssProvider::new();
  css.load_from_string(r#".write-asm-entry { border-radius: 6px; padding: 6px 8px; min-height: 20px; } "#);
  gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

  let consts = crate::CONSTS.clone();

  let mode_items = [Strings::DbgHexModeHex.get(), Strings::DbgHexModeInt.get(), Strings::DbgHexModeFloat.get()];
  let mode_refs: Vec<&str> = mode_items.iter().map(String::as_str).collect();
  let mode_dd = gtk::DropDown::from_strings(&mode_refs);
  mode_dd.set_selected(initial_mode.min(2));

  let size_int_items = [Strings::DbgHexSizeInt8.get(), Strings::DbgHexSizeInt16.get(), Strings::DbgHexSizeInt32.get(), Strings::DbgHexSizeInt64.get(), Strings::DbgHexSizeInt128.get()];
  let size_int_refs: Vec<&str> = size_int_items.iter().map(String::as_str).collect();
  let size_int = gtk::StringList::new(&size_int_refs);
  let size_f_items = [Strings::DbgHexSizeF32.get(), Strings::DbgHexSizeF64.get()];
  let size_f_refs: Vec<&str> = size_f_items.iter().map(String::as_str).collect();
  let size_f = gtk::StringList::new(&size_f_refs);

  let size_dd = gtk::DropDown::new(Some(if initial_mode == 2 { size_f.clone() } else { size_int.clone() }), None::<&gtk::Expression>);
  let init_size_sel = if initial_mode == 2 { initial_size.min(1) } else { initial_size.min(4) };
  size_dd.set_selected(init_size_sel);

  let signed_cb = gtk::CheckButton::with_label(&Strings::DbgCbSigned.get());
  signed_cb.set_active(initial_signed);
  signed_cb.set_visible(initial_mode == 1);

  let endian_dd = gtk::DropDown::from_strings(&["LE", "BE"]);
  endian_dd.set_selected(if dbg.read().endianness() == black_box::Endian::Big { 1 } else { 0 });
  endian_dd.set_tooltip_text(Some("Byte order used to encode the value"));

  let entry = gtk::Entry::new();
  entry.add_css_class("dbg-mono");
  entry.add_css_class("write-asm-entry");
  entry.set_hexpand(true);
  let ph = if initial_mode == 0 {
    Strings::DbgPhHexBytes.get()
  } else if initial_mode == 1 {
    "0 (decimal; 0x2A for hex)".to_string()
  } else {
    "0.0".to_string()
  };
  entry.set_placeholder_text(Some(&ph));

  let state: Rc<RefCell<Option<Vec<u8>>>> = Rc::new(RefCell::new(None));

  let status_lbl = gtk::Label::new(None);
  status_lbl.set_halign(gtk::Align::Start);
  status_lbl.set_wrap(true);
  status_lbl.set_hexpand(true);
  status_lbl.set_selectable(true);

  let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
  warn_icon.set_tooltip_text(Some("Byte count differs from the selected size"));
  warn_icon.set_visible(false);

  let write_btn = gtk::Button::with_label(&Strings::DbgBtnWrite.get());
  write_btn.set_sensitive(false);

  let current_lbl = gtk::Label::new(None);
  current_lbl.set_halign(gtk::Align::Start);
  current_lbl.set_hexpand(true);
  current_lbl.set_max_width_chars(32);
  current_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
  current_lbl.add_css_class("dbg-mono");
  current_lbl.set_tooltip_text(Some("Current bytes at this address"));

  let orig_bytes = dbg.read().read_mem(addr as usize, 16).unwrap_or_default();

  // Prefill the entry with the current bytes at this address, formatted for the
  // initial view (like Write-asm prefills the current opcode).
  let init_endian = dbg.read().endianness();
  let init_view = view_for(initial_mode, init_size_sel, initial_signed);
  if let Ok(b) = dbg.read().read_mem(addr as usize, init_view.size()) {
    if b.len() >= init_view.size() {
      let slice = &b[..init_view.size()];
      let t = if initial_mode == 0 { kutility::bytes::hex_pretty(slice) } else { init_view.format_value_e(slice, init_endian) };
      entry.set_text(&t);
    }
  }

  // ── Realtime validation ──
  let mode_v = mode_dd.clone();
  let size_v = size_dd.clone();
  let signed_v = signed_cb.clone();
  let entry_v = entry.clone();
  let state_v = state.clone();
  let status_v = status_lbl.clone();
  let warn_v = warn_icon.clone();
  let btn_v = write_btn.clone();
  let cur_v = current_lbl.clone();
  let orig_v = orig_bytes.clone();
  let endian_v = endian_dd.clone();
  let sync_endian_vis = {
    let mode_v = mode_dd.clone();
    let size_v = size_dd.clone();
    let signed_v = signed_cb.clone();
    let ed = endian_dd.clone();
    move || {
      let mode = mode_v.selected();
      let view = view_for(mode, size_v.selected(), signed_v.is_active());
      ed.set_visible(mode != 0 && view.size() >= 2);
    }
  };
  sync_endian_vis();
  let validate: Rc<dyn Fn()> = Rc::new(move || {
    let endian = if endian_v.selected() == 1 { black_box::Endian::Big } else { black_box::Endian::Little };
    let mode = mode_v.selected();
    let view = view_for(mode, size_v.selected(), signed_v.is_active());
    cur_v.set_markup(&format!("<span foreground='#808080'>current: {}</span>", display_current(&orig_v, view, mode, endian)));

    let text = entry_v.text().trim().to_string();
    if text.is_empty() {
      *state_v.borrow_mut() = None;
      status_v.set_markup("");
      warn_v.set_visible(false);
      btn_v.set_sensitive(false);
      return;
    }
    let parsed = match mode {
      0 => kutility::bytes::parse_hex(&text),
      1 => parse_int_value(&text, view, endian),
      _ => parse_float_value(&text, view, endian),
    };
    match parsed {
      Ok(mut bytes) => {
        let want = view.size();
        if mode == 0 && want != 0 && bytes.len() < want {
          let mut padded = vec![0u8; want - bytes.len()];
          padded.append(&mut bytes);
          bytes = padded;
        }
        let n = bytes.len();
        let mismatch = mode == 0 && want != 0 && n != want;
        warn_v.set_visible(mismatch);
        let (color, msg) = if mismatch {
          ("#E66100", format!("{n} bytes: {} (size {want})", kutility::bytes::hex_pretty(&bytes)))
        } else {
          ("#26A269", format!("{n} bytes: {}", kutility::bytes::hex_pretty(&bytes)))
        };
        status_v.set_markup(&format!("<span foreground='{color}'>{msg}</span>"));
        *state_v.borrow_mut() = Some(bytes);
        btn_v.set_sensitive(true);
      }
      Err(e) => {
        warn_v.set_visible(false);
        status_v.set_markup(&format!("<span foreground='#C01C28'>{e}</span>"));
        *state_v.borrow_mut() = None;
        btn_v.set_sensitive(false);
      }
    }
  });

  // Track the interpretation the current entry text was rendered under, so a
  // type change can re-parse it and re-render the same bytes in the new view.
  // Endianness changes intentionally do NOT re-render the entry.
  let last_state: Rc<RefCell<(u32, HexViewType, black_box::Endian)>> =
    Rc::new(RefCell::new((initial_mode, init_view, init_endian)));
  let last_mode: Rc<RefCell<u32>> = Rc::new(RefCell::new(initial_mode));
  let convert: Rc<dyn Fn()> = {
    let mode_v = mode_dd.clone();
    let size_v = size_dd.clone();
    let signed_v = signed_cb.clone();
    let entry_v = entry.clone();
    let endian_v = endian_dd.clone();
    let last = last_state.clone();
    let validate = validate.clone();
    Rc::new(move || {
      let text = entry_v.text().trim().to_string();
      if text.is_empty() {
        validate();
        return;
      }
      let (old_mode, old_view, old_endian) = *last.borrow();
      let new_mode = mode_v.selected();
      let new_view = view_for(new_mode, size_v.selected(), signed_v.is_active());
      let new_endian =
        if endian_v.selected() == 1 { black_box::Endian::Big } else { black_box::Endian::Little };
      let parsed = match old_mode {
        0 => kutility::bytes::parse_hex(&text),
        1 => parse_int_value(&text, old_view, old_endian),
        _ => parse_float_value(&text, old_view, old_endian),
      };
      let Ok(bytes) = parsed else {
        validate();
        return;
      };
      let t = if new_mode == 0 {
        kutility::bytes::hex_pretty(&bytes)
      } else {
        let mut out = bytes;
        if out.len() < new_view.size() {
          let mut padded = vec![0u8; new_view.size() - out.len()];
          padded.append(&mut out);
          out = padded;
        }
        new_view.format_value_e(&out, new_endian)
      };
      entry_v.set_text(&t);
      *last.borrow_mut() = (new_mode, new_view, new_endian);
      validate();
    })
  };

  // Type switch: swap the size model, keep the closest width, mirror the hex dump.
  let mode_m = mode_dd.clone();
  let size_m = size_dd.clone();
  let signed_m = signed_cb.clone();
  let entry_m = entry.clone();
  let size_int_m = size_int.clone();
  let size_f_m = size_f.clone();
  let convert_m = convert.clone();
  let sync_endian_vis_m = sync_endian_vis.clone();
  let last_mode_m = last_mode.clone();
  mode_dd.connect_selected_notify(move |_| {
    let prev_mode = *last_mode_m.borrow();
    let mode = mode_m.selected();
    signed_m.set_visible(mode == 1);
    let old = size_m.selected();
    let ph = if mode == 0 {
      Strings::DbgPhHexBytes.get()
    } else if mode == 1 {
      "0 (decimal; 0x2A for hex)".to_string()
    } else {
      "0.0".to_string()
    };
    entry_m.set_placeholder_text(Some(&ph));
    if mode == 2 {
      size_m.set_model(Some(&size_f_m));
      size_m.set_selected(match old {
        2 => 0,
        3 => 1,
        _ => 0,
      });
    } else if prev_mode == 2 {
      size_m.set_model(Some(&size_int_m));
      size_m.set_selected(match old {
        0 => 2,
        1 => 3,
        _ => 2,
      });
    }
    *last_mode_m.borrow_mut() = mode;
    sync_endian_vis_m();
    convert_m();
  });

  size_dd.connect_selected_notify({
    let v = convert.clone();
    let s = sync_endian_vis.clone();
    move |_| {
      s();
      v();
    }
  });
  signed_cb.connect_toggled({
    let v = convert.clone();
    let s = sync_endian_vis.clone();
    move |_| {
      s();
      v();
    }
  });
  endian_dd.connect_selected_notify({
    let v = validate.clone();
    move |_| v()
  });
  entry.connect_changed({
    let v = validate.clone();
    move |_| v()
  });

  let btn_enter = write_btn.clone();
  entry.connect_activate(move |_| {
    if btn_enter.is_sensitive() {
      btn_enter.activate();
    }
  });

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);

  let controls = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  controls.append(&mode_dd);
  controls.append(&size_dd);
  controls.append(&endian_dd);
  controls.append(&signed_cb);
  vbox.append(&controls);

  vbox.append(&entry);

  let info_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  info_box.append(&warn_icon);
  info_box.append(&status_lbl);
  vbox.append(&info_box);

  vbox.append(&current_lbl);

  let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  bottom.append(&write_btn);
  bottom.append(&close_btn);
  bottom.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  let hint = gtk::Label::new(Some("Enter to write"));
  hint.add_css_class("dim-label");
  bottom.append(&hint);
  vbox.append(&bottom);

  win.set_child(Some(&vbox));

  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });

  let state_w = state.clone();
  let aps_w = aps.clone();
  let dbg_w = dbg.clone();
  let mw_w = mw.clone();
  let win_w = win.clone();
  let a = addr as usize;
  write_btn.connect_clicked(move |_| {
    let Some(bytes) = state_w.borrow().clone() else { return };
    match commit_writes(&dbg_w, &aps_w, &[(a, bytes)]) {
      Ok(n) => {
        let _ = aps_w.read().refresh.ch.0.send(());
        crate::ui::gtk::notify::notify(&mw_w, &aps_w, kutility::UIMessage::new(Strings::MsgTitleWritten.get(), format!("{n} bytes at {:#X}", a)));
        win_w.close();
      }
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_w, &aps_w, kutility::UIMessage::new(Strings::MsgTitleError.get(), e));
      }
    }
  });

  validate();

  win.present();
}

pub(super) fn write_typed_values_dialog(dbg: &Arc<RwLock<Accessor>>, addresses: &[u64], vt: ValueType, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>) {
  if addresses.is_empty() {
    return;
  }
  let bitness = aps.read().bitness;
  let title = if addresses.len() == 1 {
    format!("Set value at {:#X}", addresses[0])
  } else {
    format!("Set value for {} addresses", addresses.len())
  };
  let win = gtk::Window::builder().title(&title).transient_for(mw).modal(true).default_width(460).default_height(-1).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let css = gtk::CssProvider::new();
  css.load_from_string(r#".write-asm-entry { border-radius: 6px; padding: 6px 8px; min-height: 20px; } "#);
  gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

  let consts = crate::CONSTS.clone();
  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);

  let type_lbl = gtk::Label::new(Some(&format!("Type: {}", vt.name())));
  type_lbl.set_halign(gtk::Align::Start);
  vbox.append(&type_lbl);

  let entry = gtk::Entry::new();
  entry.add_css_class("dbg-mono");
  entry.add_css_class("write-asm-entry");
  entry.set_hexpand(true);
  let initial = dbg.read().read_mem(addresses[0] as usize, vt.stride_for_display()).unwrap_or_default();
  entry.set_text(&vt.format_bytes(&initial, bitness));
  vbox.append(&entry);

  let status_lbl = gtk::Label::new(None);
  status_lbl.set_halign(gtk::Align::Start);
  status_lbl.set_wrap(true);
  status_lbl.set_hexpand(true);
  status_lbl.set_selectable(true);
  vbox.append(&status_lbl);

  let state: Rc<RefCell<Option<Vec<u8>>>> = Rc::new(RefCell::new(None));
  let write_btn = gtk::Button::with_label(&Strings::DbgBtnWrite.get());
  write_btn.set_sensitive(false);

  let validate: Rc<dyn Fn()> = {
    let entry_v = entry.clone();
    let state_v = state.clone();
    let status_v = status_lbl.clone();
    let btn_v = write_btn.clone();
    Rc::new(move || {
      let text = entry_v.text().trim().to_string();
      if text.is_empty() {
        *state_v.borrow_mut() = None;
        status_v.set_markup("");
        btn_v.set_sensitive(false);
        return;
      }
      match vt.parse_from_str(&text, bitness) {
        Some(bytes) => {
          status_v.set_markup(&format!("<span foreground='#26A269'>{} bytes: {}</span>", bytes.len(), kutility::bytes::hex_pretty(&bytes)));
          *state_v.borrow_mut() = Some(bytes);
          btn_v.set_sensitive(true);
        }
        None => {
          status_v.set_markup("<span foreground='#C01C28'>Cannot parse this value</span>");
          *state_v.borrow_mut() = None;
          btn_v.set_sensitive(false);
        }
      }
    })
  };
  entry.connect_changed({
    let v = validate.clone();
    move |_| v()
  });
  let btn_enter = write_btn.clone();
  entry.connect_activate(move |_| {
    if btn_enter.is_sensitive() {
      btn_enter.activate();
    }
  });

  let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  bottom.append(&write_btn);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  bottom.append(&close_btn);
  bottom.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  let hint = gtk::Label::new(Some(&format!("Enter to write to {} address(es)", addresses.len())));
  hint.add_css_class("dim-label");
  bottom.append(&hint);
  vbox.append(&bottom);

  win.set_child(Some(&vbox));
  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });

  let state_w = state.clone();
  let aps_w = aps.clone();
  let dbg_w = dbg.clone();
  let mw_w = mw.clone();
  let win_w = win.clone();
  let addrs_w: Vec<u64> = addresses.to_vec();
  let count = addresses.len();
  write_btn.connect_clicked(move |_| {
    let Some(bytes) = state_w.borrow().clone() else { return };
    let writes: Vec<(usize, Vec<u8>)> = addrs_w.iter().map(|&a| (a as usize, bytes.clone())).collect();
    match commit_writes(&dbg_w, &aps_w, &writes) {
      Ok(n) => {
        let _ = aps_w.read().refresh.ch.0.send(());
        crate::log!("[resolve-addresses] set value {:?}: {} bytes at {} address(es)", vt, n, count);
        crate::ui::gtk::notify::notify(&mw_w, &aps_w, kutility::UIMessage::new(Strings::MsgTitleWritten.get(), format!("{n} bytes written to {count} address(es)")));
        win_w.close();
      }
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_w, &aps_w, kutility::UIMessage::new(Strings::MsgTitleError.get(), e));
      }
    }
  });

  validate();
  win.present();
}
