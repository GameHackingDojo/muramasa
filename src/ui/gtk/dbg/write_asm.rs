use crate::AppState;
use crate::ui::gtk::{script::engine::{highlight_ce, setup_ce_tags}, strings::Strings};
use black_box::Accessor;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::sync::Arc;

pub(super) fn write_asm_dialog(dbg: &Arc<RwLock<Accessor>>, addr: u64, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, initial: &str) {
  let title = format!("Assemble at {:#X}", addr);
  let win = gtk::Window::builder().title(&title).transient_for(mw).modal(true).default_width(430).default_height(-1).build();

  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let consts = crate::CONSTS.clone();

  // CSS for the one-liner text view
  let css = gtk::CssProvider::new();
  css.load_from_string(r#".write-asm-entry { border-radius: 6px; padding: 6px 8px; min-height: 20px; } "#);
  gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

  let buffer = gtk::TextBuffer::new(None);
  let table = buffer.tag_table();
  let colors = aps.read().set.editor_syntax_colors.clone();
  setup_ce_tags(&table, &colors);

  let error_lbl = gtk::Label::new(None);
  error_lbl.set_halign(gtk::Align::Start);
  error_lbl.set_wrap(true);
  error_lbl.set_hexpand(true);
  // error_lbl.set_max_width_chars(60);
  error_lbl.set_selectable(true);

  let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
  warn_icon.set_tooltip_text(Some("Original instruction size differs from new. Enable NOP fill to avoid leaving garbage bytes."));
  warn_icon.set_visible(false);

  let nop_cb = gtk::CheckButton::with_label("Fill remaining bytes with NOPs");
  nop_cb.set_active(true);
  aps.write().set.fill_nops = true;

  let last_n = std::rc::Rc::new(std::cell::Cell::new(0usize));
  let last_orig_size = std::rc::Rc::new(std::cell::Cell::new(0usize));
  {
    let aps_nop = aps.clone();
    let warn_c = warn_icon.clone();
    let err_lbl_c = error_lbl.clone();
    let last_n_c = last_n.clone();
    let last_orig_c = last_orig_size.clone();
    nop_cb.connect_toggled(move |cb| {
      aps_nop.write().set.fill_nops = cb.is_active();
      let n = last_n_c.get();
      if n > 0 {
        let orig = last_orig_c.get();
        let show_warn = !cb.is_active() && orig != 0 && orig != n;
        warn_c.set_visible(show_warn);
        let size_color = if show_warn { "#E66100" } else { "#26A269" };
        let s = if n == 1 { "" } else { "s" };
        let os = if orig == 1 { "" } else { "s" };
        err_lbl_c.set_markup(&format!("<span foreground='{}'>{} byte{s}</span> (original: {} byte{os})", size_color, n, orig));
      }
    });
  }

  let assemble_btn = gtk::Button::with_label(&Strings::DbgBtnAssemble.get());
  assemble_btn.set_sensitive(false);

  let guard = std::cell::Cell::new(false);
  let dbg_c = dbg.clone();
  let error_lbl_c = error_lbl.clone();
  let btn_c = assemble_btn.clone();
  let addr_c = addr;
  let warn_c = warn_icon.clone();
  let nop_c = nop_cb.clone();
  let last_n_c = last_n.clone();
  let last_orig_c = last_orig_size.clone();
  buffer.connect_changed(move |buf| {
    if guard.replace(true) {
      return;
    }
    let start = buf.start_iter();
    let end = buf.end_iter();
    buf.remove_all_tags(&start, &end);
    highlight_ce(buf);

    let text = buf.text(&start, &end, false).trim().to_string();
    if text.is_empty() {
      error_lbl_c.set_text("");
      warn_c.set_visible(false);
      last_n_c.set(0);
      btn_c.set_sensitive(false);
    } else {
      match dbg_c.read().assemble(&text, addr_c) {
        Ok(bytes) => {
          let n = bytes.len();
          let s = if n == 1 { "" } else { "s" };
          let orig_size = dbg_c.read().disassemble(addr_c, 1).ok().and_then(|v| v.first().map(|i| i.bytes.len())).unwrap_or(0);
          let show_warn = !nop_c.is_active() && orig_size != 0 && orig_size != n;
          warn_c.set_visible(show_warn);
          let size_color = if show_warn { "#E66100" } else { "#26A269" };
          let os = if orig_size == 1 { "" } else { "s" };
          error_lbl_c.set_markup(&format!("<span foreground='{}'>{} byte{s}</span> (original: {} byte{os})", size_color, n, orig_size));
          last_n_c.set(n);
          last_orig_c.set(orig_size);

          btn_c.set_sensitive(true);
        }
        Err(e) => {
          error_lbl_c.set_markup(&format!("<span foreground='#C01C28'>{}</span>", e));
          warn_c.set_visible(false);
          last_n_c.set(0);
          btn_c.set_sensitive(false);
        }
      }
    }
    guard.set(false);
  });

  // Now set initial text so the connect_changed handler will fire and highlight it.
  if !initial.is_empty() {
    buffer.set_text(initial);
  }

  let view = gtk::TextView::with_buffer(&buffer);
  view.set_monospace(true);
  view.add_css_class("ed-mono");
  view.add_css_class("write-asm-entry");
  view.set_wrap_mode(gtk::WrapMode::None);
  view.set_height_request(36);
  view.set_accepts_tab(false);
  {
    let btn = assemble_btn.clone();
    let kc = gtk::EventControllerKey::new();
    kc.connect_key_pressed(move |_, key, _code, _state| {
      if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
        btn.activate();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    view.add_controller(kc);
  }

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  vbox.append(&view);
  let info_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  info_box.append(&warn_icon);
  info_box.append(&error_lbl);
  vbox.append(&info_box);

  let bottom_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  let close_btn = gtk::Button::with_label(&Strings::DbgBtnClose.get());
  bottom_box.append(&assemble_btn);
  bottom_box.append(&close_btn);
  bottom_box.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  bottom_box.append(&nop_cb);
  bottom_box.set_homogeneous(false);
  vbox.append(&bottom_box);
  win.set_child(Some(&vbox));

  let buffer_asm = buffer.clone();
  let dbg_a = dbg.clone();
  let aps_a = aps.clone();
  let mw_a = mw.clone();
  let win_a = win.clone();
  assemble_btn.connect_clicked(move |_| {
    let text = buffer_asm.text(&buffer_asm.start_iter(), &buffer_asm.end_iter(), false).trim().to_string();
    if text.is_empty() {
      return;
    }
    let mut bytes = match dbg_a.read().assemble(&text, addr) {
      Ok(b) => b,
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_a, &aps_a, kutility::UIMessage::new(Strings::MsgTitleError.get(), e.to_string()));
        return;
      }
    };

    // NOP padding: walk instructions from addr until cumulative >= new bytes length,
    // pad to that boundary so we don't leave partial garbage instructions behind.
    if nop_cb.is_active() {
      let new_len = bytes.len() as u64;
      let mut cumulative: u64 = 0;
      if let Ok(insns) = dbg_a.read().disassemble(addr, 32) {
        for insn in &insns {
          cumulative += insn.bytes.len() as u64;
          if cumulative >= new_len {
            break;
          }
        }
      }
      let pad_to = cumulative.max(new_len);
      while bytes.len() < pad_to as usize {
        bytes.push(0x90);
      }
    }

    let n = bytes.len();
    let r = if let Some(ref h) = aps_a.read().dbg_handle {
      let original = dbg_a.read().read_mem(addr as usize, n).unwrap_or_default();
      let r = h.write_memory(addr as usize, bytes.clone());
      if r.is_ok() {
        dbg_a.write().add_memory_edit(black_box::MemoryEdit { address: addr as usize, original_bytes: original, new_bytes: bytes });
      }
      r
    } else {
      dbg_a.write().write_bytes(addr as usize, &bytes)
    };
    match r {
      Ok(_) => {
        let _ = aps_a.read().refresh.ch.0.send(());
        crate::ui::gtk::notify::notify(&win_a, &aps_a, kutility::UIMessage::new(Strings::MsgTitleWritten.get(), format!("{} bytes at {:#X}", n, addr)));
        win_a.close();
      }
      Err(e) => {
        crate::ui::gtk::notify::notify(&win_a, &aps_a, kutility::UIMessage::new(Strings::MsgTitleError.get(), e.to_string()));
      }
    }
  });

  close_btn.connect_clicked({
    let w = win.clone();
    move |_| w.close()
  });

  win.present();
}
