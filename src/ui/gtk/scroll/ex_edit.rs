use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;

pub(crate) fn spawn_external_edit(
  editor_binary: String,
  editor_args: Vec<String>,
  file_path: PathBuf,
  initial_content: String,
  on_change: impl Fn(String) + 'static,
) -> bool {
  if let Err(err) = std::fs::write(&file_path, &initial_content) {
    crate::log!("[ExEdit] write temp file failed: {err}");
    return false;
  }
  let mut args = editor_args;
  args.push(file_path.display().to_string());
  match std::process::Command::new(&editor_binary).args(&args).spawn() {
    Ok(child) => {
      let pid = child.id();
      // ── File watcher via notify ──
      let (evt_tx, evt_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
      let mut watcher: notify::RecommendedWatcher = match notify::recommended_watcher(
        move |res| {
          let _ = evt_tx.send(res);
        },
      ) {
        Ok(w) => w,
        Err(e) => {
          crate::log!("[ExEdit] watcher create failed: {e}");
          return false;
        }
      };
      use notify::Watcher as _;
      if let Err(e) = watcher.watch(&file_path, notify::RecursiveMode::NonRecursive) {
        crate::log!("[ExEdit] watcher watch failed: {e}");
        return false;
      }
      let watcher_hold: Arc<std::sync::Mutex<Option<notify::RecommendedWatcher>>> = Arc::new(std::sync::Mutex::new(Some(watcher)));
      let wh = watcher_hold.clone();
      let file_p = file_path;
      let process_pid = pid;
      gtk::glib::source::timeout_add_local(Duration::from_millis(500), move || {
        let mut changed = false;
        while evt_rx.try_recv().is_ok() {
          changed = true;
        }
        let process_alive = std::process::Command::new("kill")
          .args(["-0", &process_pid.to_string()])
          .status()
          .map(|s| s.success())
          .unwrap_or(false);
        if changed && let Ok(script) = std::fs::read_to_string(&file_p) {
          on_change(script);
        }
        if !process_alive {
          // Editor closed — stop watching
          *wh.lock().unwrap() = None;
          gtk::glib::ControlFlow::Break
        } else {
          gtk::glib::ControlFlow::Continue
        }
      });
      true
    }
    Err(err) => {
      crate::log!("[ExEdit] spawn failed: {err}");
      false
    }
  }
}
