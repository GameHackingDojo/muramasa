use crate::ui::gtk::dbg::utils::addr_color;
use kutility::gtk::ChMsg;
use crate::ui::gtk::scroll::JUMP_CHANNEL;
use crate::ui::gtk::strings::Strings;
use crate::ui::gtk::widgets::spin::block_spin_wheel;
use crate::ui::gtk::wins::set::SyntaxColors;
use crate::AppState;
use black_box::{is_native_module_path, main_module_dir, sort_modules, StringEntry};
use gtk4::{self as gtk, prelude::*};
use kutility::MarginAll;
use std::cell::RefCell;
use std::fmt::Write as FmtWrite;
use std::rc::Rc;
use std::sync::Arc;
use parking_lot::RwLock;

pub fn show_strings_window(
  pid: i32,
  cols: &SyntaxColors,
  parent: &impl IsA<gtk::Window>,
  aps: &Arc<RwLock<AppState>>,
) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Strings) { return; }

  let consts = crate::CONSTS.clone();

  let win = gtk::ApplicationWindow::builder()
    .transient_for(parent)
    .modal(false)
    .default_width(900)
    .default_height(500)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Strings, &win);

  let header = crate::ui::gtk::widgets::app_header_with_title(&gtk::Label::new(Some(&Strings::StrTitle.get())));
  win.set_titlebar(Some(&header));

  // Scanned results per module, refreshed on each scan (used by Export)
  let results: Rc<RefCell<Vec<(String, Vec<StringEntry>)>>> = Rc::new(RefCell::new(Vec::new()));

  let export_btn = gtk::Button::with_label(&Strings::StrBtnExport.get());
  header.pack_start(&export_btn);
  {
    let results_c = results.clone();
    let win_c = win.clone();
    export_btn.connect_clicked(move |_| {
      let dialog = gtk::FileDialog::new();
      dialog.set_title(&Strings::StrExportTitle.get());
      dialog.set_initial_name(Some("strings.txt"));
      let win_for_dialog = win_c.clone();
      let res = results_c.clone();
      dialog.save(Some(&win_for_dialog), None::<&gtk::gio::Cancellable>, move |result| {
        if let Ok(file) = result {
          if let Some(path) = file.path() {
            let borrowed = res.borrow();
            let total: usize = borrowed.iter().map(|(_, v)| v.len()).sum();
            let mut content = String::new();
            let _ = writeln!(content, "{}", Strings::StrExportHeader.get().replacen("{}", &total.to_string(), 1));
            for (mod_name, entries) in borrowed.iter() {
              let _ = writeln!(content);
              let _ = writeln!(content, "{}: {}", Strings::StrExportModule.get(), mod_name);
              let _ = writeln!(content, "{}", "-".repeat(90));
              for e in entries {
                let kind_tag = match e.kind {
                  black_box::StringKind::Ascii => "ASCII",
                  black_box::StringKind::Utf8 => "UTF-8",
                  black_box::StringKind::Utf16Le => "UTF-16LE",
                };
                let _ = writeln!(content, "  0x{:016X}  {:<8}  {}", e.address, kind_tag, e.text);
              }
            }
            let _ = std::fs::write(path, content);
          }
        }
      });
    });
  }

  let vbox = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
  vbox.set_margin_all(consts.margin);
  vbox.set_vexpand(true);

  // Min length spinner + module dropdown + status label
  let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
  let min_len_lbl = gtk::Label::new(Some(&Strings::StrMinLen.get()));
  let min_len_adj = gtk::Adjustment::new(30.0, 4.0, 1000.0, 1.0, 10.0, 0.0);
  let min_len_spin = gtk::SpinButton::new(Some(&min_len_adj), 1.0, 0);
  min_len_spin.set_width_chars(6);
  block_spin_wheel(&min_len_spin);
  top_bar.append(&min_len_lbl);
  top_bar.append(&min_len_spin);

  let mod_lbl = gtk::Label::new(Some(&Strings::StrModule.get()));
  let mod_list = gtk::StringList::new(&[]);
  let mod_dropdown = gtk::DropDown::new(Some(mod_list.clone()), None::<&gtk::Expression>);
  mod_dropdown.set_enable_search(true);
  mod_dropdown.set_hexpand(true);
  mod_dropdown.set_size_request(180, -1);
  top_bar.append(&mod_lbl);
  top_bar.append(&mod_dropdown);

  let scan_btn = gtk::Button::with_label(&Strings::StrScanBtn.get());
  scan_btn.add_css_class("suggested-action");
  header.pack_end(&scan_btn);
  let title_lbl = gtk::Label::new(Some(&Strings::StrTitle.get()));
  title_lbl.set_hexpand(true);
  title_lbl.set_xalign(0.0);
  top_bar.append(&title_lbl);
  vbox.append(&top_bar);

  // Stack + Switcher
  let stack = gtk::Stack::new();
  stack.set_transition_type(gtk::StackTransitionType::Crossfade);
  stack.set_transition_duration(150);

  let switcher = gtk::StackSwitcher::new();
  switcher.set_stack(Some(&stack));
  switcher.set_halign(gtk::Align::Center);

  let tab_scroll = gtk::ScrolledWindow::new();
  tab_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
  tab_scroll.set_vexpand(false);
  tab_scroll.set_hexpand(true);
  tab_scroll.set_propagate_natural_height(true);
  tab_scroll.set_child(Some(&switcher));

  let tab_prev = gtk::Button::from_icon_name("go-previous-symbolic");
  tab_prev.add_css_class("flat");
  tab_prev.set_valign(gtk::Align::Center);
  tab_prev.set_tooltip_text(Some(&Strings::StrTabsPrev.get()));
  let tab_next = gtk::Button::from_icon_name("go-next-symbolic");
  tab_next.add_css_class("flat");
  tab_next.set_valign(gtk::Align::Center);
  tab_next.set_tooltip_text(Some(&Strings::StrTabsNext.get()));

  let tab_row = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad / 2);
  tab_row.append(&tab_prev);
  tab_row.append(&tab_scroll);
  tab_row.append(&tab_next);

  {
    let adj = tab_scroll.hadjustment();
    let update_arrows = {
      let prev = tab_prev.clone();
      let next = tab_next.clone();
      let adj = adj.clone();
      Rc::new(move || {
        let max = (adj.upper() - adj.page_size()).max(adj.lower());
        let overflow = adj.page_size() > 0.0 && adj.upper() > adj.page_size() + 0.5;
        prev.set_visible(overflow);
        next.set_visible(overflow);
        prev.set_sensitive(adj.value() > adj.lower() + 0.5);
        next.set_sensitive(adj.value() < max - 0.5);
      })
    };
    adj.connect_changed({
      let f = update_arrows.clone();
      move |_| f()
    });
    adj.connect_value_changed({
      let f = update_arrows.clone();
      move |_| f()
    });
    update_arrows();

    {
      let adj = adj.clone();
      let f = update_arrows.clone();
      tab_prev.connect_clicked(move |_| {
        let step = adj.page_size().max(64.0);
        let max = (adj.upper() - adj.page_size()).max(adj.lower());
        adj.set_value((adj.value() - step).clamp(adj.lower(), max));
        f();
      });
    }
    {
      let adj = adj.clone();
      let f = update_arrows.clone();
      tab_next.connect_clicked(move |_| {
        let step = adj.page_size().max(64.0);
        let max = (adj.upper() - adj.page_size()).max(adj.lower());
        adj.set_value((adj.value() + step).clamp(adj.lower(), max));
        f();
      });
    }
  }

  {
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::HORIZONTAL);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    let adj = tab_scroll.hadjustment();
    wheel.connect_scroll(move |_, dx, dy| {
      let delta = if dx.abs() > f64::EPSILON { dx } else { dy };
      if delta.abs() < f64::EPSILON {
        return gtk::glib::Propagation::Proceed;
      }
      let max = (adj.upper() - adj.page_size()).max(adj.lower());
      let next = (adj.value() + delta * 60.0).clamp(adj.lower(), max);
      if (next - adj.value()).abs() < 0.5 {
        return gtk::glib::Propagation::Proceed;
      }
      adj.set_value(next);
      gtk::glib::Propagation::Stop
    });
    tab_scroll.add_controller(wheel);
  }

  stack.set_vexpand(true);
  vbox.append(&tab_row);
  vbox.append(&stack);

  win.set_child(Some(&vbox));

  // Store page widgets for cleanup on rescan
  let pages: std::cell::RefCell<Vec<gtk::Widget>> = std::cell::RefCell::new(Vec::new());
  let tabs: std::cell::RefCell<Vec<(String, gtk::ListBox, gtk::SearchEntry)>> = std::cell::RefCell::new(Vec::new());

  // Populate module dropdown — native modules first (★), cache files excluded
  {
    let proc = black_box::Process::Unix(pid);
    let modules_raw = black_box::ModuleInfo::modules(proc).unwrap_or_default();
    let main_dir = main_module_dir(proc);
    let main_dir_ref = main_dir.as_deref();
    let modules = sort_modules(modules_raw, main_dir_ref);
    mod_list.append(&Strings::StrAllNative.get());
    for m in &modules {
      let prefix = if is_native_module_path(m.path.as_deref(), main_dir_ref) { "★ " } else { "" };
      mod_list.append(&format!("{}{}  [{:#010X}]", prefix, m.name, m.address));
    }
  }

  // Scan button handler
  {
    let min_len_spin = min_len_spin.clone();
    let mod_dropdown = mod_dropdown.clone();
    let mod_list = mod_list.clone();
    let scan_btn_inner = scan_btn.clone();
    let scan_btn = scan_btn.clone();
    let title_lbl = title_lbl.clone();
    let stack = stack.clone();
    let tabs = tabs.clone();
    let cols = cols.clone();
    let aps_c = aps.clone();
    let win_c = win.clone();
    let pages_c = pages.clone();
    scan_btn.connect_clicked(move |btn| {
      btn.set_sensitive(false);
      title_lbl.set_text(&Strings::StrScanning.get());

      // Clear old tabs
      {
        let mut p = pages_c.borrow_mut();
        for widget in p.drain(..) {
          stack.remove(&widget);
        }
        tabs.borrow_mut().clear();
      }

      let min_len = min_len_spin.value() as usize;
      let selected_idx = mod_dropdown.selected();
      let module_filter = if selected_idx == 0 {
        None // "All (Native)"
      } else {
        mod_list.string(selected_idx).map(|s| {
          let raw = s.to_string();
          // Strip "★ " prefix if present
          let name_part = if raw.starts_with("★ ") { &raw[2..] } else { &raw };
          // Strip trailing "  [0x...]" address suffix
          if let Some(bracket_pos) = name_part.find("  [") {
            name_part[..bracket_pos].to_string()
          } else {
            name_part.to_string()
          }
        })
      };
      let single_module = module_filter.clone();

      let (done_tx, done_rx) = crossbeam::channel::bounded(1);
      let _ = aps_c.read().tsk.ch.0.send(crate::WorkerTask::ScanStrings(pid, min_len, module_filter, Some(done_tx)));

      let scan_btn_c = scan_btn_inner.clone();
      let title_lbl_c = title_lbl.clone();
      let stack_c = stack.clone();
      let tabs_c = tabs.clone();
      let pages_c = pages.clone();
      let cols_c = cols.clone();
      let win_cc = win_c.clone();
      let single_mod = single_module.clone();
      let results_c = results.clone();
      kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(100), move |chmsg| match chmsg {
          ChMsg::Data(Ok(module_results)) => {
            let total: usize = module_results.iter().map(|(_, v)| v.len()).sum();
            let s = format!("{} — {} strings", Strings::StrTitle.get(), total);
            title_lbl_c.set_text(&s);
            win_cc.set_title(Some(&s));
            *results_c.borrow_mut() = module_results.clone();

            if single_mod.is_none() {
              // "All (Native)" — show summary tab + per-module tabs
              let all_entries: Vec<StringEntry> = module_results.iter().flat_map(|(_, v)| v.clone()).collect();
              let all_lb = build_string_list(&all_entries, &cols_c);
              let all_scroll = gtk::ScrolledWindow::new();
              all_scroll.set_vexpand(true);
              all_scroll.set_child(Some(&all_lb));
              let all_search = add_filter_row(&all_lb, &stack_c, &Strings::StrAllNative.get());
              let all_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
              all_page.append(&all_search);
              all_page.append(&all_scroll);
              all_page.set_vexpand(true);
              let page_name = "all-native";
              stack_c.add_titled(&all_page, Some(page_name), &Strings::StrAllNative.get());
              pages_c.borrow_mut().push(all_page.upcast());
              tabs_c.borrow_mut().push((page_name.to_string(), all_lb, all_search));
            }

            // Per-module tabs
            for (mod_name, entries) in &module_results {
              let lb = build_string_list(entries, &cols_c);
              let scroll = gtk::ScrolledWindow::new();
              scroll.set_vexpand(true);
              scroll.set_child(Some(&lb));
              let search = add_filter_row(&lb, &stack_c, mod_name);
              let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
              page.append(&search);
              page.append(&scroll);
              page.set_vexpand(true);
              let tab_label = if mod_name.len() > 20 {
                format!("{}…", &mod_name[..18])
              } else {
                mod_name.clone()
              };
              let pname = format!("mod-{}", mod_name);
              stack_c.add_titled(&page, Some(&pname), &tab_label);
              pages_c.borrow_mut().push(page.upcast());
              tabs_c.borrow_mut().push((pname, lb, search));
            }

            scan_btn_c.set_sensitive(true);
            gtk::glib::ControlFlow::Break
          }
          ChMsg::Data(Err(e)) => {
            title_lbl_c.set_text(&e);
            scan_btn_c.set_sensitive(true);
            gtk::glib::ControlFlow::Break
          }
          ChMsg::Tick => gtk::glib::ControlFlow::Continue,
        ChMsg::Closed => gtk::glib::ControlFlow::Break,
      });
    });
  }

  win.present();
}

type RowData = (u64, String, String);
type RowStore = Rc<RefCell<Vec<RowData>>>;

fn build_string_list(entries: &[StringEntry], cols: &SyntaxColors) -> gtk::ListBox {
  let lb = gtk::ListBox::new();
  lb.set_selection_mode(gtk::SelectionMode::Multiple);
  lb.set_activate_on_single_click(false);

  let store: RowStore = Rc::new(RefCell::new(Vec::new()));

  for entry in entries {
    let row = gtk::ListBoxRow::new();
    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);

    // Address
    let addr_str = format!("0x{:016X}", entry.address);
    let addr_lbl = gtk::Label::new(None);
    addr_lbl.set_markup(&addr_color(&format!("{:<20}", addr_str), cols));
    addr_lbl.set_size_request(200, -1);
    addr_lbl.set_xalign(0.0);
    addr_lbl.add_css_class("dbg-mono");
    hbox.append(&addr_lbl);

    // Kind tag
    let (kind_str, kind_color) = match entry.kind {
      black_box::StringKind::Ascii => (&Strings::StrKindAscii.get(), cols.label.as_str()),
      black_box::StringKind::Utf8 => (&Strings::StrKindUtf8.get(), cols.reg_fs_gs.as_str()),
      black_box::StringKind::Utf16Le => (&Strings::StrKindUtf16.get(), cols.directive.as_str()),
    };
    let kind_lbl = gtk::Label::new(Some(kind_str));
    kind_lbl.set_size_request(60, -1);
    kind_lbl.set_xalign(0.0);
    kind_lbl.set_markup(&format!("<span foreground=\"{}\">{}</span>", kind_color, kind_str));
    kind_lbl.add_css_class("dbg-mono");
    hbox.append(&kind_lbl);

    // Text content
    let display_text = if entry.text.len() > 120 {
      format!("{}…", &entry.text[..120])
    } else {
      entry.text.clone()
    };
    let text_lbl = gtk::Label::new(Some(&display_text));
    text_lbl.set_xalign(0.0);
    text_lbl.set_hexpand(true);
    text_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text_lbl.add_css_class("dbg-mono");
    hbox.append(&text_lbl);

    row.set_child(Some(&hbox));

    // Store address as tooltip
    row.set_tooltip_text(Some(&entry.text));

    // Keep full data per row index (text label is truncated; indices stable under filtering)
    let kind_tag = match entry.kind {
      black_box::StringKind::Ascii => "ASCII",
      black_box::StringKind::Utf8 => "UTF-8",
      black_box::StringKind::Utf16Le => "UTF-16LE",
    };
    store.borrow_mut().push((entry.address, kind_tag.to_string(), entry.text.clone()));

    lb.append(&row);
  }

  // ── Context menu: copy selected rows ──
  let right_click_info: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));

  let copy_text_action = gtk::gio::SimpleAction::new("str-copy-text", None);
  {
    let info = right_click_info.clone();
    let lb_c = lb.clone();
    let store_c = store.clone();
    copy_text_action.connect_activate(move |_, _| {
      let rows = target_rows(&lb_c, &info, &store_c);
      let text = rows.iter().map(|(_, _, t)| t.as_str()).collect::<Vec<_>>().join("\n");
      if !text.is_empty() {
        kutility::gtk::GTKutility::copy_text(&text);
      }
    });
  }

  let copy_addr_action = gtk::gio::SimpleAction::new("str-copy-addr", None);
  {
    let info = right_click_info.clone();
    let lb_c = lb.clone();
    let store_c = store.clone();
    copy_addr_action.connect_activate(move |_, _| {
      let rows = target_rows(&lb_c, &info, &store_c);
      let text = rows.iter().map(|(a, _, _)| format!("0x{:016X}", a)).collect::<Vec<_>>().join("\n");
      if !text.is_empty() {
        kutility::gtk::GTKutility::copy_text(&text);
      }
    });
  }

  let copy_addrtxt_action = gtk::gio::SimpleAction::new("str-copy-addr-text", None);
  {
    let info = right_click_info.clone();
    let lb_c = lb.clone();
    let store_c = store.clone();
    copy_addrtxt_action.connect_activate(move |_, _| {
      let rows = target_rows(&lb_c, &info, &store_c);
      let text = rows.iter().map(|(a, _, t)| format!("0x{:016X}\t{}", a, t)).collect::<Vec<_>>().join("\n");
      if !text.is_empty() {
        kutility::gtk::GTKutility::copy_text(&text);
      }
    });
  }

  let jump_to = Rc::new(move |addr: u64, target: &str| {
    if let Some(sender) = JUMP_CHANNEL.lock().unwrap().as_ref() {
      let _ = sender.send((addr, target.to_string()));
    }
  });

  let show_disasm_action = gtk::gio::SimpleAction::new("str-show-disasm", None);
  {
    let info = right_click_info.clone();
    let store_c = store.clone();
    let jump = jump_to.clone();
    show_disasm_action.connect_activate(move |_, _| {
      if let Some((addr, _, _)) = clicked_row(&info, &store_c) {
        jump(addr, "disasm");
      }
    });
  }

  let show_hex_action = gtk::gio::SimpleAction::new("str-show-hex", None);
  {
    let info = right_click_info.clone();
    let store_c = store.clone();
    let jump = jump_to.clone();
    show_hex_action.connect_activate(move |_, _| {
      if let Some((addr, _, _)) = clicked_row(&info, &store_c) {
        jump(addr, "hex");
      }
    });
  }

  {
    let store_c = store.clone();
    let jump = jump_to.clone();
    lb.connect_row_activated(move |_, row| {
      let data = store_c.borrow().get(row.index() as usize).cloned();
      if let Some((addr, _, _)) = data {
        jump(addr, "hex");
      }
    });
  }

  let action_group = gtk::gio::SimpleActionGroup::new();
  action_group.add_action(&copy_text_action);
  action_group.add_action(&copy_addr_action);
  action_group.add_action(&copy_addrtxt_action);
  action_group.add_action(&show_disasm_action);
  action_group.add_action(&show_hex_action);

  let copy_section = gtk::gio::Menu::new();
  copy_section.append(Some(&Strings::StrCtxCopyText.get()), Some("str.str-copy-text"));
  copy_section.append(Some(&Strings::DbgCtxCopyAddress.get()), Some("str.str-copy-addr"));
  copy_section.append(Some(&Strings::StrCtxCopyAddrText.get()), Some("str.str-copy-addr-text"));

  let nav_section = gtk::gio::Menu::new();
  nav_section.append(Some(&Strings::StrCtxShowDisasm.get()), Some("str.str-show-disasm"));
  nav_section.append(Some(&Strings::StrCtxShowHex.get()), Some("str.str-show-hex"));

  let menu_model = gtk::gio::Menu::new();
  menu_model.append_section(None, &copy_section);
  menu_model.append_section(None, &nav_section);

  let popover = gtk::PopoverMenu::from_model(Some(&menu_model));
  popover.insert_action_group("str", Some(&action_group));

  let gesture_rclk = gtk::GestureClick::new();
  gesture_rclk.set_button(3);
  {
    let info = right_click_info.clone();
    let pop = popover.clone();
    let lb_c = lb.clone();
    gesture_rclk.connect_pressed(move |_, _, gx, gy| {
      if let Some(row) = lb_c.row_at_y(gy as i32) {
        let Some(root) = lb_c.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok()) else {
          return;
        };
        if pop.parent().is_none() {
          pop.set_parent(&root);
        }
        *info.borrow_mut() = Some(row.index());
        if let Some(p) = lb_c.compute_point(&root, &gtk::graphene::Point::new(gx as f32, gy as f32)) {
          pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
        }
        pop.popup();
      }
    });
  }
  lb.add_controller(gesture_rclk);

  lb
}

fn clicked_row(info: &Rc<RefCell<Option<i32>>>, store: &RowStore) -> Option<RowData> {
  let clicked = info.borrow().unwrap_or(-1);
  if clicked < 0 {
    return None;
  }
  store.borrow().get(clicked as usize).cloned()
}

/// Rows the context-menu actions should copy: all selected rows when the right-clicked
/// row is part of the selection, otherwise just the right-clicked row.
fn target_rows(lb: &gtk::ListBox, info: &Rc<RefCell<Option<i32>>>, store: &RowStore) -> Vec<RowData> {
  let clicked = info.borrow().unwrap_or(-1);
  let selected = lb.selected_rows();
  let clicked_in_selection = selected.iter().any(|r| r.index() == clicked);
  let idxs: Vec<usize> = if clicked_in_selection && !selected.is_empty() {
    selected.iter()
      .filter(|r| r.is_visible())
      .map(|r| r.index() as usize)
      .collect()
  } else if clicked >= 0 {
    vec![clicked as usize]
  } else {
    Vec::new()
  };
  let store_b = store.borrow();
  idxs.into_iter().filter_map(|i| store_b.get(i).cloned()).collect()
}

fn add_filter_row(lb: &gtk::ListBox, stack: &gtk::Stack, tab_name: &str) -> gtk::SearchEntry {
  let search = gtk::SearchEntry::new();
  search.set_placeholder_text(Some(&Strings::StrFilter.get()));
  search.set_hexpand(true);

  let listbox = lb.clone();
  let tab_name_owned = tab_name.to_string();
  let stack_clone = stack.clone();
  search.connect_search_changed(move |entry| {
    let query = entry.text().to_string().to_lowercase();
    let _ = stack_clone; // captured but not needed per-tab
    let mut i = 0;
    while let Some(row) = listbox.row_at_index(i) {
      if query.is_empty() {
        row.set_visible(true);
      } else {
        let visible = row_text_matches(&row, &query);
        row.set_visible(visible);
      }
      i += 1;
    }
    let _ = tab_name_owned;
  });

  search
}

fn row_text_matches(row: &gtk::ListBoxRow, query: &str) -> bool {
  let child = match row.child() {
    Some(c) => c,
    None => return false,
  };
  let bx = match child.downcast_ref::<gtk::Box>() {
    Some(b) => b,
    None => return false,
  };
  // Iterate all labels in the hbox
  let mut widget = bx.first_child();
  while let Some(w) = widget {
    if let Some(lbl) = w.downcast_ref::<gtk::Label>() {
      let text = lbl.text().to_string().to_lowercase();
      if text.contains(query) {
        return true;
      }
    }
    widget = w.next_sibling();
  }
  // Also check tooltip (full string text)
  if let Some(tip) = row.tooltip_text() {
    if tip.to_string().to_lowercase().contains(query) {
      return true;
    }
  }
  false
}
