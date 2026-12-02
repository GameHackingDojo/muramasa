//! The assistant window: a transcript, a prompt, and a worker that runs one
//! model turn at a time.
//!
//! The window owns no protocol and no tool semantics.  `black_box::assistant`
//! runs the request and tool loop, `crate::ai::tools` decides what each tool
//! means, and this file only presents the result.  A turn runs on its own
//! thread because a blocking HTTP request must never sit on the GTK thread.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::AppState;
use crate::ai::{config::AssistantConfig, tools};
use crate::ui::gtk::wins::set::EditorSyntaxColors;
use crate::ui::gtk::{markdown, notify};
use black_box::assistant as ai;
use crossbeam::channel::Sender;
use gtk4::{self as gtk, prelude::*};
use kutility::gtk::{bridge_channel, ChMsg};
use kutility::MarginAll;
use parking_lot::RwLock;
use serde_json::Value;

const SEND_ICON: &str = "mail-send-symbolic";
const STOP_ICON: &str = "media-playback-stop-symbolic";

fn is_shift_tab(key: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
  key == gtk::gdk::Key::ISO_Left_Tab || (key == gtk::gdk::Key::Tab && state.contains(gtk::gdk::ModifierType::SHIFT_MASK))
}

fn mode_button_text(mode: ai::Mode) -> String {
  format!("Mode: {}", mode.label())
}

fn shortcuts_tooltip() -> String {
  [
    "Controls",
    "Enter — send",
    "Shift+Enter — newline",
    "Shift+Tab — toggle Ask / Act",
    "Mode button — toggle Ask / Act",
    "Allow writes — enable target changes in Act mode",
    "Send/Stop button — send a message or cancel the current turn",
    "Gear button — connection, rules, and providers",
    "New chat — apply current rules to a fresh conversation",
    "Spinner tooltip — live activity and tool counts",
    "Writes and target control ask for confirmation before running",
  ]
  .join("\n")
}

fn intro_text(mode: ai::Mode, providers_dir: &Path, rules: &ai::Rules) -> String {
  let summary = if mode.is_agent() {
    "Act can inspect the attached target and change it when **Allow writes** is enabled."
  } else {
    "Ask answers from the conversation only. Switch to **Act** for target tools."
  };
  let rules_text = if rules.is_empty() {
    "No custom rules yet. Open **Assistant settings** from the gear button or **Settings → Assistant**, edit the **Rules** tab, and choose **New chat**.".to_string()
  } else {
    let mut out = String::new();
    for (index, rule) in rules.lines().iter().enumerate() {
      out.push_str(&format!("{}. {}\n", index + 1, rule));
    }
    out.push_str("\nThese rules are part of the system context for every reply in this chat.");
    out
  };
  format!("# Muramasa assistant\n\n**{}** · {}\n\n## In this mode\n\n- Ask: read-only advice, no target tools.\n- Act: memory reads, address resolution, disassembly, scans, and module lists.\n- Act writes require **Allow writes** and a per-action confirmation.\n\n## Rules\n\n{}\n\n## Providers\n\nBuilt into `black_box`; add or edit your own providers under **Assistant settings → Providers**, stored in `{}`.\n", mode.label(), summary, rules_text, providers_dir.display())
}

fn push_source(source: &mut String, markdown_text: &str) {
  if !source.is_empty() && !source.ends_with("\n\n") {
    if source.ends_with('\n') {
      source.push('\n');
    } else {
      source.push_str("\n\n");
    }
  }
  source.push_str(markdown_text.trim_end_matches('\n'));
  source.push('\n');
}

fn set_md(buffer: &gtk::TextBuffer, source: &Rc<RefCell<String>>, markdown_text: &str, colours: &EditorSyntaxColors) {
  markdown::set(buffer, markdown_text, colours);
  let mut out = source.borrow_mut();
  out.clear();
  push_source(&mut out, markdown_text);
}

fn append_md(buffer: &gtk::TextBuffer, source: &Rc<RefCell<String>>, markdown_text: &str, colours: &EditorSyntaxColors) {
  markdown::append(buffer, markdown_text, colours);
  push_source(&mut source.borrow_mut(), markdown_text);
}

fn append_message(buffer: &gtk::TextBuffer, source: &Rc<RefCell<String>>, label: &str, chrome: markdown::Chrome, body: &str, colours: &EditorSyntaxColors) {
  markdown::append_chrome(buffer, label, chrome, colours);
  markdown::append(buffer, body, colours);
  let markdown_source = format!("**{label}**\n\n{}", body.trim());
  push_source(&mut source.borrow_mut(), &markdown_source);
}

fn friendly_error(error: &str) -> String {
  let Some((head, raw)) = error.split_once(": ") else {
    return error.to_string();
  };
  let Some(status) = head.strip_prefix("the endpoint returned ") else {
    return error.to_string();
  };
  let Ok(value) = serde_json::from_str::<Value>(raw) else {
    return error.to_string();
  };
  let payload = value.get("error").unwrap_or(&value);
  let message = payload.get("message").and_then(Value::as_str).unwrap_or_default();
  if message.is_empty() {
    return error.to_string();
  }
  let kind = payload.get("type").and_then(Value::as_str).unwrap_or_default();
  let mut out = format!("**{status}**\n\n{message}");
  if !kind.is_empty() {
    out.push_str(&format!("\n\n*{kind}*"));
  }
  out
}

enum AiMsg {
  Done {
    conversation: ai::Conversation,
    text: String,
    tool_calls: usize,
  },
  Cancelled {
    conversation: ai::Conversation,
  },
  Failed {
    conversation: ai::Conversation,
    error: String,
  },
}

enum AssistantEvent {
  Turn(ai::TurnEvent),
  Ai(AiMsg),
  Approval(ai::ApprovalRequest),
}

struct UiApprover {
  tx: Sender<AssistantEvent>,
  cancel: Arc<AtomicBool>,
}

impl ai::Approver for UiApprover {
  fn approve(&self, request: ai::ApprovalRequest) -> ai::ApprovalDecision {
    let (tx, rx) = crossbeam::channel::bounded(1);
    let request = ai::ApprovalRequest { reply: tx, ..request };
    if self.tx.send(AssistantEvent::Approval(request)).is_err() {
      return ai::ApprovalDecision::Deny;
    }
    loop {
      if self.cancel.load(Ordering::Relaxed) {
        return ai::ApprovalDecision::Deny;
      }
      match rx.recv_timeout(Duration::from_millis(100)) {
        Ok(decision) => return decision,
        Err(crossbeam::channel::RecvTimeoutError::Timeout) => {}
        Err(crossbeam::channel::RecvTimeoutError::Disconnected) => return ai::ApprovalDecision::Deny,
      }
    }
  }
}

#[derive(Default)]
struct Activity {
  reads: usize,
  edits: usize,
  controls: usize,
  scans: usize,
  tools: usize,
}

impl Activity {
  fn clear(&mut self) {
    *self = Self::default();
  }

  fn apply_tool(&mut self, name: &str, category: ai::ToolCategory) {
    self.tools += 1;
    match category {
      ai::ToolCategory::Read => {
        self.reads += 1;
        if name.contains("scan") {
          self.scans += 1;
        }
      }
      ai::ToolCategory::Write => self.edits += 1,
      ai::ToolCategory::Control => self.controls += 1,
      ai::ToolCategory::Other => {}
    }
  }

  fn summary(&self) -> String {
    let mut parts = Vec::new();
    if self.reads > 0 {
      parts.push(format!("reads: {}", self.reads));
    }
    if self.edits > 0 {
      parts.push(format!("edits: {}", self.edits));
    }
    if self.scans > 0 {
      parts.push(format!("scans: {}", self.scans));
    }
    if self.controls > 0 {
      parts.push(format!("controls: {}", self.controls));
    }
    if parts.is_empty() {
      "no tools used".to_string()
    } else {
      parts.join(" · ")
    }
  }
}

struct Panel {
  conversation: ai::Conversation,
  cancel: Option<Arc<AtomicBool>>,
  mode: ai::Mode,
}

impl Panel {
  fn busy(&self) -> bool {
    self.cancel.is_some()
  }
}

fn label(text: &str) -> gtk::Label {
  let l = gtk::Label::new(Some(text));
  l.set_xalign(0.0);
  l
}

fn scroll_to_end(scrolled: &gtk::ScrolledWindow) {
  let adj = scrolled.vadjustment().clone();
  gtk::glib::idle_add_local_once(move || {
    let target = (adj.upper() - adj.page_size()).max(adj.lower());
    adj.set_value(target);
  });
}

fn set_activity(spinner: &gtk::Spinner, text: &str, spinning: bool) {
  spinner.set_tooltip_text(Some(text));
  spinner.set_spinning(spinning);
  spinner.set_visible(true);
}

pub fn assistant_window(mwin: &gtk::ApplicationWindow, aps: Arc<RwLock<AppState>>) {
  if crate::ui::gtk::toolkit::toggle_singleton_window(crate::ui::gtk::toolkit::Tool::Assistant) { return; }

  let consts = crate::CONSTS.clone();
  let settings = AssistantConfig::load();
  let colours = aps.read().set.editor_syntax_colors.clone();
  let providers_dir = crate::CONSTS.conf_dir.join("providers");
  let catalog = ai::Catalog::load(Some(&providers_dir));
  for issue in catalog.errors() {
    crate::log!("[ai] provider file {issue}");
  }
  crate::log!("[ai] {} providers ({} built in); user files in {}", catalog.providers().len(), ai::catalog::Catalog::builtin_count(), providers_dir.display());

  let win = gtk::ApplicationWindow::builder()
    .transient_for(mwin)
    .modal(false)
    .resizable(true)
    .title("Assistant")
    .default_width(920)
    .default_height(760)
    .build();
  crate::ui::gtk::toolkit::register_singleton_window(crate::ui::gtk::toolkit::Tool::Assistant, &win);
  let header = crate::ui::gtk::widgets::app_header();
  win.set_titlebar(Some(&header));

  let new_btn = gtk::Button::from_icon_name("document-new-symbolic");
  new_btn.add_css_class("flat");
  new_btn.set_valign(gtk::Align::Center);
  new_btn.set_tooltip_text(Some("New chat"));
  new_btn.update_property(&[gtk::accessible::Property::Label("New chat")]);
  header.pack_start(&new_btn);

  let settings_btn = gtk::Button::from_icon_name("preferences-system-symbolic");
  settings_btn.add_css_class("flat");
  settings_btn.set_valign(gtk::Align::Center);
  settings_btn.set_tooltip_text(Some("Assistant settings: connection, rules, and providers"));
  settings_btn.update_property(&[gtk::accessible::Property::Label("Assistant settings")]);
  header.pack_start(&settings_btn);

  let copy_btn = gtk::Button::with_label("Copy Plain");
  copy_btn.set_tooltip_text(Some("Copy the rendered transcript as plain text"));
  header.pack_start(&copy_btn);

  let copy_md_btn = gtk::Button::with_label("Copy Markdown");
  copy_md_btn.set_tooltip_text(Some("Copy the transcript with its markdown syntax"));
  header.pack_start(&copy_md_btn);

  let root = gtk::Box::new(gtk::Orientation::Vertical, consts.upad as i32);
  root.set_margin_all(consts.margin);
  win.set_child(Some(&root));

  let transcript_buffer = gtk::TextBuffer::new(None);
  let transcript_src = Rc::new(RefCell::new(String::new()));
  let transcript = gtk::TextView::with_buffer(&transcript_buffer);
  transcript.set_editable(false);
  transcript.set_cursor_visible(false);
  transcript.set_wrap_mode(gtk::WrapMode::WordChar);
  transcript.set_left_margin(8);
  transcript.set_right_margin(8);
  transcript.set_top_margin(8);
  transcript.set_bottom_margin(8);
  let transcript_scrolled = gtk::ScrolledWindow::new();
  transcript_scrolled.set_child(Some(&transcript));
  transcript_scrolled.set_hexpand(true);
  transcript_scrolled.set_vexpand(true);
  transcript_scrolled.set_min_content_height(320);
  root.append(&transcript_scrolled);
  set_md(&transcript_buffer, &transcript_src, &intro_text(settings.mode, &providers_dir, &ai::Rules::parse(&settings.rules)), &colours);
  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let buffer_c = transcript_buffer.clone();
    copy_btn.connect_clicked(move |_| {
      let text = buffer_c.text(&buffer_c.start_iter(), &buffer_c.end_iter(), false).to_string();
      if text.is_empty() {
        return;
      }
      kutility::GTKutility::copy_text(text.clone());
      notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", notify::copy_preview(&text)));
    });
  }

  let panel = Rc::new(RefCell::new(Panel { conversation: ai::Conversation::new(ai::context::system_prompt(settings.mode, &ai::Rules::parse(&settings.rules))), cancel: None, mode: settings.mode }));

  let help_icon = gtk::Image::from_icon_name("dialog-information-symbolic");
  help_icon.set_tooltip_text(Some(&shortcuts_tooltip()));
  help_icon.set_valign(gtk::Align::Center);
  help_icon.update_property(&[gtk::accessible::Property::Label("Assistant controls and hotkeys")]);

  let action_btn = gtk::Button::from_icon_name(SEND_ICON);
  action_btn.add_css_class("suggested-action");
  action_btn.set_valign(gtk::Align::Center);
  action_btn.set_sensitive(false);
  action_btn.set_tooltip_text(Some("Send this message (Enter)"));
  action_btn.update_property(&[gtk::accessible::Property::Label("Send message")]);

  let input_buffer = gtk::TextBuffer::new(None);
  let input = gtk::TextView::with_buffer(&input_buffer);
  input.set_wrap_mode(gtk::WrapMode::WordChar);
  input.set_left_margin(8);
  input.set_right_margin(8);
  input.set_top_margin(8);
  input.set_bottom_margin(8);
  input.set_accepts_tab(false);
  let input_scrolled = gtk::ScrolledWindow::new();
  input_scrolled.set_child(Some(&input));
  input_scrolled.set_hexpand(true);
  input_scrolled.set_min_content_height(84);
  input_scrolled.set_max_content_height(200);
  let refresh_action: Rc<dyn Fn()> = {
    let panel_c = panel.clone();
    let input_buffer_c = input_buffer.clone();
    let action_c = action_btn.clone();
    Rc::new(move || {
      if panel_c.borrow().busy() {
        action_c.set_icon_name(STOP_ICON);
        action_c.set_sensitive(true);
        action_c.set_tooltip_text(Some("Stop the current turn"));
        action_c.update_property(&[gtk::accessible::Property::Label("Stop current turn")]);
      } else {
        action_c.set_icon_name(SEND_ICON);
        action_c.set_sensitive(input_buffer_c.char_count() > 0);
        action_c.set_tooltip_text(Some("Send this message (Enter)"));
        action_c.update_property(&[gtk::accessible::Property::Label("Send message")]);
      }
    })
  };
  let input_overlay = gtk::Overlay::new();
  input_overlay.set_child(Some(&input_scrolled));
  input_overlay.set_hexpand(true);
  let input_placeholder = label("Ask a question…");
  input_placeholder.add_css_class("dim-label");
  input_placeholder.set_can_target(false);
  input_placeholder.set_halign(gtk::Align::Start);
  input_placeholder.set_valign(gtk::Align::Start);
  input_placeholder.set_margin_start(8);
  input_placeholder.set_margin_end(8);
  input_placeholder.set_margin_top(8);
  input_overlay.add_overlay(&input_placeholder);
  {
    let placeholder_c = input_placeholder.clone();
    let refresh_c = refresh_action.clone();
    input_buffer.connect_changed(move |buf| {
      placeholder_c.set_visible(buf.char_count() == 0);
      refresh_c();
    });
  }
  root.append(&input_overlay);

  let spinner = gtk::Spinner::new();
  set_activity(&spinner, "Ready", false);
  spinner.update_property(&[gtk::accessible::Property::Label("Assistant activity")]);
  let activity_chip = label("");
  activity_chip.add_css_class("dim-label");
  let footer_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
  footer_spacer.set_hexpand(true);
  let mode_btn = gtk::Button::with_label(&mode_button_text(settings.mode));
  mode_btn.add_css_class("flat");
  mode_btn.set_tooltip_text(Some("Click or press Shift+Tab to switch Ask / Act"));
  mode_btn.update_property(&[gtk::accessible::Property::Label("Switch assistant mode")]);
  let writes_switch = gtk::Switch::new();
  writes_switch.set_state(settings.allow_writes);
  writes_switch.set_valign(gtk::Align::Center);
  writes_switch.set_tooltip_text(Some("Lets the assistant change target memory and scroll rows in Act mode"));
  writes_switch.update_property(&[gtk::accessible::Property::Label("Allow writes")]);
  let writes_box = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  writes_box.append(&label("Allow writes"));
  writes_box.append(&writes_switch);
  writes_box.set_tooltip_text(Some("Lets the assistant change target memory and scroll rows in Act mode"));
  let provider_chip = label("");
  let tools_chip = label("");
  let rules_chip = label("");
  let msgs_chip = label("");
  let footer = gtk::Box::new(gtk::Orientation::Horizontal, consts.ipad);
  footer.set_margin_top(consts.ipad);
  footer.set_hexpand(true);
  footer.append(&spinner);
  footer.append(&activity_chip);
  footer.append(&mode_btn);
  footer.append(&writes_box);
  footer.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  footer.append(&provider_chip);
  footer.append(&gtk::Separator::new(gtk::Orientation::Vertical));
  footer.append(&tools_chip);
  footer.append(&rules_chip);
  footer.append(&msgs_chip);
  footer.append(&footer_spacer);
  footer.append(&help_icon);
  footer.append(&action_btn);
  root.append(&footer);

  let last_error = Rc::new(RefCell::new(String::new()));
  let activity = Rc::new(RefCell::new(Activity::default()));
  let pending_thought = Rc::new(RefCell::new(String::new()));

  let update_footer: Rc<dyn Fn()> = {
    let panel_c = panel.clone();
    let mode_btn_c = mode_btn.clone();
    let provider_chip_c = provider_chip.clone();
    let tools_chip_c = tools_chip.clone();
    let rules_chip_c = rules_chip.clone();
    let writes_box_c = writes_box.clone();
    let writes_switch_c = writes_switch.clone();
    let msgs_chip_c = msgs_chip.clone();
    let dir = providers_dir.clone();
    Rc::new(move || {
      let config = AssistantConfig::load();
      let catalog = ai::Catalog::load(Some(&dir));
      let provider = catalog.provider(&config.provider).cloned();
      let model_allows_tools = provider.as_ref().and_then(|p| p.model(&config.model)).map(|m| m.tools).unwrap_or(true);
      mode_btn_c.set_label(&mode_button_text(config.mode));
      tools_chip_c.set_label(&format!("tools: {}", tools::specs_for(config.mode, model_allows_tools).len()));
      rules_chip_c.set_label(&format!("rules: {}", ai::Rules::parse(&config.rules).len()));
      writes_switch_c.set_state(config.allow_writes);
      writes_box_c.set_sensitive(config.mode.is_agent());
      let writes_tip = if config.mode.is_agent() {
        "Lets the assistant change target memory and scroll rows"
      } else {
        "Switch to Act to allow target writes"
      };
      writes_box_c.set_tooltip_text(Some(writes_tip));
      let provider_name = provider.map(|p| p.name).unwrap_or_else(|| config.provider.clone());
      provider_chip_c.set_label(&format!("{provider_name} · {}", config.model));
      let msgs = panel_c.borrow().conversation.messages().len().saturating_sub(1);
      msgs_chip_c.set_label(&format!("msgs: {msgs}"));
    })
  };

  let set_mode: Rc<dyn Fn(ai::Mode)> = {
    let update_c = update_footer.clone();
    let win_c = win.clone();
    let aps_c = aps.clone();
    Rc::new(move |next| {
      let mut config = AssistantConfig::load();
      config.mode = next;
      match config.save() {
        Ok(()) => crate::log!("[ai] mode set to {}", next.as_str()),
        Err(e) => notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", e)),
      }
      update_c();
    })
  };
  let toggle_mode: Rc<dyn Fn()> = {
    let set_c = set_mode.clone();
    Rc::new(move || {
      let next = AssistantConfig::load().mode.toggle();
      set_c(next);
    })
  };
  win.connect_is_active_notify({
    let update_c = update_footer.clone();
    move |_| update_c()
  });
  mode_btn.connect_clicked({
    let toggle_c = toggle_mode.clone();
    move |_| toggle_c()
  });
  writes_switch.connect_state_set({
    let update_c = update_footer.clone();
    let win_c = win.clone();
    let aps_c = aps.clone();
    move |_, state| {
      let mut config = AssistantConfig::load();
      config.allow_writes = state;
      match config.save() {
        Ok(()) => crate::log!("[ai] allow writes set to {}", config.allow_writes),
        Err(e) => notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", e)),
      }
      update_c();
      gtk::glib::Propagation::Proceed
    }
  });
  update_footer();

  settings_btn.connect_clicked({
    let win_c = win.clone();
    let update_c = update_footer.clone();
    move |_| crate::ui::gtk::wins::assistant_config::assistant_settings_dialog(win_c.upcast_ref::<gtk::Window>(), update_c.clone())
  });

  {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let source_c = transcript_src.clone();
    copy_md_btn.connect_clicked(move |_| {
      let text = source_c.borrow().clone();
      if text.is_empty() {
        return;
      }
      kutility::GTKutility::copy_text(text.clone());
      notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", notify::copy_preview(&text)));
    });
  }

  let start_chat: Rc<dyn Fn(&str)> = {
    let panel_c = panel.clone();
    let transcript_c = transcript_buffer.clone();
    let source_c = transcript_src.clone();
    let update_c = update_footer.clone();
    let spinner_c = spinner.clone();
    let input_c = input.clone();
    let colours_c = colours.clone();
    let refresh_c = refresh_action.clone();
    let dir = providers_dir.clone();
    let last_error_c = last_error.clone();
    let activity_c = activity.clone();
    let pending_thought_c = pending_thought.clone();
    Rc::new(move |status_text| {
      let config = AssistantConfig::load();
      let rules = ai::Rules::parse(&config.rules);
      let mode = config.mode;
      {
        let mut p = panel_c.borrow_mut();
        p.conversation = ai::Conversation::new(ai::context::system_prompt(mode, &rules));
        p.mode = mode;
      }
      set_md(&transcript_c, &source_c, &intro_text(mode, &dir, &rules), &colours_c);
      last_error_c.borrow_mut().clear();
      activity_c.borrow_mut().clear();
      pending_thought_c.borrow_mut().clear();
      set_activity(&spinner_c, status_text, false);
      update_c();
      refresh_c();
      input_c.grab_focus();
    })
  };
  new_btn.connect_clicked({
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let start_c = start_chat.clone();
    move |_| {
      if panel_c.borrow().busy() {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", "Stop the current turn before starting a new chat."));
        return;
      }
      start_c("Ready");
    }
  });

  let (tx, rx) = crossbeam::channel::unbounded::<AssistantEvent>();

  let send_now: Rc<dyn Fn()> = {
    let win_c = win.clone();
    let aps_c = aps.clone();
    let panel_c = panel.clone();
    let tx_c = tx.clone();
    let input_buffer_c = input_buffer.clone();
    let transcript_c = transcript_buffer.clone();
    let source_c = transcript_src.clone();
    let transcript_scrolled_c = transcript_scrolled.clone();
    let colours_c = colours.clone();
    let update_c = update_footer.clone();
    let spinner_c = spinner.clone();
    let refresh_c = refresh_action.clone();
    let dir = providers_dir.clone();
    let activity_c = activity.clone();
    let pending_thought_c = pending_thought.clone();
    Rc::new(move || {
      if panel_c.borrow().busy() {
        return;
      }
      let text = input_buffer_c.text(&input_buffer_c.start_iter(), &input_buffer_c.end_iter(), false).to_string();
      let text = text.trim().to_string();
      if text.is_empty() {
        return;
      }
      let settings = AssistantConfig::load();
      let catalog = ai::Catalog::load(Some(&dir));
      let provider = catalog.provider(&settings.provider).cloned();
      let base_url = settings.base_url.trim().to_string();
      if base_url.is_empty() {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", "Set the endpoint in Assistant settings before sending."));
        return;
      }
      let model = settings.model.trim().to_string();
      if model.is_empty() {
        notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", "Set a model in Assistant settings before sending."));
        return;
      }
      let mode = settings.mode;
      {
        let mut p = panel_c.borrow_mut();
        if p.mode != mode {
          p.conversation = ai::Conversation::new(ai::context::system_prompt(mode, &ai::Rules::parse(&settings.rules)));
          p.mode = mode;
        }
      }
      let api_key = catalog.api_key(&settings.provider, &settings.api_key);
      let model_allows_tools = provider.as_ref().and_then(|p| p.model(&model)).map(|m| m.tools).unwrap_or(true);
      let config = ai::Config {
        base_url,
        api_key,
        model: model.clone(),
        mode,
        temperature: settings.temperature,
        timeout: Duration::from_secs(settings.timeout_secs.max(5)),
      };
      let allow_writes = settings.allow_writes && mode.is_agent();

      append_message(&transcript_c, &source_c, "YOU", markdown::Chrome::User, &text, &colours_c);
      scroll_to_end(&transcript_scrolled_c);
      input_buffer_c.set_text("");
      activity_c.borrow_mut().clear();
      pending_thought_c.borrow_mut().clear();

      let cancel = Arc::new(AtomicBool::new(false));
      {
        let mut p = panel_c.borrow_mut();
        p.conversation.push_user(text);
        p.cancel = Some(cancel.clone());
      }
      update_c();
      refresh_c();
      set_activity(&spinner_c, "Waiting for the model…", true);

      let mut conversation = std::mem::replace(&mut panel_c.borrow_mut().conversation, ai::Conversation::without_system());
      let specs = tools::specs_for(mode, model_allows_tools);
      let host_tools = tools::HostTools::new(aps_c.clone(), specs, mode, model_allows_tools);
      let dispatcher = ai::Dispatcher::new(Box::new(host_tools));
      let tx_t = tx_c.clone();
      let (event_tx, event_rx) = crossbeam::channel::unbounded::<ai::TurnEvent>();
      let tx_events = tx_t.clone();
      std::thread::spawn(move || {
        while let Ok(event) = event_rx.recv() {
          let _ = tx_events.send(AssistantEvent::Turn(event));
        }
      });
      let context = ai::TurnContext::with_events(cancel.clone(), event_tx)
        .with_approver(Arc::new(UiApprover { tx: tx_t.clone(), cancel: cancel.clone() }))
        .with_policy(ai::ToolPolicy { allow_writes, allow_control: mode.is_agent() });
      crate::log!("[ai] turn requested: provider {} mode {} model {} at {}", settings.provider, mode.as_str(), config.model, config.base_url);
      std::thread::spawn(move || {
        let client = match ai::Client::new(config) {
          Ok(client) => client,
          Err(e) => {
            let _ = tx_t.send(AssistantEvent::Ai(AiMsg::Failed { conversation, error: e.message().to_string() }));
            return;
          }
        };
        let outcome = ai::run_turn(&client, &mut conversation, &dispatcher, &context);
        let msg = match outcome {
          Ok(ai::TurnOutcome::Done(turn)) => AiMsg::Done { conversation, text: turn.text, tool_calls: turn.tool_calls },
          Ok(ai::TurnOutcome::Cancelled) => AiMsg::Cancelled { conversation },
          Err(e) => AiMsg::Failed { conversation, error: e.message().to_string() },
        };
        let _ = tx_t.send(AssistantEvent::Ai(msg));
      });
    })
  };

  let cancel_turn: Rc<dyn Fn()> = {
    let panel_c = panel.clone();
    let spinner_c = spinner.clone();
    let refresh_c = refresh_action.clone();
    Rc::new(move || {
      if let Some(cancel) = panel_c.borrow().cancel.clone() {
        cancel.store(true, Ordering::Relaxed);
        set_activity(&spinner_c, "Stopping…", true);
        refresh_c();
      }
    })
  };

  action_btn.connect_clicked({
    let panel_c = panel.clone();
    let send_f = send_now.clone();
    let cancel_f = cancel_turn.clone();
    move |_| {
      if panel_c.borrow().busy() {
        cancel_f();
      } else {
        send_f();
      }
    }
  });

  {
    let f = send_now.clone();
    let toggle_c = toggle_mode.clone();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| {
      if is_shift_tab(key, state) {
        toggle_c();
        return gtk::glib::Propagation::Stop;
      }
      if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
        if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
          return gtk::glib::Propagation::Proceed;
        }
        f();
        return gtk::glib::Propagation::Stop;
      }
      gtk::glib::Propagation::Proceed
    });
    input.add_controller(keys);
  }

  {
    let panel_c = panel.clone();
    let transcript_c = transcript_buffer.clone();
    let source_c = transcript_src.clone();
    let transcript_scrolled_c = transcript_scrolled.clone();
    let spinner_c = spinner.clone();
    let activity_chip_c = activity_chip.clone();
    let win_c = win.clone();
    let aps_c = aps.clone();
    let colours_c = colours.clone();
    let update_c = update_footer.clone();
    let refresh_c = refresh_action.clone();
    let last_error_c = last_error.clone();
    let activity_c = activity.clone();
    let pending_thought_c = pending_thought.clone();
    bridge_channel(rx, Duration::from_millis(100), move |chmsg| match chmsg {
      ChMsg::Data(AssistantEvent::Turn(event)) => {
        match event {
          ai::TurnEvent::ToolStarted { name, arguments, .. } => {
            activity_c.borrow_mut().apply_tool(&name, ai::ToolCategory::for_name(&name));
            let body = format!("{name} {}", preview(&arguments));
            append_message(&transcript_c, &source_c, "TOOL", markdown::Chrome::Tool, &body, &colours_c);
            scroll_to_end(&transcript_scrolled_c);
            crate::log!("[ai] tool {body}");
          }
          ai::TurnEvent::ToolFinished { outcome, .. } => {
            let label = match outcome {
              ai::ToolOutcome::Ok => "done",
              ai::ToolOutcome::Denied => "denied",
              ai::ToolOutcome::Error => "failed",
            };
            set_activity(&spinner_c, &format!("Tool {label} · {}", activity_c.borrow().summary()), true);
          }
          ai::TurnEvent::ThoughtDelta { text } => pending_thought_c.borrow_mut().push_str(&text),
          ai::TurnEvent::TextDelta { .. } => set_activity(&spinner_c, "Receiving answer…", true),
          ai::TurnEvent::Progress { label, .. } => set_activity(&spinner_c, &label, true),
          ai::TurnEvent::TurnDone { .. } => {
            let summary = activity_c.borrow().summary();
            activity_chip_c.set_label(&summary);
            set_activity(&spinner_c, &format!("Ready — {summary}"), false);
          }
          ai::TurnEvent::Cancelled | ai::TurnEvent::Failed { .. } => {
            let summary = activity_c.borrow().summary();
            activity_chip_c.set_label(&summary);
          }
          _ => {}
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Data(AssistantEvent::Approval(request)) => {
        let ai::ApprovalRequest { action, description, options, reply, .. } = request;
        let allow = options.iter().find(|option| !option.is_reject()).map(|option| option.id.clone());
        let dialog = gtk::AlertDialog::builder()
          .modal(true)
          .message(format!("Allow {action}?"))
          .detail(description)
          .buttons(["Cancel", "Allow"])
          .default_button(1)
          .cancel_button(0)
          .build();
        dialog.choose(Some(&win_c), None::<&gtk::gio::Cancellable>, move |response| {
          let decision = if response == Ok(1) {
            allow.map(ai::ApprovalDecision::Option).unwrap_or(ai::ApprovalDecision::Allow)
          } else {
            ai::ApprovalDecision::Deny
          };
          let _ = reply.send(decision);
        });
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Data(AssistantEvent::Ai(msg)) => {
        match msg {
          AiMsg::Done { conversation, text, tool_calls } => {
            {
              let mut p = panel_c.borrow_mut();
              p.conversation = conversation;
              p.cancel = None;
            }
            let body = if text.trim().is_empty() { "(the assistant produced no text)".to_string() } else { text };
            last_error_c.borrow_mut().clear();
            append_message(&transcript_c, &source_c, "ASSISTANT", markdown::Chrome::Assistant, &body, &colours_c);
            scroll_to_end(&transcript_scrolled_c);
            update_c();
            refresh_c();
            let summary = activity_c.borrow().summary();
            activity_chip_c.set_label(&summary);
            let activity = if tool_calls == 0 { "Ready".to_string() } else { format!("Ready — {summary}") };
            set_activity(&spinner_c, &activity, false);
          }
          AiMsg::Cancelled { conversation } => {
            {
              let mut p = panel_c.borrow_mut();
              p.conversation = conversation;
              p.cancel = None;
            }
            last_error_c.borrow_mut().clear();
            append_message(&transcript_c, &source_c, "ASSISTANT", markdown::Chrome::Assistant, "(stopped)", &colours_c);
            scroll_to_end(&transcript_scrolled_c);
            update_c();
            refresh_c();
            set_activity(&spinner_c, "Stopped", false);
            crate::log!("[ai] turn cancelled");
          }
          AiMsg::Failed { conversation, error } => {
            {
              let mut p = panel_c.borrow_mut();
              p.conversation = conversation;
              p.cancel = None;
            }
            let repeated = *last_error_c.borrow() == error;
            *last_error_c.borrow_mut() = error.clone();
            let label = if repeated { "ERROR · REPEATED" } else { "ERROR" };
            let body = if repeated { "The same error repeated.".to_string() } else { friendly_error(&error) };
            append_message(&transcript_c, &source_c, label, markdown::Chrome::Error, &body, &colours_c);
            scroll_to_end(&transcript_scrolled_c);
            update_c();
            refresh_c();
            set_activity(&spinner_c, "The turn failed", false);
            crate::log!("[ai] turn failed: {error}");
            notify::notify(&win_c, &aps_c, kutility::UIMessage::new("Assistant", error));
          }
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Tick => {
        let thought = std::mem::take(&mut *pending_thought_c.borrow_mut());
        if !thought.trim().is_empty() {
          append_message(&transcript_c, &source_c, "THOUGHT", markdown::Chrome::Muted, thought.trim(), &colours_c);
          scroll_to_end(&transcript_scrolled_c);
          set_activity(&spinner_c, "Thinking…", true);
        }
        gtk::glib::ControlFlow::Continue
      }
      ChMsg::Closed => gtk::glib::ControlFlow::Break,
    });
  }

  win.present();
  input.grab_focus();
}

fn preview(args: &str) -> String {
  let one_line: String = args.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
  let trimmed = one_line.trim();
  if trimmed.chars().count() <= 120 {
    trimmed.to_string()
  } else {
    let mut out: String = trimmed.chars().take(120).collect();
    out.push('…');
    out
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_tool_preview_stays_on_one_line() {
    assert_eq!(preview("{\n  \"address\": \"0x10\"\n}"), "{   \"address\": \"0x10\" }");
  }

  #[test]
  fn a_long_tool_preview_is_clipped() {
    let long = "x".repeat(400);
    let out = preview(&long);
    assert_eq!(out.chars().count(), 121);
    assert!(out.ends_with('…'));
  }

  #[test]
  fn active_rules_are_visible_in_the_context() {
    let rules = ai::Rules::parse("- Use CE templates.\n- Never guess an address.");
    let text = intro_text(ai::Mode::Agent, Path::new("/providers"), &rules);
    assert!(text.contains("## Rules\n\n1. Use CE templates.\n2. Never guess an address.\n"));
    assert!(text.contains("part of the system context"));
  }

  #[test]
  fn the_intro_is_grouped_into_sections() {
    let ask = intro_text(ai::Mode::Chat, Path::new("/tmp/providers"), &ai::Rules::default());
    assert!(ask.starts_with("# Muramasa assistant\n\n**Ask** · "));
    assert!(ask.contains("## In this mode\n\n- Ask:"));
    assert!(ask.contains("## Rules\n\nNo custom rules yet."));
    assert!(ask.contains("## Providers\n\nBuilt into `black_box`"));
    assert!(ask.contains("`/tmp/providers`"));

    assert!(!ask.contains("MCP"));

    let act = intro_text(ai::Mode::Agent, Path::new("/tmp/providers"), &ai::Rules::default());
    assert!(act.starts_with("# Muramasa assistant\n\n**Act** · "));
    assert!(act.contains("**Allow writes** is enabled"));
  }

  #[test]
  fn an_endpoint_error_is_shown_without_the_raw_json() {
    let raw = "the endpoint returned 429 Too Many Requests: {\"type\":\"error\",\"error\":{\"type\":\"FreeUsageLimitError\",\"message\":\"Free usage limit reached.\"}}";
    assert_eq!(friendly_error(raw), "**429 Too Many Requests**\n\nFree usage limit reached.\n\n*FreeUsageLimitError*");
  }

  #[test]
  fn an_unstructured_error_is_kept_verbatim() {
    assert_eq!(friendly_error("the endpoint is offline"), "the endpoint is offline");
  }

  #[test]
  fn shift_tab_recognises_the_keysym_gtk_sends() {
    let shift = gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(is_shift_tab(gtk::gdk::Key::ISO_Left_Tab, shift));
    assert!(is_shift_tab(gtk::gdk::Key::Tab, shift));
    assert!(is_shift_tab(gtk::gdk::Key::ISO_Left_Tab, gtk::gdk::ModifierType::empty()));
    assert!(!is_shift_tab(gtk::gdk::Key::Tab, gtk::gdk::ModifierType::empty()));
  }

  #[test]
  fn mode_button_is_labelled_as_a_mode() {
    assert_eq!(mode_button_text(ai::Mode::Chat), "Mode: Ask");
    assert_eq!(mode_button_text(ai::Mode::Agent), "Mode: Act");
  }

  #[test]
  fn hover_help_lists_the_assistant_controls() {
    let help = shortcuts_tooltip();
    for expected in ["Enter — send", "Shift+Enter — newline", "Shift+Tab — toggle Ask / Act", "Allow writes", "Send/Stop button", "Gear button", "New chat", "Spinner tooltip — live activity and tool counts", "Writes and target control ask for confirmation before running"] {
      assert!(help.contains(expected), "missing {expected}");
    }
  }

  #[test]
  fn transcript_renders_markdown_and_keeps_source() {
    let source = intro_text(ai::Mode::Chat, Path::new("/providers"), &ai::Rules::default());
    let rendered = markdown::render(&source);
    let rendered_text = markdown::plain(&rendered);
    assert!(!rendered_text.contains('#'));
    assert!(!rendered_text.contains("**"));
    assert!(source.contains("## In this mode"));
    assert!(!source.contains("Agent can"));
    assert!(rendered.iter().any(|f| f.text == "Muramasa assistant" && f.styles.contains(&markdown::Style::Heading(1))));
    assert!(rendered.iter().any(|f| f.text == "Ask" && f.styles.contains(&markdown::Style::Strong)));
    assert!(rendered.iter().any(|f| f.text == "black_box" && f.styles.contains(&markdown::Style::Code)));

    let mut copied = String::new();
    push_source(&mut copied, &source);
    push_source(&mut copied, "**You**\n\nhello");
    assert!(copied.starts_with("# Muramasa assistant"));
    assert!(copied.contains("**Ask**"));
    assert!(copied.contains("`black_box`"));
    assert!(copied.contains("**You**\n\nhello"));
  }
}
