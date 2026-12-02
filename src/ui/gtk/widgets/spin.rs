use gtk4::{self as gtk, prelude::*};

/// Disable the mouse wheel on a [`gtk::SpinButton`] (GTK4 has no built-in
/// "ignore wheel" property, so a capture-phase scroll controller swallows the
/// events before the spin button's default scroll handler runs). The value can
/// still be changed with the arrow buttons or by typing.
pub fn block_spin_wheel(spin: &gtk::SpinButton) {
  let ctrl = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
  ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
  ctrl.connect_scroll(|_, _dx, _dy| gtk::glib::Propagation::Stop);
  spin.add_controller(ctrl);
}
