use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::spin::block_spin_wheel;
use crate::ui::gtk::wins::set::AddrDisplay;
use black_box::trace::{TraceBreakpointMode, TraceConfig};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;

pub fn show_trace_config_dialog(
  parent: &impl IsA<gtk::Window>,
  current_rip: Option<u64>,
  modules: &[(String, u64, usize)],
  symbols: &[(String, u64)],
  anchor_symbols: &[(String, u64)],
  addr_display: AddrDisplay,
  fallback: AddrDisplay,
  resolve: impl Fn(&str) -> Option<u64> + 'static,
  on_start: impl Fn(TraceConfig, bool) + 'static,
) {
  let win = gtk::ApplicationWindow::builder()
    .transient_for(parent)
    .modal(true)
    .default_width(420)
    .resizable(false)
    .build();

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::TraceTitle.get())));
  win.set_titlebar(Some(&header));

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
  vbox.set_margin_all(12);

  let label_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let label_lbl = gtk::Label::new(Some(&Strings::TraceLblLabel.get()));
  label_lbl.set_halign(gtk::Align::Start);
  label_lbl.set_size_request(150, -1);
  let label_entry = gtk::Entry::new();
  label_entry.set_hexpand(true);
  label_hbox.append(&label_lbl);
  label_hbox.append(&label_entry);
  vbox.append(&label_hbox);

  // ── Step count ──
  let step_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let step_lbl = gtk::Label::new(Some(&Strings::TraceLblStepCount.get()));
  step_lbl.set_halign(gtk::Align::Start);
  step_lbl.set_size_request(150, -1);
  let step_entry = gtk::Entry::new();
  step_entry.set_text("1000");
  step_entry.set_hexpand(true);
  step_hbox.append(&step_lbl);
  step_hbox.append(&step_entry);
  vbox.append(&step_hbox);

  // ── Start address ──
  let addr_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let addr_lbl = gtk::Label::new(Some(&Strings::TraceLblStartAddr.get()));
  addr_lbl.set_halign(gtk::Align::Start);
  addr_lbl.set_size_request(150, -1);
  let addr_entry = gtk::Entry::new();
  if let Some(rip) = current_rip {
    let display = black_box::resolve_addr_display(rip, addr_display, modules, symbols, anchor_symbols, fallback);
    addr_entry.set_text(&display);
  }
  addr_entry.set_placeholder_text(Some("e.g. 0x401000 — empty = current RIP"));
  addr_entry.set_hexpand(true);
  addr_hbox.append(&addr_lbl);
  addr_hbox.append(&addr_entry);
  vbox.append(&addr_hbox);

  // ── Advanced expander ──
  let adv_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
  adv_box.set_margin_start(12);
  adv_box.set_margin_end(12);

  // Start condition
  let start_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let start_lbl = gtk::Label::new(Some(&Strings::TraceLblStartCond.get()));
  start_lbl.set_halign(gtk::Align::Start);
  start_lbl.set_size_request(150, -1);
  let start_entry = gtk::Entry::new();
  start_entry.set_placeholder_text(Some("e.g. ecx == 0x100"));
  start_entry.set_hexpand(true);
  start_hbox.append(&start_lbl);
  start_hbox.append(&start_entry);
  adv_box.append(&start_hbox);

  // Stop condition
  let stop_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let stop_lbl = gtk::Label::new(Some(&Strings::TraceLblStopCond.get()));
  stop_lbl.set_halign(gtk::Align::Start);
  stop_lbl.set_size_request(150, -1);
  let stop_entry = gtk::Entry::new();
  stop_entry.set_placeholder_text(Some("e.g. rax == 0xFFFF"));
  stop_entry.set_hexpand(true);
  stop_hbox.append(&stop_lbl);
  stop_hbox.append(&stop_entry);
  adv_box.append(&stop_hbox);

  // Depth level
  let depth_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let depth_lbl = gtk::Label::new(Some(&Strings::TraceLblDepthLevel.get()));
  depth_lbl.set_halign(gtk::Align::Start);
  depth_lbl.set_size_request(150, -1);
  let depth_adj = gtk::Adjustment::new(0.0, 0.0, 32.0, 1.0, 5.0, 0.0);
  let depth_spin = gtk::SpinButton::new(Some(&depth_adj), 1.0, 0);
  depth_spin.set_hexpand(true);
  block_spin_wheel(&depth_spin);
  depth_hbox.append(&depth_lbl);
  depth_hbox.append(&depth_spin);
  adv_box.append(&depth_hbox);

  // Delay
  let delay_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let delay_lbl = gtk::Label::new(Some(&Strings::TraceLblDelay.get()));
  delay_lbl.set_halign(gtk::Align::Start);
  delay_lbl.set_size_request(150, -1);
  let delay_entry = gtk::Entry::new();
  delay_entry.set_text("0");
  delay_entry.set_hexpand(true);
  delay_hbox.append(&delay_lbl);
  delay_hbox.append(&delay_entry);
  adv_box.append(&delay_hbox);

  // Step-over timeout
  let timeout_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let timeout_lbl = gtk::Label::new(Some(&Strings::TraceLblStepOverTimeout.get()));
  timeout_lbl.set_halign(gtk::Align::Start);
  timeout_lbl.set_size_request(150, -1);
  let timeout_entry = gtk::Entry::new();
  timeout_entry.set_text("10000");
  timeout_entry.set_tooltip_text(Some("0 waits indefinitely for the call to return"));
  timeout_entry.set_hexpand(true);
  timeout_hbox.append(&timeout_lbl);
  timeout_hbox.append(&timeout_entry);
  adv_box.append(&timeout_hbox);

  let bp_mode_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let bp_mode_lbl = gtk::Label::new(Some(&Strings::TraceLblBreakpointMode.get()));
  bp_mode_lbl.set_halign(gtk::Align::Start);
  bp_mode_lbl.set_size_request(150, -1);
  let bp_hw = Strings::TraceBpHardware.get();
  let bp_sw = Strings::TraceBpSoftware.get();
  let bp_mode_dd = gtk::DropDown::from_strings(&[bp_hw.as_str(), bp_sw.as_str()]);
  bp_mode_dd.set_selected(0);
  bp_mode_dd.set_hexpand(true);
  bp_mode_hbox.append(&bp_mode_lbl);
  bp_mode_hbox.append(&bp_mode_dd);
  adv_box.append(&bp_mode_hbox);

  // Checkboxes in order
  let deref_cb = gtk::CheckButton::with_label(&Strings::TraceLblDerefPointers.get());
  deref_cb.set_halign(gtk::Align::Start);
  deref_cb.set_active(true);
  adv_box.append(&deref_cb);

  let show_progress_cb = gtk::CheckButton::with_label(&Strings::TraceLblShowProgress.get());
  show_progress_cb.set_halign(gtk::Align::Start);
  show_progress_cb.set_active(true);
  adv_box.append(&show_progress_cb);

  let freeze_other_threads_cb = gtk::CheckButton::with_label(&Strings::TraceLblFreezeOtherThreads.get());
  freeze_other_threads_cb.set_halign(gtk::Align::Start);
  freeze_other_threads_cb.set_tooltip_text(Some("Off by default: only the traced thread is stepped; opt in to hold every other thread stopped"));
  adv_box.append(&freeze_other_threads_cb);

  let capture_fpu_cb = gtk::CheckButton::with_label(&Strings::TraceLblCaptureFpu.get());
  capture_fpu_cb.set_halign(gtk::Align::Start);
  capture_fpu_cb.set_active(true);
  adv_box.append(&capture_fpu_cb);

  let single_module_cb = gtk::CheckButton::with_label(&Strings::TraceLblSingleModule.get());
  single_module_cb.set_halign(gtk::Align::Start);
  adv_box.append(&single_module_cb);

  let pause_after_cb = gtk::CheckButton::with_label(&Strings::TraceLblPauseAfterFinish.get());
  pause_after_cb.set_halign(gtk::Align::Start);
  adv_box.append(&pause_after_cb);

  let skip_system_cb = gtk::CheckButton::with_label(&Strings::TraceLblSkipSystem.get());
  skip_system_cb.set_halign(gtk::Align::Start);
  skip_system_cb.set_active(true);
  adv_box.append(&skip_system_cb);

  let step_over_rep_cb = gtk::CheckButton::with_label(&Strings::TraceLblStepOverRep.get());
  step_over_rep_cb.set_halign(gtk::Align::Start);
  step_over_rep_cb.set_active(true);
  adv_box.append(&step_over_rep_cb);

  let step_over_syscall_cb = gtk::CheckButton::with_label(&Strings::TraceLblStepOverSyscall.get());
  step_over_syscall_cb.set_halign(gtk::Align::Start);
  step_over_syscall_cb.set_active(true);
  adv_box.append(&step_over_syscall_cb);

  // Single module implies skip system
  {
    let skip_clone = skip_system_cb.clone();
    single_module_cb.connect_toggled(move |cb| {
      if cb.is_active() {
        skip_clone.set_active(true);
      }
    });
  }

  let expander = gtk::Expander::new(Some(&Strings::TraceLblAdvanced.get()));
  expander.set_child(Some(&adv_box));
  vbox.append(&expander);

  vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

  let start_btn = gtk::Button::with_label(&Strings::TraceBtnStart.get());
  start_btn.add_css_class("suggested-action");
  header.pack_end(&start_btn);
  win.set_default_widget(Some(&start_btn));

  win.set_child(Some(&vbox));

  // Wire up Start button
  {
    let win_ref = win.clone();
    start_btn.connect_clicked(move |_| {
      let step_count: u64 = step_entry.text().to_string().parse().unwrap_or(1000);
      let depth_level = depth_spin.value() as i32;
      let start_cond = start_entry.text().to_string();
      let stop_cond = stop_entry.text().to_string();
      let delay: u64 = delay_entry.text().to_string().parse().unwrap_or(0);
      let step_over_timeout_ms: u64 = timeout_entry.text().to_string().parse().unwrap_or(10_000);
      let addr_text = addr_entry.text().to_string().trim().to_string();
      let label = label_entry.text().trim().to_string();
      let start_address = if addr_text.is_empty() {
        None
      } else {
        resolve(&addr_text)
      };

      let config = TraceConfig {
        label: if label.is_empty() { None } else { Some(label) },
        step_count,
        depth_level,
        start_condition: if start_cond.is_empty() { None } else { Some(start_cond) },
        stop_condition: if stop_cond.is_empty() { None } else { Some(stop_cond) },
        skip_system_modules: skip_system_cb.is_active(),
        single_module: single_module_cb.is_active(),
        step_over_rep: step_over_rep_cb.is_active(),
        step_over_syscall: step_over_syscall_cb.is_active(),
        dereference_pointers: deref_cb.is_active(),
        start_address,
        pause_after_finish: pause_after_cb.is_active(),
        capture_fpu: capture_fpu_cb.is_active(),
        breakpoint_mode: if bp_mode_dd.selected() == 0 { TraceBreakpointMode::Hardware } else { TraceBreakpointMode::Software },
        delay,
        step_over_timeout_ms,
        freeze_other_threads: freeze_other_threads_cb.is_active(),
      };

      on_start(config, show_progress_cb.is_active());
      win_ref.close();
    });
  }

  win.present();
}
