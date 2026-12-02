// use crate::ui::gtk::dbg::parse_u64;
use black_box::{Accessor, Process, SigWildcard};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::sync::Arc;

const MAX_LEN: usize = 0x1000;

pub(super) fn show_signature_window(d: &Arc<RwLock<Accessor>>, mw: &gtk::ApplicationWindow, addr: u64) {
  let consts = crate::CONSTS.clone();
  let pid = match d.read().pid() {
    Some(pid) => pid,
    None => return,
  };

  let win = gtk::Window::builder().title("Signature Byte Pattern Generator").transient_for(mw).modal(true).default_width(400).default_height(200).build();
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  // let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  // vbox.set_margin_all(consts.margin);

  let grid = gtk::Grid::new();
  grid.set_row_spacing(consts.upad);
  grid.set_column_spacing(consts.upad);
  grid.set_margin_all(consts.margin);
  // vbox.append(&grid);
  win.set_child(Some(&grid));

  // let abox = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  // vbox.append(&abox);

  // let cbox = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  // vbox.append(&cbox);

  // ── Start address box ──
  // let box_addr = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  let lbl_addr = gtk::Label::new(Some("Start:"));
  grid.attach(&lbl_addr, 0, 0, 1, 1);
  // box_addr.append(&lbl_addr);
  let entry_addr = gtk::Entry::new();
  entry_addr.set_text(&format!("{:#X}", addr));
  // entry_addr.set_width_chars(20);
  // box_addr.append(&entry_addr);
  grid.attach(&entry_addr, 1, 0, 1, 1);
  // abox.append(&box_addr);
  // grid.attach(&box_addr, 0, 0, 1, 1);

  // ── By box ──
  // let box_by = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  let lbl_by = gtk::Label::new(Some("By:"));
  grid.attach(&lbl_by, 2, 0, 1, 1);
  // box_by.append(&lbl_by);
  let store_by = gtk::StringList::new(&["Length", "Address"]);
  let dd_by = gtk::DropDown::new(Some(store_by.clone()), None::<&gtk::Expression>);
  dd_by.set_selected(0);

  // entry_eaddr.set_text(&format!("{:#X}", addr + 0x20));
  // entry_eaddr.set_width_chars(20);
  // box_by.append(&dd_by);
  grid.attach(&dd_by, 3, 0, 1, 1);
  // abox.append(&box_by);
  // grid.attach(&box_by, 1, 0, 1, 1);

  // ── Length box ──
  // let box_var = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  let lbl_var = gtk::Label::new(Some("Len:"));
  grid.attach(&lbl_var, 0, 1, 1, 1);
  // box_var.append(&lbl_var);
  let entry_var = gtk::Entry::new();
  entry_var.set_text("0x20");
  // entry_var.set_width_chars(20);
  // box_var.append(&entry_var);
  grid.attach(&entry_var, 1, 1, 1, 1);
  // cbox.append(&box_var);
  // grid.attach(&box_var, 0, 1, 1, 1);

  // ── Wildcard box ──
  // let box_wc = gtk::Box::new(gtk::Orientation::Horizontal, 4);
  let lbl_wc = gtk::Label::new(Some("Wildcard:"));
  grid.attach(&lbl_wc, 2, 1, 1, 1);
  // box_wc.append(&lbl_wc);
  let store_wc = gtk::StringList::new(&SigWildcard::list().iter().map(|c| c.as_str()).collect::<Vec<&str>>());
  let dd_wc = gtk::DropDown::new(Some(store_wc.clone()), None::<&gtk::Expression>);
  dd_wc.set_selected(0);
  grid.attach(&dd_wc, 3, 1, 1, 1);
  // box_wc.append(&dd_wc);
  // cbox.append(&box_wc);
  // grid.attach(&box_wc, 1, 1, 1, 1);

  // ── Close button ──
  let btn_close = gtk::Button::with_label("Close");
  {
    let wc = win.clone();
    btn_close.connect_clicked(move |_| wc.close());
  }
  grid.attach(&btn_close, 0, 2, 2, 1);

  // ── Generate button ──
  let btn_gtn = gtk::Button::with_label("Generate");
  // vbox.append(&gen_btn);
  grid.attach(&btn_gtn, 2, 2, 2, 1);

  // ── Result label (initially hidden) ──
  let scroll = gtk::ScrolledWindow::new();
  scroll.set_overlay_scrolling(false);
  scroll.set_vexpand(true);
  scroll.set_min_content_height(80);
  let lbl_res = gtk::Label::new(None::<&str>);
  lbl_res.set_selectable(true);
  lbl_res.set_wrap(true);
  lbl_res.add_css_class("dbg-mono");
  lbl_res.set_visible(false);
  scroll.set_child(Some(&lbl_res));

  grid.attach(&scroll, 0, 3, 4, 4);

  win.present();

  dd_by.connect_selected_notify(move |dd| {
    match dd.selected() {
      0 => lbl_var.set_text("Len:"),
      _ => lbl_var.set_text("End:"),
    };
  });

  // ── Generate action ──
  btn_gtn.connect_clicked(move |_| {
    let (start, end) = {
      let addr: u64 = match black_box::eval_maths::<u64>(entry_addr.text()) {
        Ok(v) => v,
        Err(e) => {
          crate::log!("{e}");
          return;
        }
      };

      let var: u64 = match black_box::eval_maths::<u64>(entry_var.text()) {
        Ok(v) => v,
        Err(e) => {
          crate::log!("{e}");
          return;
        }
      };

      match dd_by.selected() {
        0 => (addr, addr + var),
        _ => (addr.min(var), addr.max(var)),
      }
    };

    let len = (end - start) as usize;

    if len > MAX_LEN {
      return;
    }

    // let len: usize = len_entry.text().parse().unwrap_or(20);
    let wc_idx = dd_wc.selected() as usize;
    let wc = match wc_idx {
      0 => SigWildcard::Question,
      1 => SigWildcard::Star,
      2 => SigWildcard::LowerX,
      _ => SigWildcard::UpperX,
    };
    match black_box::auto_signature(&Process::Unix(pid), start, len) {
      Ok(sig) => {
        let s = black_box::format_signature(&sig, wc);
        lbl_res.set_text(&s);
        lbl_res.set_visible(true);
      }
      Err(e) => {
        lbl_res.set_text(&format!("Error: {e}"));
        lbl_res.set_visible(true);
      }
    }
  });
}
