use crate::ui::gtk::dbg::{trace_config::show_trace_config_dialog, trace_view::{create_trace_window, show_trace_window, TraceViewState}};
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::lb::model::VirtualScrollHandle;
use crate::ui::gtk::wins::set::{syntax_colors_if_changed, AddrDisplay, SyntaxColors};
use crate::{AppState, WorkerTask};
use black_box::{trace::TraceConfig, Accessor, HostApi, NavPane, Process};
use gtk4 as gtk;
use kutility::gtk::ChMsg;
use parking_lot::RwLock;
use std::{cell::RefCell, rc::Rc, sync::Arc};

fn watch_theme(aps: &Arc<RwLock<AppState>>, view: &Rc<TraceViewState>, seen: &SyntaxColors) {
  let weak = Rc::downgrade(view);
  let aps_t = aps.clone();
  let mut seen = seen.clone();
  let _theme_timer = gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
    let Some(view) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
    let palette_change = syntax_colors_if_changed(&aps_t, &seen);
    if let Some(fresh) = palette_change {
      seen = fresh.clone();
      view.refresh_theme(&fresh);
    }
    gtk::glib::ControlFlow::Continue
  });
  std::mem::forget(_theme_timer);
}

pub struct TraceLaunchContext {
  pub parent: gtk::ApplicationWindow,
  pub aps: Arc<RwLock<AppState>>,
  pub dbg: Arc<RwLock<Accessor>>,
  pub refresh: Rc<dyn Fn()>,
  pub disasm_handle: Rc<RefCell<Option<VirtualScrollHandle>>>,
  pub hex_handle: Rc<RefCell<Option<VirtualScrollHandle>>>,
  pub initial_address: Option<u64>,
}

pub fn launch_trace(ctx: TraceLaunchContext) {
  let TraceLaunchContext { parent, aps, dbg, refresh, disasm_handle, hex_handle, initial_address } = ctx;
  let (resolve_syms, resolve_mods, resolve_bitness, addr_display, addr_display_fallback) = {
    let guard = aps.read();
    let bitness = guard.bitness;
    let syms = guard.script_host.read().as_ref().map(|h| h.symbols()).unwrap_or_default();
    let addr_display = guard.set.addr_display;
    let addr_display_fallback = guard.set.addr_display_fallback;
    let pid = guard.proc_info.as_ref().map(|p| p.id).filter(|&p| p > 0).unwrap_or(0);
    let mods: Vec<(String, u64, usize)> = if pid > 0 {
      black_box::ModuleInfo::modules(Process::Unix(pid))
        .ok()
        .map(|v| black_box::ModuleInfo::display_triples(&v))
        .unwrap_or_default()
    } else {
      Vec::new()
    };
    (syms, mods, bitness, addr_display, addr_display_fallback)
  };

  let resolve_syms_clone = resolve_syms.clone();
  let resolve_mods_clone = resolve_mods.clone();
  let parent_c = parent.clone();
  show_trace_config_dialog(
    &parent,
    initial_address,
    &resolve_mods_clone,
    &resolve_syms_clone,
    &resolve_syms_clone,
    addr_display,
    addr_display_fallback,
    move |text: &str| -> Option<u64> {
      let read_ptr = |_: u64| -> Option<u64> { None };
      let addr = black_box::resolve_expr(text, &resolve_syms, &resolve_mods, &read_ptr, resolve_bitness);
      (addr > 0).then_some(addr)
    },
    move |config, show_progress| {
      start_trace(
        &parent_c,
        &aps,
        &dbg,
        &refresh,
        &disasm_handle,
        &hex_handle,
        config,
        show_progress,
        addr_display,
        addr_display_fallback,
      );
    },
  );
}

#[allow(clippy::too_many_arguments)]
fn start_trace(
  parent: &gtk::ApplicationWindow,
  aps: &Arc<RwLock<AppState>>,
  dbg: &Arc<RwLock<Accessor>>,
  refresh: &Rc<dyn Fn()>,
  disasm_handle: &Rc<RefCell<Option<VirtualScrollHandle>>>,
  hex_handle: &Rc<RefCell<Option<VirtualScrollHandle>>>,
  config: TraceConfig,
  show_progress: bool,
  addr_display: AddrDisplay,
  addr_display_fallback: AddrDisplay,
) {
  let (done_tx, done_rx) = crossbeam::channel::bounded::<Result<Vec<black_box::trace::TraceEntry>, String>>(1);
  let (cols, modules, symbols, anchor_symbols) = {
    let guard = aps.read();
    let cols = guard.set.syntax_colors.clone();
    let pid = guard.proc_info.as_ref().map(|p| p.id).filter(|&p| p > 0).unwrap_or(0);
    let modules: Vec<(String, u64, usize)> = if pid > 0 {
      black_box::ModuleInfo::modules(Process::Unix(pid))
        .ok()
        .map(|v| black_box::ModuleInfo::display_triples(&v))
        .unwrap_or_default()
    } else {
      Vec::new()
    };
    let (symbols, anchor_symbols) = guard.script_host.read().as_ref()
      .map(|h| crate::ui::gtk::dbg::disasm::symbol_lists(h))
      .unwrap_or_default();
    (cols, modules, symbols, anchor_symbols)
  };

  let trace_addr = config.start_address;
  let label = config.label.clone();
  let depth_level = config.depth_level;
  crate::log!("[trace] ui: label={label:?} depth_level={depth_level} bp_mode={:?} capture_fpu={} freeze_other_threads={} show_progress={show_progress}", config.breakpoint_mode, config.capture_fpu, config.freeze_other_threads);
  let on_navigate: Option<Rc<dyn Fn(u64)>> = {
    let d_nav = dbg.clone();
    let dh_nav = disasm_handle.clone();
    let hh_nav = hex_handle.clone();
    Some(Rc::new(move |addr: u64| {
      d_nav.write().go_to_address(addr);
      d_nav.write().push_nav(NavPane::Disasm, addr, format!("{:#X}", addr));
      d_nav.write().push_nav(NavPane::Hex, addr, format!("{:#X}", addr));
      if let Some(ref h) = *dh_nav.borrow() { h.jump_to_force(addr as usize); }
      if let Some(ref h) = *hh_nav.borrow() { h.jump_to((addr / 16) as usize); }
    }))
  };

  if show_progress {
    let view = create_trace_window(parent, label, trace_addr, &cols, &modules, &symbols, &anchor_symbols, addr_display, addr_display_fallback, on_navigate);
    view.present();
    watch_theme(&aps, &view, &cols);
    let (progress_tx, progress_rx) = crossbeam::channel::bounded::<Vec<black_box::trace::TraceEntry>>(4);
    let (status_tx, status_rx) = crossbeam::channel::bounded::<String>(4);
    let _ = aps.read().tsk.ch.0.send(WorkerTask::RunTrace(config, Some(done_tx), Some(progress_tx), Some(status_tx)));

    let view_c = view.clone();
    let refresh_c = refresh.clone();
    let mut traced_count: usize = 0;
    let mut stop_reason: Option<String> = None;
    kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| {
      while let Ok(status) = status_rx.try_recv() {
        if let Some(reason) = status.strip_prefix(black_box::trace::TRACE_STATUS_STOPPED_PREFIX) {
          stop_reason = Some(reason.trim_start().to_string());
          view_c.set_title_suffix("Stopped");
          continue;
        }
        let suffix = if status == "waiting" {
          "Waiting for breakpoint…".to_string()
        } else if status == "tracing" {
          Strings::TraceRunning.get()
        } else {
          continue;
        };
        view_c.set_title_suffix(&suffix);
      }
      while let Ok(batch) = progress_rx.try_recv() {
        traced_count += batch.len();
        view_c.append_entries(&batch);
        if stop_reason.is_none() {
          view_c.set_title_suffix(&format!("{} instructions", traced_count));
        }
      }
      match chmsg {
        ChMsg::Data(Ok(entries)) => {
          if let Some(reason) = stop_reason.take() {
            view_c.set_status(&reason);
            view_c.set_title_suffix("Stopped");
          } else {
            view_c.set_title_suffix(&format!("{} instructions", entries.len()));
          }
          refresh_c();
          gtk::glib::ControlFlow::Break
        }
        ChMsg::Data(Err(e)) => {
          crate::log!("[trace] error: {e}");
          view_c.set_status(&e);
          refresh_c();
          gtk::glib::ControlFlow::Break
        }
        ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => gtk::glib::ControlFlow::Break,
      }
    });
  } else {
    let _ = aps.read().tsk.ch.0.send(WorkerTask::RunTrace(config, Some(done_tx), None, None));
    let parent_c = parent.clone();
    let cols_c = cols.clone();
    let modules_c = modules.clone();
    let symbols_c = symbols.clone();
    let anchors_c = anchor_symbols.clone();
    let refresh_c = refresh.clone();
    let aps_theme = aps.clone();
    let label = Rc::new(RefCell::new(label));
    let on_navigate = Rc::new(RefCell::new(on_navigate));
    kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(Ok(entries)) => {
        let label = label.borrow_mut().take();
        let on_navigate = on_navigate.borrow_mut().take();
        let view = show_trace_window(entries, label, &cols_c, &modules_c, &symbols_c, &anchors_c, addr_display, addr_display_fallback, &parent_c, trace_addr, on_navigate);
        watch_theme(&aps_theme, &view, &cols_c);
        refresh_c();
        gtk::glib::ControlFlow::Break
      }
      ChMsg::Data(Err(e)) => {
        crate::log!("[trace] error: {e}");
        refresh_c();
        gtk::glib::ControlFlow::Break
      }
      ChMsg::Tick => gtk::glib::ControlFlow::Continue,
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }
}
