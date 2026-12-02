use crate::{AppState, ui::gtk::{strings::Strings, widgets::{lb::{model::{MAX_LOADED_ROWS, Model, VirtualScrollHandle}, selection::{ListSelection, ListSetup, SelectMode}, steady_hover, virtual_scroll::VirtualScrollList}, panel_toggle::make_panel_toggle}, wins::set::SyntaxColors}};
use kutility::gtk::ChMsg;
use black_box::{Accessor, HexFormat, HexViewType, MemoryTracker, NavPane, ProcessStatus, detect_cpu_features};
use gtk4::{self as gtk, gio, prelude::*};
use kutility::MarginAll;
use parking_lot::RwLock;
use std::{cell::RefCell, collections::{HashMap, HashSet}, rc::Rc, sync::Arc};

use crate::ui::gtk::scroll::JUMP_CHANNEL;
pub(crate) mod bp_toggle;
mod breakpoints;
mod context;
pub(crate) mod disasm;
mod edits;
mod goto;
mod hex;
mod modules;
mod registers;
mod signature;
mod stack;
mod symbols;
pub mod watchpoint;
mod resolve_addresses;
mod trace_config;
mod trace_session;
mod trace_view;
mod strings;
mod utils;
mod value_type_picker;
mod write_asm;
mod write_value;

use breakpoints::*;
use context::*;
use disasm::*;
use edits::*;
use goto::*;
use hex::*;
use modules::*;
use registers::*;
use signature::*;
use stack::*;
use utils::*;
use value_type_picker::*;
use write_asm::*;
use write_value::*;

pub(crate) fn set_xref_refs(refs: Vec<black_box::xref::CodeReference>) {
  disasm::set_xref_refs(refs);
}

pub(crate) fn reload_xref_gutters() {
  disasm::reload_disasm();
}

pub(crate) struct XrefMarkupContext {
  colors: SyntaxColors,
  display: black_box::DisasmDisplay,
  syntax: black_box::DisasmSyntax,
}

impl XrefMarkupContext {
  pub(crate) fn from_aps(aps: &Arc<RwLock<AppState>>) -> Self {
    let guard = aps.read();
    Self {
      colors: guard.set.syntax_colors.clone(),
      display: disasm::display_from(&guard),
      syntax: guard.set.syntax,
    }
  }

  pub(crate) fn markup(&self, reference: &black_box::xref::CodeReference) -> String {
    disasm::reference_row_markup(reference, &self.colors, &self.display, self.syntax)
  }
}

pub fn dbg_ui(aps: Arc<RwLock<AppState>>, mwin: &gtk::ApplicationWindow) -> gtk::Box {
  let consts = crate::CONSTS.clone();
  let cols = Rc::new(RefCell::new(aps.read().set.syntax_colors.clone()));

  // Prefer DbgHandle for ptrace ops; use shared Accessor for non-ptrace reads.
  let dbg = aps.read().d.clone().unwrap_or_else(|| Arc::new(RwLock::new(black_box::Accessor::default())));
  if let Some(ref h) = aps.read().dbg_handle {
    let _ = h.set_syntax(aps.read().set.syntax);
  }

  let root = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  root.set_visible(false);

  // Register CSS for the current-instruction + involved-register highlights.
  {
    let css_provider = gtk::CssProvider::new();
    css_provider.load_from_string(
      ".current-instr {\n  background-color: alpha(@theme_selected_bg_color, 0.35);\n}\n.involved-reg {\n  background-color: alpha(@accent_bg_color, 0.35);\n}\nlist.dbg-steady-hover > row:hover {\n  background-color: transparent;\n}\n.dbg-hover-row {\n  background-color: alpha(@theme_selected_bg_color, 0.18);\n}\nlist.dbg-steady-hover > row:selected,\nlist.dbg-steady-hover > row.dbg-hover-row:selected {\n  background-color: var(--accent);\n  color: var(--accent-fg);\n}\n.hex-cell-selected {\n  background-color: var(--accent);\n  color: var(--accent-fg);\n}\n",
    );
    if let Some(display) = gtk::gdk::Display::default() {
      gtk::style_context_add_provider_for_display(&display, &css_provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
  }

  // ── Action group ──
  let act_grp = gio::SimpleActionGroup::new();
  root.insert_action_group("dbg", Some(&act_grp));
  mwin.insert_action_group("dbg", Some(&act_grp));

  // Undo Last Write is live only while an edit is waiting to be taken back; the
  // toolbar-state timer keeps it in step with the edit stack.
  let undo_act = gio::SimpleAction::new("undo", None);
  undo_act.set_enabled(false);
  {
    let d = dbg.clone();
    let m = mwin.clone();
    let aps_c = aps.clone();
    undo_act.connect_activate(move |_, _| {
      let edit = { d.write().pop_memory_edit() };
      match edit {
        Some(edit) => {
          if let Some(ref h) = aps_c.read().dbg_handle {
            match h.write_memory(edit.address, edit.original_bytes) {
              Ok(_) => crate::ui::gtk::notify::notify(&m, &aps_c, kutility::UIMessage::new(Strings::MsgTitleUndone.get(), Strings::MsgBodyLastUndone.get())),
              Err(e) => crate::ui::gtk::notify::notify(&m, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), e.to_string())),
            }
          }
        }
        None => crate::ui::gtk::notify::notify(&m, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), "No edits to undo")),
      }
    });
  }
  act_grp.add_action(&undo_act);

  // ──── Q1: Disassembly ────
  let disasm_frame = gtk::Frame::new(None);
  let disasm_nav = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  disasm_nav.set_margin_start(consts.margin / 2);
  disasm_nav.set_margin_end(consts.margin / 2);
  disasm_nav.set_margin_top(consts.ipad / 2);

  let proc_status = match aps.read().process_status.load(std::sync::atomic::Ordering::Relaxed) {
    1 => ProcessStatus::Running,
    2 => ProcessStatus::Paused,
    _ => ProcessStatus::Dead,
  };
  let back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
  back_btn.set_tooltip_text(Some("Back"));
  disasm_nav.append(&back_btn);
  let forward_btn = gtk::Button::from_icon_name("go-next-symbolic");
  forward_btn.set_tooltip_text(Some("Forward"));
  disasm_nav.append(&forward_btn);
  back_btn.set_sensitive(false);
  forward_btn.set_sensitive(false);
  disasm_nav.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  let btn_status = icon_cmd_btn("media-playback-start-symbolic", &Strings::DbgStatusRun.get());
  set_run_pause_icon(&btn_status, proc_status);
  disasm_nav.append(&btn_status);
  let stepi_btn = icon_cmd_btn("go-down-symbolic", &Strings::DbgBtnStepIn.get());
  disasm_nav.append(&stepi_btn);
  let stepo_btn = icon_cmd_btn("go-next-symbolic", &Strings::DbgBtnStepOver.get());
  disasm_nav.append(&stepo_btn);
  let step_out_btn = icon_cmd_btn("go-up-symbolic", &Strings::DbgBtnStepOut.get());
  disasm_nav.append(&step_out_btn);

  // ── Hamburger menu button ──
  let menu_model = gio::Menu::new();
  let bp_s = gio::Menu::new();
  bp_s.append(Some(&Strings::DbgMenuSetBP.get()), Some("dbg.set-bp"));
  bp_s.append(Some(&Strings::DbgMenuBPList.get()), Some("dbg.bp-list"));
  menu_model.append_section(Some(&Strings::DbgCtxSetBreakpoint.get()), &bp_s);
  let panel_s = gio::Menu::new();
  panel_s.append(Some(&Strings::DbgMenuStr.get()), Some("dbg.strings"));
  panel_s.append(Some(&Strings::DbgMenuModules.get()), Some("dbg.modules"));
  panel_s.append(Some(&Strings::DbgMenuTrace.get()), Some("dbg.trace"));
  panel_s.append(Some(&Strings::DbgMenuEdits.get()), Some("dbg.edits"));
  menu_model.append_section(Some(&Strings::DbgMenuPanels.get()), &panel_s);
  let view_s = gio::Menu::new();
  view_s.append(Some(&Strings::DbgMenuRefreshAll.get()), Some("dbg.refresh"));
  menu_model.append_section(Some(&Strings::DbgMenuView.get()), &view_s);
  let sym_s = gio::Menu::new();
  sym_s.append(Some(&Strings::ModulesResolveTitle.get()), Some("dbg.resolve-symbols"));
  menu_model.append_section(Some("Symbols"), &sym_s);
  let mem_s = gio::Menu::new();
  mem_s.append(Some(&Strings::DbgMenuUndoLastWrite.get()), Some("dbg.undo"));
  menu_model.append_section(Some(&Strings::DbgMenuMemory.get()), &mem_s);

  let btn_menu = gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu_model).build();
  // Anchored to the start of the popover so it opens rightward from the first
  // slot in the toolbar, where it now sits.
  if let Some(pop) = btn_menu.popover() {
    pop.set_halign(gtk::Align::Start);
  }
  disasm_nav.prepend(&gtk::Separator::new(gtk::Orientation::Vertical));
  disasm_nav.prepend(&btn_menu);

  let disasm_vlist = VirtualScrollList::new::<DisasmRowObject>();
  let disasm_model = disasm_vlist.model.clone();
  let disasm_lb = disasm_vlist.listbox.clone();
  disasm_lb.set_selection_mode(gtk::SelectionMode::None);
  disasm_lb.set_focusable(true);
  let disasm_vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  disasm_vbox.set_vexpand(true);
  disasm_vbox.append(&disasm_nav);
  disasm_vbox.append(&disasm_vlist.container);
  disasm_frame.set_child(Some(&disasm_vbox));

  let aps_c = aps.clone();
  let dbg_c = dbg.clone();
  let btn_stat = btn_status.clone();
  let stepi_btn_c = stepi_btn.clone();
  let stepo_btn_c = stepo_btn.clone();
  let step_out_btn_c = step_out_btn.clone();
  let undo_act_c = undo_act.clone();
  gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
    let s = match aps_c.read().process_status.load(std::sync::atomic::Ordering::Relaxed) {
      1 => ProcessStatus::Running,
      2 => ProcessStatus::Paused,
      _ => ProcessStatus::Dead,
    };
    set_run_pause_icon(&btn_stat, s);
    // Run/Pause and stepping need a live process: nothing to drive when dead.
    let attached = s != ProcessStatus::Dead;
    let busy = aps_c.read().proc_busy.load(std::sync::atomic::Ordering::Relaxed);
    btn_stat.set_sensitive(attached && !busy);
    let paused = s == ProcessStatus::Paused;
    stepi_btn_c.set_sensitive(paused);
    stepo_btn_c.set_sensitive(paused);
    step_out_btn_c.set_sensitive(paused);
    // Undoing needs a target to write back into and an edit to take back.
    let undoable = aps_c.read().dbg_handle.is_some() && !dbg_c.read().memory_edits().is_empty();
    undo_act_c.set_enabled(undoable);
    gtk::glib::ControlFlow::Continue
  });

  // ── Paned layout ──
  let hpaned = gtk::Paned::new(gtk::Orientation::Horizontal);
  hpaned.set_wide_handle(true);
  hpaned.set_vexpand(true);
  root.append(&hpaned);

  let left_vpaned = gtk::Paned::new(gtk::Orientation::Vertical);
  left_vpaned.set_wide_handle(true);
  hpaned.set_start_child(Some(&left_vpaned));

  let right_vpaned = gtk::Paned::new(gtk::Orientation::Vertical);
  right_vpaned.set_wide_handle(true);
  right_vpaned.set_visible(false);
  let reg_toggle = make_panel_toggle(&hpaned, &right_vpaned.upcast_ref::<gtk::Widget>());
  reg_toggle.set_margin_end(consts.ipad / 4);
  let right_side = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 4);
  right_side.append(&reg_toggle);
  right_side.append(&right_vpaned);
  hpaned.set_end_child(Some(&right_side));
  reg_toggle.set_active(true); // start folded

  left_vpaned.set_start_child(Some(&disasm_frame));

  let disasm_vhandle: Rc<RefCell<Option<VirtualScrollHandle>>> = Rc::new(RefCell::new(None));
  let hex_vhandle: Rc<RefCell<Option<VirtualScrollHandle>>> = Rc::new(RefCell::new(None));
  let stack_vhandle: Rc<RefCell<Option<VirtualScrollHandle>>> = Rc::new(RefCell::new(None));
  let disasm_selected_addrs: Rc<RefCell<Vec<(u64, u64)>>> = Rc::new(RefCell::new(Vec::new()));
  let right_click_disasm_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
  let current_instr_addr: Rc<RefCell<u64>> = Rc::new(RefCell::new(u64::MAX));
  // Restore visual selection after model replacement (scroll).
  {
    let sel = disasm_selected_addrs.clone();
    let lb = disasm_lb.clone();
    let model = disasm_model.clone();
    disasm_model.connect_items_changed(move |_, _, _, _| {
      sync_disasm_sel(&lb, &model, &sel.borrow());
    });
  }
  // Sync the current-instruction highlight after any model change.
  {
    let cur_addr = current_instr_addr.clone();
    let lb = disasm_lb.clone();
    let model = disasm_model.clone();
    disasm_model.connect_items_changed(move |_, _, _, _| {
      // The overlay mirrors this listing, so a listing that has been blanked --
      // the target detached or died -- takes the overlay's copy with it instead
      // of leaving the tab on the last page of a process that is gone.
      if model.len() == 0 {
        clear_overlay_view();
      }
      sync_disasm_current(&lb, &model, *cur_addr.borrow());
    });
  }
  {
    let lb = disasm_lb.clone();
    let anchor_idx = Rc::new(RefCell::new(None::<u64>));
    let sel = disasm_selected_addrs.clone();
    let model = disasm_model.clone();
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_PRIMARY);
    click.connect_pressed({
      let lb = lb.clone();
      let anchor_idx = anchor_idx.clone();
      let sel = sel.clone();
      let model = model.clone();
      let d_dbl = dbg.clone();
      let dh_dbl = disasm_vhandle.clone();
      let hh_dbl = hex_vhandle.clone();
      let rc_addr = right_click_disasm_addr.clone();
      move |g, n_press, _, y| {
        *rc_addr.borrow_mut() = None;
        if n_press == 2 {
          let Some(row) = lb.row_at_y(y as i32) else { return };
          let Some(addr) = model.item(row.index() as u32).and_then(|item| item.downcast::<DisasmRowObject>().ok()).map(|o| o.address()) else { return };
          let instr = match d_dbl.read().disassemble(addr, 1) {
            Ok(v) => v.into_iter().next(),
            Err(_) => return,
          };
          if let Some(target) = instr.and_then(|i| i.near_branch_target) {
            d_dbl.write().push_nav(NavPane::Disasm, addr, format!("→ {:#X}", target));
            d_dbl.write().push_nav(NavPane::Hex, addr, format!("→ {:#X}", target));
            d_dbl.write().go_to_address(target);
            if let Some(ref h) = *dh_dbl.borrow() { h.jump_to_force(target as usize); }
            if let Some(ref h) = *hh_dbl.borrow() { h.jump_to((target / 16) as usize); }
          }
          return;
        }
        if n_press != 1 {
          return;
        }
        let Some(row) = lb.row_at_y(y as i32) else { return };
        let idx = row.index();
        let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
        let ctrl = g.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let clicked_addr = model.item(idx as u32).and_then(|item| item.downcast::<DisasmRowObject>().ok()).map(|o| o.address());
        if shift {
          let anchor_addr_stored = *anchor_idx.borrow();
          let Some(anchor_addr_stored) = anchor_addr_stored else { return };
          let Some(clicked_addr) = clicked_addr else { return };
          let (lo, hi) = if anchor_addr_stored <= clicked_addr {
            (anchor_addr_stored, clicked_addr)
          } else {
            (clicked_addr, anchor_addr_stored)
          };
          let mut out = sel.borrow_mut();
          out.clear();
          out.push((lo, hi));
          drop(out);
          sync_disasm_sel(&lb, &model, &sel.borrow());
        } else if ctrl {
          if let Some(addr) = clicked_addr {
            let mut out = sel.borrow_mut();
            toggle_range(&mut out, addr);
            drop(out);
            sync_disasm_sel(&lb, &model, &sel.borrow());
          }
        } else {
          let mut out = sel.borrow_mut();
          out.clear();
          if let Some(addr) = clicked_addr {
            out.push((addr, addr));
          }
          drop(out);
          sync_disasm_sel(&lb, &model, &sel.borrow());
        }
        disasm::reload_disasm();
        if let Some(addr) = clicked_addr {
          *anchor_idx.borrow_mut() = Some(addr);
        }
      }
    });
    lb.add_controller(click);
  }

  // ── Cache-invalidation markers, shared with refresh_all ──
  let disasm_last_start: Rc<RefCell<usize>> = Rc::new(RefCell::new(usize::MAX));
  {
    let vh = disasm_vhandle.clone();
    let last = disasm_last_start.clone();
    disasm::set_xref_reload(Rc::new(move || {
      *last.borrow_mut() = usize::MAX;
      if let Some(ref h) = *vh.borrow() {
        h.refresh();
      }
    }));
  }
  let hex_cached_start: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
  let stack_cache: Rc<RefCell<Vec<(u64, String, gtk::glib::Object)>>> = Rc::new(RefCell::new(Vec::new()));
  let stack_cached_page: Rc<RefCell<Option<(u64, usize)>>> = Rc::new(RefCell::new(None));

  // ── Disassembly virtual scrollbar ──
  {
    let d = dbg.clone();
    let cols_d = Rc::clone(&cols);
    let sel = disasm_selected_addrs.clone();
    let focus_addr = right_click_disasm_addr.clone();
    let disasm_total = 1usize << 48;
    let disasm_tracker: Rc<RefCell<MemoryTracker>> = Rc::new(RefCell::new(MemoryTracker::new()));
    let disasm_cache: Rc<RefCell<Vec<(u64, String, gtk::glib::Object)>>> = Rc::new(RefCell::new(Vec::new()));
    let disasm_cache_addrs: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
    // The overlay's copy of the same page, in plain text: the cache above holds
    // GTK markup and objects, which is nothing the overlay can use.
    let disasm_plain_cache: Rc<RefCell<Vec<(u64, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let tsk_tx = aps.read().tsk.ch.0.clone();
    let aps_d = aps.clone();
    let disasm_last_start = disasm_last_start.clone();
    let loader = move |start: usize, count: usize, end_pos: &mut usize| {
      let addr = start as u64;

      // Resolve address display mode
      let (display, route_limit) = {
        // try_read: never block on aps_c while a writer (worker Detach/Attach)
        // is queued — bail to empty rows instead of deadlocking the GTK thread.
        let Some(guard) = aps_d.try_read() else {
          return Vec::new();
        };
        (disasm::display_from(&guard), guard.set.xref_route_limit.max(1))
      };

      // Fast path: same window and cached rows available
      if *disasm_last_start.borrow() == start {
        let cached = disasm_cache.borrow();
        if cached.len() >= count {
          *end_pos = start + cached.len();
          // Republished even on a hit: the overlay mirrors the page the listing
          // is on, and scrolling back to a page the cache already holds is a
          // page change like any other.
          publish_overlay_view(disasm_plain_cache.borrow().clone());
          return cached[..count].to_vec();
        }
      }

      let context = black_box::xref::GUTTER_CONTEXT;
      // Decode a window larger than the rows this loader returns. Gutters route
      // arrows from their real source to their real destination, so an arrow
      // whose other end is just outside the viewport must already be present
      // when the page is loaded; otherwise scrolling redraws it with a different
      // shape, which reads as the view "figuring itself out".
      let decode_context = |load_addr: u64, visible_addr: u64, visible_count: usize| -> Option<(Vec<black_box::DisassembledInstr>, usize, usize)> {
        let d = d.try_read()?;
        let around = d.disassemble_around(load_addr, context, visible_count + context + 10).ok()?;
        let first = around.iter().position(|i| i.address >= visible_addr)?;
        let last = (first + visible_count).min(around.len());
        if first >= last {
          return None;
        }
        {
          static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
          if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::log!("[disasm][diag] first contextual disassemble @{:#x}: {} insns, visible {}..{} ({})", load_addr, around.len(), first, last, visible_addr);
          }
        }
        Some((around, first, last))
      };

      let pre = 15u64.min(addr);
      // Both decode paths below end here, so the listing and the overlay can
      // never disagree about which page is loaded: keeping the caches and the
      // published view in one place is what guarantees that.
      let commit = |result: Vec<(u64, String, gtk::glib::Object)>, plain: Vec<(u64, String)>, insns: &[black_box::DisassembledInstr]| -> Vec<(u64, String, gtk::glib::Object)> {
        *disasm_last_start.borrow_mut() = start;
        *disasm_cache.borrow_mut() = result.clone();
        *disasm_cache_addrs.borrow_mut() = insns.iter().map(|i| i.address).collect();
        *disasm_plain_cache.borrow_mut() = plain;
        publish_overlay_view(disasm_plain_cache.borrow().clone());
        for i in insns {
          disasm_tracker.borrow_mut().store(i.address, i.bytes.clone());
        }
        result
      };
      let result = decode_context(addr, addr, count)
        .filter(|(context_insns, _, _)| context_insns.iter().any(|i| i.address == addr))
        .or_else(|| decode_context(addr - pre, addr, count))
        .or_else(|| decode_context(addr, addr, count));

      if let Some((context_insns, first, last)) = result {
        let insns = context_insns[first..last].to_vec();
        let end = insns.last().map(|last| last.address as usize + last.bytes.len()).unwrap_or(start);
        *end_pos = end;
        let selected = sel.borrow();
        let focus = focus_addr.borrow();
        let mut gutter_selected = selected.clone();
        if let Some(addr) = *focus
          && !ranges_contains(&gutter_selected, addr)
        {
          gutter_selected.push((addr, addr));
        }
        let current_bytes = insns.first().and_then(|first| {
          let last = insns.last()?;
          let len = last.address as usize - first.address as usize + last.bytes.len();
          d.try_read().and_then(|dr| dr.read_memory(first.address as usize, len).ok())
        });
        let first_addr = insns.first().map(|i| i.address as usize);
        let addr_w = addr_cell_width(insns.iter().map(|i| i.address), &display);
        let (detail, xref_count) = disasm::with_xref_refs(|refs| {
          let detail = black_box::xref::flow_gutter_detail_with_xrefs_in_window_limited(refs, &context_insns, first, insns.len(), &gutter_selected, route_limit);
          (detail, refs.len())
        });
        let drawn = detail.rows.iter().flatten().filter(|c| !c.glyph.is_whitespace()).count();
        disasm::log_xref_gutter_once(xref_count, insns.len(), drawn);
        let result: Vec<_> = insns
          .iter()
          .enumerate()
          .map(|(row, i)| {
            let curr = first_addr.and_then(|base| current_bytes.as_ref().and_then(|cb| {
              let offset = i.address as usize - base;
              cb.get(offset..offset + i.bytes.len())
            })).unwrap_or(&i.bytes);
            let cells = detail.rows.get(row).map(Vec::as_slice).unwrap_or_default();
            let text = disasm::fmt_disasm_gated(i, curr, &cols_d.borrow(), &display, addr_w, cells, &detail.arrows, &gutter_selected);
            let sel_flag = if ranges_contains(&*selected, i.address) { "*" } else { "" };
            (i.address, format!("{}{}", text, sel_flag), DisasmRowObject::new(i.address, &text, false).upcast::<gtk::glib::Object>())
          })
          .collect();
        // Update caches
        let plain = insns.iter().map(|i| (i.address, display.instr_text(i))).collect();
        commit(result, plain, &insns)
      } else {
        let mut probe = addr;
        let limit = addr.saturating_add(256);
        let mut gap = 0usize;
        let mixed = loop {
          if probe >= limit {
            break None;
          }
          if let Some((context_insns, first, last)) = decode_context(probe, probe, count.saturating_sub(gap)) {
            let insns = context_insns[first..last].to_vec();
            if insns.is_empty() {
              probe += 1;
              gap += 1;
              continue;
            }
            let end = insns.last().map(|last| last.address as usize + last.bytes.len()).unwrap_or(start);
            *end_pos = end;
            break Some((gap, context_insns, first, insns));
          }
          probe += 1;
          gap += 1;
        };

        let selected = sel.borrow();
        let focus = focus_addr.borrow();
        let mut gutter_selected = selected.clone();
        if let Some(addr) = *focus
          && !ranges_contains(&gutter_selected, addr)
        {
          gutter_selected.push((addr, addr));
        }
        match mixed {
          Some((gap, context_insns, first, insns)) => {
            // One column for the whole mixed window: the undecodable filler
            // rows and the real instructions below them have to agree or the
            // view looks torn in half.
            let addr_w = addr_cell_width((0..gap.min(count)).map(|i| addr + i as u64).chain(insns.iter().map(|i| i.address)), &display);
            let mut result = Vec::with_capacity(count);
            for i in 0..gap.min(count) {
              let a = addr + i as u64;
              let text = format!("{}  {:45}  ??", addr_color(&format!("{:<addr_w$}", &display.resolve(a)), &cols_d.borrow()), "??");
              result.push((a, String::new(), DisasmRowObject::new(a, &text, false).upcast::<gtk::glib::Object>()));
            }
            let current_bytes = insns.first().and_then(|first| {
              let last = insns.last()?;
              let len = last.address as usize - first.address as usize + last.bytes.len();
              d.try_read().and_then(|dr| dr.read_memory(first.address as usize, len).ok())
            });
            let first_addr = insns.first().map(|i| i.address as usize);
            let (detail, xref_count) = disasm::with_xref_refs(|refs| {
              let detail = black_box::xref::flow_gutter_detail_with_xrefs_in_window_limited(refs, &context_insns, first, insns.len(), &gutter_selected, route_limit);
              (detail, refs.len())
            });
            let drawn = detail.rows.iter().flatten().filter(|c| !c.glyph.is_whitespace()).count();
            disasm::log_xref_gutter_once(xref_count, insns.len(), drawn);
            for (row, i) in insns.iter().enumerate() {
              let curr = first_addr.and_then(|base| current_bytes.as_ref().and_then(|cb| {
                let offset = i.address as usize - base;
                cb.get(offset..offset + i.bytes.len())
              })).unwrap_or(&i.bytes);
              let cells = detail.rows.get(row).map(Vec::as_slice).unwrap_or_default();
              let text = disasm::fmt_disasm_gated(i, curr, &cols_d.borrow(), &display, addr_w, cells, &detail.arrows, &gutter_selected);
              let sel_flag = if ranges_contains(&*selected, i.address) { "*" } else { "" };
              result.push((i.address, format!("{}{}", text, sel_flag), DisasmRowObject::new(i.address, &text, false).upcast::<gtk::glib::Object>()));
            }
            // Update caches.  Only the decoded rows reach the overlay: the
            // filler rows above are not instructions, and the listing draws them
            // with a placeholder this view has no equivalent for.
            let plain = insns.iter().map(|i| (i.address, display.instr_text(i))).collect();
            commit(result, plain, &insns)
          }
          None => {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
              crate::log!("[disasm][diag] read failed; model unchanged");
            }
            *end_pos = start + count;
            Vec::new()
          }
        }
      }
    };
    if let Some((scroll, handle)) = disasm_model.handle_virtual(disasm_total, loader, 0) {
      scroll.set_halign(gtk::Align::End);
      scroll.set_valign(gtk::Align::Fill);
      scroll.set_vexpand(true);
      scroll.set_hexpand(false);
      scroll.set_margin_top(2);
      scroll.set_margin_bottom(2);
      scroll.set_margin_end(2);
      scroll.set_visible(false);
      disasm_vlist.container.add_overlay(&scroll);
      disasm_vlist.connect_vadj_on_scroll(&scroll);
      // Instruction-count wheel handler: disassemble exactly `scroll_step`
      // instructions, measure real byte span, advance/regress by that span.
      if disasm_vlist.ctrl.widget().is_none() {
        disasm_vlist.scrolled.add_controller(disasm_vlist.ctrl.clone());
      }
      disasm_vlist.scrolled.set_vscrollbar_policy(gtk::PolicyType::External);
      let adj = scroll.adjustment();
      let d_wheel = dbg.clone();
      let aps_c = aps.clone();
      disasm_vlist.ctrl.connect_scroll(move |_c, _dx, dy| {
        if false { crate::log!("[disasm-wheel] dy={:.1} adj_lower={:.0} adj_upper={:.0} adj_page={:.0}", dy, adj.lower(), adj.upper(), adj.page_size()); }
        if dy.abs() < f64::EPSILON {
          return gtk::glib::Propagation::Proceed;
        }
        let current = adj.value() as u64;
        let step = aps_c.read().set.scroll_step.max(1) as u64;
        let max_val = (adj.upper() - adj.page_size()).max(adj.lower());
        if dy > 0.0 {
          // Forward: disassemble `step` insns at current, advance by real byte span
          if let Ok(insns) = d_wheel.read().disassemble(current, step as usize) {
            if let (Some(first), Some(last)) = (insns.first(), insns.last()) {
              let span = (last.address + last.bytes.len() as u64).saturating_sub(first.address);
              let new_val = (adj.value() + span as f64).clamp(adj.lower(), max_val);
              if false { crate::log!("[disasm-wheel] forward: {} insns span=0x{:X} 0x{:X}->0x{:X}", insns.len(), span, current, new_val as u64); }
              adj.set_value(new_val);
              return gtk::glib::Propagation::Stop;
            }
          }
          if false { crate::log!("[disasm-wheel] forward: fallback {}", step); }
          adj.set_value((adj.value() + step as f64).clamp(adj.lower(), max_val));
          gtk::glib::Propagation::Stop
        } else {
          // Backward: disassemble from `current - step*15` (max reach for step insns),
          // find the instruction at `current`, go back `step` insns, regress by span.
          let est = current.saturating_sub(step * 15);
          // Request plenty so even 1-byte int3 chains are covered.
          if let Ok(insns) = d_wheel.read().disassemble(est, (step * 15) as usize) {
            if let Some(pos) = insns.iter().position(|i| i.address == current) {
              if pos >= step as usize {
                let target_addr = insns[pos - step as usize].address;
                let span = current.saturating_sub(target_addr);
                if false { crate::log!("[disasm-wheel] backward: {} insns span=0x{:X} 0x{:X}->0x{:X}", step, span, current, current - span); }
                let new_val = (adj.value() - span as f64).clamp(adj.lower(), max_val);
                adj.set_value(new_val);
                return gtk::glib::Propagation::Stop;
              }
            }
          }
          if false { crate::log!("[disasm-wheel] backward: fallback {}", step); }
          adj.set_value((adj.value() - step as f64).clamp(adj.lower(), max_val));
          gtk::glib::Propagation::Stop
        }
      });
      track_visibility(&handle, disasm_vlist.scrolled.upcast_ref::<gtk::Widget>());
      *disasm_vhandle.borrow_mut() = Some(handle);
      if let Some(ref regs) = *aps.read().reg_cache.read() {
        disasm_vhandle.borrow().as_ref().unwrap().jump_to_force(regs.rip as usize);
      }
    }
  }

  // ──── Q2: Hex dump ────
  let hex_line_map: Rc<RefCell<HashMap<u64, black_box::HexLine>>> = Rc::new(RefCell::new(HashMap::new()));
  let selected_cells: Selection = Rc::new(RefCell::new(HashSet::new()));
  let hex_cells = HexCells::new();
  let drag_start: Rc<RefCell<Option<CellKey>>> = Rc::new(RefCell::new(None));
  let hex_view_type: Rc<RefCell<HexViewType>> = Rc::new(RefCell::new(HexViewType::U8));
  let hex_mode: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));
  let hex_region_start: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
  let hex_region_end: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));

  // let hex_frame = gtk::Frame::new(Some(&Strings::DbgFrameHexDump.get()));
  let hex_frame = gtk::Frame::new(None);
  let hex_nav = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  hex_nav.set_margin_start(consts.margin / 2);
  hex_nav.set_margin_end(consts.margin / 2);
  hex_nav.set_margin_top(consts.ipad / 2);
  // hex_nav.set_margin_bottom(consts.ipad / 2);
  let hex_region_lbl = gtk::Label::new(None);
  hex_region_lbl.set_xalign(1.0);
  hex_region_lbl.set_halign(gtk::Align::End);
  hex_region_lbl.add_css_class("dbg-mono");
  hex_region_lbl.set_hexpand(true);

  let hex_back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
  hex_back_btn.set_tooltip_text(Some("Back"));
  hex_back_btn.set_sensitive(false);
  let hex_forward_btn = gtk::Button::from_icon_name("go-next-symbolic");
  hex_forward_btn.set_tooltip_text(Some("Forward"));
  hex_forward_btn.set_sensitive(false);

  let hex_vlist = VirtualScrollList::new::<gtk::StringObject>();
  let hex_model = hex_vlist.model.clone();
  let hex_lb = hex_vlist.listbox.clone();
  hex_lb.set_selection_mode(gtk::SelectionMode::None);
  hex_lb.set_focusable(true);
  hex_lb.add_css_class("dbg-steady-hover");
  let hex_vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad / 2);
  hex_vbox.set_vexpand(true);
  hex_vbox.append(&hex_nav);
  hex_vbox.append(&hex_vlist.container);
  hex_frame.set_child(Some(&hex_vbox));
  left_vpaned.set_end_child(Some(&hex_frame));

  // ── Hex type dropdowns ──
  let hex_type_picker = TypePicker::new(TypePickerScope::HexDump, black_box::ValueType::Hex8);
  let hex_mode_dd = hex_type_picker.mode_widget().clone();
  let hex_vtype_dd = hex_type_picker.size_widget().clone();
  let hex_signed_dd = hex_type_picker.signed_widget().clone();
  let hex_write = {
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_c = aps.clone();
    let hm = hex_mode.clone();
    let sz_dd = hex_vtype_dd.clone();
    let signed_dd = hex_signed_dd.clone();
    Rc::new(move |addr: u64| {
      write_value_dialog(&d, addr, &mw, &aps_c, *hm.borrow(), sz_dd.selected(), signed_dd.selected() == 1);
    })
  };
  let hex_vtype_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  hex_vtype_box.set_margin_end(consts.ipad / 2);
  hex_vtype_box.append(hex_type_picker.root());
  let hex_endian_dd = gtk::DropDown::from_strings(&["LE", "BE"]);
  hex_endian_dd.set_selected(if dbg.read().endianness() == black_box::Endian::Big { 1 } else { 0 });
  hex_endian_dd.set_tooltip_text(Some("Byte order for values in the hex dump"));
  hex_vtype_box.append(&hex_endian_dd);
  {
    let d = dbg.clone();
    let hex_cs = hex_cached_start.clone();
    let hex_vh = hex_vhandle.clone();
    let cells_clear = hex_cells.clone();
    let sel_clear = selected_cells.clone();
    hex_endian_dd.connect_selected_notify(move |dd| {
      d.write().sync_endianness(if dd.selected() == 1 { black_box::Endian::Big } else { black_box::Endian::Little });
      *hex_cs.borrow_mut() = None;
      cells_clear.clear();
      sel_clear.borrow_mut().clear();
      if let Some(ref h) = *hex_vh.borrow() {
        let ws = *h.win_start.read();
        h.jump_to_force(ws);
      }
    });
  }
  {
    let hvt = hex_view_type.clone();
    let hm = hex_mode.clone();
    let dd = hex_vtype_dd.clone();
    let signed_dd = hex_signed_dd.clone();
    let endian_dd_v = hex_endian_dd.clone();
    let update = move || {
      let mode = *hm.borrow();
      let size_idx = dd.selected();
      let view = if mode == 2 {
        match size_idx {
          0 => HexViewType::F32,
          _ => HexViewType::F64,
        }
      } else {
        let signed = signed_dd.selected() == 1;
        match (size_idx, signed) {
          (0, false) => HexViewType::U8,
          (0, true) => HexViewType::I8,
          (1, false) => HexViewType::U16,
          (1, true) => HexViewType::I16,
          (2, false) => HexViewType::U32,
          (2, true) => HexViewType::I32,
          (3, false) => HexViewType::U64,
          (3, true) => HexViewType::I64,
          (4, false) => HexViewType::U128,
          (4, true) => HexViewType::I128,
          _ => HexViewType::U8,
        }
      };
      *hvt.borrow_mut() = view;
      endian_dd_v.set_visible(mode != 0 && view.size() >= 2);
    };
    update();
    let hex_vh = hex_vhandle.clone();
    let cells_clear = hex_cells.clone();
    let sel_clear = selected_cells.clone();
    let refresh = move |_: &gtk::DropDown| {
      update();
      cells_clear.clear();
      sel_clear.borrow_mut().clear();
      if let Some(ref h) = *hex_vh.borrow() {
        let ws = *h.win_start.read();
        h.jump_to_force(ws);
      }
    };
    {
      let hm = hex_mode.clone();
      let md = hex_mode_dd.clone();
      let r = refresh.clone();
      hex_type_picker.connect_changed(move |_| {
        *hm.borrow_mut() = md.selected();
        r(&md);
      });
    }
  }
  hex_nav.append(&hex_back_btn);
  hex_nav.append(&hex_forward_btn);
  hex_nav.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  hex_nav.append(&hex_vtype_box);
  hex_nav.append(&hex_region_lbl);

  // ── Bind hex model factory ──
  {
    let map = hex_line_map.clone();
    let sel = selected_cells.clone();
    let cells_h = hex_cells.clone();
    let vt = hex_view_type.clone();
    let md = hex_mode.clone();
    let cols_h = Rc::clone(&cols);
    hex_lb.bind_model(Some(&hex_model), move |item| {
      let s = item.downcast_ref::<gtk::StringObject>().unwrap().string();
      let addr = addr_from_row(&s).unwrap_or(0);
      let map_ref = map.borrow();
      build_hex_row(addr, &*map_ref, *vt.borrow(), *md.borrow(), &sel, &cells_h, &cols_h.borrow()).upcast::<gtk::Widget>()
    });
  }
  steady_hover::attach(&hex_lb, &hex_model, "dbg-hover-row");

  // ── Hex cell selection via GestureDrag ──
  {
    let sel = selected_cells.clone();
    let cells_g = hex_cells.clone();
    let ds = drag_start.clone();
    let hlb = hex_lb.clone();
    let gd = gtk::GestureDrag::new();
    gd.set_button(1);

    gd.connect_drag_begin({
      let sel = sel.clone();
      let cells_g = cells_g.clone();
      let ds = ds.clone();
      let hlb = hlb.clone();
      move |gd, x, y| {
        let ctrl = gd.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let key = cell_at_xy_exact(&cells_g, &hlb, x, y);
        *ds.borrow_mut() = key;
        if let Some(k) = key {
          if ctrl {
            let was = sel.borrow().contains(&k);
            hex_set_cell(&sel, &cells_g, k, !was);
          } else {
            hex_deselect_all(&sel, &cells_g);
            hex_set_cell(&sel, &cells_g, k, true);
          }
        }
      }
    });

    gd.connect_drag_update({
      let sel = sel.clone();
      let cells_g = cells_g.clone();
      let ds = ds.clone();
      let hlb = hlb.clone();
      move |gd, dx, dy| {
        if dx.abs() < 4.0 && dy.abs() < 4.0 {
          return;
        }
        let start = match *ds.borrow() {
          Some(s) => s,
          None => return,
        };
        let (sx, sy) = match gd.start_point() {
          Some(p) => p,
          None => return,
        };
        let cx = sx + dx;
        let cy = sy + dy;
        if let Some(end) = cell_at_xy(&cells_g, &hlb, cx, cy) {
          let ctrl = gd.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
          if !ctrl {
            hex_deselect_all(&sel, &cells_g);
          }
          hex_select_range(start, end, &sel, &cells_g);
        }
      }
    });

    gd.connect_drag_end({
      let sel = sel.clone();
      let ds = ds.clone();
      let cells_g_ref = cells_g.clone();
      move |_gd, dx, dy| {
        let dragged = dx.abs() >= 4.0 || dy.abs() >= 4.0;
        if !dragged && ds.borrow().is_none() {
          hex_deselect_all(&sel, &cells_g_ref);
        }
        *ds.borrow_mut() = None;
      }
    });

    hex_lb.add_controller(gd);
  }

  {
    let cells_g = hex_cells.clone();
    let hlb = hex_lb.clone();
    let hvt_g = hex_view_type.clone();
    let write = hex_write.clone();
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_pressed(move |_, n_press, x, y| {
      if n_press != 2 {
        return;
      }
      let Some((addr, ci)) = cell_at_xy_exact(&cells_g, &hlb, x, y) else { return };
      let size = hvt_g.borrow().size().max(1);
      write(addr + (ci * size) as u64);
    });
    hex_lb.add_controller(click);
  }

  // ── Hex dump virtual scrollbar ──
  {
    let d = dbg.clone();
    let hvt = hex_view_type.clone();
    let hlm = hex_line_map.clone();
    let hex_rlbl = hex_region_lbl.clone();
    let hex_rs = hex_region_start.clone();
    let hex_re = hex_region_end.clone();
    let hex_total = 1usize << 44;
    let hex_tracker: Rc<RefCell<MemoryTracker>> = Rc::new(RefCell::new(MemoryTracker::new()));
    let hex_cache: Rc<RefCell<Vec<(u64, String, gtk::glib::Object)>>> = Rc::new(RefCell::new(Vec::new()));
    let hex_cached_view: Rc<RefCell<Option<HexViewType>>> = Rc::new(RefCell::new(None));
    let tsk_tx = aps.read().tsk.ch.0.clone();
    let hex_cached_start = hex_cached_start.clone();
    let loader = move |start: usize, count: usize, end_pos: &mut usize| {
      let Some(d) = d.try_read() else { return vec![] };
      let Some(pid) = d.pid() else { return vec![] };
      let addr = (start as u64) * 16;

      // Fast path: check cached data
      if *hex_cached_view.borrow() == Some(*hvt.borrow()) && *hex_cached_start.borrow() == Some(start) {
        let cached = hex_cache.borrow();
        if cached.len() == count {
          *end_pos = start + count;
          return cached.clone();
        }
      }

      let mut map = hlm.borrow_mut();
      map.clear();

      // Update region info if outside cached region
      {
        let r_s = *hex_rs.borrow();
        let r_e = *hex_re.borrow();
        let end_addr = addr + (count as u64) * 16;
        if end_addr > r_e || addr < r_s {
          if let Ok(maps) = black_box::maps(&black_box::Process::Unix(pid), black_box::MapsGroup::Used) {
            for mmap in &maps {
              let (base, end) = mmap.address;
              if addr >= base as u64 && addr < end as u64 {
                *hex_rs.borrow_mut() = base as u64;
                *hex_re.borrow_mut() = end as u64;
                let size = end - base;
                let sstr = if size >= 1024 * 1024 {
                  format!("{:.1}M", size as f64 / (1024.0 * 1024.0))
                } else if size >= 1024 {
                  format!("{:.1}K", size as f64 / 1024.0)
                } else {
                  format!("{}", size)
                };
                hex_rlbl.set_text(&format!("Region: {:#X}-{:#X} ({}) {}", base, end, sstr, mmap.perms));
                break;
              }
            }
          }
        }
      }

      let fetch_hex = || -> Option<Vec<black_box::HexLine>> {
        let r = d.hex_dump(addr, count * 16, black_box::HexFormat::Ascii, *hvt.borrow());
        {
          static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
          if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            match &r {
              Ok(v) => crate::log!("[hex][diag] first hex_dump @{:#x}: Ok({} lines)", addr, v.len()),
              Err(e) => crate::log!("[hex][diag] first hex_dump @{:#x}: Err({})", addr, e),
            }
          }
        }
        r.ok()
      };

      let fetch_mem = |a: usize, len: usize| -> Option<Vec<u8>> {
        d.read_memory(a, len).ok()
      };

      let lines = match fetch_hex() {
        Some(lines) => lines,
        None => {
          let vt = *hvt.borrow();
          let mut lines = Vec::new();
          for i in 0..count {
            let a = addr + (i as u64) * 16;
            let Some(bytes) = fetch_mem(a as usize, 16) else { continue };
            if bytes.len() < 16 {
              continue;
            }
            let values = black_box::hex_values_from_bytes_e(&bytes[..16], vt, d.endianness());
            let cells: Vec<black_box::HexCell> = (0..16).map(|j| black_box::HexCell { address: a + j as u64, byte: bytes[j] }).collect();
            let text: String = bytes.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect();
            lines.push(black_box::HexLine { address: a, cells, text, values });
          }
          if lines.is_empty() {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
              crate::log!("[hex][diag] read failed; model unchanged");
            }
            *end_pos = start + count;
            return Vec::new();
          }
          lines
        }
      };

      let result: Vec<(u64, String, gtk::glib::Object)> = {
        *end_pos = start + count;
        map.clear();
        for line in &lines {
          map.insert(line.address, line.clone());
        }
        (0..count)
          .map(|i| {
            let a = addr + (i as u64) * 16;
            let addr_hex = format!("{:016X}", a);
            if let Some(line) = map.get(&a) { (a, line.hex(), gtk::StringObject::new(&addr_hex).upcast::<gtk::glib::Object>()) } else { (a, String::new(), gtk::StringObject::new(&addr_hex).upcast::<gtk::glib::Object>()) }
          })
          .collect()
      };
      *hex_cached_view.borrow_mut() = Some(*hvt.borrow());
      *hex_cached_start.borrow_mut() = Some(start);
      *hex_cache.borrow_mut() = result.clone();
      result
    };
    if let Some((scroll, handle)) = hex_model.handle_virtual(hex_total, loader, 3) {
      scroll.set_halign(gtk::Align::End);
      scroll.set_valign(gtk::Align::Fill);
      scroll.set_vexpand(true);
      scroll.set_hexpand(false);
      scroll.set_margin_top(2);
      scroll.set_margin_bottom(2);
      scroll.set_margin_end(2);
      scroll.set_visible(false);
      hex_vlist.container.add_overlay(&scroll);
      hex_vlist.connect_vadj_on_scroll(&scroll);
      hex_vlist.connect_wheel_to_adjustment(&scroll.adjustment(), aps.read().set.scroll_step);
      track_visibility(&handle, hex_vlist.scrolled.upcast_ref::<gtk::Widget>());
      *hex_vhandle.borrow_mut() = Some(handle);
      if let Some(ref regs) = *aps.read().reg_cache.read() {
        hex_vhandle.borrow().as_ref().unwrap().jump_to_force((regs.rip as usize) / 16);
      }
    }
  }

  // ──── Q3: Registers ────
  let rw = register_ui(aps.clone(), &consts, &dbg, &mwin, &right_vpaned);

  // ──── Q4: Stack ────
  let stack_frame = gtk::Frame::new(Some(&Strings::DbgFrameStack.get()));
  let stack_vlist = VirtualScrollList::new::<gtk::StringObject>();
  let stack_model = stack_vlist.model.clone();
  let stack_lb = stack_vlist.listbox.clone();
  stack_lb.set_selection_mode(gtk::SelectionMode::None);
  stack_lb.set_focusable(true);
  stack_lb.add_css_class("dbg-steady-hover");
  stack_frame.set_child(Some(&stack_vlist.container));
  right_vpaned.set_end_child(Some(&stack_frame));
  // ── Stack virtual scrollbar ──
  {
    let aps_sc = aps.clone();
    let d = dbg.clone();
    let cols_s = Rc::clone(&cols);
    let stack_total = 1usize << 20;
    let tsk_tx = aps.read().tsk.ch.0.clone();
    let stack_cache = stack_cache.clone();
    let stack_cached_page = stack_cached_page.clone();
    let loader = move |start: usize, count: usize, end_pos: &mut usize| {
      let Some(a) = aps_sc.try_read() else { return vec![] };
      let Some(regs) = a.reg_cache.read().clone() else { return vec![] };
      let rsp = regs.rsp;
      let addr = rsp + (start as u64 * 8);

      // Fast path: cached data for THIS page.  The key is (rsp, start) — the
      // same row set the cache was built from — so a scroll to another page, a
      // new rsp (reattach, thread switch), or a colour-scheme flip (cache
      // cleared) can never serve stale markup.  Length alone was never a
      // identity: it matched any page and froze the pane on the first one.
      {
        let cached = stack_cache.borrow();
        if cached.len() == count && *stack_cached_page.borrow() == Some((rsp, start)) {
          *end_pos = start + count;
          return cached.clone();
        }
      }

      let Some(d) = d.try_read() else { return vec![] };
      let result = match d.read_memory(addr as usize, count * 8) {
        Ok(bytes) => {
          {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
              crate::log!("[stack][diag] first read_memory @{:#x}: Ok({} bytes)", addr as usize, bytes.len());
            }
          }
          let n = (0..count).take_while(|&i| i * 8 < bytes.len()).count();
          *end_pos = start + n;
          let result: Vec<_> = (0..count)
            .take_while(|&i| i * 8 < bytes.len())
            .map(|i| {
              let a = rsp + ((start + i) as u64 * 8);
              let mut arr = [0u8; 8];
              arr.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
              let val = u64::from_ne_bytes(arr);
              let text = format!("{}  {}", addr_color(&format!("{:<20}", format!("0x{:X}", a)), &cols_s.borrow()), color_span(&format!("{:016X}", val), &cols_s.borrow().stack_value));
              (a, text.clone(), gtk::StringObject::new(&text).upcast::<gtk::glib::Object>())
            })
            .collect();
          *stack_cache.borrow_mut() = result.clone();
          *stack_cached_page.borrow_mut() = Some((rsp, start));
          result
        }
        Err(e) => {
          static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
          if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::log!("[stack][diag] read failed ({}); model unchanged", e);
          }
          *end_pos = start + count;
          Vec::new()
        }
      };
      result
    };
    if let Some((scroll, handle)) = stack_model.handle_virtual(stack_total, loader, 3) {
      scroll.set_halign(gtk::Align::End);
      scroll.set_valign(gtk::Align::Fill);
      scroll.set_vexpand(true);
      scroll.set_hexpand(false);
      scroll.set_margin_top(2);
      scroll.set_margin_bottom(2);
      scroll.set_margin_end(2);
      scroll.set_visible(false);
      stack_vlist.container.add_overlay(&scroll);
      stack_vlist.connect_vadj_on_scroll(&scroll);
      stack_vlist.connect_wheel_to_adjustment(&scroll.adjustment(), aps.read().set.scroll_step);
      track_visibility(&handle, stack_vlist.scrolled.upcast_ref::<gtk::Widget>());
      *stack_vhandle.borrow_mut() = Some(handle);
      let _r = aps.read().reg_cache.read().clone();
      if _r.is_some() {
        stack_vhandle.borrow().as_ref().unwrap().jump_to_force(0);
      }
    }
  }

  {
    let margin = consts.margin;
    stack_lb.bind_model(Some(&stack_model), move |item| {
      let s = item.downcast_ref::<gtk::StringObject>().map(|o| o.string()).unwrap_or_default();
      let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 0);
      let lbl = gtk::Label::new(None);
      lbl.set_xalign(0.0);
      lbl.set_yalign(0.5);
      lbl.set_hexpand(true);
      lbl.set_margin_top(margin / 4);
      lbl.set_margin_bottom(margin / 4);
      lbl.set_margin_start(margin / 2);
      lbl.set_margin_end(margin / 2);
      lbl.add_css_class("dbg-mono");
      lbl.set_markup(&s);
      lbl.set_selectable(false);
      lbl.set_can_focus(false);
      box_.append(&lbl);
      box_.upcast::<gtk::Widget>()
    });
  }

  let stack_sel = ListSelection::attach(
    &stack_lb,
    &stack_model,
    ListSetup {
      mode: SelectMode::Multi,
      key_of: Rc::new(|_, item| stack_row_key(item)),
      keyboard: true,
      allow_select_all: false,
    },
    None,
  );
  steady_hover::attach(&stack_lb, &stack_model, "dbg-hover-row");

  hpaned.set_position(9999);
  hpaned.set_shrink_end_child(false);
  {
    let pane = hpaned.clone();
    let toggle = reg_toggle.clone();
    pane.connect_position_notify(move |p| {
      if toggle.is_active() && p.position() < p.max_position() {
        p.set_position(p.max_position());
      }
    });
  }
  left_vpaned.set_position(450);
  right_vpaned.set_position(450);
  right_vpaned.set_size_request(100, -1);

  // Process is attached on the worker thread via WorkerTask.
  // No immediate re-attach here — that would shift ptrace ownership
  // off the worker thread and cause ESRCH on subsequent ptrace calls.

  // ── Shared refresh fn ──
  /// `reload_views` gates the disasm/hex/stack reload path.  The caller sets it
  /// false only for a dead target; every live refresh retries the panes.  A
  /// failed read returns no rows, so the current rows stay untouched until a
  /// later refresh succeeds.
  fn seed_initial_nav(d: &Arc<RwLock<Accessor>>, pane: NavPane, addr: u64) {
    if addr == 0 || addr as usize == usize::MAX {
      return;
    }
    d.write().seed_nav(pane, addr, format!("{:#X}", addr));
  }

  fn refresh_all(d: &Arc<RwLock<Accessor>>, pid: i32, disasm_vhandle: &RefCell<Option<VirtualScrollHandle>>, reg_gp_lb: &gtk::ListBox, reg_gp_m: &Model, reg_gp_cache: &RefCell<Vec<String>>, reg_more_lb: &gtk::ListBox, reg_more_m: &Model, reg_more_cache: &RefCell<Vec<String>>, hex_vhandle: &RefCell<Option<VirtualScrollHandle>>, stack_vhandle: &RefCell<Option<VirtualScrollHandle>>, cols: &SyntaxColors, regs: &black_box::Registers, fpu: Option<&black_box::FpuState>, bitness: u32, has_avx: bool, has_avx512: bool,
    disasm_last_start: &RefCell<usize>, hex_cached_start: &RefCell<Option<usize>>, stack_cache: &RefCell<Vec<(u64, String, gtk::glib::Object)>>, stack_cached_page: &RefCell<Option<(u64, usize)>>, reload_views: bool) {
    if pid <= 0 {
      return;
    }
    if let Some(ref h) = *disasm_vhandle.borrow() {
      if h.model.len() == 0 {
        if regs.rip != 0 && h.jump_to_force(regs.rip as usize) {
          seed_initial_nav(d, NavPane::Disasm, regs.rip);
        }
      } else if reload_views {
        *disasm_last_start.borrow_mut() = usize::MAX;
        h.refresh();
      }
    }
    populate_registers(reg_gp_lb, reg_gp_cache, reg_gp_m, reg_more_lb, reg_more_cache, reg_more_m, cols, regs, fpu, bitness, has_avx, has_avx512);

    if let Some(ref h) = *hex_vhandle.borrow() {
      if h.model.len() == 0 {
        if regs.rip != 0 && h.jump_to_force((regs.rip as usize) / 16) {
          seed_initial_nav(d, NavPane::Hex, regs.rip & !0xF);
        }
      } else if reload_views {
        *hex_cached_start.borrow_mut() = None;
        h.refresh();
      }
    }

    if let Some(ref h) = *stack_vhandle.borrow() {
      if h.model.len() == 0 {
        h.jump_to_force(0);
      } else if reload_views {
        // Invalidate the stack page cache so the loader rebuilds rows instead
        // of serving the fast path — same treatment disasm/hex get above.
        stack_cache.borrow_mut().clear();
        *stack_cached_page.borrow_mut() = None;
        h.refresh();
      }
    }
  }

  /// Keep a handle's `visible` flag in step with whether its widget is on screen,
  /// so [`VirtualScrollHandle::refresh`] can stand down while nobody can see it.
  ///
  /// Deliberately no "catch up now" call: rows are not marked stale, so the next
  /// scheduled refresh reloads them once the view is back, which is at most one
  /// refresh period away and costs nothing while the view is still hidden.
  fn track_visibility(handle: &VirtualScrollHandle, widget: &gtk::Widget) {
    let flag = handle.visible.clone();
    flag.set(widget.is_mapped());
    let flag_unmap = flag.clone();
    widget.connect_map(move |_| flag.set(true));
    widget.connect_unmap(move |_| flag_unmap.set(false));
  }

  /// Blank a virtual-scroll view so it doesn't keep showing a stale target
  /// after the process detaches/dies. Called on PS_DEAD in refresh_cb.
  fn clear_view_handle(vh: &RefCell<Option<VirtualScrollHandle>>) {
    if let Some(ref h) = *vh.borrow() {
      if h.model.len() > 0 {
        let empty: Vec<gtk::glib::Object> = Vec::new();
        h.model.replace_all(&empty);
        *h.content_cache.write() = Vec::new();
        *h.win_start.write() = 0;
      }
    }
  }

  // ── Menu actions ──
  fn add_act<F>(grp: &gio::SimpleActionGroup, name: &str, f: F)
  where
    F: Fn() + 'static,
  {
    let a = gio::SimpleAction::new(name, None);
    let _ = a.connect_activate(move |_, _| f());
    grp.add_action(&a);
  }

  // ── Shared refresh callback ──
  let bp_model_slot: Rc<RefCell<Option<Model>>> = Default::default();
  {
    let orphan_rx = aps.read().orphan_wp.ch.1.clone();
    watchpoint::bridge_orphan_watchpoints(orphan_rx, dbg.clone(), aps.clone(), mwin.clone());
  }
  let refresh_cb: Rc<dyn Fn()> = {
    let aps = aps.clone();
    let d = dbg.clone();
    let disasm_vh = disasm_vhandle.clone();
    let reg_gp_lb = rw.gp_lb.clone();
    let reg_gp_m = rw.gp_model.clone();
    let reg_gp_c = rw.gp_cache.clone();
    let reg_more_lb = rw.more_lb.clone();
    let reg_more_m = rw.more_model.clone();
    let reg_more_c = rw.more_cache.clone();
    let hex_vh = hex_vhandle.clone();
    let stack_vh = stack_vhandle.clone();
    let cols_c = Rc::clone(&cols);
    let cur_addr = current_instr_addr.clone();
    let dis_lb = disasm_lb.clone();
    let dis_md = disasm_model.clone();
    let disasm_last_start_c = disasm_last_start.clone();
    let hex_cached_start_c = hex_cached_start.clone();
    let stack_cache_c = stack_cache.clone();
    let stack_cached_page_c = stack_cached_page.clone();
    let prev_colors: Rc<RefCell<Option<SyntaxColors>>> = Default::default();
    let prev_syntax: Rc<RefCell<Option<black_box::DisasmSyntax>>> = Default::default();
    let back_btn_r = back_btn.clone();
    let forward_btn_r = forward_btn.clone();
    let hex_back_btn_r = hex_back_btn.clone();
    let hex_forward_btn_r = hex_forward_btn.clone();
    Rc::new(move || {
      // Re-read syntax colors from settings so scheme changes appear live
      let fresh = aps.read().set.syntax_colors.clone();
      let colors_changed = prev_colors.borrow().as_ref() != Some(&fresh);
      *cols_c.borrow_mut() = fresh;
      if colors_changed {
        *prev_colors.borrow_mut() = Some(cols_c.borrow().clone());
        // Stack rows carry colour markup like every other pane; drop the page
        // cache so the loader rebuilds them with the new scheme (the dark-mode
        // palette on a light background was the invisible-text bug).
        stack_cache_c.borrow_mut().clear();
        *stack_cached_page_c.borrow_mut() = None;
      }

      // Re-read disassembly syntax so a live change (settings dropdown / config
      // import) re-decodes the disasm pane without a restart.  On change we
      // invalidate the disasm cache and force a re-render via the handle.
      // The backend comparison catches drift from an Accessor rebuild (attach /
      // detach / re-attach reset default_syntax to Gas), which the settings-only
      // prev_syntax comparison cannot detect.
      let fresh_syntax = aps.read().set.syntax;
      let backend_syntax = d.read().syntax();
      let syntax_changed = prev_syntax.borrow().as_ref() != Some(&fresh_syntax) || backend_syntax != fresh_syntax;
      if syntax_changed {
        crate::log!("[disasm] re-syncing syntax {:?}->{:?}", backend_syntax, fresh_syntax);
        *prev_syntax.borrow_mut() = Some(fresh_syntax);
        d.write().set_syntax(fresh_syntax);
        *disasm_last_start_c.borrow_mut() = usize::MAX;
        if let Some(ref h) = *disasm_vh.borrow() {
          h.refresh();
        }
      }

      // TEMP-DIAG: one-time dump of the refresh entry state to locate the
      // empty-views root cause.
      {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
          let status = aps.read().process_status.load(std::sync::atomic::Ordering::Relaxed);
          let regs_some = aps.read().reg_cache.read().is_some();
          let pid = d.read().pid();
          let handle_none = aps.read().dbg_handle.is_none();
          crate::log!("[refresh_cb][diag] first entry: process_status={} reg_cache_some={} d.pid()={:?} dbg_handle_none={}", status, regs_some, pid, handle_none);
        }
      }

      // One-shot: position views at entry point / main module after attach.
      let ep = aps.read().attach_entry_point.swap(usize::MAX, std::sync::atomic::Ordering::Relaxed);
      if ep != usize::MAX
        && let Some(ref h) = *disasm_vh.borrow()
        && h.jump_to_force(ep) {
        seed_initial_nav(&d, NavPane::Disasm, ep as u64);
      }
      let mm = aps.read().attach_main_module.swap(usize::MAX, std::sync::atomic::Ordering::Relaxed);
      if mm != usize::MAX
        && let Some(ref h) = *hex_vh.borrow()
        && h.jump_to_force(mm / 16) {
        seed_initial_nav(&d, NavPane::Hex, mm as u64);
      }

      let Some(regs) = aps.read().reg_cache.read().clone() else {
        // Process is dead — clear stale register display.
        if aps.read().process_status.load(std::sync::atomic::Ordering::Relaxed) == crate::PS_DEAD {
          disasm::clear_xref_refs();
          clear_view_handle(&disasm_vh);
          clear_view_handle(&hex_vh);
          clear_view_handle(&stack_vh);
          let old_gp = reg_gp_c.borrow().clone();
          if !old_gp.is_empty() {
            let old_s: Vec<(u64, String)> = old_gp.iter().enumerate().map(|(i, s)| (i as u64, s.clone())).collect();
            reg_gp_m.replace_diff(&old_s, &[]);
            reg_gp_c.borrow_mut().clear();
          }
          let old_more = reg_more_c.borrow().clone();
          if !old_more.is_empty() {
            let old_s: Vec<(u64, String)> = old_more.iter().enumerate().map(|(i, s)| (i as u64, s.clone())).collect();
            reg_more_m.replace_diff(&old_s, &[]);
            reg_more_c.borrow_mut().clear();
          }
        }
        return;
      };

      // Consume one-shot BP-hit address; jump disasm view and mark highlight.
      let rip = regs.rip;
      let bp_addr = aps.read().last_bp_hit_addr.swap(u64::MAX, std::sync::atomic::Ordering::Relaxed);
      if bp_addr != u64::MAX {
        d.write().push_nav(NavPane::Disasm, bp_addr, format!("BP {:#X}", bp_addr));
        *cur_addr.borrow_mut() = bp_addr;
        if let Some(ref h) = *disasm_vh.borrow() {
          h.jump_to_force(bp_addr as usize);
        }
      } else {
        // Consume one-shot exception address; jump all views to the fault site.
        let exc_addr = aps.read().last_exception_addr.swap(u64::MAX, std::sync::atomic::Ordering::Relaxed);
        if exc_addr != u64::MAX {
          d.write().push_nav(NavPane::Disasm, exc_addr, format!("EXC {:#X}", exc_addr));
          d.write().push_nav(NavPane::Hex, exc_addr, format!("EXC {:#X}", exc_addr));
          *cur_addr.borrow_mut() = exc_addr;
          if let Some(ref h) = *disasm_vh.borrow() {
            h.jump_to_force(exc_addr as usize);
          }
          if let Some(ref h) = *hex_vh.borrow() {
            h.jump_to_force(exc_addr as usize / 16);
          }
          if let Some(ref h) = *stack_vh.borrow() {
            h.jump_to_force(exc_addr as usize);
          }
        } else {
          *cur_addr.borrow_mut() = rip;
        }
      }

      let cpu = detect_cpu_features();
      let has_avx = cpu.avx;
      let has_avx512 = cpu.avx512f;
      let fpu = aps.read().fpu_cache.read().clone();

      // Don't acquire d.read() if process is already dead — the shared Accessor's
      // pid hasn't been synced yet, and holding the read lock would deadlock
      // detach's d.write() on the worker thread.
      if aps.read().process_status.load(std::sync::atomic::Ordering::Relaxed) == crate::PS_DEAD {
        disasm::clear_xref_refs();
        clear_view_handle(&disasm_vh);
        clear_view_handle(&hex_vh);
        clear_view_handle(&stack_vh);
        let old_gp = reg_gp_c.borrow().clone();
        if !old_gp.is_empty() {
          let old_s: Vec<(u64, String)> = old_gp.iter().enumerate().map(|(i, s)| (i as u64, s.clone())).collect();
          reg_gp_m.replace_diff(&old_s, &[]);
          reg_gp_c.borrow_mut().clear();
        }
        let old_more = reg_more_c.borrow().clone();
        if !old_more.is_empty() {
          let old_s: Vec<(u64, String)> = old_more.iter().enumerate().map(|(i, s)| (i as u64, s.clone())).collect();
          reg_more_m.replace_diff(&old_s, &[]);
          reg_more_c.borrow_mut().clear();
        }
        return;
      }

      // Lock-order rule: never acquire aps_c.read() while d.read() is held.
      // The worker's Detach phase-1 takes aps_c.write() then d.write(); a GTK
      // path that holds d.read() then takes aps_c.read() inverts that order and
      // deadlocks permanently when the process exits (the worker spins waiting
      // for d.write() while the GTK thread spins waiting for aps_c.read()).
      // The row loaders reachable from refresh_all() acquire aps_c.read() too,
      // so the shared Accessor guard must NEVER be held across that call —
      // snapshot everything we need inside one short-read block, drop the
      // guard, THEN refresh.
      let dead = aps.read().process_status.load(std::sync::atomic::Ordering::Relaxed) == crate::PS_DEAD;
      let (pid, bitness) = {
        let d = d.read();
        // Update nav button sensitivity based on history position inside the
        // same short-lived read guard.
        back_btn_r.set_sensitive(d.nav_can_back(NavPane::Disasm));
        forward_btn_r.set_sensitive(d.nav_can_forward(NavPane::Disasm));
        hex_back_btn_r.set_sensitive(d.nav_can_back(NavPane::Hex));
        hex_forward_btn_r.set_sensitive(d.nav_can_forward(NavPane::Hex));
        (d.pid().unwrap_or(0), d.bitness().unwrap_or(64))
      };
      let reload_views = !dead;
      refresh_all(&d, pid, &disasm_vh, &reg_gp_lb, &reg_gp_m, &reg_gp_c, &reg_more_lb, &reg_more_m, &reg_more_c, &hex_vh, &stack_vh, &cols_c.borrow(), &regs, fpu.as_ref(), bitness, has_avx, has_avx512,
        &disasm_last_start_c, &hex_cached_start_c, &stack_cache_c, &stack_cached_page_c, reload_views);

      // Force hex widget rebuild when colour scheme changed
      if colors_changed {
        if let Some(ref h) = *hex_vh.borrow() {
          h.model.signal_chg();
        }
      }

      // Sync the current-instruction highlight on the disassembly listbox.
      sync_disasm_current(&dis_lb, &dis_md, *cur_addr.borrow());
    })
  };

  // ── Auto-refresh (rate-honoring, paused-aware) ──
  {
    let aps_t = aps.clone();
    let refresh = refresh_cb.clone();
    let refresh_rx = aps.read().refresh.ch.1.clone();
    let bp_model_t = bp_model_slot.clone();
    let d_t = dbg.clone();
    let last_refresh: std::sync::Arc<std::sync::Mutex<std::time::Instant>> = std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1)));
    let last_status: std::sync::Arc<std::sync::atomic::AtomicU8> = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(1));
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
      let mut refresh_now = false;
      while refresh_rx.try_recv().is_ok() {
        refresh_now = true;
      }
      let status = aps_t.read().process_status.load(std::sync::atomic::Ordering::Relaxed);
      let prev = last_status.swap(status, std::sync::atomic::Ordering::Relaxed);
      if status == 1 && prev != 1 {
        refresh_now = true;
      } else if status != 1 && prev == 1 {
        refresh_now = true;
      }
      if refresh_now {
        refresh();
        if let Some(ref m) = *bp_model_t.borrow() {
          populate_model(m, &d_t, &aps_t);
        }
      }
      if status == 1 {
        let rate = aps_t.read().set.refresh_rate;
        if rate > 0 {
          let mut last = last_refresh.lock().unwrap();
          if last.elapsed() >= std::time::Duration::from_millis(rate) {
            *last = std::time::Instant::now();
            refresh();
          }
        }
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── Delayed auto-attach (polls every 2s) ──
  {
    let dbg_t = dbg.clone();
    let refresh_t = refresh_cb.clone();
    let disasm_vh_t = disasm_vhandle.clone();
    let hex_vh_t = hex_vhandle.clone();
    let stack_vh_t = stack_vhandle.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
      if dbg_t.read().pid().is_none() {
        if let Ok(regs) = dbg_t.read().registers() {
          if let Some(ref h) = *disasm_vh_t.borrow() {
            h.jump_to_force(regs.rip as usize);
          }
          if let Some(ref h) = *hex_vh_t.borrow() {
            h.jump_to_force((regs.rip as usize) / 16);
          }
          if let Some(ref h) = *stack_vh_t.borrow() {
            h.jump_to_force(0);
          }
        }
        refresh_t();
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  add_act(&act_grp, "run", {
    let aps_c = aps.clone();
    move || {
      if aps_c.read().dbg_handle.is_none() {
        return;
      }
      if aps_c.read().proc_busy.load(std::sync::atomic::Ordering::Relaxed) {
        return;
      }
      let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Resume);
    }
  });
  add_act(&act_grp, "pause", {
    let aps_c = aps.clone();
    move || {
      if aps_c.read().dbg_handle.is_none() {
        return;
      }
      if aps_c.read().proc_busy.load(std::sync::atomic::Ordering::Relaxed) {
        return;
      }
      let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Pause);
    }
  });
  add_act(&act_grp, "step_in", {
    let aps_c = aps.clone();
    let d = dbg.clone();
    move || {
      if aps_c.read().dbg_handle.is_none() {
        return;
      }
      let rip = d.read().current_address();
      d.write().push_nav(NavPane::Disasm, rip, format!("{:#X}", rip));
      let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::StepIn(None));
    }
  });
  add_act(&act_grp, "step_over", {
    let aps_c = aps.clone();
    let d = dbg.clone();
    move || {
      if aps_c.read().dbg_handle.is_none() {
        return;
      }
      let rip = d.read().current_address();
      d.write().push_nav(NavPane::Disasm, rip, format!("{:#X}", rip));
      let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::StepOver(None));
    }
  });
  add_act(&act_grp, "step_out", {
    let aps_c = aps.clone();
    let d = dbg.clone();
    move || {
      if aps_c.read().dbg_handle.is_none() {
        return;
      }
      let rip = d.read().current_address();
      d.write().push_nav(NavPane::Disasm, rip, format!("{:#X}", rip));
      let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::StepOut(None));
    }
  });
  add_act(&act_grp, "refresh", {
    let r = refresh_cb.clone();
    move || r()
  });
  add_act(&act_grp, "resolve-symbols", {
    let aps_c = aps.clone();
    let mwin_c = mwin.clone();
    move || {
      symbols::show_symbols_dialog(&aps_c, &mwin_c);
    }
  });

  // ── Toolbar button connections ──
  btn_status.connect_clicked({
    let a = act_grp.clone();
    let aps_c = aps.clone();
    move |_| {
      let action = match aps_c.read().process_status.load(std::sync::atomic::Ordering::Relaxed) {
        1 => "pause",
        _ => "run",
      };
      let _ = a.activate_action(action, None::<&gtk::glib::Variant>);
    }
  });
  stepi_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("step_in", None::<&gtk::glib::Variant>);
    }
  });
  stepo_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("step_over", None::<&gtk::glib::Variant>);
    }
  });
  step_out_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("step_out", None::<&gtk::glib::Variant>);
    }
  });
  back_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("nav-back", None::<&gtk::glib::Variant>);
    }
  });
  forward_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("nav-forward", None::<&gtk::glib::Variant>);
    }
  });
  hex_back_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("hex-nav-back", None::<&gtk::glib::Variant>);
    }
  });
  hex_forward_btn.connect_clicked({
    let a = act_grp.clone();
    move |_| {
      let _ = a.activate_action("hex-nav-forward", None::<&gtk::glib::Variant>);
    }
  });

  let bp_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));

  // ── Set BP action ──
  add_act(&act_grp, "set-bp", {
    let d = dbg.clone();
    let mw = mwin.clone();
    let bp_addr_c = bp_addr.clone();
    let aps = aps.clone();
    move || {
      let dialog_win = gtk::Window::builder()
        .title(&Strings::DbgMenuSetBP.get())
        .transient_for(&mw)
        .modal(true)
        .default_width(320)
        .resizable(false)
        .build();
      let hdr = crate::ui::gtk::widgets::app_header();
      dialog_win.set_titlebar(Some(&hdr));

      let vbox = gtk::Box::new(gtk::Orientation::Vertical, 8);
      vbox.set_margin_all(12);

      let entry = gtk::Entry::new();
      entry.set_placeholder_text(Some(&Strings::DbgPhBPAddr.get()));
      entry.set_width_chars(14);
      if let Some(a) = *bp_addr_c.borrow() {
        entry.set_text(&format!("{:#X}", a));
      }
      vbox.append(&entry);

      let bp_type_items = [Strings::DbgBPTypeSW.get(), Strings::DbgBPTypeHWEx.get(), Strings::DbgBPTypeHWWr.get(), Strings::DbgBPTypeHWRd.get()];
      let bp_type_refs: Vec<&str> = bp_type_items.iter().map(String::as_str).collect();
      let bp_type_dd = gtk::DropDown::from_strings(&bp_type_refs);
      bp_type_dd.set_selected(0);
      vbox.append(&bp_type_dd);

      let hw_size_items = [Strings::DbgBPHWSize1.get(), Strings::DbgBPHWSize2.get(), Strings::DbgBPHWSize4.get(), Strings::DbgBPHWSize8.get()];
      let hw_size_refs: Vec<&str> = hw_size_items.iter().map(String::as_str).collect();
      let hw_size_dd = gtk::DropDown::from_strings(&hw_size_refs);
      hw_size_dd.set_selected(2);
      vbox.append(&hw_size_dd);

      let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
      btn_box.set_halign(gtk::Align::End);
      let place_btn = gtk::Button::with_label(&Strings::DbgBtnPlace.get());
      place_btn.add_css_class("suggested-action");
      let cancel_btn = gtk::Button::with_label(&Strings::TraceBtnClose.get());
      btn_box.append(&place_btn);
      btn_box.append(&cancel_btn);
      vbox.append(&btn_box);

      dialog_win.set_child(Some(&vbox));

      {
        let d = d.clone();
        let t = bp_type_dd.clone();
        let mw = mw.clone();
        let aps_c = aps.clone();
        let dw = dialog_win.clone();
        place_btn.connect_clicked(move |_| {
          let a = match black_box::eval_maths::<usize>(&entry.text()) {
            Ok(a) => a as usize,
            Err(_) => return,
          };
          let size = match hw_size_dd.selected() {
            0 => 1u8,
            1 => 2u8,
            2 => 4u8,
            _ => 8u8,
          };
          let r = match t.selected() {
            0 => {
              if let Some(ref h) = aps_c.read().dbg_handle {
                h.place_bp(a).map_err(|e| e.to_string())
              } else {
                d.write().place_bp(a).map_err(|e| e.to_string())
              }
            }
            1 => {
              if let Some(ref h) = aps_c.read().dbg_handle {
                h.place_hw_bp(a, 1, black_box::HwCondition::Execute).map_err(|e| e.to_string())
              } else {
                d.write().place_hw_bp(a, 1, black_box::HwCondition::Execute).map_err(|e| e.to_string())
              }
            }
            2 => {
              if let Some(ref h) = aps_c.read().dbg_handle {
                h.place_hw_bp(a, size, black_box::HwCondition::Write).map_err(|e| e.to_string())
              } else {
                d.write().place_hw_bp(a, size, black_box::HwCondition::Write).map_err(|e| e.to_string())
              }
            }
            3 => {
              if let Some(ref h) = aps_c.read().dbg_handle {
                h.place_hw_bp(a, size, black_box::HwCondition::Read).map_err(|e| e.to_string())
              } else {
                d.write().place_hw_bp(a, size, black_box::HwCondition::Read).map_err(|e| e.to_string())
              }
            }
            _ => unreachable!()
          };
          if let Err(e) = r {
            crate::ui::gtk::notify::notify(&mw, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), e));
          } else if let Some(ref h) = aps_c.read().dbg_handle {
            if let Ok(bps) = h.breakpoints() {
              d.write().set_breakpoints(bps);
            }
          }
          dw.close();
        });
      }
      cancel_btn.connect_clicked({
        let dw = dialog_win.clone();
        move |_| dw.close()
      });
      dialog_win.present();
    }
  });

  // ── Breakpoints list action ──
  add_act(&act_grp, "bp-list", {
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_bp = aps.clone();
    let bp_model = bp_model_slot.clone();
    move || {
      show_breakpoints_window(&d, &mw, &aps_bp, &bp_model);
    }
  });

  // ── Strings action ──
  add_act(&act_grp, "strings", {
    let mw = mwin.clone();
    let aps_c = aps.clone();
    move || {
      let pid = aps_c.read().proc_info.as_ref().map(|p| p.id).filter(|&p| p > 0).unwrap_or(0);
      if pid == 0 {
        crate::ui::gtk::notify::notify(&mw, &aps_c, kutility::UIMessage::new(Strings::MsgTitleError.get(), Strings::MsgBodyNoProcSel.get()));
        return;
      }
      let cols = aps_c.read().set.syntax_colors.clone();
      super::dbg::strings::show_strings_window(pid, &cols, &mw, &aps_c);
    }
  });

  // ── Modules action ──
  add_act(&act_grp, "modules", {
    let aps_s = aps.clone();
    let mw_s = mwin.clone();
    move || {
      show_modules_window(&aps_s, &mw_s);
    }
  });

  add_act(&act_grp, "trace", {
    let aps_t = aps.clone();
    let mw_t = mwin.clone();
    let dbg_t = dbg.clone();
    let refresh_t = refresh_cb.clone();
    let dh_t = disasm_vhandle.clone();
    let hh_t = hex_vhandle.clone();
    move || {
      let current_rip = aps_t.read().reg_cache.read().as_ref().map(|r| r.rip);
      trace_session::launch_trace(trace_session::TraceLaunchContext {
        parent: mw_t.clone(),
        aps: aps_t.clone(),
        dbg: dbg_t.clone(),
        refresh: refresh_t.clone(),
        disasm_handle: dh_t.clone(),
        hex_handle: hh_t.clone(),
        initial_address: current_rip,
      });
    }
  });

  // ── Navigation back/forward actions ──
  add_act(&act_grp, "nav-back", {
    let d = dbg.clone();
    let dh = disasm_vhandle.clone();
    let back_btn = back_btn.clone();
    let forward_btn = forward_btn.clone();
    move || {
      let addr = d.write().nav_back(NavPane::Disasm);
      if let Some(addr) = addr {
        d.write().go_to_address(addr);
        if let Some(ref h) = *dh.borrow() { h.jump_to_force(addr as usize); }
      }
      let guard = d.read();
      back_btn.set_sensitive(guard.nav_can_back(NavPane::Disasm));
      forward_btn.set_sensitive(guard.nav_can_forward(NavPane::Disasm));
    }
  });
  add_act(&act_grp, "nav-forward", {
    let d = dbg.clone();
    let dh = disasm_vhandle.clone();
    let back_btn = back_btn.clone();
    let forward_btn = forward_btn.clone();
    move || {
      let addr = d.write().nav_forward(NavPane::Disasm);
      if let Some(addr) = addr {
        d.write().go_to_address(addr);
        if let Some(ref h) = *dh.borrow() { h.jump_to_force(addr as usize); }
      }
      let guard = d.read();
      back_btn.set_sensitive(guard.nav_can_back(NavPane::Disasm));
      forward_btn.set_sensitive(guard.nav_can_forward(NavPane::Disasm));
    }
  });
  add_act(&act_grp, "hex-nav-back", {
    let d = dbg.clone();
    let hh = hex_vhandle.clone();
    let back_btn = hex_back_btn.clone();
    let forward_btn = hex_forward_btn.clone();
    move || {
      let addr = d.write().nav_back(NavPane::Hex);
      if let Some(addr) = addr {
        if let Some(ref h) = *hh.borrow() { h.jump_to((addr / 16) as usize); }
      }
      let guard = d.read();
      back_btn.set_sensitive(guard.nav_can_back(NavPane::Hex));
      forward_btn.set_sensitive(guard.nav_can_forward(NavPane::Hex));
    }
  });
  add_act(&act_grp, "hex-nav-forward", {
    let d = dbg.clone();
    let hh = hex_vhandle.clone();
    let back_btn = hex_back_btn.clone();
    let forward_btn = hex_forward_btn.clone();
    move || {
      let addr = d.write().nav_forward(NavPane::Hex);
      if let Some(addr) = addr {
        if let Some(ref h) = *hh.borrow() { h.jump_to((addr / 16) as usize); }
      }
      let guard = d.read();
      back_btn.set_sensitive(guard.nav_can_back(NavPane::Hex));
      forward_btn.set_sensitive(guard.nav_can_forward(NavPane::Hex));
    }
  });

  // ── Edit History action ──
  add_act(&act_grp, "edits", {
    let d = dbg.clone();
    let mw = mwin.clone();
    let aps_c = aps.clone();
    move || {
      show_edit_history(&d, &aps_c, &mw);
    }
  });

  // ── Go to Address dialog ──
  let go_address_dialog = {
    let d = dbg.clone();
    let hex_vh = hex_vhandle.clone();
    let mw = mwin.clone();
    let hex_vt = hex_view_type.clone();
    let hlm = hex_line_map.clone();
    let aps_g = aps.clone();
    move || go_address_dialog(&d, &hex_vh, &mw, &hex_vt, &hlm, &aps_g)
  };

  // ── Go to Address dialog (disassembler) ──
  let go_address_dialog_disasm = {
    let d = dbg.clone();
    let disasm_vh = disasm_vhandle.clone();
    let mw = mwin.clone();
    let aps_g = aps.clone();
    move || go_address_dialog_disasm(&d, &disasm_vh, &mw, &aps_g)
  };

  // ── Context menu for disassembly ──
  {
    let disasm_context = {
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      Rc::new(move || {
        let selected: Vec<u64> = sel.borrow().first().map(|&(lo, _)| lo).into_iter().collect();
        context_values(selected, *addr_r.borrow()).first().copied()
      })
    };

    let copy_addr_action = gtk::gio::SimpleAction::new("copy-addr", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_addr_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::Address)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_bytes_action = gtk::gio::SimpleAction::new("copy-bytes", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_bytes_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::Bytes)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_opcode_action = gtk::gio::SimpleAction::new("copy-opcode", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_opcode_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::Opcode)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_addr_bytes_action = gtk::gio::SimpleAction::new("copy-addr-bytes", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_addr_bytes_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::AddressBytes)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_bytes_opcode_action = gtk::gio::SimpleAction::new("copy-bytes-opcode", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_bytes_opcode_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::BytesOpcode)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_line_action = gtk::gio::SimpleAction::new("copy-line", None);
    {
      let d = dbg.clone();
      let sel = disasm_selected_addrs.clone();
      let addr_r = right_click_disasm_addr.clone();
      let aps_c = aps.clone();
      copy_line_action.connect_activate(move |_, _| {
        let addr = match *addr_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let s = {
          let sel = sel.borrow();
          copy_selection_text(&aps_c, &d, &sel, addr, CopyField::Line)
        };
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let go_hex_action = gtk::gio::SimpleAction::new("go-hex", None);
    {
      let hex_vh = hex_vhandle.clone();
      let d = dbg.clone();
      let hlm = hex_line_map.clone();
      let hex_vt = hex_view_type.clone();
      let disasm_target = disasm_context.clone();
      go_hex_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        if let Some(d) = d.try_read() {
          let Ok(lines) = d.hex_dump(a, MAX_LOADED_ROWS * 16, HexFormat::Ascii, *hex_vt.borrow()) else { return };
          {
            let mut map = hlm.borrow_mut();
            map.clear();
            for line in &lines {
              map.insert(line.address, line.clone());
            }
          }
        }
        if let Some(ref h) = *hex_vh.borrow() {
          d.write().push_nav(NavPane::Hex, a, format!("{:#X}", a));
          h.jump_to((a / 16) as usize);
        }
      });
    }

    let go_addr_action = gtk::gio::SimpleAction::new("go-addr", None);
    let go_dialog_disasm = go_address_dialog_disasm.clone();
    go_addr_action.connect_activate(move |_, _| go_dialog_disasm());

    let follow_branch_action = gtk::gio::SimpleAction::new("follow-branch", None);
    follow_branch_action.set_enabled(false);
    {
      let d = dbg.clone();
      let dh = disasm_vhandle.clone();
      let hh = hex_vhandle.clone();
      let disasm_target = disasm_context.clone();
      follow_branch_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let instr = match d.read().disassemble(a, 1) {
          Ok(v) => v.into_iter().next(),
          Err(_) => return,
        };
        let instr = match instr {
          Some(i) => i,
          None => return,
        };
        if let Some(target) = instr.near_branch_target {
          d.write().push_nav(NavPane::Disasm, a, format!("→ {:#X}", target));
          d.write().push_nav(NavPane::Hex, a, format!("→ {:#X}", target));
          d.write().go_to_address(target);
          if let Some(ref h) = *dh.borrow() { h.jump_to_force(target as usize); }
          if let Some(ref h) = *hh.borrow() { h.jump_to((target / 16) as usize); }
        }
      });
    }

    let module_xref_action = gtk::gio::SimpleAction::new("module-xref", None);
    {
      let aps_c = aps.clone();
      let mwin_c = mwin.clone();
      module_xref_action.connect_activate(move |_, _| {
        crate::ui::gtk::wins::analyse::module_xref_window(&mwin_c, &aps_c);
      });
    }

    let instruction_xref_action = gtk::gio::SimpleAction::new("instruction-xref", None);
    {
      let aps_c = aps.clone();
      let mwin_c = mwin.clone();
      let disasm_target = disasm_context.clone();
      instruction_xref_action.connect_activate(move |_, _| {
        if let Some(addr) = disasm_target() {
          crate::ui::gtk::wins::analyse::instruction_xref_window(&mwin_c, &aps_c, Some(addr));
        }
      });
    }

    let xref_toggle_label = if disasm::xref_visible() { "Hide Xrefs" } else { "Show Xrefs" };
    let xref_toggle_item = gtk::gio::MenuItem::new(Some(xref_toggle_label), Some("disasm.toggle-xrefs"));
    let toggle_xref_action = gtk::gio::SimpleAction::new("toggle-xrefs", None);
    {
      let item = xref_toggle_item.clone();
      let action = toggle_xref_action.clone();
      disasm::set_xref_controls(Rc::new(move |visible, has_refs| {
        item.set_label(if visible { Some("Hide Xrefs") } else { Some("Show Xrefs") });
        action.set_enabled(has_refs);
      }));
      toggle_xref_action.connect_activate(move |_, _| {
        disasm::set_xref_visible(!disasm::xref_visible());
      });
      disasm::publish_xref_controls();
    }

    let set_bp_sw_action = gtk::gio::SimpleAction::new("set-bp-sw", None);
    {
      let aps_d = aps.clone();
      let disasm_target = disasm_context.clone();
      set_bp_sw_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let tsk_tx = aps_d.read().tsk.ch.0.clone();
        let _ = tsk_tx.send(crate::WorkerTask::PlaceBp(a as usize, None));
      });
    }

    let set_bp_hw_ex_action = gtk::gio::SimpleAction::new("set-bp-hw-ex", None);
    {
      let aps_d = aps.clone();
      let disasm_target = disasm_context.clone();
      set_bp_hw_ex_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let tsk_tx = aps_d.read().tsk.ch.0.clone();
        let _ = tsk_tx.send(crate::WorkerTask::PlaceHwBp(a as usize, 1, black_box::HwCondition::Execute, None));
      });
    }

    let set_bp_hw_wr_action = gtk::gio::SimpleAction::new("set-bp-hw-wr", None);
    {
      let aps_d = aps.clone();
      let disasm_target = disasm_context.clone();
      set_bp_hw_wr_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let tsk_tx = aps_d.read().tsk.ch.0.clone();
        let _ = tsk_tx.send(crate::WorkerTask::PlaceHwBp(a as usize, 4, black_box::HwCondition::Write, None));
      });
    }

    let set_bp_hw_rd_action = gtk::gio::SimpleAction::new("set-bp-hw-rd", None);
    {
      let aps_d = aps.clone();
      let disasm_target = disasm_context.clone();
      set_bp_hw_rd_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let tsk_tx = aps_d.read().tsk.ch.0.clone();
        let _ = tsk_tx.send(crate::WorkerTask::PlaceHwBp(a as usize, 4, black_box::HwCondition::Read, None));
      });
    }

    let set_wp_action = {
      let act = gtk::gio::SimpleAction::new("set-watchpoint", None);
      let aps_w = aps.clone();
      let mw_w = mwin.clone();
      let target = disasm_context.clone();
      act.connect_activate(move |_, _| {
        let a = match target() {
          Some(a) => a,
          None => return,
        };
        let spec = watchpoint::WatchpointSpec { address: a, size: 4, condition: black_box::HwCondition::Write };
        watchpoint::prompt(&mw_w, &aps_w, spec, None);
      });
      act
    };

    let resolve_addresses_action = gtk::gio::SimpleAction::new("resolve-addresses", None);
    {
      let aps_d = aps.clone();
      let d = dbg.clone();
      let mw = mwin.clone();
      let ra_target = right_click_disasm_addr.clone();
      resolve_addresses_action.connect_activate(move |_, _| {
        let a = match *ra_target.borrow() {
          Some(a) => a,
          None => return,
        };
        let d_t = d.clone();
        let aps_t = aps_d.clone();
        let mw_t = mw.clone();
        let aps_place = aps_d.clone();
        let mw_place = mw.clone();
        watchpoint::place_with(watchpoint::WatchpointSpec { address: a, size: 1, condition: black_box::HwCondition::Execute }, &aps_place, &mw_place, move |bp_id| {
          resolve_addresses::show_window(bp_id, a, &d_t, &aps_t, &mw_t);
        });
      });
    }

    let write_asm_action = gtk::gio::SimpleAction::new("write-asm", None);
    {
      let d = dbg.clone();
      let mw = mwin.clone();
      let aps_c = aps.clone();
      let disasm_target = disasm_context.clone();
      write_asm_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let initial = d.read().disassemble(a, 1).ok().and_then(|v| v.into_iter().next()).map(|i| i.formatted()).unwrap_or_default();
        write_asm_dialog(&d, a, &mw, &aps_c, &initial);
      });
    }

    let signature_action = gtk::gio::SimpleAction::new("signature", None);
    {
      let d = dbg.clone();
      let mw = mwin.clone();
      let disasm_target = disasm_context.clone();
      signature_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        show_signature_window(&d, &mw, a);
      });
    }


    let script_editor_action = gtk::gio::SimpleAction::new("script-editor", None);
    {
      let aps_c = aps.clone();
      let mw = mwin.clone();
      let disasm_target = disasm_context.clone();
      script_editor_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        // Always a new script, never a lookup. A disassembly address is a
        // place, not an entry, and several scripts can legitimately be
        // written about the same place: one per script, one per hook, one
        // left half finished. Matching on the address made the second one
        // impossible to write -- the first script to claim an address became
        // the script for it, and every later open of that address offered to
        // overwrite it.
        //
        // So the editor opens empty and the first Save asks what to call the
        // entry and adds a row. The address rides along because the debugger
        // does know it and the list wants it; nothing is matched on it.
        let route = crate::ui::gtk::script::editor::save_route(crate::ui::gtk::scroll::SaveTarget::NewEntry {
          name: crate::ui::gtk::strings::Strings::ScrSaveNameDefault.get(),
          address: Some(format!("{a:#X}")),
        });
        crate::ui::gtk::script::editor::long_script_editor(aps_c.clone(), &mw, None, Some(a), 0, route).present();
      });
    }

    let add_loc_action = gtk::gio::SimpleAction::new("add-loc", None);
    {
      let d = dbg.clone();
      let mw = mwin.clone();
      let aps_n = aps.clone();
      let disasm_target = disasm_context.clone();
      add_loc_action.connect_activate(move |_, _| {
        let a = match disasm_target() {
          Some(a) => a,
          None => return,
        };
        let instr = match d.read().disassemble(a, 1) {
          Ok(v) => v.into_iter().next(),
          Err(_) => None,
        };
        let addr_hex = format!("0x{:X}", a);
        let bytes_str = instr.as_ref().map(|i| i.bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let opcode_str = instr.as_ref().map(|i| i.tokens.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let actual_line = if opcode_str.is_empty() {
          bytes_str.clone()
        } else {
          format!("{}:{}", bytes_str, opcode_str)
        };

        let consts = crate::CONSTS.clone();
        let dialog_win = gtk::Window::builder()
          .title("Add to Saved Locations")
          .transient_for(&mw)
          .modal(true)
          .default_width(420)
          .default_height(160)
          .build();
        let hdr = crate::ui::gtk::widgets::app_header();
        dialog_win.set_titlebar(Some(&hdr));

        let grid = gtk::Grid::new();
        grid.set_row_spacing(consts.upad);
        grid.set_column_spacing(consts.upad);
        grid.set_margin_all(consts.margin);
        dialog_win.set_child(Some(&grid));

        let lbl = gtk::Label::new(Some("Description:"));
        lbl.set_xalign(0.0);
        grid.attach(&lbl, 0, 0, 1, 1);
        let desc_entry = gtk::Entry::new();
        desc_entry.set_hexpand(true);
        desc_entry.set_text(&addr_hex);
        grid.attach(&desc_entry, 1, 0, 1, 1);

        let lbl_addr = gtk::Label::new(Some("Address:"));
        lbl_addr.set_xalign(0.0);
        grid.attach(&lbl_addr, 0, 1, 1, 1);
        let addr_lbl = gtk::Label::new(Some(&addr_hex));
        addr_lbl.set_xalign(0.0);
        addr_lbl.add_css_class("dbg-mono");
        grid.attach(&addr_lbl, 1, 1, 1, 1);

        let lbl_op = gtk::Label::new(Some("Opcode:"));
        lbl_op.set_xalign(0.0);
        grid.attach(&lbl_op, 0, 2, 1, 1);
        let op_lbl = gtk::Label::new(Some(&opcode_str));
        op_lbl.set_xalign(0.0);
        op_lbl.set_selectable(true);
        op_lbl.add_css_class("dbg-mono");
        grid.attach(&op_lbl, 1, 2, 1, 1);

        let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
        btn_box.set_halign(gtk::Align::End);
        grid.attach(&btn_box, 0, 3, 2, 1);

        let cancel_btn = gtk::Button::with_label("Cancel");
        let win_c = dialog_win.clone();
        cancel_btn.connect_clicked(move |_| win_c.close());
        btn_box.append(&cancel_btn);

        let ok_btn = gtk::Button::with_label("Add");
        {
          let dialog_win_c = dialog_win.clone();
          let desc_entry_c = desc_entry.clone();
          let d_c = d.clone();
          let a_c = a;
          let addr_hex_c = addr_hex.clone();
          let actual_line_c = actual_line.clone();
          let mw_n = mw.clone();
          let aps_loc = aps_n.clone();
          ok_btn.connect_clicked(move |_| {
            let desc = desc_entry_c.text().to_string();
            let signature = {
              if let Some(ref i) = instr {
                let pid = d_c.read().pid();
                match pid {
                  Some(pid) => {
                    let proc = black_box::Process::Unix(pid);
                    match black_box::auto_signature(&proc, a_c, i.bytes.len()) {
                      Ok(sig) => black_box::format_signature(&sig, black_box::SigWildcard::Question),
                      Err(_) => String::new(),
                    }
                  }
                  None => String::new(),
                }
              } else {
                String::new()
              }
            };
            let entry = black_box::SavedLocation {
              description: desc,
              address_string: addr_hex_c.clone(),
              before: Vec::new(),
              actual: vec![actual_line_c.clone()],
              after: Vec::new(),
              version: 1,
              last_modified: crate::ui::gtk::scroll::now_ts(),
              signature,
            };
            crate::ui::gtk::scroll::SAVED_LOCATIONS.lock().unwrap().push(entry);
            crate::ui::gtk::notify::notify(&mw_n, &aps_loc, kutility::UIMessage::new("Saved Locations", format!("Added {} to Saved Locations", addr_hex_c)));
            dialog_win_c.close();
          });
        }
        btn_box.append(&ok_btn);

        dialog_win.present();
      });
    }

    let trace_action = gtk::gio::SimpleAction::new("trace", None);
    {
      let d = dbg.clone();
      let mw = mwin.clone();
      let aps_c = aps.clone();
      let disasm_target = disasm_context.clone();
      let refresh_t = refresh_cb.clone();
      let dh_r = disasm_vhandle.clone();
      let hh_r = hex_vhandle.clone();
      trace_action.connect_activate(move |_, _| {
        let Some(addr) = disasm_target() else { return; };
        trace_session::launch_trace(trace_session::TraceLaunchContext {
          parent: mw.clone(),
          aps: aps_c.clone(),
          dbg: d.clone(),
          refresh: refresh_t.clone(),
          disasm_handle: dh_r.clone(),
          hex_handle: hh_r.clone(),
          initial_address: Some(addr),
        });
      });
    }

    let action_group = gtk::gio::SimpleActionGroup::new();
    action_group.add_action(&copy_addr_action);
    action_group.add_action(&copy_bytes_action);
    action_group.add_action(&copy_opcode_action);
    action_group.add_action(&copy_addr_bytes_action);
    action_group.add_action(&copy_bytes_opcode_action);
    action_group.add_action(&copy_line_action);
    action_group.add_action(&go_hex_action);
    action_group.add_action(&go_addr_action);
    action_group.add_action(&follow_branch_action);
    action_group.add_action(&module_xref_action);
    action_group.add_action(&instruction_xref_action);
    action_group.add_action(&toggle_xref_action);
    action_group.add_action(&set_bp_sw_action);
    action_group.add_action(&set_bp_hw_ex_action);
    action_group.add_action(&set_bp_hw_wr_action);
    action_group.add_action(&set_bp_hw_rd_action);
    action_group.add_action(&set_wp_action);
    action_group.add_action(&resolve_addresses_action);
    action_group.add_action(&write_asm_action);
    action_group.add_action(&signature_action);
    action_group.add_action(&script_editor_action);
    action_group.add_action(&add_loc_action);
    action_group.add_action(&trace_action);
    disasm_vlist.container.insert_action_group("disasm", Some(&action_group));

    let menu_model = gtk::gio::Menu::new();
    let copy_s = gtk::gio::Menu::new();
    copy_s.append(Some(&Strings::DbgCtxCopyAddress.get()), Some("disasm.copy-addr"));
    copy_s.append(Some(&Strings::DbgCtxCopyBytes.get()), Some("disasm.copy-bytes"));
    copy_s.append(Some(&Strings::DbgCtxCopyOpcode.get()), Some("disasm.copy-opcode"));
    copy_s.append(Some(&Strings::DbgCtxCopyAddrBytes.get()), Some("disasm.copy-addr-bytes"));
    copy_s.append(Some(&Strings::DbgCtxCopyBytesOpcode.get()), Some("disasm.copy-bytes-opcode"));
    copy_s.append(Some(&Strings::DbgCtxCopyLine.get()), Some("disasm.copy-line"));
    menu_model.append_submenu(Some(&Strings::DbgCtxCopy.get()), &copy_s);
    let nav_s = gtk::gio::Menu::new();
    nav_s.append(Some(&Strings::DbgCtxFollowBranch.get()), Some("disasm.follow-branch"));
    nav_s.append(Some(&Strings::DbgCtxGoToHex.get()), Some("disasm.go-hex"));
    nav_s.append(Some(&Strings::DbgCtxGoToAddr.get()), Some("disasm.go-addr"));
    let xref_s = gtk::gio::Menu::new();
    xref_s.append(Some("Module Xref"), Some("disasm.module-xref"));
    xref_s.append(Some("Instruction Xref"), Some("disasm.instruction-xref"));
    xref_s.append_item(&xref_toggle_item);
    nav_s.append_submenu(Some("Xref"), &xref_s);
    menu_model.append_section(Some(&Strings::DbgCtxNavigate.get()), &nav_s);
    let act_s = gtk::gio::Menu::new();
    let bp_sub = gtk::gio::Menu::new();
    bp_sub.append(Some(&Strings::DbgBPTypeSW.get()), Some("disasm.set-bp-sw"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWEx.get()), Some("disasm.set-bp-hw-ex"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWWr.get()), Some("disasm.set-bp-hw-wr"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWRd.get()), Some("disasm.set-bp-hw-rd"));
    act_s.append_submenu(Some(&Strings::DbgCtxSetBreakpoint.get()), &bp_sub);
    act_s.append(Some(&Strings::DbgCtxSetWatchpoint.get()), Some("disasm.set-watchpoint"));
    act_s.append(Some(&Strings::DbgCtxResolveAddresses.get()), Some("disasm.resolve-addresses"));
    act_s.append(Some(&Strings::DbgCtxWriteAsm.get()), Some("disasm.write-asm"));
    act_s.append(Some("Signature"), Some("disasm.signature"));
    act_s.append(Some("Script Editor"), Some("disasm.script-editor"));
    act_s.append(Some("Add to Saved Locations"), Some("disasm.add-loc"));
    act_s.append(Some(&Strings::DbgBtnTrace.get()), Some("disasm.trace"));
    menu_model.append_section(Some(&Strings::DbgCtxActions.get()), &act_s);

    let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
    popover.set_parent(&disasm_vlist.container);

    let gesture = gtk::GestureClick::new();
    gesture.set_button(3);
    let addr_rc = right_click_disasm_addr.clone();
    let container_pop = disasm_vlist.container.clone();
    let dm = disasm_model.clone();
    let follow_branch_gate = follow_branch_action.clone();
    let resolve_gate = resolve_addresses_action.clone();
    let disasm_target_gate = disasm_context.clone();
    let d_gate = dbg.clone();
    gesture.connect_pressed(move |gesture, _, gx, gy| {
      follow_branch_gate.set_enabled(false);
      resolve_gate.set_enabled(false);
      let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return,
      };
      let row = match lb.row_at_y(gy as i32) {
        Some(r) => r,
        None => return,
      };
      let addr = dm.item(row.index() as u32)
          .and_then(|item| item.downcast::<DisasmRowObject>().ok())
          .map(|o| o.address())
          .unwrap_or(0);
      *addr_rc.borrow_mut() = Some(addr);
      disasm::reload_disasm();
      let decoded = disasm_target_gate()
        .and_then(|a| d_gate.read().disassemble(a, 1).ok())
        .and_then(|v| v.into_iter().next());
      let is_branch = decoded.as_ref().and_then(|i| i.near_branch_target).is_some();
      let ra_count = resolve_addresses::memory_operand_count(&d_gate, addr);
      crate::log!("[resolve-addresses] target={:#X} mem_refs={}", addr, ra_count);
      follow_branch_gate.set_enabled(is_branch);
      resolve_gate.set_enabled(ra_count > 0);
      if let Some(p) = lb.compute_point(&container_pop, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
      }
      popover.popup();
    });
    disasm_lb.add_controller(gesture);
  }

  // ── Disasm keyboard shortcuts ──
  {
    let go_dialog = go_address_dialog_disasm.clone();
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.connect_key_pressed(move |_, keyval, _code, state| {
      if keyval == gtk::gdk::Key::g && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        go_dialog();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    disasm_lb.add_controller(key_ctrl);
  }

  // ── Context menu for hex ──
  {
    let right_click_hex_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let right_click_hex_bp_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let right_click_hex_cell_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let right_click_hex_cell_key: Rc<RefCell<Option<CellKey>>> = Rc::new(RefCell::new(None));
    let hex_context = {
      let sel = selected_cells.clone();
      let hvt = hex_view_type.clone();
      let addr_r = right_click_hex_addr.clone();
      Rc::new(move || {
        let sz = hvt.borrow().size().max(1);
        let mut keys: Vec<CellKey> = sel.borrow().iter().copied().collect();
        keys.sort();
        let selected: Vec<u64> = keys.into_iter().map(|(a, ci)| a + (ci * sz) as u64).collect();
        context_values(selected, *addr_r.borrow()).first().copied()
      })
    };

    let copy_addr_action = gtk::gio::SimpleAction::new("copy-addr", None);
    {
      let hex_target = hex_context.clone();
      copy_addr_action.connect_activate(move |_, _| {
        let addr = match hex_target() {
          Some(a) => a,
          None => return,
        };
        let s = format!("{:#X}", addr);
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_bytes_action = gtk::gio::SimpleAction::new("copy-bytes", None);
    {
      let hlm = hex_line_map.clone();
      let hex_target = hex_context.clone();
      copy_bytes_action.connect_activate(move |_, _| {
        let addr = match hex_target() {
          Some(a) => a,
          None => return,
        };
        let s = hlm.borrow().get(&addr).map(|line| line.cells.iter().map(|c| format!("{:02X}", c.byte)).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_sel_action = gtk::gio::SimpleAction::new("copy-sel", None);
    {
      let sel_cells = selected_cells.clone();
      let cells_g = hex_cells.clone();
      let key_r = right_click_hex_cell_key.clone();
      copy_sel_action.connect_activate(move |_, _| {
        let mut sorted: Vec<CellKey> = sel_cells.borrow().iter().copied().collect();
        sorted.sort();
        let keys = context_values(sorted, *key_r.borrow());
        let s = cells_g.values_for(&keys).join(" ");
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let copy_line_action = gtk::gio::SimpleAction::new("copy-line", None);
    {
      let hlm = hex_line_map.clone();
      let hm = hex_mode.clone();
      let hvt = hex_view_type.clone();
      let hex_target = hex_context.clone();
      copy_line_action.connect_activate(move |_, _| {
        let addr = match hex_target() {
          Some(a) => a,
          None => return,
        };
        let hlm = hlm.borrow();
        let mode = *hm.borrow();
        let vt = *hvt.borrow();
        let s = hlm
          .get(&addr)
          .map(|line| {
            let body = if mode == 0 {
              let sz = vt.size().max(1);
              let hex_part: String = line.cells.chunks(sz).map(|chunk| chunk.iter().map(|c| format!("{:02X}", c.byte)).collect::<String>()).collect::<Vec<_>>().join(" ");
              let asc_part: String = line.text.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '.' }).collect();
              format!("{}  |{}|", hex_part, asc_part)
            } else {
              let vals: Vec<String> = line.values.iter().map(|v| shorten_display_val(v, vt)).collect();
              let asc_part: String = line.text.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '.' }).collect();
              format!("{}  |{}|", vals.join("  "), asc_part)
            };
            format!("{:#X}  {}", addr, body)
          })
          .unwrap_or_default();
        kutility::gtk::GTKutility::copy_text(&s);
      });
    }

    let go_disasm_action = gtk::gio::SimpleAction::new("go-disasm", None);
    {
      let disasm_vh = disasm_vhandle.clone();
      let hex_target = hex_context.clone();
      let d = dbg.clone();
      go_disasm_action.connect_activate(move |_, _| {
        let a = match hex_target() {
          Some(a) => a,
          None => return,
        };
        d.write().push_nav(NavPane::Disasm, a, format!("{:#X}", a));
        if let Some(ref h) = *disasm_vh.borrow() {
          h.jump_to_force(a as usize);
        }
      });
    }

    let go_rip_action = gtk::gio::SimpleAction::new("go-rip", None);
    {
      let hex_vh = hex_vhandle.clone();
      let d = dbg.clone();
      let ref_aps = aps.clone();
      go_rip_action.connect_activate(move |_, _| {
        if let Some(ref r) = *ref_aps.read().reg_cache.read() {
          if let Some(ref h) = *hex_vh.borrow() {
            d.write().push_nav(NavPane::Hex, r.rip, format!("{:#X}", r.rip));
            h.jump_to_force((r.rip / 16) as usize);
          }
        }
      });
    }

    let go_addr_action = gtk::gio::SimpleAction::new("go-addr", None);
    let go_dialog_h = go_address_dialog.clone();
    go_addr_action.connect_activate(move |_, _| go_dialog_h());

    let write_action = gtk::gio::SimpleAction::new("write", None);
    {
      let hex_target = hex_context.clone();
      let write = hex_write.clone();
      write_action.connect_activate(move |_, _| {
        if let Some(a) = hex_target() {
          write(a);
        }
      });
    }

    // Compare Structure
    let compare_struct_action = gtk::gio::SimpleAction::new("compare-struct", None);
    {
      let aps_c = aps.clone();
      let mw_c = mwin.clone();
      let hex_target = hex_context.clone();
      compare_struct_action.connect_activate(move |_, _| {
        let a = match hex_target() {
          Some(a) => a,
          None => return,
        };
        crate::ui::gtk::wins::struct_compare::open_struct_compare(&aps_c, vec![a], "Hex Dump", &mw_c);
      });
    }

    let aps_h = aps.clone();
    let tsk_h = aps_h.read().tsk.ch.0.clone();
    let msg_h = aps_h.read().msg.ch.0.clone();
    let bp_addr_r = right_click_hex_bp_addr.clone();
    let hvt = hex_view_type.clone();

    let set_bp_sw_action = gtk::gio::SimpleAction::new("set-bp-sw", None);
    {
      let tsk_tx = tsk_h.clone();
      let bp_r = bp_addr_r.clone();
      set_bp_sw_action.connect_activate(move |_, _| {
        let a = match *bp_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let _ = tsk_tx.send(crate::WorkerTask::PlaceBp(a as usize, None));
      });
    }

    let make_hw_bp_action = |name: &str, cond: black_box::HwCondition| {
      let act = gtk::gio::SimpleAction::new(name, None);
      let tsk_tx = tsk_h.clone();
      let msg_tx = msg_h.clone();
      let bp_r = bp_addr_r.clone();
      let hvt_c = hvt.clone();
      act.connect_activate(move |_, _| {
        let a = match *bp_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let bp_size = if cond == black_box::HwCondition::Execute { 1 } else { hvt_c.borrow().size() };
        if bp_size > 8 {
          let _ = msg_tx.send(kutility::UIMessage::new(Strings::MsgTitleError.get(), format!("Hardware breakpoint size too large: {} bytes (max 8)", bp_size)));
          return;
        }
        let _ = tsk_tx.send(crate::WorkerTask::PlaceHwBp(a as usize, bp_size as u8, cond, None));
      });
      act
    };
    let set_bp_hw_ex_action = make_hw_bp_action("set-bp-hw-ex", black_box::HwCondition::Execute);
    let set_bp_hw_wr_action = make_hw_bp_action("set-bp-hw-wr", black_box::HwCondition::Write);
    let set_bp_hw_rd_action = make_hw_bp_action("set-bp-hw-rd", black_box::HwCondition::Read);

    let aps_h = aps.clone();
    let d = dbg.clone();
    let mw = mwin.clone();

    let set_wp_action = {
      let act = gtk::gio::SimpleAction::new("set-watchpoint", None);
      let bp_r = bp_addr_r.clone();
      let hvt_c = hvt.clone();
      let aps_w = aps_h.clone();
      let mw_w = mw.clone();
      act.connect_activate(move |_, _| {
        let a = match *bp_r.borrow() {
          Some(a) => a,
          None => return,
        };
        let selected_size = hvt_c.borrow().size();
        let size = if matches!(selected_size, 1 | 2 | 4 | 8) { selected_size as u8 } else { 4 };
        let spec = watchpoint::WatchpointSpec { address: a, size, condition: black_box::HwCondition::Write };
        watchpoint::prompt(&mw_w, &aps_w, spec, None);
      });
      act
    };

    let action_group = gtk::gio::SimpleActionGroup::new();
    action_group.add_action(&copy_addr_action);
    action_group.add_action(&copy_bytes_action);
    action_group.add_action(&copy_sel_action);
    action_group.add_action(&copy_line_action);
    action_group.add_action(&go_disasm_action);
    action_group.add_action(&go_rip_action);
    action_group.add_action(&go_addr_action);
    action_group.add_action(&set_bp_sw_action);
    action_group.add_action(&set_bp_hw_ex_action);
    action_group.add_action(&set_bp_hw_wr_action);
    action_group.add_action(&set_bp_hw_rd_action);
    action_group.add_action(&set_wp_action);
    action_group.add_action(&write_action);
    action_group.add_action(&compare_struct_action);
    hex_vlist.container.insert_action_group("hex", Some(&action_group));

    let menu_model = gtk::gio::Menu::new();
    let copy_s = gtk::gio::Menu::new();
    copy_s.append(Some(&Strings::DbgCtxCopyAddress.get()), Some("hex.copy-addr"));
    copy_s.append(Some(&Strings::DbgCtxCopyBytes.get()), Some("hex.copy-bytes"));
    copy_s.append(Some(&Strings::DbgCtxCopySelection.get()), Some("hex.copy-sel"));
    copy_s.append(Some(&Strings::DbgCtxCopyLine.get()), Some("hex.copy-line"));
    menu_model.append_submenu(Some(&Strings::DbgCtxCopy.get()), &copy_s);
    let nav_s = gtk::gio::Menu::new();
    nav_s.append(Some(&Strings::DbgCtxGoToDisasm.get()), Some("hex.go-disasm"));
    nav_s.append(Some(&Strings::DbgCtxGoToRIP.get()), Some("hex.go-rip"));
    nav_s.append(Some(&Strings::DbgCtxGoToAddr.get()), Some("hex.go-addr"));
    menu_model.append_section(Some(&Strings::DbgCtxNavigate.get()), &nav_s);
    let act_s = gtk::gio::Menu::new();
    let bp_sub = gtk::gio::Menu::new();
    bp_sub.append(Some(&Strings::DbgBPTypeSW.get()), Some("hex.set-bp-sw"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWEx.get()), Some("hex.set-bp-hw-ex"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWWr.get()), Some("hex.set-bp-hw-wr"));
    bp_sub.append(Some(&Strings::DbgBPTypeHWRd.get()), Some("hex.set-bp-hw-rd"));
    act_s.append_submenu(Some(&Strings::DbgCtxSetBreakpoint.get()), &bp_sub);
    act_s.append(Some(&Strings::DbgCtxSetWatchpoint.get()), Some("hex.set-watchpoint"));
    act_s.append(Some(&Strings::DbgBtnWrite.get()), Some("hex.write"));
    act_s.append(Some("Compare Structure"), Some("hex.compare-struct"));
    menu_model.append_section(Some(&Strings::DbgCtxActions.get()), &act_s);

    let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
    popover.set_parent(&hex_vlist.container);

    let gesture = gtk::GestureClick::new();
    gesture.set_button(3);
    let addr_rc = right_click_hex_addr.clone();
    let bp_addr_rc = right_click_hex_bp_addr.clone();
    let cell_addr_rc = right_click_hex_cell_addr.clone();
    let cell_key_rc = right_click_hex_cell_key.clone();
    let container_pop = hex_vlist.container.clone();
    let hvt_g = hex_view_type.clone();
    let sel_cells_g = selected_cells.clone();
    let cells_g = hex_cells.clone();
    gesture.connect_pressed(move |gesture, _, gx, gy| {
      let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return,
      };
      let row = lb.row_at_y(gy as i32);
      let addr = row.as_ref().and_then(|r| addr_from_widget(r.child())).unwrap_or(0);
      if addr == 0 {
        return;
      }
      *addr_rc.borrow_mut() = Some(addr);
      let sz = hvt_g.borrow().size();
      let cell = cell_at_xy(&cells_g, &lb, gx, gy);
      *cell_key_rc.borrow_mut() = cell;
      let cell_addr = cell.map(|(a, ci)| a + (ci * sz) as u64).unwrap_or(addr);
      *cell_addr_rc.borrow_mut() = Some(cell_addr);
      let bp_addr = {
        let cells = sel_cells_g.borrow();
        cells.iter().filter_map(|&(a, ci)| if a == addr { Some(addr + (ci * sz) as u64) } else { None }).min().unwrap_or(cell_addr)
      };
      *bp_addr_rc.borrow_mut() = Some(bp_addr);
      if let Some(p) = lb.compute_point(&container_pop, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
      }
      popover.popup();
    });
    hex_lb.add_controller(gesture);
  }

  // ── Hex dump keyboard shortcut: Ctrl+G → Go to Address ──
  {
    let go_dialog = go_address_dialog.clone();
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.connect_key_pressed(move |_, keyval, _code, state| {
      if keyval == gtk::gdk::Key::g && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        go_dialog();
        gtk::glib::Propagation::Stop
      } else {
        gtk::glib::Propagation::Proceed
      }
    });
    hex_lb.add_controller(key_ctrl);
  }

  let right_click_addr: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
  let right_click_val: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));

  // ── Context menu for stack ──
  {
    // Copy Selection
    let copy_selection_action = gtk::gio::SimpleAction::new("copy-selection", None);
    {
      let sel = stack_sel.clone();
      let model = stack_model.clone();
      let addr_r = right_click_addr.clone();
      copy_selection_action.connect_activate(move |_, _| {
        let keys: std::collections::HashSet<u64> = context_values(sel.selected_keys(), *addr_r.borrow()).into_iter().collect();
        let mut lines: Vec<String> = Vec::new();
        for i in 0..model.len() {
          if let Some(item) = model.item(i as u32) {
            if let Some(addr) = stack_row_key(&item) {
              if keys.contains(&addr) {
                if let Some(s) = item.downcast_ref::<gtk::StringObject>() {
                  lines.push(strip_markup(&s.string()));
                }
              }
            }
          }
        }
        if !lines.is_empty() {
          kutility::gtk::GTKutility::copy_text(&lines.join("\n"));
        }
      });
    }

    // Follow in Hex
    let follow_hex_action = gtk::gio::SimpleAction::new("follow-hex", None);
    {
      let hex_vh = hex_vhandle.clone();
      let hex_vt = hex_view_type.clone();
      let d = dbg.clone();
      let hlm = hex_line_map.clone();
      let model = stack_model.clone();
      let val_r = right_click_val.clone();
      let sel = stack_sel.clone();
      follow_hex_action.connect_activate(move |_, _| {
        let keys: std::collections::HashSet<u64> = sel.selected_keys().into_iter().collect();
        let selected_val = (0..model.len()).find_map(|i| {
          let item = model.item(i as u32)?;
          let addr = stack_row_key(&item)?;
          if !keys.contains(&addr) {
            return None;
          }
          let s = item.downcast_ref::<gtk::StringObject>()?;
          strip_markup(&s.string()).split_whitespace().nth(1).and_then(|v| u64::from_str_radix(v, 16).ok())
        });
        let v = match context_values(selected_val.into_iter().collect::<Vec<_>>(), *val_r.borrow()).first().copied() {
          Some(v) => v,
          None => return,
        };
        if let Some(d) = d.try_read() {
          let Ok(lines) = d.hex_dump(v, MAX_LOADED_ROWS * 16, HexFormat::Ascii, *hex_vt.borrow()) else { return };
          {
            let mut map = hlm.borrow_mut();
            map.clear();
            for line in &lines {
              map.insert(line.address, line.clone());
            }
          }
        }
        if let Some(ref h) = *hex_vh.borrow() {
          d.write().push_nav(NavPane::Hex, v, format!("{:#X}", v));
          h.jump_to((v / 16) as usize);
        }
      });
    }

    // Write
    let write_action = gtk::gio::SimpleAction::new("write", None);
    {
      let d = dbg.clone();
      let mw = mwin.clone();
      let aps_c = aps.clone();
      let addr_r = right_click_addr.clone();
      let sel = stack_sel.clone();
      write_action.connect_activate(move |_, _| {
        let a = match context_values(sel.selected_keys(), *addr_r.borrow()).first().copied() {
          Some(a) => a,
          None => return,
        };
        // Default to a pointer-sized unsigned integer write matching the bitness.
        let bitness = d.read().bitness().unwrap_or(64);
        let size_idx = if bitness == 32 { 2 } else { 3 };
        write_value_dialog(&d, a, &mw, &aps_c, 1, size_idx, false);
      });
    }

    let action_group = gtk::gio::SimpleActionGroup::new();
    action_group.add_action(&copy_selection_action);
    action_group.add_action(&follow_hex_action);
    action_group.add_action(&write_action);
    stack_vlist.container.insert_action_group("stack", Some(&action_group));

    let menu_model = gtk::gio::Menu::new();
    menu_model.append(Some(&Strings::DbgCtxCopySelection.get()), Some("stack.copy-selection"));
    menu_model.append(Some(&Strings::DbgCtxFollowInHex.get()), Some("stack.follow-hex"));
    menu_model.append(Some(&Strings::DbgBtnWrite.get()), Some("stack.write"));

    let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
    popover.set_parent(&stack_vlist.container);

    let gesture = gtk::GestureClick::new();
    gesture.set_button(3);
    let addr_rc = right_click_addr.clone();
    let val_rc = right_click_val.clone();
    let container_pop = stack_vlist.container.clone();
    gesture.connect_pressed(move |gesture, _, gx, gy| {
      let lb = match gesture.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return,
      };
      let row = lb.row_at_y(gy as i32);
      let text = row.as_ref().map(|r| find_row_text(r)).unwrap_or_default();
      if text.is_empty() {
        return;
      }
      let addr = addr_from_row(&text).unwrap_or(0);
      let val = text.split_whitespace().nth(1).and_then(|v| u64::from_str_radix(v, 16).ok()).unwrap_or(0);
      *addr_rc.borrow_mut() = Some(addr);
      *val_rc.borrow_mut() = Some(val);
      if let Some(p) = lb.compute_point(&container_pop, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
      }
      popover.popup();
    });
    stack_lb.add_controller(gesture);
  }

  // ── Keyboard shortcuts ──
  let key_ctrl = gtk::EventControllerKey::new();
  key_ctrl.connect_key_pressed({
    let act_grp = act_grp.clone();
    move |_, keyval, _, _| match keyval {
      gtk::gdk::Key::F5 => {
        let _ = act_grp.activate_action("run", None::<&gtk::glib::Variant>);
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::F6 => {
        let _ = act_grp.activate_action("step_in", None::<&gtk::glib::Variant>);
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::F7 => {
        let _ = act_grp.activate_action("step_over", None::<&gtk::glib::Variant>);
        gtk::glib::Propagation::Stop
      }
      gtk::gdk::Key::F8 => {
        let _ = act_grp.activate_action("refresh", None::<&gtk::glib::Variant>);
        gtk::glib::Propagation::Stop
      }
      _ => gtk::glib::Propagation::Proceed,
    }
  });
  root.add_controller(key_ctrl);

  // ── Disassembler copy keyboard shortcuts ──
  {
    let d_c = dbg.clone();
    let cols_c = Rc::clone(&cols);
    let aps_c = aps.clone();
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.connect_key_pressed(move |ctrl, keyval, _, state| {
      if (keyval != gtk::gdk::Key::c && keyval != gtk::gdk::Key::C) || !state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        return gtk::glib::Propagation::Proceed;
      }
      let lb = match ctrl.widget().and_then(|w| w.downcast::<gtk::ListBox>().ok()) {
        Some(lb) => lb,
        None => return gtk::glib::Propagation::Proceed,
      };
      let row = lb.selected_row();
      let text = row.as_ref().map(|r| find_row_text(r)).unwrap_or_default();
      let addr = addr_from_row(&text).unwrap_or(0);
      if addr == 0 {
        return gtk::glib::Propagation::Proceed;
      }
      let display = {
        let guard = aps_c.read();
        black_box::DisasmDisplay {
          mode: guard.set.addr_display,
          fallback: guard.set.addr_display_fallback,
          modules: guard.proc_info.as_ref()
            .and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok())
            .map(|ms| black_box::ModuleInfo::display_triples(&ms))
            .unwrap_or_default(),
          symbols: guard.script_host.read().as_ref()
            .map(|h| crate::ui::gtk::dbg::disasm::symbol_lists(h).0)
            .unwrap_or_default(),
          anchor_symbols: guard.script_host.read().as_ref()
            .map(|h| crate::ui::gtk::dbg::disasm::symbol_lists(h).1)
            .unwrap_or_default(),
        }
      };
      let resolved = display.resolve(addr);
      let instr = d_c.read().disassemble(addr, 1).ok().and_then(|v| v.into_iter().next());
      let text_to_copy = if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) && state.contains(gtk::gdk::ModifierType::ALT_MASK) {
        instr.as_ref().map(|i| fmt_disasm(i, &i.bytes, &cols_c.borrow(), &display, ADDR_MIN_WIDTH, "")).unwrap_or_default()
      } else if state & gtk::gdk::ModifierType::SHIFT_MASK != gtk::gdk::ModifierType::empty() {
        instr.as_ref().map(|i| i.bytes_text()).unwrap_or_default()
      } else {
        resolved
      };
      kutility::gtk::GTKutility::copy_text(&text_to_copy);
      gtk::glib::Propagation::Stop
    });
    disasm_lb.add_controller(key_ctrl);
  }

  // ── Jump-to-address receiver ──
  {
    let (jump_s, jump_r) = crossbeam::channel::unbounded();
    *JUMP_CHANNEL.lock().unwrap() = Some(jump_s);
    let dh = disasm_vhandle.clone();
    let hh = hex_vhandle.clone();
    let d = dbg.clone();
    let root_c = root.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
      while let Ok((addr, target)) = jump_r.try_recv() {
        root_c.set_visible(true);
        if addr == 0 {
          continue;
        }
        match target.as_str() {
          "hex" => {
            if let Some(ref h) = *hh.borrow() {
              d.write().push_nav(NavPane::Hex, addr, format!("{:#X}", addr));
              h.jump_to((addr / 16) as usize);
            }
          }
          "disasm" => {
            if let Some(ref h) = *dh.borrow() {
              d.write().push_nav(NavPane::Disasm, addr, format!("{:#X}", addr));
              h.jump_to_force(addr as usize);
            }
          }
          _ => {}
        }
      }
      gtk::glib::ControlFlow::Continue
    });
  }

  // ── Register inspector timer ──
  {
    let aps_t = aps.clone();
    let d_t = dbg.clone();
    let sel_reg_t = rw.sel_reg.clone();
    let sel_tab_t = rw.sel_tab.clone();
    let ins_val_lbl_t = rw.ins_val_lbl.clone();
    // Module list + symbol table for the inspector.
    //
    // This is the most expensive thing this window does when it has nothing
    // else to do. ModuleInfo::modules walks every loaded module and
    // symbol_lists pulls the export table for each one -- on a normal target that
    // is tens of thousands of symbols -- and it ran four times a second for as
    // long as a register stayed selected, which is most of the time somebody is
    // reading the pane. Two seconds is far finer than the inspector needs: it
    // is a read-out for the one register you clicked, not a live view, and a
    // module that mapped a moment ago turning up on the next tick costs
    // nothing.
    struct InspectorInputs {
      pid: i32,
      built: std::time::Instant,
      modules: Vec<(String, u64, usize)>,
      symbols: Vec<(String, u64)>,
      anchors: Vec<(String, u64)>,
    }
    const INSPECTOR_INPUT_TTL: std::time::Duration = std::time::Duration::from_secs(2);
    let ins_inputs_t: Rc<RefCell<Option<InspectorInputs>>> = Rc::new(RefCell::new(None));
    let ins_interp_lbl_t = rw.ins_interp_lbl.clone();
    let ins_controls_t = rw.ins_controls.clone();
    let ins_frame_t = rw.ins_frame.clone();
    let ins_name_lbl_t = rw.ins_name_lbl.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
      let rate = aps_t.read().set.refresh_rate;
      if rate == 0 {
        return gtk::glib::ControlFlow::Continue;
      }
      // Don't refresh if the process is dead (no ptrace needed for this check).
      if aps_t.read().process_status.load(std::sync::atomic::Ordering::Relaxed) == crate::PS_DEAD {
        return gtk::glib::ControlFlow::Continue;
      }
      let aps_g = aps_t.read();
      let reg_cache = aps_g.reg_cache.read();
      let Some(ref regs) = *reg_cache else {
        return gtk::glib::ControlFlow::Continue;
      };
      // Update inspector if a register is selected
      if let Some(idx) = *sel_reg_t.borrow() {
        let is_more = *sel_tab_t.borrow();
        let d_r = d_t.read();
        let bitness = d_r.bitness().unwrap_or(64);
        let cpu = detect_cpu_features();
        let fpu_cache = aps_g.fpu_cache.read();
        let pid = aps_g.proc_info.as_ref().map(|pi| pi.id).unwrap_or(0);
        let mut slot = ins_inputs_t.borrow_mut();
        let stale = match slot.as_ref() {
          None => true,
          Some(c) => c.pid != pid || c.built.elapsed() > INSPECTOR_INPUT_TTL,
        };
        if stale {
          let modules: Vec<(String, u64, usize)> = aps_g.proc_info.as_ref()
            .and_then(|pi| black_box::ModuleInfo::modules(pi.proc).ok())
            .map(|ms| black_box::ModuleInfo::display_triples(&ms))
            .unwrap_or_default();
          let (symbols, anchors): (Vec<(String, u64)>, Vec<(String, u64)>) = aps_g.script_host.read().as_ref()
            .map(|h| {
              crate::ui::gtk::dbg::disasm::symbol_lists(h)
            }).unwrap_or_default();
          *slot = Some(InspectorInputs { pid, built: std::time::Instant::now(), modules, symbols, anchors });
        }
        let cached = slot.as_ref().expect("filled just above");
        let cols = aps_g.set.syntax_colors.clone();
        update_inspector(idx, is_more, bitness, cpu.avx, cpu.avx512f, &*reg_cache, &*fpu_cache, &ins_name_lbl_t, &ins_val_lbl_t, &ins_interp_lbl_t, &ins_frame_t, &ins_controls_t, &cached.modules, &cached.symbols, &cached.anchors, Some(&*d_r), &cols);
      } else {
        ins_frame_t.set_visible(false);
      }
      // Deliberately no view reloads here.  refresh_cb already reloads the
      // disasm/hex/stack panes every refresh period, and it is the only one that
      // knows about the watchpoint-storm guard: it holds the last-known-good rows
      // while an armed watchpoint traps the tracee constantly.  Refreshing here
      // too meant doing that work twice per period, and -- worse -- doing it
      // *anyway* in exactly the case the guard exists for, so a watchpoint
      // storm was enough to make the panes race the tracee and flash "??" at it.
      gtk::glib::ControlFlow::Continue
    });
  }

  root
}


/// The [`black_box::Machine`] a script-template render asks its facts of, from
/// the attached session.
///
/// A render's facts are a pure function of a snapshot: which process, what
/// modules and symbols, the selected address, the date. All of those live on
/// [`AppState`] for this session, and the display resolution is the same one
/// the disasm loader builds on every refresh. A session with nothing attached
/// produces the empty machine -- every fact empty, which is what a template has
/// when nothing is attached, and the honest answer rather than a guess.
///
/// `target_address` is the address the user has selected (the disasm cursor),
/// which this UI knows and `AppState` does not keep; `None` means "no
/// selection", and the reference tool's address prompt then has nothing to
/// default to.
pub(crate) fn machine_from(aps: &AppState, target_address: Option<u64>) -> black_box::Machine {
  let display = disasm::display_from(aps);
  // The template's `Game Executable   :` line is CE's main-image file name and
  // `%exeVersion%` is that image's PE version, so both come from
  // `ModuleInfo::main_module`: on Wine that is the first `.exe` module (the
  // game), while `/proc/<pid>/exe` — the process path — is the loader the game
  // was started through. The process path and task name remain the fallback for
  // a target whose modules cannot be enumerated.
  let main = aps.proc_info.as_ref().and_then(|pi| black_box::ModuleInfo::main_module(pi.proc).ok());
  let main_path = main.as_ref().and_then(|m| m.path.as_deref());
  let file_name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string();
  let process_name = main_path
    .or_else(|| aps.proc_info.as_ref().and_then(|pi| pi.path.as_deref()))
    .map(file_name)
    .or_else(|| main.as_ref().map(|m| m.name.clone()))
    .or_else(|| aps.proc_info.as_ref().map(|pi| pi.name.clone()))
    .unwrap_or_default();
  black_box::Machine {
    proc: aps.proc_info.as_ref().map(|pi| pi.id as u32),
    accessor: aps.d.clone(),
    display,
    target_address: target_address.unwrap_or(0),
    process_name,
    exe_path: main_path.map(str::to_string).or_else(|| aps.proc_info.as_ref().and_then(|pi| pi.path.clone())),
    script_date: black_box::today(),
    // The one fact that is not about the target: who is generating this. Read
    // through the settings rather than copied into the machine by the caller, so
    // that a name changed in Settings is in the next render without anything
    // having to remember to go and look.
    author: aps.set.author_name(),
  }
}

/// The disassembly rows the overlay mirrors.
///
/// A thin door onto `disasm`'s registry so the overlay does not have to reach
/// into the debug module's internals: what it gets is the page the debug listing
/// has loaded, in plain text, with the current instruction marked.  Empty until
/// the listing has decoded anything, which the overlay shows as "No
/// disassembly".
pub(crate) fn overlay_disasm_rows() -> Vec<black_box::overlay::DisasmLine> { disasm::overlay_view() }
