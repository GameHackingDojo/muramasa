//! Modular console logging.
//!
//! Every console line this app and its libraries print is expected to start
//! with a bracketed tag -- `[scan]`, `[dbg_thread] WriteMemory addr=...`,
//! `[trace] step=17 ...`.  That tag is all this module needs to know, which
//! buys two things: a library can start (or stop) tagging without a change
//! here, and a module can be added or removed without touching a single call
//! site.  `black_box` prints through plain `eprintln!` and is picked up for
//! free.
//!
//! Each module owns a set of line prefixes plus a toggle.  The stderr tee in
//! `main.rs` asks [`passes`] once per line and drops the line from the console
//! and the debug-log window when its module is off.  The session log file still
//! receives everything, deliberately: a toggle is a statement about what you
//! want to *read*, while the full record is what makes a stall like the script
//! activation one diagnosable after the fact.
//!
//! A line that matches no module always passes.  A new tag somewhere in the
//! codebase therefore shows up by default instead of silently disappearing,
//! which is the only safe default for something that did not exist when this
//! table was written.  `every_log_tag_in_the_tree_is_claimed_by_a_module`
//! exists to keep that from quietly becoming untrue.
//!
//! When several prefixes match the same line the longest wins.  That is what
//! lets `[dbg_thread] WriteMemory ...` sit in its own module while
//! `[dbg_thread] TakeDbg: ...` stays in the parent, without the entries having
//! to be kept in a hand-ordered list.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// A titled section of the toggles UI.
pub struct Group {
  /// Stable id; only used inside this table.
  pub key: &'static str,
  /// Label shown in the toggles UI.
  pub name: &'static str,
}

/// One toggleable logging module.
pub struct Module {
  /// Stable id written to the config file.  Never renamed: a rename would
  /// silently discard the user's saved choice for that module.
  pub key: &'static str,
  /// Label shown in the toggles UI.
  pub name: &'static str,
  /// Key of the owning [`Group`].
  pub group: &'static str,
  /// Console-line prefixes owned by this module.
  pub prefixes: &'static [&'static str],
  /// Whether the module logs when the config expresses no opinion.  Chosen to
  /// reproduce the old `SPAM_PREFIXES` behaviour for everything that list
  /// covered, so upgrading changes nothing until a toggle is used.
  pub default_on: bool,
}

const G_DEBUGGER: &str = "debugger";
const G_MEMORY: &str = "memory";
const G_SCAN: &str = "scan";
const G_LIST: &str = "list";
const G_PROCESS: &str = "process";
const G_APP: &str = "app";

/// Sections of the toggles UI, in display order.
pub const GROUPS: &[Group] = &[
  Group { key: G_DEBUGGER, name: "Debugger" },
  Group { key: G_MEMORY, name: "Memory" },
  Group { key: G_SCAN, name: "Scan" },
  Group { key: G_LIST, name: "Scroll list" },
  Group { key: G_PROCESS, name: "Process" },
  Group { key: G_APP, name: "Application" },
];
/// Every module, grouped and in display order within each group.
///
/// The `default_on` choices worth stating: the per-operation chatter that used to
/// be dropped by `SPAM_PREFIXES` (`trace-steps`, `dbg-writes`, `mm-write`,
/// `mm-alloc`, `dbg-write`) is off, as is the other per-write noise this table
/// newly exposes (`mm-handles`, `ce-host`, `ce-alloc`, `list-widget`,
/// `breakpoint`, `inject`).  Everything that reports state, failure or progress
/// is on, because that is what a bug report needs.
pub const MODULES: &[Module] = &[
  // -- Debugger ------------------------------------------------------------
  Module {
    key: "disasm",
    name: "Disassembler",
    group: G_DEBUGGER,
    prefixes: &["[disasm]", "[disasm-wheel]"],
    default_on: true,
  },
  Module {
    key: "analyse",
    name: "Analysis",
    group: G_DEBUGGER,
    prefixes: &["[analyse]"],
    default_on: true,
  },
  Module {
    key: "hex",
    name: "Hex view",
    group: G_DEBUGGER,
    prefixes: &["[hex]"],
    default_on: true,
  },
  Module {
    key: "stack",
    name: "Stack view",
    group: G_DEBUGGER,
    prefixes: &["[stack]"],
    default_on: true,
  },
  Module {
    key: "trace",
    name: "Trace control",
    group: G_DEBUGGER,
    prefixes: &["[trace]"],
    default_on: true,
  },
  Module {
    // Per-step.  The single loudest source of scrollback in a long trace.
    key: "trace-steps",
    name: "Trace per-step",
    group: G_DEBUGGER,
    prefixes: &["[trace] step="],
    default_on: false,
  },
  Module {
    key: "dbg",
    name: "Debugger core",
    group: G_DEBUGGER,
    prefixes: &["[dbg", "[try_wait_for_event]", "[refresh_cb]"],
    default_on: true,
  },
  Module {
    key: "accessor",
    name: "Target accessor",
    group: G_DEBUGGER,
    prefixes: &["[Accessor"],
    default_on: true,
  },
  Module {
    // Fires once per breakpoint hit, including each step-over leg.
    key: "breakpoint",
    name: "Breakpoint hits",
    group: G_DEBUGGER,
    prefixes: &["[bp]", "[dbg::step_over_bp]"],
    default_on: false,
  },
  Module {
    key: "resolve-addresses",
    name: "Resolve addresses",
    group: G_DEBUGGER,
    prefixes: &["[resolve-addresses]"],
    default_on: false,
  },
  Module {
    key: "dbg-thread",
    name: "Debugger thread",
    group: G_DEBUGGER,
    prefixes: &["[dbg_thread]", "[DbgHandle]"],
    default_on: true,
  },
  Module {
    key: "dbg-writes",
    name: "Debugger thread writes",
    group: G_DEBUGGER,
    prefixes: &["[dbg_thread] WriteMemory"],
    default_on: false,
  },
  Module {
    key: "dbg-write",
    name: "Debugger write path",
    group: G_DEBUGGER,
    prefixes: &["[dbg::write_bytes]"],
    default_on: false,
  },

  // -- Memory --------------------------------------------------------------
  Module {
    key: "mm",
    name: "Memory access",
    group: G_MEMORY,
    prefixes: &["[mm]", "[mm::", "[test_simple_shellcode]", "[wait_for_trap_stop]"],
    default_on: true,
  },
  Module {
    // One line per opened/reused handle; a bulk read produces dozens.
    key: "mm-handles",
    name: "Memory handle cache",
    group: G_MEMORY,
    prefixes: &["[mm] cache", "[mm] opened fresh handle", "[mm] release"],
    default_on: false,
  },
  Module {
    key: "mm-write",
    name: "Memory writes",
    group: G_MEMORY,
    prefixes: &["[mm::write]"],
    default_on: false,
  },
  Module {
    key: "mm-alloc",
    name: "Memory allocation",
    group: G_MEMORY,
    prefixes: &["[mm::allocate", "[mm::deallocate"],
    default_on: false,
  },
  Module {
    key: "mm-pool",
    name: "Memory pool",
    group: G_MEMORY,
    prefixes: &["[pool]"],
    default_on: true,
  },
  Module {
    key: "probe",
    name: "Target probe",
    group: G_MEMORY,
    prefixes: &["[probe]", "[mrm]"],
    default_on: true,
  },

  // -- Scan ----------------------------------------------------------------
  Module {
    key: "scan",
    name: "Scan",
    group: G_SCAN,
    prefixes: &["[scan]"],
    default_on: true,
  },
  Module {
    key: "rescan",
    name: "Rescan",
    group: G_SCAN,
    prefixes: &["[rescan]"],
    default_on: true,
  },
  Module {
    key: "pointer-scan",
    name: "Pointer scan",
    group: G_SCAN,
    prefixes: &["[ptr]"],
    default_on: true,
  },
  Module {
    key: "scan-sessions",
    name: "Scan restore",
    group: G_SCAN,
    prefixes: &["[scanner-idle]", "[restore]"],
    default_on: true,
  },
  // -- Scroll list ---------------------------------------------------------
  Module {
    key: "list",
    name: "List",
    group: G_LIST,
    prefixes: &["[scroll]", "[scroll-refresh]"],
    default_on: true,
  },
  Module {
    key: "scripts",
    name: "Scripts",
    group: G_LIST,
    prefixes: &["[script]", "[Script", "[Section:", "[data]"],
    default_on: true,
  },
  Module {
    key: "ce-lua",
    name: "CE Lua",
    group: G_LIST,
    prefixes: &["[ce-lua]", "[CE-Lua]"],
    default_on: true,
  },
  Module {
    key: "ce-asm",
    name: "Assembler errors",
    group: G_LIST,
    prefixes: &["[asm]"],
    default_on: true,
  },
  Module {
    // One block per `{$lua}` / `alloc(` call, plus the caves a failed run gives back.
    key: "ce-alloc",
    name: "Script allocations",
    group: G_LIST,
    prefixes: &["[CeEngine::Alloc]", "[alloc]"],
    default_on: false,
  },
  Module {
    // Printed once per read or write that goes through the script host.
    key: "ce-host",
    name: "Script host dispatch",
    group: G_LIST,
    prefixes: &["[Host"],
    default_on: false,
  },
  Module {
    key: "ce-wasm",
    name: "WebAssembly engine",
    group: G_LIST,
    prefixes: &["[wasm]"],
    default_on: true,
  },
  Module {
    key: "list-external-edit",
    name: "External editor",
    group: G_LIST,
    prefixes: &["[ExEdit]"],
    default_on: true,
  },
  Module {
    key: "list-widget",
    name: "List widget plumbing",
    group: G_LIST,
    prefixes: &["[vlist]", "[handle_scrl]", "[wheel]"],
    default_on: false,
  },
  Module {
    key: "ct-import",
    name: "Scroll list import",
    group: G_LIST,
    prefixes: &["[ct import]"],
    default_on: true,
  },

  // -- Process -------------------------------------------------------------
  Module {
    key: "worker",
    name: "Worker",
    group: G_PROCESS,
    prefixes: &["[worker]"],
    default_on: true,
  },
  Module {
    // How a captured launch recipe is rebuilt and how a relaunched target ends.
    key: "pm",
    name: "Process launch",
    group: G_PROCESS,
    prefixes: &["[pm]"],
    default_on: true,
  },
  Module {
    key: "proc-window",
    name: "Process window",
    group: G_PROCESS,
    prefixes: &["[procwin]", "[proc_window]"],
    default_on: true,
  },
  Module {
    key: "attach",
    name: "Attach",
    group: G_PROCESS,
    prefixes: &["[attach]", "[resident-prompt]"],
    default_on: true,
  },
  Module {
    key: "detach",
    name: "Detach",
    group: G_PROCESS,
    prefixes: &["[detach]", "[take_dbg]", "[stop_dbg]", "[shutdown]", "[terminate]"],
    default_on: true,
  },
  Module {
    // Post-mortem cleanup: the crash prompt and the stale-pid termination.
    key: "crash-cleanup",
    name: "Crash cleanup",
    group: G_PROCESS,
    prefixes: &["[crash-cleanup]"],
    default_on: true,
  },
  Module {
    key: "status",
    name: "Target status",
    group: G_PROCESS,
    prefixes: &["[status]", "[check_alive]"],
    default_on: true,
  },
  Module {
    key: "run-script",
    name: "Script run",
    group: G_PROCESS,
    prefixes: &["[RunScript]"],
    default_on: true,
  },
  Module {
    key: "symbols",
    name: "Symbol resolution",
    group: G_PROCESS,
    prefixes: &["[load_native_symbols]"],
    default_on: true,
  },
  Module {
    // Only the linux injector is this loud; kept off by default everywhere so
    // the same config behaves the same on both platforms.
    key: "inject",
    name: "Injector",
    group: G_PROCESS,
    prefixes: &["[inject", "[diag]", "[overlay_host]"],
    default_on: false,
  },

  // -- Application ---------------------------------------------------------
  Module {
    // What the host does with a command the in-target overlay filed: a pause, a
    // scan, a capture release.  One line per action, and only when it fails.
    key: "overlay",
    name: "Overlay",
    group: G_APP,
    prefixes: &["[overlay]"],
    default_on: true,
  },
  Module {
    key: "hotkeys",
    name: "Hotkeys",
    group: G_APP,
    prefixes: &["[hotkeys]", "[hotkey]"],
    default_on: true,
  },
  Module {
    // One line per message the user was shown, whatever its presentation.
    key: "notify",
    name: "Notifications",
    group: G_APP,
    prefixes: &["[notify]"],
    default_on: true,
  },
  Module {
    key: "assistant",
    name: "Assistant",
    group: G_APP,
    prefixes: &["[ai]"],
    default_on: true,
  },
  Module {
    key: "settings",
    name: "Settings",
    group: G_APP,
    prefixes: &["[settings]", "[plugins]", "[log]", "[themes]"],
    default_on: true,
  },
  Module {
    // Font registration runs once at start-up and never again.
    key: "startup",
    name: "Start-up",
    group: G_APP,
    prefixes: &["[fonts]"],
    default_on: false,
  },
];

/// Bit `i` of the mask is `MODULES[i]`.
const N: usize = MODULES.len();

/// The whole address budget of the mask.  Exceeding it would alias two modules
/// onto one toggle, which is worse than not compiling.
const _: () = assert!(N <= 64);

/// Which modules are on.  One atomic, so a toggle is a single fetch-op and the
/// per-line check in the log tee is a single load with no lock on the hot path.
static ENABLED: AtomicU64 = AtomicU64::new(0);

fn bit(i: usize) -> u64 { 1u64 << i }

fn default_mask() -> u64 {
  let mut mask = 0u64;
  for (i, module) in MODULES.iter().enumerate() {
    if module.default_on {
      mask |= bit(i);
    }
  }
  mask
}

fn index_of(key: &str) -> Option<usize> {
  MODULES.iter().position(|m| m.key == key)
}

fn group_mask(group: &str) -> u64 {
  let mut mask = 0u64;
  for (i, module) in MODULES.iter().enumerate() {
    if module.group == group {
      mask |= bit(i);
    }
  }
  mask
}

/// Index of the module that owns `line`, or `None` when nothing claims it.
///
/// Longest prefix wins, so a module can carve a narrower slice out of a tag
/// that another module also matches.
pub(crate) fn owner_of(line: &str) -> Option<usize> {
  let mut best: Option<(usize, usize)> = None;
  for (i, module) in MODULES.iter().enumerate() {
    for prefix in module.prefixes {
      if line.starts_with(prefix) && best.is_none_or(|(best_len, _)| prefix.len() > best_len) {
        best = Some((prefix.len(), i));
      }
    }
  }
  best.map(|(_, i)| i)
}

/// Whether `line` should reach the console and the debug-log window.
///
/// The session log file does not consult this; see the module docs.
pub fn passes(line: &str) -> bool {
  match owner_of(line) {
    Some(i) => ENABLED.load(Ordering::Acquire) & bit(i) != 0,
    None => true,
  }
}

/// Apply persisted overrides on top of the compiled-in defaults.  Call once,
/// before anything can log.
pub fn init(overrides: &BTreeMap<String, bool>) {
  let mut mask = default_mask();
  for (key, on) in overrides {
    match index_of(key) {
      Some(i) => {
        if *on {
          mask |= bit(i);
        } else {
          mask &= !bit(i);
        }
      }
      // An unknown key means a module that has since been renamed or removed.
      // Dropping it is the only reading that does something sensible: there is
      // nothing left to switch on.
      None => {}
    }
  }
  ENABLED.store(mask, Ordering::Release);
}

/// The overrides worth persisting: every module whose state differs from its
/// `default_on`.
///
/// Storing only deviations is what lets a module added in a later build pick up
/// its own default instead of inheriting whatever this build happened to ship.
pub fn overrides() -> BTreeMap<String, bool> {
  let mask = ENABLED.load(Ordering::Acquire);
  let mut out = BTreeMap::new();
  for (i, module) in MODULES.iter().enumerate() {
    let on = mask & bit(i) != 0;
    if on != module.default_on {
      out.insert(module.key.to_string(), on);
    }
  }
  out
}

pub fn enabled(key: &str) -> bool {
  match index_of(key) {
    Some(i) => ENABLED.load(Ordering::Acquire) & bit(i) != 0,
    // Not a known module: nothing can be switched off for it.
    None => true,
  }
}

pub fn set_enabled(key: &str, on: bool) {
  if let Some(i) = index_of(key) {
    if on {
      ENABLED.fetch_or(bit(i), Ordering::AcqRel);
    } else {
      ENABLED.fetch_and(!bit(i), Ordering::AcqRel);
    }
  }
}

/// What a group's members currently add up to, for a tri-state toggle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupState {
  AllOn,
  Mixed,
  AllOff,
}

pub fn group_state(group: &str) -> GroupState {
  let group = group_mask(group);
  let on = group & ENABLED.load(Ordering::Acquire);
  if on == group {
    GroupState::AllOn
  } else if on == 0 {
    GroupState::AllOff
  } else {
    GroupState::Mixed
  }
}

pub fn set_group(group: &str, on: bool) {
  let group = group_mask(group);
  if group == 0 {
    return;
  }
  if on {
    ENABLED.fetch_or(group, Ordering::AcqRel);
  } else {
    ENABLED.fetch_and(!group, Ordering::AcqRel);
  }
}

pub fn reset_to_defaults() {
  ENABLED.store(default_mask(), Ordering::Release);
}

/// The modules belonging to `group`, in display order.
pub fn modules_in(group: &str) -> impl Iterator<Item = &'static Module> {
  MODULES.iter().filter(move |m| m.group == group)
}
#[cfg(test)]
mod tests {
  use super::*;

  /// The mask is process-global, so anything that writes it has to run alone.
  static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

  fn key_of(line: &str) -> Option<&'static str> {
    owner_of(line).map(|i| MODULES[i].key)
  }

  #[test]
  fn longest_prefix_wins() {
    // Both "[trace]" and "[trace] step=" match; the narrower one owns it.
    assert_eq!(key_of("[trace] start: pid=1"), Some("trace"));
    assert_eq!(key_of("[trace] step=17 rip=0x0 len=1 fc=None"), Some("trace-steps"));
    assert_eq!(key_of("[dbg_thread] TakeDbg: done"), Some("dbg-thread"));
    assert_eq!(key_of("[dbg_thread] WriteMemory addr=0x1 len=4"), Some("dbg-writes"));
    assert_eq!(key_of("[mm] something else"), Some("mm"));
    assert_eq!(key_of("[mm] cache hit pid=4"), Some("mm-handles"));
    assert_eq!(key_of("[mm] release: CLOSING handle 7 for pid 4"), Some("mm-handles"));
  }

  #[test]
  fn unregistered_lines_have_no_owner() {
    assert_eq!(key_of("hello world"), None);
    assert_eq!(key_of("[not-a-module] hi"), None);
    // Case-sensitive: [Script] and [script] are different tags but both are
    // claimed, and nothing else should be.
    assert_eq!(key_of("[Script] refused a second activation"), Some("scripts"));
    assert_eq!(key_of("[script] template failed"), Some("scripts"));
    // A prefix without its closing bracket still matches, as the old
    // SPAM_PREFIXES entries relied on.
    assert_eq!(key_of("[mm::allocate_paused] pid=2"), Some("mm-alloc"));
    assert_eq!(key_of("[mm::deallocate] pid=2"), Some("mm-alloc"));
  }

  #[test]
  fn every_group_is_declared_and_every_module_belongs_to_one() {
    for module in MODULES {
      assert!(
        GROUPS.iter().any(|g| g.key == module.group),
        "module {} names unknown group {}",
        module.key,
        module.group
      );
    }
    // A group with no modules would render as a dead header.
    for group in GROUPS {
      assert!(
        MODULES.iter().any(|m| m.group == group.key),
        "group {} has no modules",
        group.key
      );
    }
  }

  #[test]
  fn keys_are_unique_and_every_prefix_is_a_tag() {
    let mut keys: Vec<&str> = MODULES.iter().map(|m| m.key).collect();
    let count = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), count, "duplicate module key");
    for module in MODULES {
      assert!(!module.name.is_empty(), "{} has no label", module.key);
      assert!(!module.prefixes.is_empty(), "{} claims no prefixes", module.key);
      for prefix in module.prefixes {
        assert!(prefix.starts_with('['), "{}: prefix {prefix:?} is not a tag", module.key);
      }
    }
  }

  #[test]
  fn defaults_match_the_old_spam_list() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init(&BTreeMap::new());
    // Every prefix the removed SPAM_PREFIXES const covered, off by default.
    for spam in ["[mm::write]", "[mm::allocate", "[mm::deallocate", "[dbg::write_bytes]", "[dbg_thread] WriteMemory", "[trace] step="] {
      let sample = format!("{spam} some trailing text");
      assert!(!passes(&sample), "{} should be hidden by default", spam);
    }
    // And a line that used to survive untouched still does.
    assert!(passes("[scan] count = 10 | 1.2s"));
    assert!(passes("plain unprefixed line"));
  }

  #[test]
  fn toggling_is_per_module_and_overrides_round_trip() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init(&BTreeMap::new());

    assert!(passes("[disasm] re-syncing syntax"));
    assert!(passes("[mm] something"));
    assert!(!passes("[mm] cache hit pid=4"));

    set_enabled("disasm", false);
    assert!(!passes("[disasm] re-syncing syntax"));
    // Its neighbour in the same group is untouched.
    assert!(passes("[hex][diag] first hex_dump"));
    assert!(passes("[mm] something"));

    // Both groups hold modules that are off by default, so "mixed" is their
    // resting state, not a sign that anything went wrong.
    assert_eq!(group_state(G_DEBUGGER), GroupState::Mixed);
    assert_eq!(group_state(G_MEMORY), GroupState::Mixed);

    set_group(G_DEBUGGER, false);
    assert!(!passes("[disasm] re-syncing syntax"));
    assert!(!passes("[hex][diag] first hex_dump"));
    assert!(!passes("[trace] start: pid=1"));
    assert_eq!(group_state(G_DEBUGGER), GroupState::AllOff);

    // Switching a group on turns the members that default to off on too, which
    // is why the group reads as fully on rather than settling back to mixed.
    set_group(G_DEBUGGER, true);
    assert_eq!(group_state(G_DEBUGGER), GroupState::AllOn);
    assert!(passes("[trace] step=1 rip=0x0"));

    // Only deviations are persisted, and re-applying them reproduces the state.
    set_enabled("disasm", false);
    let saved = overrides();
    assert_eq!(saved.get("disasm"), Some(&false));
    assert!(!saved.contains_key("hex"), "a module left at its default must not be stored");
    init(&saved);
    assert!(!passes("[disasm] re-syncing syntax"));
    assert!(passes("[trace] step=1 rip=0x0"));

    // A module added by a later build keeps its own default, because nothing was
    // stored for it -- which here means the memory group is still mixed.
    assert_eq!(group_state(G_MEMORY), GroupState::Mixed);
    assert!(!passes("[mm] cache hit pid=4"));

    reset_to_defaults();
    assert!(passes("[disasm] re-syncing syntax"));
    assert!(!passes("[trace] step=1 rip=0x0"));
  }

  #[test]
  fn unknown_keys_are_ignored_rather_than_panicking() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut saved = BTreeMap::new();
    saved.insert("a-module-that-no-longer-exists".to_string(), false);
    saved.insert("disasm".to_string(), false);
    init(&saved);
    assert!(!passes("[disasm] re-syncing syntax"));
    assert!(passes("[hex][diag] first hex_dump"));
    assert!(enabled("a-module-that-no-longer-exists"), "unknown keys report on");
    init(&BTreeMap::new());
  }

  /// Every `[tag]` that a printing macro in the tree opens a line with.
  ///
  /// Scanned out of the sources rather than kept in a list beside this test: the
  /// whole point is to catch a tag that no module claims, and a list maintained
  /// by hand would only ever agree with itself.
  #[test]
  fn every_log_tag_in_the_tree_is_claimed_by_a_module() {
    let tags = tags_in_tree();
    // Guards against a scan that reads nothing and passes for the wrong reason:
    // a broken path or an emptied source tree would otherwise make this green.
    assert!(tags.len() > 30, "the scan only found {} tags, so it is probably reading nothing", tags.len());
    for known in ["[scan]", "[dbg_thread]", "[mm::write]", "[disasm]"] {
      assert!(tags.iter().any(|t| t == known), "the scan missed {known}");
    }
    // Either direction counts: normally the tag extends the prefix, but a
    // prefix may name more of the tag than the scanner saw -- `[ct import]` is
    // scanned as `[ct`, because a tag ends at its first space.
    let claimed = |tag: &str| MODULES.iter().any(|m| m.prefixes.iter().any(|p| tag.starts_with(p) || p.starts_with(tag)));
    let unclaimed: Vec<&str> = tags.iter().map(String::as_str).filter(|tag| !claimed(tag)).collect();
    assert!(unclaimed.is_empty(), "no module claims these log tags: {unclaimed:?}");

    // The same check in the other direction.  A prefix that no line in the tree
    // starts with is dead configuration: it shows up as a toggle that appears to
    // control nothing, which is worse than not offering it at all.
    let unused: Vec<&str> = MODULES
      .iter()
      .filter(|m| !tags.iter().any(|tag| m.prefixes.iter().any(|p| tag.starts_with(p) || p.starts_with(tag))))
      .map(|m| m.key)
      .collect();
    assert!(unused.is_empty(), "these modules claim no tag that exists: {unused:?}");
  }

  const PRINTERS: &[&str] = &["log!", "println!", "eprintln!", "print!", "log_mm!"];

  fn tags_in_tree() -> Vec<String> {
    let mut found = std::collections::BTreeSet::new();
    for dir in source_dirs() {
      walk(&dir, &mut found);
    }
    found.into_iter().collect()
  }

  /// The source directories worth scanning: this crate's, plus the `black_box`
  /// crates when they sit next to it as a path dependency.  A missing sibling is
  /// not a failure -- what is guaranteed is that this crate's own tags are always
  /// checked.
  fn source_dirs() -> Vec<std::path::PathBuf> {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut dirs = vec![manifest.join("src")];
    let Ok(entries) = std::fs::read_dir(manifest.join("..").join("black_box")) else {
      return dirs;
    };
    let mut crates: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    crates.sort();
    dirs.extend(crates.into_iter().map(|c| c.join("src")).filter(|s| s.is_dir()));
    dirs
  }

  fn walk(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
      let path = entry.path();
      if path.is_dir() {
        walk(&path, found);
      } else if path.extension().is_some_and(|e| e == "rs") {
        scan(&path, found);
      }
    }
  }

  /// Pick the leading `[tag]` out of each line a printing macro formats.
  ///
  /// The tag runs to the first bracket, quote, backslash, space or paren, and the
  /// closing bracket is kept, because a module prefix is written the way the tag
  /// is written and the test compares the two directly.  An unclosed tag stops
  /// early and stays open, which is exactly how the old spam list spelled
  /// `[mm::allocate`.
  fn scan(path: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let bytes = text.as_bytes();
    for (i, _) in text.match_indices("(\"[") {
      // `(["` also matches an array literal holding a string -- `["data", ..]` --
      // so the macro name has to be the text immediately before the paren, not
      // merely somewhere nearby.
      let before = text[..i].trim_end();
      if !PRINTERS.iter().any(|m| before.ends_with(m)) {
        continue;
      }
      let tag_start = i + 2;
      let mut end = tag_start;
      while end < bytes.len() && !matches!(bytes[end], b']' | b'"' | b'\\' | b' ' | b'(' | b')') {
        end += 1;
      }
      if bytes.get(end) == Some(&b']') {
        end += 1;
      }
      // A tag with an interpolation in it names no module by construction.
      if end - tag_start < 2 || text[tag_start..end].contains(['{', '%']) {
        continue;
      }
      found.insert(text[tag_start..end].to_string());
    }
  }
}