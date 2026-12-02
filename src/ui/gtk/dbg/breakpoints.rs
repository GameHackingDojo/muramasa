use crate::{AppState, ui::gtk::dbg::bp_toggle::set_glyph, ui::gtk::widgets::lb::model::Model};
use kutility::gtk::ChMsg;
use crate::ui::gtk::strings::{Strings, hw_condition_from_label, hw_condition_label};
use black_box::{BpType, Accessor, HwCondition};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::RefCell, rc::Rc, sync::Arc};

mod bp_row_obj {
  use gtk::{glib, prelude::*, subclass::prelude::*};
  use gtk4 as gtk;
  use std::cell::RefCell;

  #[derive(Default, glib::Properties, Debug)]
  #[properties(wrapper_type = super::BpRowObject)]
  pub struct BpRowObject {
    #[property(get, set)]
    pub id: RefCell<u64>,
    #[property(get, set)]
    pub bp_type: RefCell<String>,
    #[property(get, set)]
    pub kind: RefCell<String>,
    #[property(get, set)]
    pub size: RefCell<String>,
    #[property(get, set)]
    pub address: RefCell<String>,
    #[property(get, set)]
    pub condition: RefCell<String>,
    #[property(get, set)]
    pub state: RefCell<String>,
    #[property(get, set)]
    pub hit_count: RefCell<u64>,
  }

  #[glib::object_subclass]
  impl ObjectSubclass for BpRowObject {
    const NAME: &str = "DbgBpRowObject";
    type Type = super::BpRowObject;
  }

  #[glib::derived_properties]
  impl ObjectImpl for BpRowObject {}
}

gtk::glib::wrapper! {
  pub struct BpRowObject(ObjectSubclass<bp_row_obj::BpRowObject>);
}

impl BpRowObject {
  fn new(id: u64, bp_type: &str, kind: &str, size: &str, address: &str, condition: &str, state: &str, hit_count: u64) -> Self { gtk::glib::Object::builder().property("id", id).property("bp_type", bp_type).property("kind", kind).property("size", size).property("address", address).property("condition", condition).property("state", state).property("hit_count", hit_count).build() }

  fn to_row(&self) -> gtk::Widget {
    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let id_lbl = gtk::Label::new(Some(&format!("{}", self.id())));
    id_lbl.set_size_request(50, -1);
    id_lbl.set_xalign(0.1);
    box_.append(&id_lbl);
    let type_lbl = gtk::Label::new(Some(&self.bp_type()));
    type_lbl.set_size_request(90, -1);
    type_lbl.set_xalign(0.0);
    box_.append(&type_lbl);
    let kind_lbl = gtk::Label::new(Some(&self.kind()));
    kind_lbl.set_size_request(190, -1);
    kind_lbl.set_xalign(0.0);
    box_.append(&kind_lbl);
    let size_lbl = gtk::Label::new(Some(&self.size()));
    size_lbl.set_size_request(50, -1);
    size_lbl.set_xalign(0.0);
    box_.append(&size_lbl);
    let addr_lbl = gtk::Label::new(Some(&self.address()));
    addr_lbl.set_size_request(170, -1);
    addr_lbl.set_xalign(0.0);
    addr_lbl.add_css_class("dbg-mono");
    box_.append(&addr_lbl);
    let cond_lbl = gtk::Label::new(Some(&self.condition()));
    cond_lbl.set_size_request(100, -1);
    cond_lbl.set_xalign(0.0);
    box_.append(&cond_lbl);
    let state_lbl = gtk::Label::new(Some(&self.state()));
    state_lbl.set_size_request(80, -1);
    state_lbl.set_xalign(0.0);
    box_.append(&state_lbl);
    let hit_lbl = gtk::Label::new(Some(&format!("{}", self.hit_count())));
    hit_lbl.set_size_request(80, -1);
    hit_lbl.set_xalign(0.0);
    box_.append(&hit_lbl);
    box_.upcast::<gtk::Widget>()
  }
}

fn kind_label(bp: &black_box::Breakpoint) -> String {
  match black_box::hw_watchpoints::breakpoint_kind(bp) {
    black_box::hw_watchpoints::BreakpointKind::Software => Strings::BpKindSoftware.get(),
    black_box::hw_watchpoints::BreakpointKind::HardwareExecute => Strings::BpKindHardware.get(),
    black_box::hw_watchpoints::BreakpointKind::HardwareWatchpoint => Strings::BpKindWatchpoint.get(),
    black_box::hw_watchpoints::BreakpointKind::RecoveredWatchpoint => Strings::BpKindRecovered.get(),
    black_box::hw_watchpoints::BreakpointKind::UnrecognizedHardware => Strings::BpKindUnrecognized.get(),
  }
}

pub(super) fn populate_model(model: &Model, d: &Arc<RwLock<Accessor>>, aps: &Arc<RwLock<AppState>>) {
  crate::sync_breakpoint_cache(aps);
  let bps = d.read().breakpoints().to_vec();
  let objs: Vec<BpRowObject> = bps
    .iter()
    .map(|bp| {
      // "Enabled"/"Disabled" come from `Strings` so the row text and the
      // `state() == "Enabled"` check below cannot drift apart, which is what
      // happens the moment one of them is a literal.
      let cond_str = match (bp.bp_type, bp.hw_condition) {
        (BpType::Hardware, Some(c)) => hw_condition_label(c),
        _ => String::new(),
      };
      let size_str = if bp.bp_type == BpType::Hardware { format!("{}", bp.size) } else { String::new() };
  // Bound first: `get()` hands back an owned string, and borrowing `.as_str()`
  // straight out of it inside the `new(...)` call would borrow a temporary that
  // dies at the end of the statement.
  let state_str = if bp.enabled { Strings::BpStateEnabled.get() } else { Strings::BpStateDisabled.get() };
      BpRowObject::new(bp.id, &format!("{}", bp.bp_type), &kind_label(bp), &size_str, &format!("{:#018x}", bp.address), &cond_str, &state_str, bp.hit_count)
    })
    .collect();
  let gos: Vec<gtk::glib::Object> = objs.into_iter().map(|o| o.upcast::<gtk::glib::Object>()).collect();
  model.replace_all(&gos);
}

pub(super) fn show_breakpoints_window(d: &Arc<RwLock<Accessor>>, mw: &gtk::ApplicationWindow, aps: &Arc<RwLock<AppState>>, bp_model: &Rc<RefCell<Option<Model>>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Breakpoints) { return; }

  let aps_owned = aps.clone();
  let win = gtk::ApplicationWindow::builder().transient_for(mw).modal(false).default_width(600).default_height(400).build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Breakpoints, &win);

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some("Breakpoints")));
  win.set_titlebar(Some(&header));

  let consts = crate::CONSTS.clone();

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  win.set_child(Some(&vbox));

  let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  hdr.add_css_class("dbg-mono");
  let mk_hdr = |text: &str, w: i32| {
    let l = gtk::Label::new(Some(text));
    l.set_size_request(w, -1);
    l.set_xalign(0.0);
    l
  };
  hdr.append(&mk_hdr("ID", 50));
  hdr.append(&mk_hdr("Type", 90));
  hdr.append(&mk_hdr(Strings::BpColKind.get().as_str(), 190));
  hdr.append(&mk_hdr("Size", 50));
  hdr.append(&mk_hdr("Address", 170));
  hdr.append(&mk_hdr("Condition", 100));
  hdr.append(&mk_hdr("State", 80));
  hdr.append(&mk_hdr("Hit Count", 80));
  vbox.append(&hdr);

  let scrolled = gtk::ScrolledWindow::new();
  scrolled.set_overlay_scrolling(false);
  scrolled.set_vexpand(true);
  vbox.append(&scrolled);

  let model = Model::new();
  *bp_model.borrow_mut() = Some(model.clone());
  let listbox = gtk::ListBox::new();
  listbox.bind_model(Some(&model), move |item| item.downcast_ref::<BpRowObject>().map(|o| o.to_row()).unwrap_or_else(|| gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast()));
  scrolled.set_child(Some(&listbox));

  populate_model(&model, d, aps);

  let _msg_tx_bp = aps.read().msg.ch.0.clone();
  let tsk_tx_bp = aps.read().tsk.ch.0.clone();

  // ── Right-click context menu ──
  {
    let d_c = d.clone();
    let model_c = model.clone();
    let win_c = win.clone();
    let tsk_tx_c = tsk_tx_bp.clone();
    let gesture = gtk::GestureClick::new();
    gesture.set_button(3);
    gesture.connect_pressed(move |gesture, _, gx, gy| {
      let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return,
      };
      let Some(row) = lb.row_at_y(gy as i32) else { return };
      let idx = row.index();
      if idx < 0 {
        return;
      }
      let bp_obj = model_c.item(idx as u32).and_then(|obj| obj.downcast::<BpRowObject>().ok());
      let Some(bp_obj) = bp_obj else { return };

      let id = bp_obj.id();
      let addr_str = bp_obj.address();
      let address = usize::from_str_radix(addr_str.trim_start_matches("0x"), 16).unwrap_or(0);
      let bp_type = bp_obj.bp_type();
      let cond_str = bp_obj.condition();
      let is_hw = bp_type == "Hardware";
      let is_enabled = bp_obj.state() == Strings::BpStateEnabled.get();

      let pop_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

      // Create the main popover up front so every menu item can dismiss it.
      // autohide(true) only closes on outside click / Escape, not on an item
      // click, so each action must popdown() explicitly.
      let pop = gtk::Popover::builder().child(&pop_box).autohide(true).has_arrow(false).build();
      pop.set_parent(&win_c);
      pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(gx as i32, gy as i32, 1, 1)));

      macro_rules! add_btn { ($($lbl:expr, $cb:expr),+ $(,)?) => { $( { let cb = $cb; let pop_c = pop.clone(); let b = gtk::Button::with_label($lbl); b.connect_clicked(move |_| { cb(); pop_c.popdown(); }); b.add_css_class("flat"); pop_box.append(&b); } )+ } }

      // Toggle enable/disable
      let cb_enable = {
        let tsk_en = tsk_tx_c.clone();
        let d_en = d_c.clone();
        let model_en = model_c.clone();
        let aps_en = aps_owned.clone();
        move || {
          let (done_tx, done_rx) = crossbeam::channel::bounded::<()>(1);
          let _ = tsk_en.send(if is_enabled { crate::WorkerTask::DisableBp(id, Some(done_tx)) } else { crate::WorkerTask::EnableBp(id, Some(done_tx)) });
          let d_en = d_en.clone();
          let model_en = model_en.clone();
          let aps_en = aps_en.clone();
          kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
            ChMsg::Data(_) => {
              populate_model(&model_en, &d_en, &aps_en);
              gtk::glib::ControlFlow::Break
            }
            ChMsg::Tick => gtk::glib::ControlFlow::Continue,
            ChMsg::Closed => gtk::glib::ControlFlow::Break,
          });
        }
      };
      let toggle_btn = gtk::Button::new();
      set_glyph(&toggle_btn, is_enabled);
      toggle_btn.add_css_class("flat");
      let pop_c = pop.clone();
      toggle_btn.connect_clicked(move |_| {
        cb_enable();
        pop_c.popdown();
      });
      pop_box.append(&toggle_btn);

      // Remove
      let cb_remove = {
        let tsk_rm = tsk_tx_c.clone();
        let d_rm = d_c.clone();
        let model_rm = model_c.clone();
        let aps_rm = aps_owned.clone();
        move || {
          let (done_tx, done_rx) = crossbeam::channel::bounded::<()>(1);
          crate::ui::gtk::dbg::watchpoint::close_watchpoints_window(id);
          let _ = tsk_rm.send(crate::WorkerTask::RemoveBp(id, Some(done_tx)));
          let d_rm = d_rm.clone();
          let model_rm = model_rm.clone();
          let aps_rm = aps_rm.clone();
          kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
            ChMsg::Data(_) => {
              populate_model(&model_rm, &d_rm, &aps_rm);
              gtk::glib::ControlFlow::Break
            }
            ChMsg::Tick => gtk::glib::ControlFlow::Continue,
            ChMsg::Closed => gtk::glib::ControlFlow::Break,
          });
        }
      };
      add_btn!("Remove", cb_remove);

      pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

      // Change Type button
      let type_lbl = gtk::Button::with_label("Change Type");
      type_lbl.add_css_class("flat");
      pop_box.append(&type_lbl);

      // Change Condition button (HW only)
      let cond_lbl = if is_hw {
        let c = gtk::Button::with_label("Change Condition");
        c.add_css_class("flat");
        pop_box.append(&c);
        Some(c)
      } else {
        None
      };

      // ── Connect Change Type sub-menu ──
      let pop_type = pop.clone();
      let d_t = d_c.clone();
      let aps_t = aps_owned.clone();
      let tsk_t = tsk_tx_c.clone();
      let model_t = model_c.clone();
      type_lbl.connect_clicked(move |_| {
        let sub = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let sub_pop = gtk::Popover::builder().child(&sub).autohide(true).has_arrow(false).build();
        sub_pop.set_parent(&pop_type);
        for t in &["Software", "Hardware"] {
          if *t == bp_type {
            continue;
          }
          let t_str = *t;
          let d_s = d_t.clone();
          let aps_s = aps_t.clone();
          let tsk_s = tsk_t.clone();
          let b = gtk::Button::with_label(t_str);
          b.add_css_class("flat");
          let a = address;
          let old_id = id;
          let model_s = model_t.clone();
          let sub_pop_c = sub_pop.clone();
          let pop_type_c = pop_type.clone();
          b.connect_clicked(move |_| {
            // Close the sub-menu and the main menu before switching the type.
            sub_pop_c.popdown();
            pop_type_c.popdown();
            let (done_tx, done_rx) = crossbeam::channel::bounded::<()>(1);
            let d_s = d_s.clone();
            let aps_s = aps_s.clone();
            let tsk_s = tsk_s.clone();
            crate::ui::gtk::dbg::watchpoint::close_watchpoints_window(old_id);
            let _ = tsk_s.send(crate::WorkerTask::RemoveBp(old_id, None));
            if t_str == "Hardware" {
              let _ = tsk_s.send(crate::WorkerTask::PlaceHwBp(a, 1, HwCondition::Execute, Some(done_tx)));
            } else {
              let _ = tsk_s.send(crate::WorkerTask::PlaceBp(a, Some(done_tx)));
            };
            let model_s = model_s.clone();
            let d_s = d_s.clone();
            let aps_s = aps_s.clone();
            kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
              ChMsg::Data(_) => {
                populate_model(&model_s, &d_s, &aps_s);
                gtk::glib::ControlFlow::Break
              }
              ChMsg::Tick => gtk::glib::ControlFlow::Continue,
              ChMsg::Closed => gtk::glib::ControlFlow::Break,
            });
          });
          sub.append(&b);
        }
        sub_pop.popup();
      });

      // ── Connect Change Condition sub-menu (HW only) ──
      if let Some(cond_lbl) = cond_lbl {
        let pop_cnd = pop.clone();
        let d_cnd = d_c.clone();
        let aps_cnd = aps_owned.clone();
        let tsk_cnd = tsk_tx_c.clone();
        let model_cnd = model_c.clone();
        cond_lbl.connect_clicked(move |_| {
          let sub = gtk::Box::new(gtk::Orientation::Vertical, 0);
          let sub_pop = gtk::Popover::builder().child(&sub).autohide(true).has_arrow(false).build();
          sub_pop.set_parent(&pop_cnd);
          for c_str in [Strings::DbgCondExecute.get(), Strings::DbgCondWrite.get(), Strings::DbgCondRead.get()] {
            if c_str == cond_str {
              continue;
            }
            let cond = hw_condition_from_label(&c_str).unwrap_or(HwCondition::Execute);
            let d_s = d_cnd.clone();
            let aps_s = aps_cnd.clone();
            let tsk_s = tsk_cnd.clone();
            let b = gtk::Button::with_label(&c_str);
            b.add_css_class("flat");
            let a = address;
            let old_id = id;
            let model_s = model_cnd.clone();
            let sub_pop_c = sub_pop.clone();
            let pop_cnd_c = pop_cnd.clone();
            b.connect_clicked(move |_| {
              // Close the sub-menu and the main menu before changing the condition.
              sub_pop_c.popdown();
              pop_cnd_c.popdown();
              let (done_tx, done_rx) = crossbeam::channel::bounded::<()>(1);
              crate::ui::gtk::dbg::watchpoint::close_watchpoints_window(old_id);
              let _ = tsk_s.send(crate::WorkerTask::RemoveBp(old_id, None));
              let _ = tsk_s.send(crate::WorkerTask::PlaceHwBp(a, 4, cond, Some(done_tx)));
              let model_s = model_s.clone();
              let d_s = d_s.clone();
              let aps_s = aps_s.clone();
              kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
                ChMsg::Data(_) => {
                  populate_model(&model_s, &d_s, &aps_s);
                  gtk::glib::ControlFlow::Break
                }
                ChMsg::Tick => gtk::glib::ControlFlow::Continue,
                ChMsg::Closed => gtk::glib::ControlFlow::Break,
              });
            });
            sub.append(&b);
          }
          sub_pop.popup();
        });
      }

      pop.popup();
    });
    listbox.add_controller(gesture);
  }

  // Header bar buttons
  let refresh_btn = gtk::Button::builder().label("Refresh").build();
  let d_c = d.clone();
  let aps_c = aps.clone();
  let model_c = model.clone();
  refresh_btn.connect_clicked(move |_| {
    populate_model(&model_c, &d_c, &aps_c);
  });
  header.pack_end(&refresh_btn);

  win.present();
}
