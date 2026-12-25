//! Folding a rendered template into a script that already has one.
//!
//! A rendered template is a whole script, not a fragment: a `{ ... }` header,
//! then `[Enable]`, then `[Disable]`. Two templates dropped into one buffer
//! therefore arrive as two `[Enable]` heads and two `[Disable]` heads, and that
//! is not a script that works. `extract_ce_section` ends a section at the first
//! line that both starts with `[` and ends with `]`, so the second `[Enable]`
//! terminates the first one -- the first template's disable section then runs
//! the *second* template's enable code, in the wrong order, with the wrong
//! allocations already gone.
//!
//! So the incoming text is split the same way the plugin split it, the bodies
//! are concatenated, and the pieces go back with one head each. The split rule
//! here is deliberately the extractor's rule, not a stricter one: if the two
//! disagreed then a merged script would execute a different set of lines than
//! the script it was built from, which is the one failure this module exists to
//! make impossible.

/// One line of a CE script, tagged with where it belongs.
#[derive(Debug, PartialEq)]
enum Part {
  Head,
  Enable,
  Disable,
  Tail,
}

/// A CE script taken apart into the pieces a template contributes to.
#[derive(Debug, Default, PartialEq)]
pub struct Split {
  /// Everything before the first section head: the `{ ... }` header block and
  /// whatever else the author put above it.
  pub head: Vec<String>,
  pub enable: Vec<String>,
  pub disable: Vec<String>,
  /// Anything under a section head we do not name, each head kept with its own
  /// body.
  ///
  /// The head line is part of its section, not decoration: drop it and the body
  /// has no boundary, so it becomes part of whichever section came before it --
  /// for a `[Lua]` block that means the disable code silently grows a tail of
  /// Lua. Preserved verbatim, boundary and all, for the same reason the split
  /// rule matches the extractor's: a merged script has to break where the
  /// extractor breaks, or it is not the same script.
  pub tail: Vec<String>,
}

/// Is this line a section head?
///
/// The extractor's rule, verbatim: a trimmed line that both starts with `[`
/// and ends with `]`. Note this is *not* "is this `[Enable]`" -- `[rbx+8]` on
/// a line of its own would satisfy it too. Matching the extractor exactly is
/// the point; being smarter here would mean splitting a script differently from
/// the thing that runs it.
fn is_section_head(line: &str) -> bool {
  let t = line.trim();
  t.starts_with('[') && t.ends_with(']')
}

/// Which section does this head open?
fn head_part(line: &str) -> Part {
  let t = line.trim();
  let inner = t.trim_start_matches('[').trim_end_matches(']');
  if inner.eq_ignore_ascii_case("enable") {
    Part::Enable
  } else if inner.eq_ignore_ascii_case("disable") {
    Part::Disable
  } else {
    Part::Tail
  }
}

/// Split a CE script into head, `[Enable]`, `[Disable]` and the rest.
///
/// The `[Enable]` and `[Disable]` lines themselves are consumed -- `merge`
/// writes its own, so keeping them would leave two of each. Every other head
/// line is kept, in `tail`, with its body under it.
pub fn split(text: &str) -> Split {
  let mut out = Split::default();
  let mut at = Part::Head;
  for line in text.lines() {
    if is_section_head(line) {
      at = head_part(line);
      // Only `[Enable]` and `[Disable]` have slots of their own and are rebuilt
      // from scratch. Every other head keeps its line, because it is the only
      // thing separating its body from the section above it.
      if at == Part::Tail {
        out.tail.push(line.to_string());
      }
      continue;
    }
    match at {
      Part::Head => out.head.push(line.to_string()),
      Part::Enable => out.enable.push(line.to_string()),
      Part::Disable => out.disable.push(line.to_string()),
      Part::Tail => out.tail.push(line.to_string()),
    }
  }
  out
}

/// The marker `Machine::window` writes into every ORIGINAL CODE snapshot.
///
/// Both it and the `{ ... }` header are brace blocks that arrive from a
/// template, so the shape cannot tell them apart. This can: nothing else in a
/// generated script contains that line.
const SNAPSHOT_MARKER: &str = "ORIGINAL CODE - INJECTION POINT:";

/// Pull the `{ ... }` blocks out of `lines`.
///
/// A block is a line that opens with `{` and everything through the line that
/// closes it -- no nesting, because `strip_ce_block_comments` in the script
/// crate treats a nested `{` as ending the comment at the first `}`, so a
/// nested reading would not be the one that runs. `{$lua}`-style directives are
/// left alone: they are code, not comments. An unterminated block is put back
/// rather than swallowed, because dropping half a block is worse than leaving
/// it in place.
fn take_brace_blocks(lines: &[String]) -> (Vec<String>, Vec<String>) {
  let mut rest = Vec::new();
  let mut blocks: Vec<String> = Vec::new();
  let mut open: Option<Vec<String>> = None;

  for line in lines {
    match open.as_mut() {
      None => {
        let t = line.trim_start();
        if t.starts_with('{') && !t.starts_with("{$") {
          open = Some(vec![line.clone()]);
          if line.contains('}') {
            blocks.push(open.take().expect("just built").join("\n"));
          }
        } else {
          rest.push(line.clone());
        }
      }
      Some(block) => {
        block.push(line.clone());
        if line.contains('}') {
          blocks.push(open.take().expect("in progress").join("\n"));
        }
      }
    }
  }
  // Unterminated: give it back untouched rather than lose it.
  if let Some(block) = open {
    rest.extend(block);
  }
  (rest, blocks)
}

/// Drop leading and trailing blank lines, and collapse runs of blanks to one.
///
/// Templates are padded with blank lines around their sections; concatenated
/// bodies would otherwise meet as four blank lines, and the eighth template
/// added would make it worse every time.
fn tidy(mut lines: Vec<String>) -> Vec<String> {
  while lines.first().map(|l| l.trim().is_empty()).unwrap_or(false) {
    lines.remove(0);
  }
  while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
    lines.pop();
  }
  let mut out: Vec<String> = Vec::new();
  let mut blank = false;
  for line in lines {
    if line.trim().is_empty() {
      if blank {
        continue;
      }
      blank = true;
    } else {
      blank = false;
    }
    out.push(line);
  }
  while out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
    out.pop();
  }
  out
}

/// Split one script's head lines into its header block and the rest.
fn take_header(lines: &[String]) -> (Vec<String>, Option<String>) {
  let (rest, blocks) = take_brace_blocks(lines);
  let mut header = None;
  let mut kept = rest;
  for block in blocks {
    if block.contains(SNAPSHOT_MARKER) {
      // A snapshot that somehow landed above the sections: keep it with the
      // snapshots rather than call it a header.
      kept.push(block);
      continue;
    }
    if header.is_none() {
      header = Some(block);
    } else {
      kept.push(block);
    }
  }
  (kept, header)
}

/// Pull `Field : value` pairs out of a `{ ... }` header block.
fn header_fields(block: &str) -> Vec<(String, String)> {
  let mut out = Vec::new();
  for line in block.lines() {
    let t = line.trim();
    if t.starts_with('{') || t.starts_with('}') || t.is_empty() {
      continue;
    }
    // Split on the *first* colon only: a version or a path can contain more.
    if let Some((k, v)) = t.split_once(':') {
      let k = k.trim();
      if k.is_empty() {
        continue;
      }
      out.push((k.to_string(), v.trim().to_string()));
    }
  }
  out
}

/// Merge two header blocks into one, keeping every distinct value.
///
/// Two templates aimed at different modules must not quietly agree on one:
/// the module list is the thing you check when a script does not find its
/// target, so both names go in. Same field, same value, stays one line --
/// which is the common case and the reason this does not turn into noise.
fn merge_headers(a: Option<&str>, b: Option<&str>) -> Option<String> {
  let (Some(x), Some(y)) = (a, b) else {
    // One side has no header at all -- an empty editor, or a buffer the author
    // never added one to. Whatever exists is the whole of it.
    return a.or(b).map(str::to_string);
  };

  let mut merged: Vec<(String, Vec<String>)> = Vec::new();
  for (k, v) in header_fields(x).into_iter().chain(header_fields(y)) {
    match merged.iter_mut().find(|(mk, _)| *mk == k) {
      Some((_, vals)) => {
        if !vals.iter().any(|have| *have == v) {
          vals.push(v);
        }
      }
      None => merged.push((k, vec![v])),
    }
  }
  if merged.is_empty() {
    return Some(String::from("{\n}"));
  }

  // Re-align to the widest field name, so the values still form a column.
  let width = merged.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
  let mut out = String::from("{\n");
  for (k, vals) in &merged {
    out.push_str(&format!("  {k:<width$} : {}\n", vals.join(", "), width = width));
  }
  out.push('}');
  Some(out)
}

/// Take one script's disable body apart into its code and its snapshots.
///
/// The snapshots are `%additionalInfo%`, which every template puts at the end
/// of its `[Disable]`. Concatenating two disable bodies naively would bury the
/// first template's code under the second's snapshot, so they are lifted out
/// here and put back at the end of the merged section.
fn take_snapshots(lines: &[String]) -> (Vec<String>, Vec<String>) {
  let (rest, blocks) = take_brace_blocks(lines);
  let mut snaps = Vec::new();
  let mut code = rest;
  for block in blocks {
    if block.contains(SNAPSHOT_MARKER) {
      snaps.push(block);
    } else {
      code.push(block);
    }
  }
  (code, snaps)
}

fn joined(lines: &[String]) -> String { lines.iter().map(String::as_str).collect::<Vec<_>>().join("\n") }

/// Fold `incoming` into `existing`, both whole scripts.
///
/// The result is one script: one header block, one `[Enable]`, one `[Disable]`,
/// every snapshot in `[Disable]` at the very end, and any section under a head
/// we do not name kept after that rather than dropped.
pub fn merge(existing: &str, incoming: &str) -> String {
  let a = split(existing);
  let b = split(incoming);

  let (a_head_rest, a_header) = take_header(&a.head);
  let (b_head_rest, b_header) = take_header(&b.head);
  let (a_dis_code, a_snaps) = take_snapshots(&a.disable);
  let (b_dis_code, b_snaps) = take_snapshots(&b.disable);

  let enable = tidy(a.enable.iter().chain(b.enable.iter()).cloned().collect());
  let disable = tidy(a_dis_code.iter().chain(b_dis_code.iter()).cloned().collect());
  // A tail is a section under a head we do not name -- `[Lua]`, or anything
  // else -- so it is neither folded into nor swallowed by the two sections we do
  // name. Both sides keep theirs, and both sides' tail snapshots join the rest.
  //
  // Both halves are needed. Lifting the tail's snapshots out and then emitting
  // the tail verbatim prints one twice; not lifting them buries the first
  // template's disable code under a comment. Reading only `a.tail` loses the
  // incoming script's tail outright, which is the one thing the `tail` field
  // exists to prevent.
  let (a_tail_rest, a_tail_snaps) = take_snapshots(&a.tail);
  let (b_tail_rest, b_tail_snaps) = take_snapshots(&b.tail);
  let snaps: Vec<String> = a_snaps
    .into_iter()
    .chain(b_snaps)
    .chain(a_tail_snaps)
    .chain(b_tail_snaps)
    .collect();
  let tail = tidy(a_tail_rest.iter().chain(b_tail_rest.iter()).cloned().collect());

  let mut out = String::new();
  if let Some(h) = merge_headers(a_header.as_deref(), b_header.as_deref()) {
    out.push_str(&h);
    out.push_str("\n\n");
  }
  for line in a_head_rest.iter().chain(b_head_rest.iter()) {
    out.push_str(line);
    out.push('\n');
  }
  if !enable.is_empty() {
    out.push_str("[Enable]\n\n");
    out.push_str(&joined(&enable));
    out.push('\n');
  }
  if !disable.is_empty() || !snaps.is_empty() {
    out.push_str("\n[Disable]\n\n");
    if !disable.is_empty() {
      out.push_str(&joined(&disable));
      out.push('\n');
    }
    for snap in &snaps {
      out.push('\n');
      out.push_str(snap);
      out.push('\n');
    }
  }
  if !tail.is_empty() {
    out.push('\n');
    out.push_str(&joined(&tail));
    out.push('\n');
  }
  out
}

/// Does this text already look like a script with sections?
///
/// The one thing the editor needs to decide between folding and splicing: a
/// buffer with an `[Enable]` already in it is a script being built, and the new
/// template belongs inside it. A buffer with nothing (or only hand-written
/// code and no sections) is not, and splicing at the cursor is what the author
/// meant.
pub fn has_sections(text: &str) -> bool { text.lines().any(|l| is_section_head(l) && head_part(l) != Part::Tail) }

#[cfg(test)]
mod tests {
  use super::*;

  /// A template as the plugin renders it: header, `[Enable]`, `[Disable]`,
  /// snapshot last.
  fn rendered(module: &str, extra_enable: &str, extra_disable: &str) -> String {
    format!(
      "{{\n  Game Executable   : target.exe\n  Module Name       : {module}\n  Script Date       : 2026-10-02\n  Author            : ken\n}}\n\n\
[Enable]\n\n{extra_enable}\n\n[Disable]\n\n{extra_disable}\n\n\
{{\n// ORIGINAL CODE - INJECTION POINT: {module}+0x1000\n\n{module}+0x1000: 90 - nop\n// ---------- INJECTING HERE ----------\n{module}+0x1005: EB 01 - jmp short +1\n// ---------- DONE INJECTING  ----------\n}}\n"
    )
  }

  fn has_one_head(s: &str, head: &str) -> bool { s.lines().filter(|l| l.trim().eq_ignore_ascii_case(head)).count() == 1 }

  #[test]
  fn one_survives_a_merge_unchanged_in_shape() {
    let a = rendered("target.exe", "alloc(a_cheat, 8, target.exe)", "dealloc(*)");
    let b = rendered("target.exe", "alloc(b_cheat, 8, target.exe)", "dealloc(*)");
    let m = merge(&a, &b);

    assert!(has_one_head(&m, "[Enable]"), "more than one [Enable]:\n{m}");
    assert!(has_one_head(&m, "[Disable]"), "more than one [Disable]:\n{m}");
    assert!(m.contains("alloc(a_cheat"), "first enable body missing:\n{m}");
    assert!(m.contains("alloc(b_cheat"), "second enable body missing:\n{m}");
    assert!(m.contains("dealloc(*)"), "disable body missing:\n{m}");
  }

  /// The whole point: what the engine extracts must be both bodies, in order.
  #[test]
  fn the_extractor_sees_both_enable_bodies() {
    let a = rendered("target.exe", "alloc(a_cheat, 8, target.exe)", "dealloc(*)");
    let b = rendered("target.exe", "alloc(b_cheat, 8, target.exe)", "dealloc(*)");
    let m = merge(&a, &b);

    let en = black_box::extract_ce_section(&m, "ENABLE");
    assert!(en.contains("alloc(a_cheat"), "first body not in ENABLE:\n{en}");
    assert!(en.contains("alloc(b_cheat"), "second body not in ENABLE:\n{en}");

    let dis = black_box::extract_ce_section(&m, "DISABLE");
    assert!(dis.contains("dealloc(*)"), "disable body not in DISABLE:\n{dis}");
    // extract_ce_section hands the section back verbatim, comments included --
    // stripping happens later, when the section is parsed. So what matters here
    // is where the snapshot sits relative to the code, not that it is absent.
    let code_at = dis.find("dealloc(*)").expect("no disable code in DISABLE");
    let snap_at = dis.find(SNAPSHOT_MARKER).expect("no snapshot in DISABLE");
    assert!(code_at < snap_at, "a snapshot landed before the disable code:\n{dis}");

    // The end-to-end check, and the reason any of this matters: the merged text
    // is still a script the CE parser accepts. Without it a merge could produce
    // something structurally tidy and unparseable, and that would only be
    // found at the moment somebody pressed Enable.
    black_box::parse_ce_script(&m).expect("merged script does not parse");
  }

  #[test]
  fn headers_merge_into_one_and_keep_both_modules() {
    let a = rendered("engine.dll", "alloc(a_cheat, 8, engine.dll)", "dealloc(*)");
    let b = rendered("target.exe", "alloc(b_cheat, 8, target.exe)", "dealloc(*)");
    let m = merge(&a, &b);

    let headers = m.matches("Game Executable").count();
    assert_eq!(headers, 1, "two header blocks survived:\n{m}");
    let mods: Vec<&str> = m.lines().filter(|l| l.contains("Module Name")).collect();
    assert_eq!(mods.len(), 1, "Module Name is not one line:\n{m}");
    assert!(mods[0].contains("engine.dll") && mods[0].contains("target.exe"), "a module was lost:\n{}", mods[0]);
    // Same value twice must not become "target.exe, target.exe".
    let dup = rendered("target.exe", "x", "y");
    let m2 = merge(&a, &dup);
    for line in m2.lines().filter(|l| l.contains("Game Executable")) {
      assert!(!line.contains("target.exe, target.exe"), "value duplicated:\n{line}");
    }
  }

  #[test]
  fn snapshots_all_sit_at_the_end() {
    let a = rendered("engine.dll", "alloc(a_cheat, 8, engine.dll)", "dealloc(*)");
    let b = rendered("target.exe", "alloc(b_cheat, 8, target.exe)", "unregistersymbol(*)");
    let m = merge(&a, &b);

    let snap_at = m.find(SNAPSHOT_MARKER).expect("no snapshot at all");
    let code_at = m.find("unregistersymbol(*)").expect("no disable code");
    assert!(snap_at > code_at, "a snapshot landed before the disable code:\n{m}");
    assert_eq!(m.matches(SNAPSHOT_MARKER).count(), 2, "a snapshot was lost:\n{m}");
  }

  #[test]
  fn a_brace_directive_is_not_mistaken_for_a_comment_block() {
    let script = "[Enable]\n\n{$lua}\nalloc(x, 8)\n";
    let (rest, blocks) = take_brace_blocks(&script.lines().map(str::to_string).collect::<Vec<_>>());
    assert!(blocks.is_empty(), "a directive was taken as a block: {blocks:?}");
    assert!(rest.iter().any(|l| l.starts_with("{$lua}")), "directive was dropped: {rest:?}");
  }

  #[test]
  fn an_unterminated_block_is_kept_not_swallowed() {
    let lines: Vec<String> = vec!["{".into(), "  half a thing".into()];
    let (rest, blocks) = take_brace_blocks(&lines);
    assert!(blocks.is_empty(), "reported a block that never closed");
    assert_eq!(rest, lines, "an unterminated block was dropped: {rest:?}");
  }

  #[test]
  fn section_heads_are_found_the_way_the_extractor_finds_them() {
    // Mirrors extract_ce_section's take_while, so the two cannot drift.
    let script = "[Enable]\n\nalloc(a)\n[Disable]\n\ndealloc(a)\n";
    let s = split(script);
    assert_eq!(s.enable, vec!["", "alloc(a)"]);
    assert_eq!(s.disable, vec!["", "dealloc(a)"]);
    // Nothing precedes the first section head, which is what carries the
    // `{ ... }` header block in a real script.
    assert!(s.head.is_empty(), "something landed above [Enable]: {:?}", s.head);
  }

  #[test]
  fn merging_into_a_buffer_with_no_sections_is_not_offered() {
    assert!(!has_sections(""));
    assert!(!has_sections("just some hand written lines\n"));
    assert!(!has_sections("mov eax, [rbx+8]\nret\n"));
    assert!(has_sections("[Enable]\n"));
    assert!(has_sections("[disable]\n"));
  }

  /// A section under a head we do not name survives the merge exactly once, and
  /// a snapshot parked in one is neither dropped nor printed twice.
  ///
  /// This is the shape a hand-edited script ends up in: somebody moved a
  /// snapshot out of `[Disable]` into a `[Lua]` block that only their own build
  /// reads. The merge has no business judging that -- it only has to not lose
  /// it and not duplicate it.
  #[test]
  fn an_unnamed_section_survives_the_merge_exactly_once() {
    let base = rendered("target.exe", "alloc(a_cheat, 8, target.exe)", "dealloc(*)");
    let parked = format!(
      "{base}\n[Lua]\n\nprint('a')\n\n{{\n{SNAPSHOT_MARKER} parked\n\ntarget.exe+0x900: 90 - nop\n}}\n"
    );
    let plain = format!("{base}\n[Lua]\n\nprint('b')\n");
    let m = merge(&parked, &plain);

    assert!(m.contains("print('a')"), "the existing script's tail was dropped:\n{m}");
    assert!(m.contains("print('b')"), "the incoming script's tail was dropped:\n{m}");
    // One from `base` (parked side, in [Disable]), one from `base` (plain side,
    // in [Disable]), one parked in [Lua]. Anything else is a loss or a double.
    assert_eq!(m.matches(SNAPSHOT_MARKER).count(), 3, "a snapshot was lost or duplicated:\n{m}");
    // And it has to land after the disable body, or the extractor reads it as
    // part of [Disable].
    let code_at = m.find("dealloc(*)").expect("no disable code");
    let lua_at = m.find("[Lua]").expect("no [Lua] section");
    assert!(code_at < lua_at, "[Lua] landed inside the disable body:\n{m}");
  }
}
