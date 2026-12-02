use crate::{WorkerTask, ui::gtk::strings::Strings};
use gtk4::{self as gtk, prelude::*};
use kutility::gtk::{ChMsg, bridge_channel};
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Clone)]
pub(crate) struct BpToggle {
  pending: Rc<Cell<bool>>,
  syncing: Rc<Cell<bool>>,
}

pub(crate) fn set_glyph(btn: &gtk::Button, active: bool) {
  btn.set_icon_name(if active { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
  let label = if active { Strings::BpBtnDisable.get() } else { Strings::BpBtnEnable.get() };
  btn.set_tooltip_text(Some(&label));
  btn.update_property(&[gtk::accessible::Property::Label(&label)]);
}

impl BpToggle {
  pub(crate) fn new() -> Self {
    Self { pending: Rc::new(Cell::new(false)), syncing: Rc::new(Cell::new(false)) }
  }

  pub(crate) fn pending(&self) -> bool {
    self.pending.get()
  }

  pub(crate) fn style(btn: &gtk::ToggleButton, active: bool) {
    set_glyph(btn.upcast_ref::<gtk::Button>(), active);
    if active {
      btn.remove_css_class("destructive-action");
      btn.add_css_class("suggested-action");
    } else {
      btn.remove_css_class("suggested-action");
      btn.add_css_class("destructive-action");
    }
  }

  pub(crate) fn set_active(&self, btn: &gtk::ToggleButton, active: bool) {
    self.syncing.set(true);
    if btn.is_active() != active {
      btn.set_active(active);
    }
    Self::style(btn, active);
    self.syncing.set(false);
  }

  pub(crate) fn connect(&self, btn: &gtk::ToggleButton, tsk: crossbeam::channel::Sender<WorkerTask>, bp_id: u64) {
    let state = self.clone();
    btn.connect_toggled(move |btn| {
      if state.syncing.get() || state.pending.get() {
        return;
      }
      let desired = btn.is_active();
      Self::style(btn, desired);
      crate::log!("[bp] toggle bp={} request active={}", bp_id, desired);
      state.pending.set(true);
      let (done_tx, done_rx) = crossbeam::channel::bounded::<()>(1);
      let task = if desired { WorkerTask::EnableBp(bp_id, Some(done_tx)) } else { WorkerTask::DisableBp(bp_id, Some(done_tx)) };
      if tsk.send(task).is_err() {
        state.pending.set(false);
        crate::log!("[bp] toggle bp={} request dropped: worker channel closed", bp_id);
        return;
      }
      let done_state = state.clone();
      let done_btn = btn.clone();
      bridge_channel(done_rx, Duration::from_millis(100), move |chmsg| match chmsg {
        ChMsg::Data(()) => {
          done_state.pending.set(false);
          Self::style(&done_btn, done_btn.is_active());
          crate::log!("[bp] toggle bp={} done active={}", bp_id, done_btn.is_active());
          gtk::glib::ControlFlow::Break
        }
        ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => {
          done_state.pending.set(false);
          crate::log!("[bp] toggle bp={} result channel closed; pending cleared", bp_id);
          gtk::glib::ControlFlow::Break
        }
      });
    });
  }
}
