use crate::{AppState, ui::gtk::{dbg::dbg_ui, scanner::scanner_ui, script::engine::script_eng, scroll::scroll_ui, status_bar::status_bar_ui, theme_files::THEME_FILES, vpanel::vpanel_ui, wins::set::{AppSettings, SyntaxScheme}}};
use kutility::gtk::ChMsg;
use gtk4::{self as gtk, prelude::*};
use gtk::glib;
use gtk::glib::Variant;
use parking_lot::RwLock;
use std::{cell::RefCell, rc::Rc, sync::Arc};

// Button icons
pub const ICON_SEARCH_BUTTON_BYTES: &[u8] = include_bytes!("../../../res/icons/ui/Fishing.svg");
pub const ICON_PROCESS_BUTTON_BYTES: &[u8] = include_bytes!("../../../res/icons/ui/Processes.svg");
pub const ICON_DEBUGGER_BUTTON_BYTES: &[u8] = include_bytes!("../../../res/icons/ui/Debugger.svg");
pub const ICON_SCROLLS_BUTTON_BYTES: &[u8] = include_bytes!("../../../res/icons/ui/Scripts.svg");
pub const ICON_SETTINGS_BUTTON_BYTES: &[u8] = include_bytes!("../../../res/icons/ui/Settings.svg");


/// Build the CSS `font-family` list for a configured family.
///
/// The bundled Ubuntu fonts are registered with Pango on Windows (see
/// `fonts::register_with_pango`), but a number of the UI's symbol glyphs
/// (stars, arrows, flags, ...) live only in the Segoe symbol fonts. Naming
/// them explicitly keeps those from rendering as tofu boxes. On Unix the list
/// is left untouched so the Linux look stays exactly as it was.
pub(crate) fn font_stack(family: &str, mono: bool) -> String {
  let mut stack = format!("\"{}\"", family);
  #[cfg(target_os = "windows")]
  if mono {
    stack.push_str(", \"Consolas\", \"Segoe UI Symbol\", \"Segoe UI Emoji\", monospace");
  } else {
    stack.push_str(", \"Segoe UI\", \"Segoe UI Symbol\", \"Segoe UI Emoji\", sans-serif");
  }
  #[cfg(not(target_os = "windows"))]
  let _ = mono;
  stack
}

/// Install the overlay actions on an action group, and keep them in step with the
/// state they act on.
///
/// Both the main window's menu bar and the debugger's offer these, so they live
/// here once. Two copies is not a matter of taste here: the pair has to agree with
/// the worker about *when* `overlay_injected` is cleared, and the way it goes wrong
/// when they disagree is a deinject that failed being reported to the user as a
/// clean removal, with nothing left in the menu to retry from. The same goes for
/// their labels and sensitivity, which is a third thing to copy rather than derive.
///
/// **One item, two jobs.**  Injection and deinjection are the same button pressed
/// in two states, so they are one menu item whose label and target flip together:
/// "Inject Overlay" dispatches the inject task while nothing is in, "Deinject
/// Overlay" dispatches the deinject task once something is.  Two separate items
/// would leave the muted one sitting in the menu as a puzzle -- a greyed
/// "Deinject Overlay" is not a thing the user can want, it is the state they are
/// already in.  The show/hide item is the same shape.
///
/// The labels live on the menu items, not on the actions: `GSimpleAction` has no
/// `label` property (setting one aborts the process with "property 'label' of type
/// 'GSimpleAction' not found"), so the only place a live label can sit is the
/// `gio::Menu` item. This function therefore owns the overlay section too -- it
/// appends it to the given `parent` menu and rebuilds it as the state turns over,
/// which is what keeps the labels and the actions from being able to disagree.
///
/// `toast_win` is where the result is announced, which is the main window even when
/// the action was invoked from the debugger: it is where the user is looking, and a
/// toast on a window that may be hidden behind it is not a report.
pub(crate) fn overlay_actions(
  grp: &impl gtk::gio::prelude::ActionMapExt,
  aps: Arc<RwLock<AppState>>,
  toast_win: &gtk::ApplicationWindow,
  parent: &gtk::gio::Menu,
  detail_prefix: &str,
) {
  let prefix = detail_prefix.to_owned();
  let detail = move |name: &str| format!("{prefix}.{name}");

  // The one button.  It reads the same flag the label is drawn from and hands the
  // work to whichever of the two tasks that state calls for, so the item can never
  // be labelled for one task and dispatch the other.
  let inject = gtk::gio::SimpleAction::new("inject-overlay", None);
  {
    let aps_c = aps.clone();
    let mw = toast_win.clone();
    inject.connect_activate(move |action, _| {
      let aps_msg = aps_c.clone();
      let was_injected = aps_c.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed);
      if was_injected {
        dispatch_overlay_task(&aps_c, &mw, crate::WorkerTask::DeinjectOverlay, |ok| {
          // Nothing to record here, deliberately: the flag is the worker's to clear,
          // and only on success. It says the overlay is *in*, and a deinject that
          // failed left it that way -- clearing it from here as well would take the
          // menu's only retry away from a target that is still being overlaid.
          if ok { "Overlay removed." } else { "Overlay deinject failed -- see the log." }
        });
      } else {
        dispatch_overlay_task(&aps_c, &mw, crate::WorkerTask::InjectOverlay, move |ok| {
          if ok {
            aps_msg.write().overlay_injected.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::ui::gtk::overlay::push_appearance(&aps_msg);
            let _ = black_box::overlay::show();
            std::thread::sleep(std::time::Duration::from_millis(100));
            crate::ui::gtk::overlay::push_appearance(&aps_msg);
            let _ = black_box::overlay::show();
            "Overlay injected."
          } else {
            "Overlay inject failed."
          }
        });
      }
      // The poll below redraws the label on its next tick, so the button is never
      // left naming the task it just ran.
      let _ = action;
    });
  }

  let toggle_ov = gtk::gio::SimpleAction::new("toggle-overlay", None);
  {
    let aps_c = aps.clone();
    toggle_ov.connect_activate(move |_, _| {
      let _ = crate::ui::gtk::overlay::toggle_shown(&aps_c);
    });
  }
  let toggle_cursor = gtk::gio::SimpleAction::new("toggle-cursor", None);
  {
    let aps_c = aps.clone();
    toggle_cursor.connect_activate(move |_, _| {
      let _ = crate::ui::gtk::overlay::toggle_cursor(&aps_c);
    });
  }
  inject.set_enabled(false);
  toggle_ov.set_enabled(false);
  grp.add_action(&inject);
  grp.add_action(&toggle_ov);
  grp.add_action(&toggle_cursor);

  // The section this function owns, rebuilt whenever the state below turns over.
  // `gio::Menu` has no "replace one item", so the whole section is dropped and
  // re-appended -- two items, once per state change, is not a cost worth a
  // cleverer shape.
  let section = gtk::gio::Menu::new();
  parent.append_section(Some("Overlay"), &section);

  // Polled rather than driven by a property notify, because the flag it turns on is
  // a plain atomic the worker sets from another thread. Weak, so that closing a
  // window ends this rather than leaving a timer behind holding actions that
  // nothing can reach any more.
  let weak = (inject.downgrade(), toggle_ov.downgrade(), toggle_cursor.downgrade());
  let aps_poll = aps.clone();
  // The last labels drawn, so a refresh that changes nothing leaves the menu alone.
  let mut last: Option<(bool, bool, bool, bool)> = None;
  gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
    let (Some(inject), Some(toggle), Some(tc)) = (weak.0.upgrade(), weak.1.upgrade(), weak.2.upgrade()) else {
      return gtk::glib::ControlFlow::Break;
    };
    let attached = aps_poll.read().proc_info.as_ref().map(|p| p.id > 0) == Some(true);
    let injected = aps_poll.read().overlay_injected.load(std::sync::atomic::Ordering::Relaxed);
    let shown = injected && black_box::overlay::is_shown();
    let cursor_on = aps_poll.read().set.overlay_draw_cursor;
    // Live whenever there is a target to act on: Inject with nothing in, Deinject
    // with something in, and Show/Hide only once there is an overlay to show.
    let actionable = attached;
    let togglable = attached && injected;
    inject.set_enabled(actionable);
    toggle.set_enabled(togglable);
    tc.set_enabled(injected);
    if last == Some((actionable, togglable, shown, cursor_on)) {
      return gtk::glib::ControlFlow::Continue;
    }
    last = Some((actionable, togglable, shown, cursor_on));
    section.remove_all();
    // The label names the state the press produces, which is the state the user is
    // not in -- one item, never both spellings at once.
    section.append(Some(if injected { "Deinject Graphics Module" } else { "Inject Graphics Module" }), Some(&detail("inject-overlay")));
    section.append(Some(if shown { "Hide Overlay" } else { "Show Overlay" }), Some(&detail("toggle-overlay")));
    section.append(Some(if cursor_on { "Hide Cursor" } else { "Show Cursor" }), Some(&detail("toggle-cursor")));
    gtk::glib::ControlFlow::Continue
  });
}

/// Hand an overlay task to the worker and say how it went.
///
/// The shared shape of both overlay actions: refuse without a target, hand the work
/// over, wait for the flag to come back, report it. Split out because the one thing
/// the two must not disagree about is that flag -- it is what the menus read to
/// decide whether Inject or Deinject is the live option, and a report that says
/// "removed" for a deinject that failed leaves the user with neither.
///
/// `task` is passed as its constructor so the reply channel can be built here, where
/// the waiting happens, rather than by the caller guessing at the shape.
fn dispatch_overlay_task(
  aps: &Arc<RwLock<AppState>>,
  toast_win: &gtk::ApplicationWindow,
  task: fn(Option<crossbeam::channel::Sender<bool>>) -> crate::WorkerTask,
  on_result: impl FnMut(bool) -> &'static str + 'static,
) {
  if aps.read().proc_info.as_ref().map(|p| p.id > 0) != Some(true) {
    crate::ui::gtk::notify::notify(toast_win, aps, kutility::UIMessage::new("Overlay", "No process attached."));
    return;
  }
  let (done_tx, done_rx) = crossbeam::channel::bounded::<bool>(1);
  let _ = aps.write().tsk.ch.0.send(task(Some(done_tx)));
  let mw = toast_win.clone();
  let mut on_result = on_result;
  let aps_c = aps.clone();
  kutility::gtk::bridge_channel(done_rx, std::time::Duration::from_millis(500), move |chmsg| match chmsg {
    kutility::gtk::ChMsg::Data(ok) => {
      crate::ui::gtk::notify::notify(&mw, &aps_c, kutility::UIMessage::new("Overlay", on_result(ok)));
      gtk::glib::ControlFlow::Break
    }
    kutility::gtk::ChMsg::Tick => gtk::glib::ControlFlow::Continue,
    kutility::gtk::ChMsg::Closed => gtk::glib::ControlFlow::Break,
  });
}

pub fn gtk_ui(aps: Arc<RwLock<AppState>>) -> gtk::glib::ExitCode {
  let application = gtk::Application::builder().application_id("com.gamehackingdojo.Muramasa").build();
  let consts = crate::CONSTS.clone();

  // When "restore scanner tabs on restart" is off, every scan tab's saved
  // files (the open scan data in the temp dir) are removed on exit so they
  // can't leak. When it's on, the files are exactly what gets restored next
  // startup, so they must be kept.
  let aps_shutdown = aps.clone();
  application.connect_shutdown(move |_| {
    kutility::gtk::clear_thread_state();
    crate::ui::gtk::hotkeys::clear_thread_state();
    if !aps_shutdown.read().set.restore_scanner_tabs {
      crate::ui::gtk::scanner::delete_all_scan_files();
    }
    if aps_shutdown.read().set.deactivate_scripts_on_exit {
      crate::ui::gtk::scroll::deactivate_all_scripts(&aps_shutdown);
    }
    // Detach last: this restores any software breakpoints we wrote and, on
    // Windows, stops the OS from killing the debuggee when Muramasa exits.
    // Must run before the process goes away so the target is left running.
    aps_shutdown.write().shutdown_detach();
  });

  application.connect_activate(move |app| {
    // dark mode
    // gtk::Settings::default().expect(obfstr::obfstr!("Failed to get settings")).set_gtk_application_prefer_dark_theme(aps.read().settings.dark_mode);

    // Add CSS
    let css_provider = gtk::CssProvider::new();

    let set = if let Ok(set) = super::wins::set::AppSettings::import() { set } else { AppSettings::default() };

    let scheme = set.dark_mode;
    let dbg_font = set.debugger_font.clone();
    let ed_font = set.editor_font.clone();
    let ui_font = set.ui_font.clone();
    aps.write().set = set;
    // Apply the persisted universal operation mode to black_box's centric
    // read/write dispatch so every memory access follows the selected mode.
    black_box::set_operation_mode(Some(aps.read().set.operation_mode));
    // Recompute colours from the current scheme when possible (imported
    // settings may carry stale syntax_colors); Custom stays exactly as saved.
    if aps.read().set.syntax_scheme != SyntaxScheme::Custom {
      let scheme = aps.read().set.syntax_scheme;
      let dark = aps.read().set.dark_mode;
      aps.write().set.syntax_colors = scheme.colors(dark);
    }
    let mut missing_custom_theme = false;
    let (theme, active_custom) = {
      let theme = aps.read().set.theme;
      let active_name = aps.read().set.active_custom_theme.clone();
      let custom = active_name.and_then(|name| THEME_FILES.read().get(&name).cloned());
      if theme == gtk4_themes::Themes::Custom && custom.is_none() {
        missing_custom_theme = true;
        crate::log!("[themes] active custom theme is missing; using GHD for this session");
        let mut guard = aps.write();
        guard.set.theme = gtk4_themes::Themes::GHD;
        guard.set.active_custom_theme = None;
        (gtk4_themes::Themes::GHD, gtk4_themes::CustomTheme::default())
      } else {
        (theme, custom.unwrap_or_default())
      }
    };
    gtk4_themes::Themes::register(&css_provider);
    aps.write().set.theme = theme.set_with_custom(&css_provider, Some(gtk4_themes::Themes::scheme_from_bool(scheme)), &active_custom);
    crate::ui::gtk::widgets::dnd::set_theme_palette(theme, scheme, (theme == gtk4_themes::Themes::Custom).then_some(&active_custom));

    // Font CSS providers for debugger, editor, and UI.
    let dbg_font_css = gtk::CssProvider::new();
    if !dbg_font.is_empty() {
      dbg_font_css.load_from_string(&format!(".dbg-mono {{ font-family: {}; }}", font_stack(&dbg_font, true)));
    }
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &dbg_font_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let ed_font_css = gtk::CssProvider::new();
    if !ed_font.is_empty() {
      ed_font_css.load_from_string(&format!(".ed-mono {{ font-family: {}; }}", font_stack(&ed_font, true)));
    }
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &ed_font_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let ui_font_css = gtk::CssProvider::new();
    if !ui_font.is_empty() {
      ui_font_css.load_from_string(&format!("window {{ font-family: {}; }}", font_stack(&ui_font, false)));
    }
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &ui_font_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    // Glyph toggle icons (★/☆, →) used by the process window — two states via CSS.
    let glyph_css = gtk::CssProvider::new();
    glyph_css.load_from_string(
      ".proc-glyph { font-size: 16px; }
       .proc-aa { font-family: \"Segoe UI Symbol\", \"Segoe UI Emoji\", sans-serif; }
       .proc-fav, .proc-arrow { background: none; background-color: transparent; border: none; box-shadow: none; padding: 0; min-width: 0; min-height: 0; opacity: 0.4; }
       .proc-fav:hover, .proc-arrow:hover { color: @accent_color; color: var(--accent, @accent_color); opacity: 0.9; }
       .proc-fav:checked, .proc-arrow:checked { color: @accent_color; color: var(--accent, @accent_color); opacity: 1.0; }
       .proc-fav:checked:hover, .proc-arrow:checked:hover { opacity: 1.0; }
       row:selected .proc-fav, row:selected .proc-fav:hover, row:selected .proc-fav:checked, row:selected .proc-fav:checked:hover,
       row:selected .proc-arrow, row:selected .proc-arrow:hover, row:selected .proc-arrow:checked, row:selected .proc-arrow:checked:hover { color: var(--accent-fg, @theme_selected_fg_color); }",
    );
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &glyph_css, gtk::STYLE_PROVIDER_PRIORITY_USER);

    // let css_bytes: &[u8] = include_bytes!("gtk.css");
    // let css_gbytes = gtk::glib::Bytes::from(&css_bytes[..]);
    // provider.load_from_bytes(&css_gbytes);
    // gtk::StyleContext::add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let mwin_sz = kutility::RectSize::new(850, 850);

    // Main window
    let mwin = gtk::ApplicationWindow::new(app);
    mwin.set_title(Some(&consts.app_name));
    mwin.set_default_size(mwin_sz.w, mwin_sz.h);
    mwin.set_resizable(true);
    if missing_custom_theme {
      crate::ui::gtk::notify::notify(&mwin, &aps, kutility::UIMessage::new(crate::ui::gtk::strings::Strings::ThemeMissingTitle.get(), crate::ui::gtk::strings::Strings::ThemeMissingBody.get()));
    }

    // Windows GTK uses Pango's DirectWrite backend, which ignores fontconfig.
    // Register the bundled fonts with the map the widgets actually use so the
    // configured "Ubuntu Sans" family resolves (Linux gets them through
    // fontconfig in `fonts::init_fonts`).
    #[cfg(target_os = "windows")]
    crate::fonts::register_with_pango(&mwin);

    let app_c = app.clone();

    // Quit the app when the window is closed
    mwin.connect_close_request(move |_| {
      app_c.quit();
      gtk::glib::Propagation::Proceed // Allow the window to close
    });

    let header = crate::ui::gtk::widgets::app_header();
    mwin.set_titlebar(Some(&header));

    // ── Menu ──────────────────────────────────────────────
    let menu_model = gtk::gio::Menu::new();

    let scroll_menu = gtk::gio::Menu::new();
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileOpenScroll.get()), Some("win.open-scroll"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileSaveScroll.get()), Some("win.save-scroll"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileSaveScrollAs.get()), Some("win.save-scroll-as"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileExportScroll.get()), Some("win.export-scroll"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileOpenScrollLocation.get()), Some("win.open-scroll-location"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileCloseScroll.get()), Some("win.close-scroll"));
    scroll_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuFileImportCT.get()), Some("win.import-ct"));

    let target_menu = gtk::gio::Menu::new();
    target_menu.append(Some(&crate::ui::gtk::strings::Strings::MenuAttach.get()), Some("win.attach"));
    target_menu.append(Some("Detach"), Some("win.detach"));
    target_menu.append(Some("Terminate"), Some("win.terminate"));
    target_menu.append(Some("Restart"), Some("win.restart"));

    let nav_sec = gtk::gio::Menu::new();
    nav_sec.append_submenu(Some(&crate::ui::gtk::strings::Strings::MenuScroll.get()), &scroll_menu);
    nav_sec.append_submenu(Some(&crate::ui::gtk::strings::Strings::MenuTarget.get()), &target_menu);
    menu_model.append_section(None, &nav_sec);

    let detach_act = gtk::gio::SimpleAction::new("detach", None);
    {
      let aps_c = aps.clone();
      detach_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::process::detach_by_hand(&aps_c);
      });
    }
    detach_act.set_enabled(false);
    mwin.add_action(&detach_act);

    let attach_act = gtk::gio::SimpleAction::new("attach", None);
    {
      let mwin_c = mwin.clone();
      let aps_c = aps.clone();
      attach_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::process::process_win(&mwin_c, aps_c.clone());
      });
    }
    mwin.add_action(&attach_act);

    // Terminate ends the target; Restart ends it and relaunches it from a spec
    // captured just before the terminate, then re-attaches and re-injects the
    // overlay.  Restart is preflighted, so a launch that cannot be
    // reconstructed leaves the target running.  Both are
    // process-lifecycle actions, so they sit beside Detach and share its
    // sensitivity: there is nothing to end until something is attached.
    let terminate_act = gtk::gio::SimpleAction::new("terminate", None);
    {
      let aps_c = aps.clone();
      terminate_act.connect_activate(move |_, _| {
        let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Terminate);
      });
    }
    terminate_act.set_enabled(false);
    mwin.add_action(&terminate_act);

    let restart_act = gtk::gio::SimpleAction::new("restart", None);
    {
      let aps_c = aps.clone();
      restart_act.connect_activate(move |_, _| {
        let _ = aps_c.write().tsk.ch.0.send(crate::WorkerTask::Restart);
      });
    }
    restart_act.set_enabled(false);
    mwin.add_action(&restart_act);

    // Open Scroll action
    let open_scroll_act = gtk::gio::SimpleAction::new("open-scroll", None);
    {
      let mwin_c = mwin.clone();
      open_scroll_act.connect_activate(move |_, _| {
        let dialog = gtk::FileDialog::builder().title(crate::ui::gtk::strings::Strings::MenuFileOpenScroll.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let scroll_filter = gtk::FileFilter::new();
        scroll_filter.add_pattern("*.bbl");
        scroll_filter.set_name(Some("Muramasa Scroll (*.bbl)"));
        let _ = filters.append(&scroll_filter);
        let all_filter = gtk::FileFilter::new();
        all_filter.add_pattern("*");
        all_filter.set_name(Some("All files"));
        let _ = filters.append(&all_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&scroll_filter));
        let mwin_d = mwin_c.clone();
        dialog.open(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |result| {
          if let Ok(file) = result {
            if let Some(path) = file.path() {
              let path_str = path.display().to_string();
              let dlg = gtk::AlertDialog::builder()
                .modal(true)
                .message(&crate::ui::gtk::strings::Strings::MenuScrollOpenTitle.get())
                .detail(&crate::ui::gtk::strings::Strings::MenuScrollOpenPrompt.get())
                .buttons(["Cancel", crate::ui::gtk::strings::Strings::MenuScrollReplace.get().as_str(), crate::ui::gtk::strings::Strings::MenuScrollMerge.get().as_str()])
                .cancel_button(0)
                .default_button(1)
                .build();
              dlg.choose(Some(&mwin_d), None::<&gtk::gio::Cancellable>, move |res| {
                let merge = match res {
                  Ok(2) => true,
                  Ok(1) => false,
                  _ => return,
                };
                if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
                  let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::Open(path_str, merge));
                }
              });
            }
          }
        });
      });
    }
    mwin.add_action(&open_scroll_act);

    // Save Scroll action
    let save_scroll_act = gtk::gio::SimpleAction::new("save-scroll", None);
    {
      let mwin_c = mwin.clone();
      let aps_c = aps.clone();
      save_scroll_act.connect_activate(move |_, _| {
        let existing = aps_c.read().set.last_scroll_path.clone();
        if let Some(path) = existing {
          if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
            let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::Save(Some(path)));
          }
          return;
        }
        let dialog = gtk::FileDialog::builder().title(crate::ui::gtk::strings::Strings::MenuFileSaveScroll.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let scroll_filter = gtk::FileFilter::new();
        scroll_filter.add_pattern("*.bbl");
        scroll_filter.set_name(Some("Muramasa Scroll (*.bbl)"));
        let _ = filters.append(&scroll_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&scroll_filter));
        dialog.save(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |result| {
          if let Ok(file) = result {
            if let Some(path) = file.path() {
              let path_str = path.display().to_string();
              let final_path = if !path_str.ends_with(".bbl") { format!("{path_str}.bbl") } else { path_str };
              if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
                let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::Save(Some(final_path)));
              }
            }
          }
        });
      });
    }
    mwin.add_action(&save_scroll_act);

    // Save Scroll As action
    let save_scroll_as_act = gtk::gio::SimpleAction::new("save-scroll-as", None);
    {
      let mwin_c = mwin.clone();
      save_scroll_as_act.connect_activate(move |_, _| {
        let dialog = gtk::FileDialog::builder().title(crate::ui::gtk::strings::Strings::MenuFileSaveScrollAs.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let scroll_filter = gtk::FileFilter::new();
        scroll_filter.add_pattern("*.bbl");
        scroll_filter.set_name(Some("Muramasa Scroll (*.bbl)"));
        let _ = filters.append(&scroll_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&scroll_filter));
        dialog.save(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |result| {
          if let Ok(file) = result {
            if let Some(path) = file.path() {
              let path_str = path.display().to_string();
              let final_path = if !path_str.ends_with(".bbl") { format!("{path_str}.bbl") } else { path_str };
              if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
                let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::SaveAs(final_path));
              }
            }
          }
        });
      });
    }
    mwin.add_action(&save_scroll_as_act);

    // Export Scroll action
    let export_scroll_act = gtk::gio::SimpleAction::new("export-scroll", None);
    {
      let mwin_c = mwin.clone();
      export_scroll_act.connect_activate(move |_, _| {
        let dialog = gtk::FileDialog::builder().title(crate::ui::gtk::strings::Strings::MenuFileExportScroll.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let scroll_filter = gtk::FileFilter::new();
        scroll_filter.add_pattern("*.bbl");
        scroll_filter.set_name(Some("Muramasa Scroll (*.bbl)"));
        let _ = filters.append(&scroll_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&scroll_filter));
        dialog.save(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |result| {
          if let Ok(file) = result {
            if let Some(path) = file.path() {
              let path_str = path.display().to_string();
              let final_path = if !path_str.ends_with(".bbl") { format!("{path_str}.bbl") } else { path_str };
              if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
                let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::Export(final_path));
              }
            }
          }
        });
      });
    }
    mwin.add_action(&export_scroll_act);

    // Open Scroll Location action
    let open_scroll_location_act = gtk::gio::SimpleAction::new("open-scroll-location", None);
    {
      let aps_c = aps.clone();
      open_scroll_location_act.connect_activate(move |_, _| {
        let Some(path) = aps_c.read().set.last_scroll_path.clone() else { return };
        let dir = std::path::Path::new(&path).parent().map(|p| p.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from(&path));
        let _ = kutility::gtk::GTKutility::open_folder(&dir);
      });
    }
    open_scroll_location_act.set_enabled(false);
    mwin.add_action(&open_scroll_location_act);

    // Close Scroll action
    let close_scroll_act = gtk::gio::SimpleAction::new("close-scroll", None);
    {
      let mwin_c = mwin.clone();
      close_scroll_act.connect_activate(move |_, _| {
        let dlg = gtk::AlertDialog::builder()
          .modal(true)
          .message(&crate::ui::gtk::strings::Strings::MenuScrollCloseTitle.get())
          .detail(&crate::ui::gtk::strings::Strings::MenuScrollClosePrompt.get())
          .buttons(["Cancel", crate::ui::gtk::strings::Strings::MenuFileCloseScroll.get().as_str()])
          .cancel_button(0)
          .default_button(0)
          .build();
        dlg.choose(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |res| {
          if res == Ok(1) {
            if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
              let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::CloseClear);
            }
          }
        });
      });
    }
    mwin.add_action(&close_scroll_act);

    let aps_actions = aps.clone();
    let save_act_c = save_scroll_act.clone();
    let save_as_act_c = save_scroll_as_act.clone();
    let export_act_c = export_scroll_act.clone();
    let open_location_act_c = open_scroll_location_act.clone();
    let close_act_c = close_scroll_act.clone();
    crate::ui::gtk::scroll::set_actions_hook(move || {
      let has_data = crate::ui::gtk::scroll::has_scroll_data();
      let has_path = aps_actions.read().set.last_scroll_path.as_ref().is_some_and(|p| !p.is_empty());
      save_act_c.set_enabled(has_data);
      save_as_act_c.set_enabled(has_data);
      export_act_c.set_enabled(has_data);
      close_act_c.set_enabled(has_data);
      open_location_act_c.set_enabled(has_path);
    });

    // Import CT action
    let import_ct_act = gtk::gio::SimpleAction::new("import-ct", None);
    {
      let mwin_c = mwin.clone();
      import_ct_act.connect_activate(move |_, _| {
        let dialog = gtk::FileDialog::builder().title(crate::ui::gtk::strings::Strings::MenuFileImportCT.get()).build();
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let ct_filter = gtk::FileFilter::new();
        ct_filter.add_pattern("*.CT");
        ct_filter.add_pattern("*.ct");
        ct_filter.set_name(Some("CE Table (*.CT)"));
        let _ = filters.append(&ct_filter);
        let all_filter = gtk::FileFilter::new();
        all_filter.add_pattern("*");
        all_filter.set_name(Some("All files"));
        let _ = filters.append(&all_filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&ct_filter));
        dialog.open(Some(&mwin_c), None::<&gtk::gio::Cancellable>, move |result| {
          if let Ok(file) = result {
            if let Some(path) = file.path() {
              if let Some(tx) = crate::ui::gtk::scroll::FILE_IO_CHANNEL.lock().unwrap().as_ref() {
                let _ = tx.send(crate::ui::gtk::scroll::ScrollFileCmd::ImportCT(path.display().to_string()));
              }
            }
          }
        });
      });
    }
    mwin.add_action(&import_ct_act);

    // Assistant action
    let assistant_act = gtk::gio::SimpleAction::new("assistant", None);
    {
      let mwin_c = mwin.clone();
      let aps_c = aps.clone();
      assistant_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::assistant::assistant_window(&mwin_c, aps_c.clone());
      });
    }
    mwin.add_action(&assistant_act);

    // Settings action
    let settings_act = gtk::gio::SimpleAction::new("settings", None);
    {
      let aps_c = aps.clone();
      let mwin_c = mwin.clone();
      let css_c = css_provider.clone();
      let dbg_fc = dbg_font_css.clone();
      let ed_fc = ed_font_css.clone();
      let ui_fc = ui_font_css.clone();
      settings_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::set::settings_win(&mwin_c, aps_c.clone(), &css_c, &dbg_fc, &ed_fc, &ui_fc);
      });
    }
    mwin.add_action(&settings_act);

    // Debug Log action
    let debug_log_act = gtk::gio::SimpleAction::new("debug-log", None);
    {
      let mwin_c = mwin.clone();
      let aps_c = aps.clone();
      debug_log_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::debug_log::debug_log_window(&mwin_c, aps_c.clone());
      });
    }
    mwin.add_action(&debug_log_act);

    let notify_log_act = gtk::gio::SimpleAction::new("notify-log", None);
    {
      let mwin_c = mwin.clone();
      notify_log_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::notify_log::notify_log_window(&mwin_c);
      });
    }
    mwin.add_action(&notify_log_act);
    overlay_actions(&mwin, aps.clone(), &mwin, &menu_model, "win");

    // About action
    let about_act = gtk::gio::SimpleAction::new("about", None);
    {
      let mwin_c = mwin.clone();
      about_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::about::about_win(&mwin_c);
      });
    }
    mwin.add_action(&about_act);

    let changelog_act = gtk::gio::SimpleAction::new("changelog", None);
    {
      let mwin_c = mwin.clone();
      changelog_act.connect_activate(move |_, _| {
        crate::ui::gtk::wins::changelog::changelog_win(&mwin_c);
      });
    }
    mwin.add_action(&changelog_act);

    let app_sec = gtk::gio::Menu::new();
    app_sec.append(Some(&crate::ui::gtk::strings::Strings::MenuFileSettings.get()), Some("win.settings"));
    app_sec.append(Some(&crate::ui::gtk::strings::Strings::MenuFileDebugLog.get()), Some("win.debug-log"));
    app_sec.append(Some(&crate::ui::gtk::strings::Strings::MenuFileNotifyLog.get()), Some("win.notify-log"));
    app_sec.append(Some(&crate::ui::gtk::strings::Strings::MenuChangelog.get()), Some("win.changelog"));
    app_sec.append(Some(&crate::ui::gtk::strings::Strings::MenuFileAbout.get()), Some("win.about"));
    menu_model.append_section(None, &app_sec);

    let btn_menu = gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu_model).build();
    // Left, not right.  The header packs no other child and sets no title
    // widget, so this is the only thing deciding which side it lands on.
    header.pack_start(&btn_menu);
    // A `menu_model` button builds its popover with halign FILL, which centres
    // a panel far wider than the button on it — and with the button packed at
    // the header's start that puts the panel's left edge ~80px off the window.
    // Anchor the panel to the button's left edge instead so the menu opens out
    // of the button rather than out of the middle.  The arrow is left alone: it
    // still points at the button it belongs to, and it costs no horizontal
    // alignment either way.
    if let Some(pop) = btn_menu.popover() {
      pop.set_halign(gtk::Align::Start);
    }

    // The status bar rides the header: the target on the left of the title,
    // the mode and details button on the right.  It is not a band of its own,
    // so the panes get the height it would have taken.
    status_bar_ui(&header, &mwin, aps.clone());

    let (entry_s, entry_rx) = crossbeam::channel::unbounded();
    let scanner = scanner_ui(aps.clone(), Some(entry_s), &mwin);
    let scroll = scroll_ui(aps.clone(), entry_rx, &mwin);

    // ── CE-faithful Lua engine (FEAT 2) ─────────────────────────────
    // Spawn the single shared interpreter once, after scroll_ui has set up
    // the SCROLL statics (ACTION_CHANNEL / SCROLL_ENTRIES / SCROLL_ATTR_CHANNEL).
    // The bridge lets Lua read entries (snapshot/by_id/by_description) and
    // funnel every mutation back through the ACTION/ATTR channels so
    // persistence + refresh stay on the GTK thread.  Output lines are
    // forwarded to the debug-log window; timer lifecycle is bridged to glib
    // timeout sources on the main loop, each tick firing FireTimer back.
    {
      let (lua_out_tx, lua_out_rx) = crossbeam::channel::unbounded::<String>();
      let (timer_tx, timer_rx) = crossbeam::channel::unbounded::<black_box::TimerMsg>();
      let bridge: Arc<dyn black_box::EntryBridge> = Arc::new(crate::ui::gtk::scroll::ScrollBridge);
      const LUA_BUDGET_LIMIT: u64 = 1_000_000; // 8192-instr chunks per activation
      match black_box::spawn_engine(bridge, lua_out_tx, timer_tx, LUA_BUDGET_LIMIT) {
        Ok(handle) => {
          aps.write().lua_engine = Some(handle.clone());

          // Output sink → debug log window
          kutility::gtk::bridge_channel(lua_out_rx, std::time::Duration::from_millis(50), move |chmsg| match chmsg {
            ChMsg::Data(line) => {
              crate::diag::publish_line(line);
              gtk::glib::ControlFlow::Continue
            }
            _ => gtk::glib::ControlFlow::Continue,
          });

          // Timer bridge: Start/Restart/Stop → glib timeout sources.
          // Each tick calls handle.fire_timer(id) back into the engine.
          let timer_sources: Rc<RefCell<std::collections::HashMap<u64, gtk::glib::SourceId>>> = Rc::new(RefCell::new(std::collections::HashMap::new()));
          let h2 = handle.clone();
          kutility::gtk::bridge_channel(timer_rx, std::time::Duration::from_millis(20), move |chmsg| match chmsg {
            ChMsg::Data(msg) => {
              match msg {
                black_box::TimerMsg::Start { id, interval_ms } | black_box::TimerMsg::Restart { id, interval_ms } => {
                  if let Some(old) = timer_sources.borrow_mut().remove(&id) {
                    old.remove();
                  }
                  let h = h2.clone();
                  let source = gtk::glib::timeout_add_local(std::time::Duration::from_millis(interval_ms.max(1)), move || {
                    h.fire_timer(id);
                    gtk::glib::ControlFlow::Continue
                  });
                  timer_sources.borrow_mut().insert(id, source);
                }
                black_box::TimerMsg::Stop { id } => {
                  if let Some(src) = timer_sources.borrow_mut().remove(&id) {
                    src.remove();
                  }
                }
              }
              gtk::glib::ControlFlow::Continue
            }
            _ => gtk::glib::ControlFlow::Continue,
          });
        }
        Err(e) => crate::log!("[CE-Lua] engine spawn failed: {e}"),
      }
    }

    // ── Hotkeys ───────────────────────────────────────────────────────
    // The backend is chosen from settings and owns OS resources for the whole
    // session, so it is resolved once here.  Resyncs ride the scroll persist
    // path and the Settings tab.
    let hk_kind = crate::ui::gtk::hotkeys::resolve_backend(&aps.read().set.hotkey_backend);
    crate::ui::gtk::hotkeys::init(&mwin, hk_kind, aps.read().set.hotkey_poll_ms);
    // The consume flag is part of what the overlay table carries, so it has to
    // be in place before the binds are published rather than after.
    crate::ui::gtk::hotkeys::set_overlay_consume(aps.read().set.overlay_consume_hotkeys);
    // Restore the app-level bindings before the first resync so a persisted
    // function hotkey is live from the start.
    crate::ui::gtk::hotkeys::set_global_binds(crate::ui::gtk::wins::set::global_binds(&aps));
    // App-level dispatch.  Registered here because the handler needs the main
    // window and the app state, both of which exist by now.
    {
      let mwin_g = mwin.clone();
      let aps_g = aps.clone();
      crate::ui::gtk::hotkeys::set_global_handler(move |f| crate::ui::gtk::wins::set::run_global_hotkey(f, &mwin_g, &aps_g));
    }

    let dbg = dbg_ui(aps.clone(), &mwin);
    let script_eng = script_eng(aps.clone(), &mwin);

    let tool_ctx = crate::ui::gtk::toolkit::ToolContext {
      mwin: mwin.clone(),
      aps: aps.clone(),
      scanner: scanner.clone(),
      scroll: scroll.clone(),
      dbg: dbg.clone(),
      script_eng: script_eng.clone(),
      css_provider: css_provider.clone(),
      dbg_font_css: dbg_font_css.clone(),
      ed_font_css: ed_font_css.clone(),
      ui_font_css: ui_font_css.clone(),
    };
    let vpanel = vpanel_ui(&tool_ctx);
    let edit_controls = crate::ui::gtk::vpanel::layout_controls_ui(&tool_ctx);
    let edit_palette = crate::ui::gtk::wins::tools::tools_palette_ui(&tool_ctx);

    let half_h = mwin_sz.h / 2;
    let half_content_w = (mwin_sz.w - 50) / 2;

    let rvpaned = gtk::Paned::new(gtk::Orientation::Vertical);

    let area_top = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
    area_top.append(&scanner);
    rvpaned.set_start_child(Some(&area_top));

    let area_bot = gtk::Box::new(gtk::Orientation::Vertical, consts.ipad);
    area_bot.append(&scroll);
    rvpaned.set_end_child(Some(&area_bot));

    rvpaned.set_position(half_h);

    // inner_hpaned: dbg | rvpaned
    let inner_hpaned = gtk::Paned::new(gtk::Orientation::Horizontal);
    inner_hpaned.set_start_child(Some(&dbg));
    inner_hpaned.set_end_child(Some(&rvpaned));
    inner_hpaned.set_position(if dbg.is_visible() { half_content_w } else { 0 });

    let outer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    outer.append(&vpanel);
    inner_hpaned.set_vexpand(true);
    let right_vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    right_vbox.set_hexpand(true);
    right_vbox.append(&inner_hpaned);
    outer.append(&right_vbox);

    let stage = gtk::Overlay::new();
    stage.set_child(Some(&outer));
    stage.add_overlay(&edit_controls);
    stage.add_overlay(&edit_palette);
    mwin.set_child(Some(&stage));

    // ── inner_hpaned divider: dbg vs rvpaned ──
    let ih_saved: Rc<RefCell<i32>> = Rc::new(RefCell::new(half_content_w));
    let ih_forced: Rc<RefCell<bool>> = Rc::new(RefCell::new(!dbg.is_visible()));

    let adj_inner = |ih: &gtk::Paned, d: &gtk::Box, s: &gtk::Widget, sc: &gtk::Box, sv: &Rc<RefCell<i32>>, fr: &Rc<RefCell<bool>>| {
      let dbg_vis = d.is_visible();
      let right_vis = s.is_visible() || sc.is_visible();
      if !dbg_vis {
        if !*fr.borrow() {
          *sv.borrow_mut() = ih.position();
        }
        *fr.borrow_mut() = true;
        ih.set_position(0);
      } else if !right_vis {
        if !*fr.borrow() {
          *sv.borrow_mut() = ih.position();
        }
        *fr.borrow_mut() = true;
        ih.set_position(i32::MAX);
      } else if *fr.borrow() {
        *fr.borrow_mut() = false;
        ih.set_position(*sv.borrow());
      }
    };

    let ih = inner_hpaned.clone();
    let d = dbg.clone();
    let s = scanner.clone();
    let sc = scroll.clone();
    let sv = ih_saved.clone();
    let fr = ih_forced.clone();
    dbg.connect_visible_notify(move |_| adj_inner(&ih, &d, &s, &sc, &sv, &fr));

    let ih = inner_hpaned.clone();
    let d = dbg.clone();
    let s = scanner.clone();
    let sc = scroll.clone();
    let sv = ih_saved.clone();
    let fr = ih_forced.clone();
    scanner.connect_visible_notify(move |_| adj_inner(&ih, &d, &s, &sc, &sv, &fr));

    let ih = inner_hpaned.clone();
    let d = dbg.clone();
    let s = scanner.clone();
    let sc = scroll.clone();
    scroll.connect_visible_notify(move |_| adj_inner(&ih, &d, &s, &sc, &ih_saved, &ih_forced));

    // ── rvpaned divider: scanner vs scroll ──
    let rv_saved: Rc<RefCell<i32>> = Rc::new(RefCell::new(rvpaned.position()));
    let rv_forced: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let adj_rv = |rv: &gtk::Paned, s: &gtk::Widget, sc: &gtk::Box, sv: &Rc<RefCell<i32>>, fr: &Rc<RefCell<bool>>| {
      let s_vis = s.is_visible();
      let sc_vis = sc.is_visible();
      if !s_vis && !sc_vis {
        if !*fr.borrow() {
          *sv.borrow_mut() = rv.position();
        }
        *fr.borrow_mut() = true;
      } else if !s_vis {
        if !*fr.borrow() {
          *sv.borrow_mut() = rv.position();
        }
        *fr.borrow_mut() = true;
        rv.set_position(0);
      } else if !sc_vis {
        if !*fr.borrow() {
          *sv.borrow_mut() = rv.position();
        }
        *fr.borrow_mut() = true;
        rv.set_position(i32::MAX);
      } else if *fr.borrow() {
        *fr.borrow_mut() = false;
        rv.set_position(*sv.borrow());
      }
    };

    let rv = rvpaned.clone();
    let s = scanner.clone();
    let sc = scroll.clone();
    let sv = rv_saved.clone();
    let fr = rv_forced.clone();
    scanner.connect_visible_notify(move |_| adj_rv(&rv, &s, &sc, &sv, &fr));

    let rv = rvpaned.clone();
    let s = scanner.clone();
    let sc = scroll.clone();
    scroll.connect_visible_notify(move |_| adj_rv(&rv, &s, &sc, &rv_saved, &rv_forced));

    let mwin_c = mwin.clone();
    // let mut c = 0;

    let detach_act_c = detach_act.clone();
    let terminate_act_c = terminate_act.clone();
    let restart_act_c = restart_act.clone();
    // Actions are owned by the window; their sensitivity is polled by overlay_actions().

    // gtk::glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
    //   let proc = aps_c.read().proc_info.clone();
    //   let attached = proc.is_some();
    //   detach_act_c.set_enabled(attached);

    //   if let Some(proc) = proc {
    //     if !proc.is_running() {
    //       if let Err(e) = aps_c.write().detach() {
    //         kutility::GTKutility::msg_box(&mwin_c, kutility::UIMessage::new(obfstr::obfstr!("Error"), format!("{e}, {}", proc.name)));
    //       }
    //     }
    //   } else {
    //     auto_attach(aps_c.clone(), &mut cant_attach);

    //     // c += 1;
    //     // println!("Searching.. {}", c);
    //   }

    //   gtk::glib::ControlFlow::Continue
    // });

    let aps_c = aps.clone();
    let msg = aps.read().msg.clone();

    gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
      let attached = aps_c.read().proc_info.is_some();
      detach_act_c.set_enabled(attached);
      terminate_act_c.set_enabled(attached);
      restart_act_c.set_enabled(attached);
      // Overlay action sensitivity is handled in overlay_actions()'s own poll.

      if let Ok(m) = msg.ch.1.try_recv() {
        crate::ui::gtk::notify::notify(&mwin_c, &aps_c, m);
      }

      gtk::glib::ControlFlow::Continue
    });

    gtk::glib::timeout_add_local(std::time::Duration::from_secs(1), move || gtk::glib::ControlFlow::Continue);

    mwin.present();

    // Every copy reports itself from kutility's clipboard owner, so a new copy
    // action cannot be added without its confirmation.
    kutility::gtk::set_copy_notifier({
      let mwin = mwin.clone();
      let aps = aps.clone();
      move |text| crate::ui::gtk::notify::copied(&mwin, &aps, text)
    });

    // The window exists now: let the worker start auto-attaching.  Before this
    // point an attach would hold the state lock that building the UI needs, and
    // the user would stare at nothing while a target was injected.
    aps.read().ui_presented.store(true, std::sync::atomic::Ordering::Relaxed);

    // After `present`, so a plugin that failed to load has a window to be a
    // toast on. Before the periodic timeouts matter and well after every
    // widget exists, so the first script-editor open is instant.
    crate::plugins::report_on_launch(&mwin, &aps);

    #[cfg(target_os = "windows")]
    kutility::GTKutility::centre_to_screen(&mwin).unwrap();
  });

  application.run()
}
