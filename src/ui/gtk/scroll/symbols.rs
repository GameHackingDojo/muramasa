use crate::ui::gtk::scroll::JUMP_CHANNEL;
use crate::AppState;
use black_box::HostApi;
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::sync::Arc;

mod sym_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::SymRowObject)]
  pub struct SymRowObject {
    #[property(get, set)]
    pub name: RefCell<String>,
    #[property(get, set)]
    pub address: RefCell<String>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for SymRowObject {
    const NAME: &str = "DbgSymRowObject";
    type Type = super::SymRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for SymRowObject {}
}

gtk::glib::wrapper! {
  pub struct SymRowObject(ObjectSubclass<sym_row_obj::SymRowObject>);
}

impl SymRowObject {
  fn new(name: &str, address: &str) -> Self { gtk::glib::Object::builder().property("name", name).property("address", address).build() }

  fn to_row(&self) -> gtk::Widget {
    let name_lbl = gtk::Label::new(Some(&self.name()));
    name_lbl.set_xalign(0.0);
    name_lbl.set_hexpand(true);

    let addr_lbl = gtk::Label::new(Some(&self.address()));
    addr_lbl.set_xalign(0.0);
    addr_lbl.add_css_class("dbg-mono");

    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    box_.set_margin_start(8);
    box_.set_margin_end(8);
    box_.append(&name_lbl);
    box_.append(&addr_lbl);
    box_.upcast::<gtk::Widget>()
  }
}

pub fn populate_symbols(listbox: &gtk::ListBox, aps: &Arc<RwLock<AppState>>) {
  while let Some(row) = listbox.row_at_index(0) {
    listbox.remove(&row);
  }

  let host = aps.read().script_host.read().clone();
  let syms: Vec<(String, u64)> = match host {
    Some(ref h) => h.symbols(),
    None => return,
  };

  let mut sorted = syms;
  sorted.sort_by(|a, b| a.0.cmp(&b.0));

  for (name, addr) in &sorted {
    let obj = SymRowObject::new(name, &format!("{:#018x}", addr));
    listbox.append(&obj.to_row());
  }
}

pub fn show_symbols_window(aps: &Arc<RwLock<AppState>>, mw: &gtk::ApplicationWindow) {
  let win = gtk::ApplicationWindow::builder().transient_for(mw).modal(false).default_width(500).default_height(400).build();

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some("Symbols")));
  win.set_titlebar(Some(&header));

  let consts = crate::CONSTS.clone();

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  // Column headers
  let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  hdr.set_margin_start(8);
  hdr.set_margin_end(8);
  hdr.add_css_class("dbg-mono");
  let name_hdr = gtk::Label::new(Some("Name"));
  name_hdr.set_hexpand(true);
  name_hdr.set_xalign(0.0);
  hdr.append(&name_hdr);
  let addr_hdr = gtk::Label::new(Some("Address"));
  addr_hdr.set_xalign(0.0);
  hdr.append(&addr_hdr);
  vbox.append(&hdr);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_vexpand(true);
  vbox.append(&scrolled);

  let listbox = gtk::ListBox::new();
  scrolled.set_child(Some(&listbox));

  populate_symbols(&listbox, aps);

  // Double-click navigates to address in disassembler
  listbox.connect_row_activated(move |_lb, row| {
    if let Some(child) = row.child() {
      if let Some(box_) = child.downcast_ref::<gtk::Box>() {
        let mut iter = box_.first_child();
        // skip name label, get address label
        if let Some(ref name_lbl) = iter {
          iter = name_lbl.next_sibling();
        }
        if let Some(addr_lbl) = iter.and_then(|w| w.downcast::<gtk::Label>().ok()) {
          let txt = addr_lbl.text();
          let s = txt.trim_start_matches("0x").trim_start_matches("0X");
          if let Ok(addr) = u64::from_str_radix(s, 16) {
            if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
              let _ = sender.send((addr, "disasm".to_string()));
            }
          }
        }
      }
    }
  });

  // Refresh button
  let aps_c = aps.clone();
  let listbox_c = listbox.clone();
  let refresh_btn = gtk::Button::with_label("Refresh");
  refresh_btn.connect_clicked(move |_| {
    populate_symbols(&listbox_c, &aps_c);
  });
  header.pack_end(&refresh_btn);

  win.present();
}
