//! Persistent watchpoint-hit logging.
//!
//! Each captured watchpoint hit is written to `/tmp/muramasa/watchpoints.log`
//! exactly once, together with:
//!
//!  * the raw trap RIP and the register snapshot taken at the hit,
//!  * the WINDOW SNAPSHOT — the disassembly the watchpoint window renders
//!    (`culprit_instr_for_hit` + `disassemble_around(culprit, 4, 4)`), reproduced as
//!    plain lines so it is literally what the GUI shows,
//!  * the REAL ASM — an independent reference decode of the same live bytes
//!    anchored on the guaranteed-true trap RIP (`disassemble_reference_around_trap`),
//!  * a raw-byte hexdump of the window, and
//!  * an automatic COMPARE + verdict so a corrupt window snapshot is flagged.

use black_box::{Breakpoint, Accessor, DisassembledInstr, WatchpointHit};
use parking_lot::RwLock;
#[cfg(test)]
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

const LOG_DIR: &str = "muramasa";
const LOG_NAME: &str = "watchpoints.log";
const HEX_BYTES: usize = 160; // raw-byte window read for the reference decode

/// The canonical disassembly line format used by BOTH the window-snapshot
/// renderer and the real-asm renderer, so COMPARE can parse them identically:
/// `{marker} {addr:#018x}: {bytes:<45} {mnemonic + operands}`.
pub fn asm_line(marker: char, addr: u64, bytes: &[u8], op: &str) -> String {
  let b = bytes.iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ");
  format!("{} {:#018x}: {:<45} {}", marker, addr, b, op)
}

/// Parse an [`asm_line`] into `(address, tail)` where `tail` is the bytes +
/// mnemonic text right of the colon.
fn parse_line(line: &str) -> Option<(u64, String)> {
  let l = line.trim_start();
  let idx = l.find("0x")?;
  let addr_token = &l[idx..];
  let colon = addr_token.find(':')?;
  let a = u64::from_str_radix(addr_token[..colon].trim_start_matches("0x").trim(), 16).ok()?;
  Some((a, addr_token[colon + 1..].trim().to_string()))
}

fn fmt_reg(val: u64, bitness: u32) -> String {
  if bitness == 32 { format!("{:#010x}", val as u32) } else { format!("{:#018x}", val) }
}

fn regs_line(r: &black_box::Registers, rip: u64, bitness: u32) -> String {
  let mut parts = vec![
    format!("rax={}", fmt_reg(r.rax, bitness)),
    format!("rbx={}", fmt_reg(r.rbx, bitness)),
    format!("rcx={}", fmt_reg(r.rcx, bitness)),
    format!("rdx={}", fmt_reg(r.rdx, bitness)),
    format!("rsi={}", fmt_reg(r.rsi, bitness)),
    format!("rdi={}", fmt_reg(r.rdi, bitness)),
    format!("rbp={}", fmt_reg(r.rbp, bitness)),
    format!("rsp={}", fmt_reg(r.rsp, bitness)),
    format!("eflags={:#x}", r.eflags),
    format!("rip={:#x}", rip),
  ];
  if bitness != 32 {
    for (i, v) in [r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15].into_iter().enumerate() {
      parts.push(format!("r{}=0x{:x}", 8 + i, v));
    }
  }
  parts.join("  ")
}

fn now_stamp() -> String {
  let n = time::OffsetDateTime::now_utc();
  format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", n.year(), n.month() as u8, n.day(), n.hour(), n.minute(), n.second())
}

/// Append-only log file with rotation.
pub struct WatchLog {
  path: PathBuf,
  size: u64,
}

impl WatchLog {
  pub fn new() -> Self {
    let path = std::env::temp_dir().join(LOG_DIR).join(LOG_NAME);
    let size = crate::diag::watchpoint_size(&path);
    Self { path, size }
  }

  pub fn session(&mut self, name: &str, pid: i32) {
    self.write(&format!(
      "\n============================================================\n\
       session attach name={} pid={} {}\n\
       ============================================================\n",
      name,
      pid,
      now_stamp()
    ));
  }

  pub fn write(&mut self, text: &str) {
    crate::diag::write_watchpoint(&self.path, &mut self.size, text);
  }
}

/// Log one captured watchpoint hit (deduplication by `(bp_id, rip)` is the
/// caller's responsibility).  Never logs the same hit twice.
pub fn record_hit(d: &Arc<RwLock<Accessor>>, bp: &Breakpoint, hit: &WatchpointHit, log: &mut WatchLog) {
  let is_exec = matches!(bp.hw_condition, Some(black_box::HwCondition::Execute) | Some(black_box::HwCondition::ExecuteCount));
  let cond_str = bp.hw_condition.map(|c| format!("{}", c)).unwrap_or_default();
  let total = bp.hit_count;

  // ── Window snapshot: literally what the GUI renders. ──
  let win_culp = crate::ui::gtk::dbg::watchpoint::culprit_instr_for_hit(d, hit, bp.address as u64, bp.size, is_exec);
  let win_lines = crate::ui::gtk::dbg::watchpoint::snapshot_plain_lines(d, hit, bp.address as u64, bp.size, is_exec);

  // ── Real asm: independent reference decode of the live byte window.
  // Resolve the per-address bitness the same way the GUI's disassemble does
  // (the raw `bitness()` field is None for an Internal/i386-Wine backend, and
  // falling back to 64 decodes 32-bit bytes with 64-bit register names and a
  // bogus rip-relative address, producing a false "CORRUPT" verdict). ──
  let buf_start = hit.rip.saturating_sub(64);
  let bytes = d.read().read_memory(buf_start as usize, HEX_BYTES).unwrap_or_default();
  let bitness = d
    .read()
    .resolved_bitness_for(d.read().pid().unwrap_or(0), hit.rip)
    .unwrap_or_else(|_| d.read().bitness().unwrap_or(64));
  let (real_instrs, real_culp_addr) = black_box::disassemble_reference_around_trap(&bytes, buf_start, hit.rip, bitness, is_exec, 4, 4);
  let real_lines: Vec<String> = real_instrs
    .iter()
    .map(|i| asm_line(if Some(i.address) == real_culp_addr { '→' } else { ' ' }, i.address, &i.bytes, &i.formatted()))
    .collect();
  let real_culp = real_culp_addr.and_then(|a| real_instrs.iter().find(|i| i.address == a));

  // ── Compare. ──
  let win_culp_ref = win_culp.as_ref().map(culp_from);
  let real_culp_ref = real_culp.map(culp_from);
  let (verdict, diffs) = compare(&win_lines, win_culp_ref, &real_lines, real_culp_ref);

  // ── Assemble + write the block. ──
  let mut block = String::new();
  block.push_str(&format!("\n===== HIT  bp={} @{:#x} size={} condition={}  total={}  {}\n", bp.id, bp.address, bp.size, cond_str, total, now_stamp()));
  block.push_str(&format!("raw_rip {:#x}\n", hit.rip));
  block.push_str(&format!("regs   {}\n", regs_line(&hit.registers, hit.rip, bitness)));

  block.push_str("--- WINDOW SNAPSHOT (as displayed in the watchpoint window) ---\n");
  if win_lines.is_empty() {
    block.push_str("  (could not disassemble)\n");
  }
  for l in &win_lines {
    block.push_str(l);
    block.push('\n');
  }

  block.push_str("--- REAL ASM (reference decode of live bytes below) ---\n");
  if real_lines.is_empty() {
    block.push_str("  (could not decode)\n");
  }
  for l in &real_lines {
    block.push_str(l);
    block.push('\n');
  }

  block.push_str(&format!("--- RAW BYTES [{:#x} .. {:#x}] ---\n", buf_start, buf_start.wrapping_add(bytes.len().min(HEX_BYTES) as u64)));
  block.push_str("  offset                                   ascii\n");
  for l in kutility::bytes::hexdump(&bytes, buf_start) {
    block.push_str(&l);
    block.push('\n');
  }

  block.push_str("--- COMPARE ---\n");
  for d in &diffs {
    block.push_str(d);
    block.push('\n');
  }
  block.push_str(&format!("VERDICT: {}\n", verdict));

  log.write(&block);

  let win_c = win_culp.as_ref().map(|c| (c.address, c.bytes.len()));
  let real_c = real_culp.map(|c| (c.address, c.bytes.len()));
  crate::log!(
    "[wp] hit bp={} @{:#x} cond={} total={} raw_rip={:#x}  window_culprit={:#x}({})  real_culprit={:#x}({})  {}",
    bp.id,
    bp.address,
    cond_str,
    total,
    hit.rip,
    win_c.map(|(a, n)| a).unwrap_or(0),
    win_c.map(|(_, n)| n).unwrap_or(0),
    real_c.map(|(a, n)| a).unwrap_or(0),
    real_c.map(|(_, n)| n).unwrap_or(0),
    verdict
  );
}

/// Minimal culprit descriptor so `compare` can be unit-tested without
/// constructing full `DisassembledInstr` fixtures.
struct Culp {
  addr: u64,
  bytes: Vec<u8>,
  op: String,
}

impl Culp {
  fn clone_of(&self) -> Culp {
    Culp { addr: self.addr, bytes: self.bytes.clone(), op: self.op.clone() }
  }
}

fn culp_from(c: &DisassembledInstr) -> Culp {
  Culp { addr: c.address, bytes: c.bytes.clone(), op: c.formatted() }
}

fn compare(win_lines: &[String], win_culp: Option<Culp>, real_lines: &[String], real_culp: Option<Culp>) -> (String, Vec<String>) {
  let win_map: std::collections::HashMap<u64, String> = win_lines.iter().filter_map(|l| parse_line(l)).collect();
  let real_map: std::collections::HashMap<u64, String> = real_lines.iter().filter_map(|l| parse_line(l)).collect();

  let mut diffs: Vec<String> = Vec::new();

  let culp_ok = match (&win_culp, &real_culp) {
    (Some(w), Some(r)) => w.addr == r.addr && w.bytes == r.bytes && w.op == r.op,
    _ => false,
  };
  if !culp_ok {
    let w = win_culp.map(|c| format!("{:#x} ({})", c.addr, c.bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ")));
    let r = real_culp.map(|c| format!("{:#x} ({})", c.addr, c.bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ")));
    diffs.push(format!(
      "MISMATCH: window culprit {} ≠ real culprit {}",
      w.clone().unwrap_or_else(|| "none".into()),
      r.clone().unwrap_or_else(|| "none".into())
    ));
  }

  let mut row_diffs = 0usize;
  let mut row_diff_examples: Vec<String> = Vec::new();
  for (a, wt) in &real_map {
    if let Some(rt) = win_map.get(a) {
      if wt.trim() != rt.trim() {
        row_diffs += 1;
        if row_diff_examples.len() < 3 {
          row_diff_examples.push(format!("row {:#x}: window [{}] vs real [{}]", a, wt.trim(), rt.trim()));
        }
      }
    }
  }
  if row_diffs > 0 {
    diffs.push(format!("{} instruction row(s) differ at shared addresses", row_diffs));
    diffs.extend(row_diff_examples);
  }

  let extra_real = real_map.keys().filter(|a| !win_map.contains_key(a)).count();
  let missing_real = win_map.keys().filter(|a| !real_map.contains_key(a)).count();
  if extra_real > 0 || missing_real > 0 {
    diffs.push(format!("address alignment differs: {} real-only, {} window-only", extra_real, missing_real));
  }

  let verdict = if diffs.is_empty() { "MATCH — snapshot agrees with real assembly".to_string() } else { "WINDOW SNAPSHOT IS CORRUPT — does not match real assembly".to_string() };
  (verdict, diffs)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn line(marker: char, addr: u64, bytes: &[u8], op: &str) -> String {
    asm_line(marker, addr, bytes, op)
  }

  #[test]
  fn parse_roundtrip() {
    let l = line('→', 0x5655_0000_598u64, &[0x89, 0x05, 0xD2, 0x2A, 0x00, 0x00], "mov [0x56550000B070],eax");
    let p = parse_line(&l).expect("parse");
    assert_eq!(p.0, 0x5655_0000_598);
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(norm(&p.1), norm("89 05 D2 2A 00 00  mov [0x56550000B070],eax"));
  }

  #[test]
  fn compare_identical_matches() {
    let a = line('→', 0x1000, &[0x89], "mov");
    let b = line(' ', 0x1002, &[0x90], "nop");
    let culp = Culp { addr: 0x1000, bytes: vec![0x89], op: "mov".into() };
    let (v, d) = compare(&[a.clone(), b.clone()], Some(culp.clone_of()), &[a.clone(), b.clone()], Some(culp.clone_of()));
    assert!(d.is_empty(), "expected no diffs, got {d:?}");
    assert!(v.starts_with("MATCH"), "verdict: {v}");
  }

  #[test]
  fn compare_culprit_mismatch_detected() {
    let a = line('→', 0x1000, &[0x89], "mov");
    let win_culp = Culp { addr: 0x1000, bytes: vec![0x89], op: "mov".into() };
    let real_culp = Culp { addr: 0x1040, bytes: vec![0x89], op: "mov".into() };
    let (v, d) = compare(&[a.clone()], Some(win_culp), &[a.clone()], Some(real_culp));
    assert!(v.starts_with("WINDOW SNAPSHOT IS CORRUPT"), "verdict: {v}");
    assert!(d.iter().any(|x| x.starts_with("MISMATCH: window culprit")), "diffs: {d:?}");
  }

  #[test]
  fn compare_row_diff_detected() {
    let a = line('→', 0x1000, &[0x89], "mov AH diff");
    let b = line(' ', 0x1002, &[0x90], "nop");
    let bad_a = line('→', 0x1000, &[0x89], "mov OTHER");
    let culp = Culp { addr: 0x1000, bytes: vec![0x89], op: "mov".into() };
    let (v, d) = compare(&[a.clone(), b.clone()], Some(culp.clone_of()), &[bad_a.clone(), b.clone()], Some(culp.clone_of()));
    assert!(v.starts_with("WINDOW SNAPSHOT IS CORRUPT"), "verdict: {v}");
    assert!(d.iter().any(|x| x.starts_with("1 instruction row(s) differ")), "diffs: {d:?}");
  }

  #[test]
  fn compare_alignment_diff_detected() {
    let real = vec![line(' ', 0x1000, &[0x89], "mov"), line(' ', 0x1006, &[0x90], "nop")];
    // Window omits the nop row entirely (skewed alignment).
    let win = vec![line(' ', 0x1000, &[0x89], "mov"), line(' ', 0x1009, &[0x90], "nop at wrong addr")];
    let (v, d) = compare(&win, None, &real, None);
    assert!(v.starts_with("WINDOW SNAPSHOT IS CORRUPT"), "verdict: {v}");
    assert!(d.iter().any(|x| x.contains("address alignment differs")), "diffs: {d:?}");
  }

  #[test]
  fn rotation_keeps_single_file() {
    let dir = std::env::temp_dir().join("muramasa_test");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut log = WatchLog { path: dir.join(LOG_NAME), size: 0 };
    for _ in 0..300 {
      log.write(&"x".repeat(1 << 15));
    }
    assert!(log.path.with_extension("log.1").exists(), "rotated copy exists");
    assert!(log.size <= crate::diag::MAX_WATCHPOINT_SIZE, "size tracked after rotation");
    let _ = fs::remove_dir_all(&dir);
  }
}