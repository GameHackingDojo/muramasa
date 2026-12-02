use crate::AppState;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

const SZ_NAMES: &[&str] = &["8-bit", "16-bit", "32-bit", "64-bit", "128-bit"];
const SZ_VALS: &[usize] = &[1, 2, 4, 8, 16];

enum Index {
  DecU = 0,
  DecI,
  Hex,
  Bin,
  F32,
  F64,
  Ascii,
  Utf8,
  Utf16,
  Asm86,
  Asm64,
  Count,
}

pub fn vcvt_win(mwin: &gtk::ApplicationWindow, _aps: Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::ValueConverter) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder().transient_for(mwin).resizable(false).title(obfstr::obfstr!("Value Converter")).default_width(520).default_height(400).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::ValueConverter, &win);

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  grid.set_margin_all(consts.margin);

  let mut grow: i32 = 0;

  // ── Size selector + Signed toggle ───────────────────────
  let sz_lbl = gtk::Label::new(Some("Size"));
  let sz_bx = gtk::Box::new(gtk4::Orientation::Horizontal, consts.ipad);
  let sz_dd = gtk::DropDown::from_strings(&SZ_NAMES);
  sz_dd.set_hexpand(true);
  sz_dd.set_selected(3);
  let signed_cb = gtk::CheckButton::with_label("Signed");
  sz_bx.append(&sz_dd);
  sz_bx.append(&signed_cb);
  grid.attach(&sz_lbl, 0, grow, 1, 1);
  grid.attach(&sz_bx, 1, grow, 1, 1);
  // grid.attach(&signed_cb, 2, grow, 1, 1);
  grow += 1;

  // ── Entries ─────────────────────────────────────────────
  let entries: Vec<gtk::Entry> = (0..Index::Count as usize).map(|_| gtk::Entry::new()).collect();
  for e in &entries {
    e.set_hexpand(true);
  }

  let labels = ["Decimal (unsigned)", "Decimal (signed)", "Hex", "Binary", "Float (f32)", "Float (f64)", "ASCII", "UTF-8", "UTF-16", "ASM X86", "ASM X64"];
  for (i, lbl_text) in labels.iter().enumerate() {
    let lbl = gtk::Label::new(Some(lbl_text));
    grid.attach(&lbl, 0, grow, 1, 1);
    grid.attach(&entries[i], 1, grow, 1, 1);
    grow += 1;
  }
  entries[Index::Bin as usize].set_editable(false);
  entries[Index::Asm86 as usize].set_editable(false);
  entries[Index::Asm64 as usize].set_editable(false);

  win.set_child(Some(&grid));
  win.present();

  // ── Re-entrancy guard ───────────────────────────────────
  let busy = Rc::new(RefCell::new(false));

  // ── Refresh all fields from a canonical byte vector ─────
  fn set_all(entries: &[gtk::Entry], bytes: &[u8], size: usize, signed: bool, skip: usize) {
    let raw = black_box::bytes_to_u128(bytes);

    if skip != Index::DecU as usize {
      entries[Index::DecU as usize].set_text(&raw.to_string());
    }
    if signed {
      let signed_val = match size {
        1 => i8::from_ne_bytes(bytes[..1].try_into().unwrap()) as i128,
        2 => i16::from_ne_bytes(bytes[..2].try_into().unwrap()) as i128,
        4 => i32::from_ne_bytes(bytes[..4].try_into().unwrap()) as i128,
        8 => i64::from_ne_bytes(bytes[..8].try_into().unwrap()) as i128,
        16 => i128::from_ne_bytes(bytes[..16].try_into().unwrap()) as i128,
        _ => raw as i128,
      };
      if skip != Index::DecI as usize {
        entries[Index::DecI as usize].set_text(&signed_val.to_string());
      }
    } else if skip != Index::DecI as usize {
      entries[Index::DecI as usize].set_text(&raw.to_string());
    }
    if skip != Index::Hex as usize {
      entries[Index::Hex as usize].set_text(&black_box::format_hex(bytes));
    }
    if skip != Index::Bin as usize {
      entries[Index::Bin as usize].set_text(&black_box::format_binary(bytes));
    }

    if size >= 4 {
      let mut f32_arr = [0u8; 4];
      f32_arr.copy_from_slice(&bytes[..4]);
      let f32_val = f32::from_ne_bytes(f32_arr);
      if skip != Index::F32 as usize {
        entries[Index::F32 as usize].set_text(&black_box::shorten_float(&f32_val.to_string()));
      }
    }
    if size >= 8 {
      let mut f64_arr = [0u8; 8];
      f64_arr.copy_from_slice(&bytes[..8]);
      let f64_val = f64::from_ne_bytes(f64_arr);
      if skip != Index::F64 as usize {
        entries[Index::F64 as usize].set_text(&black_box::shorten_float(&f64_val.to_string()));
      }
    }

    if skip != Index::Ascii as usize {
      entries[Index::Ascii as usize].set_text(&bytes.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect::<String>());
    }
    if skip != Index::Utf8 as usize {
      entries[Index::Utf8 as usize].set_text(&String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| "invalid UTF-8".into()));
    }
    if skip != Index::Utf16 as usize && bytes.len() >= 2 {
      let utf16_chars: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_ne_bytes(c.try_into().unwrap())).collect();
      entries[Index::Utf16 as usize].set_text(&String::from_utf16(&utf16_chars).unwrap_or_else(|_| "invalid UTF-16".into()));
    }

    if skip != Index::Asm86 as usize {
      entries[Index::Asm86 as usize].set_text(&black_box::disassemble_bytes(bytes, 32, 0));
    }
    if skip != Index::Asm64 as usize {
      entries[Index::Asm64 as usize].set_text(&black_box::disassemble_bytes(bytes, 64, 0));
    }
  }

  // ── Parse source entry and refresh all ──────────────────
  fn parse_and_update(entries: &[gtk::Entry], src: usize, sz_dd: &gtk::DropDown, signed_cb: &gtk::CheckButton) {
    let text = entries[src].text();
    let size = SZ_VALS[sz_dd.selected() as usize];
    let signed = signed_cb.is_active();

    let bytes: Option<Vec<u8>> = match src {
      i if i == Index::DecU as usize || i == Index::DecI as usize => black_box::parse_numeric(&text).map(|v| black_box::u128_to_bytes(v, size)),
      i if i == Index::Hex as usize => {
        let clean = text.trim().strip_prefix("0x").or_else(|| text.trim().strip_prefix("0X")).unwrap_or(text.trim());
        let clean: String = clean.chars().filter(|c| !c.is_whitespace()).collect();
        u128::from_str_radix(&clean, 16).ok().map(|v| black_box::u128_to_bytes(v, size))
      }
      i if i == Index::Bin as usize => {
        let clean: String = text.chars().filter(|&c| c == '0' || c == '1').collect();
        if clean.is_empty() {
          return;
        }
        let mut val: u128 = 0;
        for c in clean.chars() {
          val = (val.wrapping_shl(1)) | (c as u128 - 0x30);
        }
        Some(black_box::u128_to_bytes(val, size))
      }
      i if i == Index::F32 as usize => text.trim().parse::<f32>().ok().map(|v| v.to_ne_bytes().to_vec()),
      i if i == Index::F64 as usize => text.trim().parse::<f64>().ok().map(|v| v.to_ne_bytes().to_vec()),
      i if i == Index::Ascii as usize => {
        if text.is_empty() {
          return;
        }
        Some(text.as_bytes().to_vec())
      }
      i if i == Index::Utf8 as usize => {
        if text.is_empty() {
          return;
        }
        Some(text.as_bytes().to_vec())
      }
      i if i == Index::Utf16 as usize => {
        if text.is_empty() {
          return;
        }
        Some(text.encode_utf16().flat_map(|c| c.to_ne_bytes()).collect())
      }
      _ => return,
    };
    let bytes = match bytes {
      Some(b) if !b.is_empty() => b,
      _ => return,
    };
    set_all(entries, &bytes, size, signed, src);
  }

  // ── Wire up entries ─────────────────────────────────────
  for (i, entry) in entries.iter().enumerate() {
    let entries_c = entries.clone();
    let busy_c = busy.clone();
    let sz_dd_c = sz_dd.clone();
    let signed_cb_c = signed_cb.clone();
    entry.connect_changed(move |_| {
      if *busy_c.borrow() {
        return;
      }
      *busy_c.borrow_mut() = true;
      parse_and_update(&entries_c, i, &sz_dd_c, &signed_cb_c);
      *busy_c.borrow_mut() = false;
    });
  }

  // ── Size / signed changes re-parse from DecU ────────────
  let entries_c = entries.clone();
  let busy_c = busy.clone();
  let sz_dd_c = sz_dd.clone();
  let signed_cb_c = signed_cb.clone();

  // Size dropdown change
  let entries_c2 = entries_c.clone();
  let busy_c2 = busy_c.clone();
  let signed_cb_c2 = signed_cb_c.clone();
  sz_dd.connect_selected_notify(move |dd| {
    if *busy_c2.borrow() {
      return;
    }
    *busy_c2.borrow_mut() = true;
    parse_and_update(&entries_c2, Index::DecU as usize, dd, &signed_cb_c2);
    *busy_c2.borrow_mut() = false;
  });

  // Signed toggle change
  let entries_c3 = entries_c.clone();
  let busy_c3 = busy_c.clone();
  let sz_dd_c3 = sz_dd_c.clone();
  signed_cb.connect_toggled(move |cb| {
    if *busy_c3.borrow() {
      return;
    }
    *busy_c3.borrow_mut() = true;
    parse_and_update(&entries_c3, Index::DecU as usize, &sz_dd_c3, cb);
    *busy_c3.borrow_mut() = false;
  });
}
