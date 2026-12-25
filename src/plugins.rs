//! Where script-editor templates come from.
//!
//! Every template in this program is served by a wasm component in the plugins
//! folder. The one that ships inside the executable is deployed there on launch,
//! so that folder is the single place a template can come from and a user can
//! drop their own component in beside it.
//!
//! Two decisions here are worth stating, because both were tempting to get
//! backwards:
//!
//! * A plugin that fails to load is reported and skipped, never fatal. The
//!   templates are a convenience; refusing to start a debugger because one file
//!   in a folder is wrong would be a worse program than one without templates.
//! * Loading happens once, lazily, and the result is kept. Re-reading the folder
//!   every time the script editor opens would re-compile every component on
//!   every open, and a user who replaces a plugin would see the change appear
//!   and disappear depending on how many editors they had open.
//!
//! # Where the template text went
//!
//! A template is a *name* first. The text is produced by a second call, `render`,
//! which may stop and ask the user a question first -- a script template cannot
//! be rendered until it knows what the script is called. So nothing here holds
//! template bodies: this module holds the bytes it loaded, and [`render`] hands
//! those to a fresh instance with a prompter that can actually open a window.
//! That is why the loaded `Plugin`s themselves are not kept: a `Store` is `Send`
//! but not `Sync`, and the right home for a render that blocks on a dialog is a
//! worker thread with its own instance.
//!
//! # Why the language is a string
//!
//! The plugin sends the language its template is written in, as *it* spells it
//! ("ce", "lua", ...). The set of languages is this application's to decide, and
//! a plugin written before the next language existed must still load and serve
//! nothing for it rather than fail. Comparison is case-insensitive, so a plugin
//! that spells "CE" matches an editor that says "ce".

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

/// The editor languages, in dropdown order, and the canonical spelling a plugin
/// is matched against.
///
/// A string per language rather than an enum, because it is the plugin's own
/// spelling from `Template::language` that is compared, not a value this
/// program produced.
pub fn lang_name(lang: u32) -> &'static str {
  match lang {
    0 => "bbs",
    1 => "ce",
    2 => "rhai",
    _ => "lua",
  }
}

/// One template as offered to the user, with the plugin it came from.
///
/// The plugin's file stem travels with the template because two plugins can
/// serve templates with the same name, and the picker has to be able to tell
/// them apart. It is not shown unless more than one plugin loaded -- with a
/// single plugin the qualifier is noise, and it is noise on every row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
  pub plugin: String,
  pub name: String,
  pub shortcut: String,
  /// The editor language this template is for, as the plugin spelled it.
  pub language: String,
}

/// What one run of the loader did, so launch can report it and the editor can
/// draw from it without asking again.
#[derive(Clone, Debug, Default)]
pub struct Set {
  /// Templates from every plugin that loaded, in file order.
  pub templates: Vec<Template>,
  /// How many plugins loaded. Not the same as "how many files are in the
  /// folder": a file that failed is not a plugin.
  pub plugin_count: usize,
  /// One line per failure: `<file>: <why>`. Never empty when a file failed, and
  /// never a reason to stop loading the rest.
  pub errors: Vec<String>,
  /// One line per built-in this run wrote or replaced. Empty on every launch
  /// after the first, which is the case that matters: a line written on every
  /// launch is a line nobody reads.
  pub deployed: Vec<String>,
}

/// The loaded set, plus what is needed to render from it later: the plugin's own
/// bytes, so a render call can build a fresh instance on a worker thread instead
/// of re-reading the folder (which would observe a plugin that was replaced
/// between launch and first use -- an inconsistency this memoised set exists to
/// forbid) or sharing one instance across threads (which `Store` forbids).
struct Loaded {
  set: Set,
  /// `file_stem -> the bytes that `set` was built from`.
  by_stem: HashMap<String, Vec<u8>>,
}

static LOADED: LazyLock<Mutex<Option<Arc<Loaded>>>> = LazyLock::new(|| Mutex::new(None));

fn ensure_loaded() -> Arc<Loaded> {
  let mut guard = LOADED.lock();
  if guard.is_none() {
    *guard = Some(Arc::new(load_into(crate::CONSTS.plugins_dir.clone())));
  }
  guard.clone().unwrap_or_else(|| unreachable!("the lock was just filled"))
}

/// Load the plugins, once, and return what was found.
///
/// Safe to call from anywhere and as often as you like; the work happens on the
/// first call. The result is cloned out rather than handed back as a guard
/// because every caller wants to look at it and then get on with something else,
/// and holding a `MutexGuard` across UI code is how a deadlocked UI happens.
pub fn templates() -> Set {
  ensure_loaded().set.clone()
}

fn load_into(dir: std::path::PathBuf) -> Loaded {
  let mut set = Set::default();
  let mut by_stem = HashMap::new();

  // Deployment first, so a first launch has something to load. Failing to
  // deploy is not fatal either: a read-only config folder still gets to use
  // whatever the user put there by hand, and the built-in templates are simply
  // unavailable, which the dropdown shows honestly rather than pretending.
  let (changed, failures) = deploy_builtins(&dir);
  set.deployed = changed;
  set.errors.extend(failures);

  let (loaded, bad) = black_box::plugin::load_all(&dir);
  for (file, err) in bad {
    set.errors.push(format!("{file}: {err}"));
  }

  for p in &loaded {
    // The bytes are re-read rather than taken from the loader, which hands back
    // an instance but not the file. One extra read on the launch path of a
    // folder of a handful of small files, to make every later `render` a single
    // call instead of a directory walk.
    if let Ok(bytes) = std::fs::read(dir.join(format!("{}.wasm", p.file_stem))) {
      by_stem.insert(p.file_stem.clone(), bytes);
    }
    for t in &p.templates {
      set.templates.push(Template {
        plugin: p.file_stem.clone(),
        name: t.name.clone(),
        shortcut: t.shortcut.clone(),
        language: t.language.clone(),
      });
    }
  }
  set.plugin_count = loaded.len();
  Loaded { set, by_stem }
}

/// Deploy what we ship into `dir`, then load it.
///
/// The directory is a parameter rather than read from `CONSTS` inside, so this
/// can be run against a scratch folder. The whole path -- deploy, load, flatten,
/// count -- is exactly what a mistake anywhere in it would produce an empty or
/// wrong picker for, and it is worth being able to run it without touching the
/// user's real config directory.
fn load_from(dir: &std::path::Path) -> Set {
  load_into(dir.to_path_buf()).set
}

/// One line per built-in that actually changed on disk, and nothing for the ones
/// that did not.
///
/// A deploy that changed nothing produces no line, which is what happens on
/// every launch after the first. Writing a line then would mean the log says
/// something every time and therefore says nothing.
///
/// The two lists are separate because they are not the same kind of thing: one
/// is a note about something that worked, the other is a complaint. Filing them
/// together would mean the caller cannot report a failure without also claiming
/// a success.
fn deploy_builtins(dir: &std::path::Path) -> (Vec<String>, Vec<String>) {
  let mut changed = Vec::new();
  let mut failed = Vec::new();
  for (name, outcome) in black_box::plugin::deploy_all(dir) {
    match outcome {
      // Silence is the point: the overwhelmingly common case, on every launch
      // after the first.
      Ok(black_box::plugin::Deployed::AlreadyCurrent) => {}
      Ok(black_box::plugin::Deployed::Installed) => changed.push(format!("{name}: installed")),
      Ok(black_box::plugin::Deployed::Replaced { was, now }) => changed.push(format!("{name}: replaced {was} with {now}")),
      // Said out loud rather than hidden, because a plugin that is newer than
      // the program running it is the one case here that is a mismatch the
      // user needs to know about.
      Ok(black_box::plugin::Deployed::KeptNewer { was, now }) => failed.push(format!("{name}: kept the installed {was}, but this build ships {now}")),
      Err(e) => failed.push(format!("{name}: {e}")),
    }
  }
  (changed, failed)
}

/// Load the plugins now and say anything that went wrong.
///
/// Called once from `main`, which means the first script-editor open does not
/// pay for the load -- and, more to the point, means a broken plugin is
/// reported at launch rather than the first time someone happens to open the
/// editor and wonders why the picker is empty.
///
/// Loading is still lazy and memoised underneath, so calling this is not a
/// special case: it is the same work, done earlier.
pub fn report_on_launch(win: &gtk4::ApplicationWindow, aps: &std::sync::Arc<parking_lot::RwLock<crate::AppState>>) {
  let set = templates();
  crate::log!("[plugins] {} plugin(s), {} template(s) from {}", set.plugin_count, set.templates.len(), crate::CONSTS.plugins_dir.display());
  for line in &set.deployed {
    crate::log!("[plugins] {line}");
  }
  for line in &set.errors {
    crate::log!("[plugins] FAILED {line}");
  }
  // One toast, not one per failure. A folder of three broken components should
  // say so once; three toasts stack over each other and the first one is the
  // only one anyone reads.
  if !set.errors.is_empty() {
    let head = if set.templates.is_empty() {
      format!("{} plugin(s) would not load, so there are no templates. See the log.", set.errors.len())
    } else {
      format!("{} plugin(s) would not load; {} template(s) are still available.", set.errors.len(), set.templates.len())
    };
    crate::ui::gtk::notify::notify(win, aps, kutility::UIMessage::new("Plugins", head));
  }
}

/// What the script editor's dropdown should show, in order, from an already
/// loaded set, for one editor language.
///
/// Row 0 is always the placeholder, so a freshly opened editor has nothing
/// selected and picking nothing inserts nothing. That is deliberate: a picker
/// whose first row is a real template is a picker that inserts a template by
/// accident the first time anyone touches it.
///
/// A template's name is qualified with its plugin only when more than one plugin
/// loaded. With one, the qualifier is on every row to disambiguate nothing, and
/// the rows are the user's to read.
///
/// The rows never contain a template in a different language, because the
/// language a template belongs to is the plugin's claim and the picker is where
/// that claim has to be honoured. The editor asks for rows for the language it
/// is currently editing, and that is also the index space [`row_template_from`]
/// resolves against -- the two functions must be handed the *same* language or a
/// row resolves to the wrong template.
pub fn rows_from(set: &Set, lang: u32) -> Vec<String> {
  let want = lang_name(lang);
  let mut out = Vec::new();
  for t in set.templates.iter().filter(|t| t.language.eq_ignore_ascii_case(want)) {
    out.push(label_for(set, t));
  }
  out
}

/// What one template reads as in a row: its name, or its name behind its plugin's
/// when there is more than one plugin to tell apart.
///
/// Spelled once because [`template_rows`] and [`rows_from`] both have to apply the
/// same rule, and a row list that qualifies where the menu does not is a menu
/// showing two identical labels where the list promised one and one.
fn label_for(set: &Set, t: &Template) -> String {
  if set.plugin_count > 1 { format!("{}  —  {}", t.plugin, t.name) } else { t.name.clone() }
}

/// The template behind row `index` of [`rows_from`], within one editor language.
///
/// Index-based, and therefore only as good as [`rows_from`] being the list it
/// indexes *for the same language*. The two are kept honest by a test that walks
/// every row of one against the other, because a picker whose row 3 is a
/// different template than its label says inserts the wrong thing into a script.
///
/// There is no placeholder row and no reserved index. There used to be one, and
/// it existed for a reason that has gone away: a `DropDown` emits
/// `notify::selected` for its own initial state, so a picker built on one had to
/// open holding a row that stood for nothing, or opening the editor spliced a
/// body into the script. The templates are offered as menu items now, which are
/// actions rather than selections, so there is no state to misread and nothing
/// for a placeholder to hold back.
pub fn row_template_from(set: &Set, lang: u32, index: u32) -> Option<Template> {
  let want = lang_name(lang);
  set.templates.iter().filter(|t| t.language.eq_ignore_ascii_case(want)).nth(index as usize).cloned()
}

/// One row of the template submenu: the text on it, the action it fires, and the
/// template that action has to insert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateRow {
  pub label: String,
  pub action: String,
  pub plugin: String,
  pub name: String,
}

/// The window action one template row fires.
///
/// Separate from the code that builds the row because a test has to be able to
/// name an action without building a menu to find its name, and two format
/// strings for one id is one of them being wrong.
pub fn template_id(lang: u32, index: usize) -> String {
  format!("template-{}-{}", lang, index)
}

/// Every template [`rows_from`] would show for `lang`, each carrying the template
/// it resolves to.
///
/// This is [`rows_from`] and [`row_template_from`] walked together instead of
/// beside each other, because the thing that can go wrong is not a wrong label or
/// a wrong template but the two disagreeing -- and a caller holding one widget
/// cannot be asked to compare them. The menu is built from this, and the test that
/// matters is here rather than in the widget code.
///
/// The action id carries the language as well as the row index, and it has to.
/// An id is registered once on the window and then kept, so an id that named only
/// the index would be claimed by row 0 of whichever language the editor opened
/// on; the next language's row 0 would find the id taken, keep the action that
/// was already there, and go on inserting the *first* language's template while
/// displaying the new one's label. Both halves are in the id because both are
/// what the action stands for.
pub fn template_rows(lang: u32) -> Vec<TemplateRow> {
  template_rows_from(&ensure_loaded().set, lang)
}

/// [`template_rows`] against a `Set` the caller already has, so a test can ask
/// the question against a set it built rather than against whatever happens to be
/// installed on the machine running it.
pub fn template_rows_from(set: &Set, lang: u32) -> Vec<TemplateRow> {
  let want = lang_name(lang);
  set
    .templates
    .iter()
    .filter(|t| t.language.eq_ignore_ascii_case(want))
    .enumerate()
    .map(|(i, t)| TemplateRow {
      label: label_for(set, t),
      action: template_id(lang, i),
      plugin: t.plugin.clone(),
      name: t.name.clone(),
    })
    .collect()
}

/// [`rows_from`] over the process-wide set.
pub fn rows_for(lang: u32) -> Vec<String> {
  rows_from(&ensure_loaded().set, lang)
}

/// [`row_template_from`] over the process-wide set.
pub fn row_template(lang: u32, index: u32) -> Option<Template> {
  row_template_from(&ensure_loaded().set, lang, index)
}

/// Render a template, on whatever thread you are on, blocking while it asks.
///
/// This is the one function that talks to a person, so the caller is expected to
/// be a worker thread: `render` loads a fresh instance and calls into it, and a
/// plugin may stop and ask the user a question in the middle. The prompter is
/// the application's -- it has to put a window on the GTK thread, and this module
/// does not know how windows work.
///
/// The bytes come from the memoised load, which is the point of keeping them:
/// the templates shown in the picker and the text a render produces are two
/// observations of the *same* plugin. Rendering always reloads the component
/// (a fresh instance on a worker, never one shared across threads), and that is
/// cheap because wasmtime caches compiled modules in the process engine.
///
/// `machine` is the snapshot the render's placeholders are filled from -- the
/// attached process, its modules and symbols, the selected address -- and the
/// caller builds it, because the facts live in this program's own session state
/// and not in anything a plugin or this module can see. A caller with no
/// session passes [`black_box::Machine::default`] and every fact comes back
/// empty, which is what a template becomes when nothing is attached.
pub fn render(file_stem: &str, name: &str, prompter: Arc<dyn black_box::plugin::Prompter>, machine: black_box::Machine) -> Result<String, String> {
  let loaded = ensure_loaded();
  let bytes = loaded
    .by_stem
    .get(file_stem)
    .ok_or_else(|| format!("`{file_stem}` did not load, so it cannot render anything"))?
    .clone();
  black_box::plugin::render(black_box::plugin::engine(), file_stem, &bytes, name, prompter, machine).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  fn tpl(plugin: &str, name: &str, language: &str) -> Template {
    Template { plugin: plugin.into(), name: name.into(), shortcut: String::new(), language: language.into() }
  }

  /// No action id ever means two different templates, whatever language the
  /// editor is on.
  ///
  /// This is the failure this pins, and it is invisible from inside one menu:
  /// the id carries the row index, and an action is registered on the window once
  /// and then kept, so if the id does not also carry the language then row 0 of
  /// the second language claims an id row 0 of the first already owns -- and the
  /// menu goes on displaying the new language's label while inserting the old
  /// language's template. Both rows read correctly on screen. The script gets
  /// the wrong one.
  ///
  /// Walked across every language rather than one at a time, for the same reason.
  #[test]
  fn one_action_id_never_means_two_templates() {
    let set = Set {
      templates: vec![
        tpl("ce-plugin", "first", "ce"),
        tpl("ce-plugin", "second", "ce"),
        tpl("lua-plugin", "first", "lua"),
        tpl("other", "rhai only", "rhai"),
      ],
      plugin_count: 2,
      ..Set::default()
    };

    // Two templates of different languages are allowed the same *name*; they are
    // not allowed the same action.
    let mut meaning: HashMap<String, (String, String)> = HashMap::new();
    for lang in 0..4u32 {
      for row in template_rows_from(&set, lang) {
        let what = (row.plugin.clone(), row.name.clone());
        if let Some(prev) = meaning.insert(row.action.clone(), what.clone()) {
          assert_eq!(prev, what, "action {} means both {prev:?} and {what:?}", row.action);
        }
      }
    }

    // The id is a function of the language and the index, and of nothing else --
    // so a language moving produces a different action rather than a reused one.
    assert_ne!(template_id(1, 0), template_id(3, 0));
    assert_eq!(template_id(1, 0), template_id(1, 0));
  }

  /// A row's label, its action, and the template that action inserts are the
  /// same template, on every row, for every language.
  ///
  /// The other half of the same walk. The action pairing is pinned above because
  /// it is the subtle one; this pins the ordinary one -- that the plugin
  /// qualifier is applied the same way in [`template_rows`] as in [`rows_from`],
  /// so the menu and the row list cannot offer two different labels for one
  /// template.
  #[test]
  fn a_row_names_the_template_its_action_inserts() {
    for set in [
      Set::default(),
      Set { templates: vec![tpl("only", "lone", "ce")], plugin_count: 1, ..Set::default() },
      Set {
        templates: vec![tpl("first", "same", "ce"), tpl("second", "same", "ce"), tpl("first", "lua one", "lua")],
        plugin_count: 2,
        ..Set::default()
      },
    ] {
      for lang in 0..4u32 {
        let rows = rows_from(&set, lang);
        let trows = template_rows_from(&set, lang);
        assert_eq!(trows.len(), rows.len(), "lang {lang}: the menu and the row list disagree on how many: {rows:?} / {trows:?}");
        for (i, (label, trow)) in rows.iter().zip(trows.iter()).enumerate() {
          assert_eq!(label, &trow.label, "lang {lang} row {i}");
          assert_eq!(trow.action, template_id(lang, i), "lang {lang} row {i} fires the wrong id");
          assert!(label.contains(&trow.name), "lang {lang} row {i} reads {label:?} but inserts {:?}", trow.name);
          let behind = row_template_from(&set, lang, i as u32).expect("a row that resolves to nothing");
          assert_eq!((behind.plugin, behind.name), (trow.plugin.clone(), trow.name.clone()), "lang {lang} row {i}");
        }
        // One past the end is not a row, in the menu's numbering either.
        assert_eq!(trows.last().map(|r| r.action.clone()), Some(template_id(lang, rows.len().saturating_sub(1))).filter(|_| !rows.is_empty()));
      }
    }
  }

  /// One plugin's rows are not decorated. The qualifier is noise when there is
  /// nothing to disambiguate.
  #[test]
  fn a_single_plugins_rows_are_not_qualified() {
    let set = Set { templates: vec![tpl("asm-script-templates", "AOB", "ce")], plugin_count: 1, ..Set::default() };
    assert_eq!(rows_from(&set, 1), vec!["AOB".to_string()]);
  }

  /// Two plugins' rows are, because two plugins can serve the same name.
  #[test]
  fn rows_are_qualified_when_more_than_one_plugin_loaded() {
    let set = Set {
      templates: vec![tpl("first", "AOB", "ce"), tpl("second", "AOB", "ce")],
      plugin_count: 2,
      ..Set::default()
    };
    let rows = rows_from(&set, 1);
    assert!(rows[0].contains("first") && rows[0].contains("AOB"), "row 0 does not name its plugin: {rows:?}");
    assert!(rows[1].contains("second") && rows[1].contains("AOB"), "row 1 does not name its plugin: {rows:?}");
    // And the two rows are actually distinguishable, which is the whole reason
    // for qualifying them. Two identical labels would be a worse picker than
    // no picker.
    assert_ne!(rows[0], rows[1], "two plugins' identically named templates render as the same row: {rows:?}");
  }

  /// Every template serves under exactly one language. That the language lives
  /// in the template is the contract, so a set built by hand has to behave the
  /// same way the loader's set does: a template whose language is not the one
  /// being edited must not appear in the rows, and must not be reachable by an
  /// index into them.
  #[test]
  fn a_template_shows_only_under_its_own_language() {
    let set = Set {
      templates: vec![tpl("p", "CE one", "CE"), tpl("p", "lua one", "lua"), tpl("p", "ce two", "ce"), tpl("p", "bbs one", "bbs")],
      plugin_count: 1,
      ..Set::default()
    };
    // "CE" and "ce" are the same language: comparison is case-insensitive.
    let ce_rows = rows_from(&set, 1);
    let want: Vec<String> = vec!["CE one".to_string(), "ce two".to_string()];
    assert_eq!(ce_rows, want, "the ce rows: {ce_rows:?}");
    assert_eq!(row_template_from(&set, 1, 1).map(|t| t.name), Some("ce two".into()));

    // A language with nothing behind it has no rows at all.
    let rhai_rows = rows_from(&set, 2);
    assert!(rhai_rows.is_empty(), "rhai should have no rows: {rhai_rows:?}");
    assert_eq!(row_template_from(&set, 2, 0), None, "rhai row 0 resolves to a template: {rhai_rows:?}");

    // The lua rows and the ce rows are different index spaces even though the
    // templates are in one flat list.
    assert_eq!(row_template_from(&set, 3, 0).map(|t| t.name), Some("lua one".into()));
  }

  /// The whole path, against a scratch folder: deploy, load, flatten, count.
  ///
  /// Every other test here takes a hand-built `Set`, which means each of them
  /// would still pass if `load_from` returned nothing at all. This one starts
  /// from an empty directory and ends holding the built-in plugin's templates,
  /// so a mistake anywhere in the chain -- a field that moved, a plugin count
  /// that stopped being set, a directory that is not the one that was deployed
  /// into -- shows up as an empty picker.
  ///
  /// It is the only test here that touches a filesystem, and it touches a
  /// temporary one: a test that deployed into the user's real config directory
  /// would be a test that cannot be run twice.
  #[test]
  fn a_fresh_folder_yields_the_builtin_plugins_templates() {
    let dir = std::env::temp_dir().join("muramasa-app-plugins-test");
    let _ = std::fs::remove_dir_all(&dir);
    // Not created: deploying is what is supposed to create it.
    assert!(!dir.exists(), "the scratch folder was left over from a previous run");

    let loaded = load_into(dir.clone());
    let set = loaded.set;

    assert!(set.errors.is_empty(), "a first run into an empty folder reported errors: {:?}", set.errors);
    assert_eq!(set.plugin_count, 1, "expected exactly the one built-in plugin: {set:?}");
    assert!(!set.templates.is_empty(), "the built-in plugin loaded and served nothing: {set:?}");
    assert_eq!(set.deployed.len(), 1, "expected one line for the one plugin that changed on disk: {:?}", set.deployed);

    // The templates carry the plugin they came from, which is what makes a
    // two-plugin picker possible. A blank here would silently produce
    // unqualified rows.
    assert!(set.templates.iter().all(|t| !t.plugin.is_empty()), "a template has no plugin name: {:?}", set.templates);
    assert!(set.templates.iter().all(|t| !t.name.is_empty()), "a template has no name: {:?}", set.templates);
    assert!(set.templates.iter().all(|t| !t.language.is_empty()), "a template has no language: {:?}", set.templates);

    // The rows it produces resolve back to those same templates, in one
    // language at a time. The shipped plugin serves ce and lua templates, so
    // both of those languages have rows and bbs has none.
    for lang in [0u32, 1, 2, 3] {
      let rows = rows_from(&set, lang);
      if lang == 0 || lang == 2 {
        assert!(rows.is_empty(), "language {lang} has no templates and should serve no rows: {rows:?}");
        continue;
      }
      assert!(!rows.is_empty(), "language {lang} served no templates: {rows:?}");
      for i in 0..rows.len() {
        assert!(row_template_from(&set, lang, i as u32).is_some(), "row {i} ({} in lang {lang}) resolves to nothing", rows[i]);
        assert_eq!(
          row_template_from(&set, lang, i as u32).map(|t| t.language.eq_ignore_ascii_case(lang_name(lang))),
          Some(true),
          "row {i} resolves to a template of another language"
        );
      }
    }

    let _ = std::fs::remove_dir_all(&dir);
  }

  /// A second run changes nothing on disk, so it says nothing.
  ///
  /// The reason this matters is the quiet one: a deploy that rewrote an
  /// identical file on every launch would leave a log line saying so on every
  /// launch, which is what makes a log line stop being read.
  #[test]
  fn a_second_run_over_the_same_folder_reports_nothing_changed() {
    let dir = std::env::temp_dir().join("muramasa-app-plugins-twice");
    let _ = std::fs::remove_dir_all(&dir);
    let first = load_from(&dir);
    assert_eq!(first.deployed.len(), 1, "the first run should have installed something: {:?}", first);

    let second = load_from(&dir);
    assert!(second.deployed.is_empty(), "the second run claimed to have changed something: {:?}", second.deployed);
    assert!(second.errors.is_empty(), "the second run reported errors: {:?}", second.errors);
    assert_eq!(second.templates, first.templates, "the second run served different templates than the first");
    let _ = std::fs::remove_dir_all(&dir);
  }

  /// The two functions agree, on every row, for a set that has both an empty
  /// plugin list and a full one.
  ///
  /// This is the pairing that has to hold: the row list is what the user sees
  /// and the index is what the code resolves it by. A row that renders a
  /// template and resolves to a different one inserts the wrong script.
  ///
  /// The index space is the whole row list with nothing reserved in it. Row 0 is
  /// a real template, so an empty set answers no rows at all and every row that
  /// does exist has to answer for itself.
  #[test]
  fn every_row_resolves_to_the_template_it_names() {
    for set in [
      Set::default(),
      Set { templates: (0..3).map(|i| tpl("p", &format!("T{i}"), "ce")).collect(), plugin_count: 1, ..Set::default() },
      Set {
        templates: vec![tpl("a", "Same", "ce"), tpl("b", "Same", "ce"), tpl("a", "Other", "ce")],
        plugin_count: 2,
        ..Set::default()
      },
    ] {
      let lang = 1u32;
      let rows = rows_from(&set, lang);
      let want = set.templates.iter().filter(|t| t.language.eq_ignore_ascii_case(lang_name(lang))).count();
      assert_eq!(rows.len(), want, "row count does not match the template count for lang {lang}: {rows:?}");
      // The row always names the template. It names the plugin only when there
      // is more than one to tell apart, which is the same rule `rows_from`
      // applies -- restated here so a change to one without the other is a
      // failing test rather than a row that quietly stops being findable.
      let qualify = set.plugin_count > 1;
      for (i, label) in rows.iter().enumerate() {
        let got = row_template_from(&set, lang, i as u32).unwrap_or_else(|| panic!("row {i} ({label}) resolves to nothing"));
        assert!(label.contains(&got.name), "row {i} reads {label:?} but resolves to {}", got.name);
        assert_eq!(
          label.contains(&got.plugin),
          qualify,
          "row {i} reads {label:?} and resolves to {} / {}; the plugin is named={} but more_than_one={qualify}", got.plugin, got.name, qualify
        );
      }
      // Past the end is nothing, not a panic and not a wrap-around.
      assert_eq!(row_template_from(&set, lang, rows.len() as u32), None);
      assert_eq!(row_template_from(&set, lang, u32::MAX), None);
    }
  }
}
