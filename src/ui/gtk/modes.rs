use crate::AppState;
use kutility::gtk::{ChMsg, bridge_channel};
use crate::ui::gtk::icons;
use crate::ui::gtk::strings::Strings;
use gtk4::{self as gtk, prelude::*};
use parking_lot::RwLock;
use std::sync::{Arc, atomic::Ordering};

const EXTERNAL: &[u8] = include_bytes!("../../../res/icons/ui/External.svg");
const INTERNAL: &[u8] = include_bytes!("../../../res/icons/ui/Internal.svg");
const KERNEL: &[u8] = include_bytes!("../../../res/icons/ui/Kernel.svg");

/// The operation modes offered to the user, in presentation order.  The header
/// switcher, the process window's selector and the settings dropdown all read
/// this list, so the order and the set of modes cannot drift between the places
/// that offer them.
///
/// Kernel is deliberately absent while its backend is still a stub: an attach
/// through it can only fail, so it is not a choice the app can offer.  The
/// variant and `KernelDbg` stay in the library, and returning it here is the one
/// line that turns it back on once the backend exists.
pub(crate) const ALL: [black_box::OperationMode; 2] = [black_box::OperationMode::External, black_box::OperationMode::Internal];

/// Whether the app offers `mode` to the user.  The selector lists and the
/// config import both ask here, so a mode can never be selectable in one place
/// and refused in another.
pub(crate) fn available(mode: black_box::OperationMode) -> bool { ALL.contains(&mode) }

/// Where a mode sits in [`ALL`]: the number a dropdown or segmented control
/// uses to name it.  Positions are derived here, never from enum discriminants,
/// so the presented order has one statement.
pub(crate) fn index(mode: black_box::OperationMode) -> u32 { ALL.iter().position(|m| *m == mode).unwrap_or(0) as u32 }

/// The glyph that stands for an operation mode.  This is the one statement of
/// which asset means which mode; everything that draws a mode goes through
/// [`image`] or [`labelled`].
fn glyph(mode: black_box::OperationMode) -> (&'static str, &'static [u8]) {
  match mode {
    black_box::OperationMode::External => ("muramasa-external-symbolic", EXTERNAL),
    black_box::OperationMode::Internal => ("muramasa-internal-symbolic", INTERNAL),
    black_box::OperationMode::Kernel => ("muramasa-kernel-symbolic", KERNEL),
  }
}

/// A mode's glyph as a themed image at `size` pixels.
pub(crate) fn image(mode: black_box::OperationMode, size: i32) -> gtk::Image {
  let (name, svg) = glyph(mode);
  icons::themed(name, svg, size)
}

/// A mode shown as glyph + name.  `centred` says how the pair sits in the
/// space it is given: a menu row lets the name stretch so a check mark added
/// after it stays flush right, while a segmented button keeps the glyph and
/// name centred in the button's share of the strip.
pub(crate) fn labelled(mode: black_box::OperationMode, size: i32, centred: bool) -> gtk::Box {
  let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
  row.append(&image(mode, size));
  let lbl = gtk::Label::new(Some(&mode.to_string()));
  lbl.set_xalign(0.0);
  if !centred {
    lbl.set_hexpand(true);
  }
  row.append(&lbl);
  if centred {
    row.set_halign(gtk::Align::Center);
  }
  row
}

/// The single owner for a user-initiated operation-mode change.
///
/// Applies and persists the choice, then — when a target is attached — asks
/// for confirmation and reconnects the session through the new mode.  A switch
/// cannot ride the running session: the live `Accessor` belongs to the mode it
/// was built with, so the target has to be detached and attached again through
/// the selected backend (Internal injects the probe on the way in).
///
/// `settled` runs once, when the question is answered: `true` when the mode is
/// in force, `false` when the user backed out.  A reconnect is asynchronous, so
/// the caller can keep its control disabled until then.
pub(crate) fn request_switch(parent: Option<&gtk::Window>, aps: &Arc<RwLock<AppState>>, mode: black_box::OperationMode, settled: impl Fn(bool) + 'static) {
  // An unoffered mode (Kernel today) can only fail at attach, so it is refused
  // before anything is persisted or a live session is traded away.
  if !available(mode) {
    settled(false);
    return;
  }

  if mode == aps.read().set.operation_mode {
    settled(true);
    return;
  }

  // An attach is in flight: there is no session to reconfigure yet, and
  // changing the mode underneath the running attach would only make the
  // header disagree with the Accessor being built.
  if aps.read().attaching.load(Ordering::Relaxed) {
    settled(false);
    return;
  }

  // Detached means there is nothing to reconnect: the mode simply becomes the
  // one the next attach will use.
  let target = {
    let rs = aps.read();
    if rs.process_status.load(Ordering::Relaxed) == crate::PS_DEAD { None } else { rs.proc_info.clone() }
  };
  let Some(proc_info) = target else {
    aps.write().set.set_operation_mode(mode);
    settled(true);
    return;
  };

  let mut detail = format!("{}{}{}", Strings::ModeSwitchBodyTarget.get(), proc_info.name, Strings::ModeSwitchBodyTail.get());
  if mode == black_box::OperationMode::Internal {
    detail.push_str(&Strings::ModeSwitchBodyProbe.get());
  }
  let cancel_lbl = Strings::DlgBtnCancel.get();
  let switch_lbl = Strings::ModeSwitchBtnSwitch.get();
  let dlg = gtk::AlertDialog::builder()
    .modal(true)
    .message(format!("{}: {}", Strings::ModeSwitchTitle.get(), mode))
    .detail(detail)
    .buttons([cancel_lbl.as_str(), switch_lbl.as_str()])
    .default_button(0)
    .cancel_button(0)
    .build();

  let aps_c = aps.clone();
  let parent_c = parent.cloned();
  dlg.choose(parent_c.as_ref(), None::<&gtk::gio::Cancellable>, move |res| {
    if !matches!(res, Ok(1)) {
      settled(false);
      return;
    }
    aps_c.write().set.set_operation_mode(mode);
    let (done_tx, done_rx) = crossbeam::channel::bounded::<bool>(1);
    if aps_c.read().tsk.ch.0.send(crate::WorkerTask::Reattach(Some(done_tx))).is_err() {
      // No worker to reconnect with.  The mode is applied; the session is
      // already gone with the failed hand-off, so there is nothing to wait on.
      settled(true);
      return;
    }
    bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(_) => {
        settled(true);
        gtk::glib::ControlFlow::Break
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => {
        // The reconnect was answered elsewhere (or cancelled in the resident
        // probe dialog); the chosen mode still stands.
        settled(true);
        gtk::glib::ControlFlow::Break
      }
    });
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Kernel's backend is a stub, so it must not be offered anywhere.  Every
  /// selector and the config import ask `available`, so this one assertion
  /// covers all of them.
  #[test]
  fn kernel_is_not_offered() {
    assert_eq!(ALL.len(), 2);
    assert!(available(black_box::OperationMode::External));
    assert!(available(black_box::OperationMode::Internal));
    assert!(!available(black_box::OperationMode::Kernel));
  }
}
