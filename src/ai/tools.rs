//! The tools the assistant may call.
//!
//! Every tool is a thin, read-mostly wrapper over an owner that already exists:
//! memory access goes through the debugger handle (so the selected operation
//! mode decides the mechanism), address resolution through the scroll list's
//! evaluator, scans through the script host, and scroll-row changes through the
//! scroll list's own channels.  Nothing here keeps a second copy of a rule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use black_box::assistant::{CallCtx, Mode, ToolError, ToolProvider, ToolSpec};
use black_box::{HostApi, ModuleInfo, VType};
use parking_lot::RwLock;
use serde_json::{Value, json};

use crate::AppState;
use crate::ui::gtk::{hotkeys, notify, scroll};

/// What every tool call gets to look at.
pub(crate) struct ToolCtx {
  pub(crate) aps: Arc<RwLock<AppState>>,
  pub(crate) mode: Mode,
  pub(crate) model_allows_tools: bool,
  pub(crate) cancel: Arc<AtomicBool>,
}

/// How many addresses a scan result reports before it summarises the rest.
const SCAN_REPORT_CAP: usize = 64;
/// The largest read a model may ask for in one call.
const READ_CAP: usize = 8192;

/// The declarations sent with every request.
pub(crate) fn specs() -> Vec<ToolSpec> {
  vec![
    ToolSpec::new(
      "get_status",
      "Report whether a target is attached, its pid, name, bitness, byte order and whether it is running or paused.",
      json!({"type": "object", "properties": {}}),
    ),
    ToolSpec::new(
      "list_modules",
      "List the loaded modules of the attached target. Each entry has a name, a base address and a size in bytes.",
      json!({
        "type": "object",
        "properties": {"filter": {"type": "string", "description": "Only return modules whose name contains this text (case-insensitive)."}}
      }),
    ),
    ToolSpec::new(
      "read_memory",
      "Read raw bytes from the attached target. Returns the bytes as hex and as printable ASCII.",
      json!({
        "type": "object",
        "properties": {
          "address": {"type": "string", "description": "Hex or decimal address, or an expression such as game.exe+0x1234."},
          "length": {"type": "integer", "description": "Number of bytes, 1 to 8192. Defaults to 64."}
        },
        "required": ["address"]
      }),
    ),
    ToolSpec::new(
      "write_memory",
      "Write raw bytes to the attached target. Refused unless the user enabled Allow writes.",
      json!({
        "type": "object",
        "properties": {
          "address": {"type": "string", "description": "Hex or decimal address, or an expression."},
          "hex": {"type": "string", "description": "Bytes to write as hex, e.g. \"90 90 48 8B 05\"."}
        },
        "required": ["address", "hex"]
      }),
    ),
    ToolSpec::new(
      "resolve_expression",
      "Evaluate a scroll-list address expression: a module plus offset (game.exe+0x1234), a symbol, or a pointer chain such as [game.exe+0x10]+0x20.",
      json!({
        "type": "object",
        "properties": {"expression": {"type": "string"}},
        "required": ["expression"]
      }),
    ),
    ToolSpec::new(
      "disassemble",
      "Disassemble instructions at an address in the attached target.",
      json!({
        "type": "object",
        "properties": {
          "address": {"type": "string", "description": "Hex or decimal address, or an expression."},
          "count": {"type": "integer", "description": "Number of instructions, 1 to 128. Defaults to 16."}
        },
        "required": ["address"]
      }),
    ),
    ToolSpec::new(
      "scan_value",
      "Search the target's memory for a value. Returns the matching addresses, capped at 64.",
      json!({
        "type": "object",
        "properties": {
          "value": {"type": "string", "description": "The value as text, e.g. \"100\" or \"3.5\"."},
          "type": {"type": "string", "description": "u8, i8, u16, i16, u32, i32, u64, i64, f32, f64 or string. Defaults to u32."}
        },
        "required": ["value"]
      }),
    ),
    ToolSpec::new(
      "scan_aob",
      "Search the target's memory for a byte pattern. Returns the matching addresses, capped at 64.",
      json!({
        "type": "object",
        "properties": {"pattern": {"type": "string", "description": "Hex bytes with ? wildcards, e.g. \"48 8B 05 ?? ?? ?? ??\"."}},
        "required": ["pattern"]
      }),
    ),
    ToolSpec::new("pause", "Pause the attached target.", json!({"type": "object", "properties": {}})),
    ToolSpec::new("resume", "Resume the attached target.", json!({"type": "object", "properties": {}})),
    ToolSpec::new(
      "scroll_list",
      "List the rows of the scroll list, with their ids, names, types, addresses, offsets and live values.",
      json!({"type": "object", "properties": {}}),
    ),
    ToolSpec::new(
      "scroll_add",
      "Add a row to the scroll list. The address is a scroll-list expression; pointer chains use offsets.",
      json!({
        "type": "object",
        "properties": {
          "name": {"type": "string"},
          "type": {"type": "string", "description": "u8, i8, u16, i16, u32, i32, u64, i64, f32, f64 or string. Defaults to u32."},
          "address": {"type": "string", "description": "Address or expression."},
          "value": {"type": "string", "description": "Optional initial value."},
          "pointer": {"type": "boolean", "description": "Treat the address as the base of a pointer chain."},
          "offsets": {"type": "array", "items": {"type": "integer"}, "description": "Pointer offsets applied in order, lowest level last."}
        },
        "required": ["name", "address"]
      }),
    ),
    ToolSpec::new(
      "scroll_set_value",
      "Write a value into an existing scroll-list row, using the row's own type and pointer chain. Refused unless Allow writes is on.",
      json!({
        "type": "object",
        "properties": {"id": {"type": "integer"}, "value": {"type": "string"}},
        "required": ["id", "value"]
      }),
    ),
    ToolSpec::new(
      "scroll_set_enabled",
      "Enable or disable a scroll-list row. Refused unless Allow writes is on.",
      json!({
        "type": "object",
        "properties": {"id": {"type": "integer"}, "enabled": {"type": "boolean"}},
        "required": ["id", "enabled"]
      }),
    ),
    ToolSpec::new(
      "recent_messages",
      "Read the messages Muramasa showed this session, newest last.",
      json!({
        "type": "object",
        "properties": {"count": {"type": "integer", "description": "How many messages, 1 to 200. Defaults to 40."}}
      }),
    ),
  ]
}

pub(crate) fn specs_for(mode: Mode, model_allows_tools: bool) -> Vec<ToolSpec> {
  if mode.is_agent() && model_allows_tools {
    specs()
  } else {
    Vec::new()
  }
}

/// Run one tool and return what the model should see.
///
/// A failure is a normal result string, not a panic and not an empty answer: the
/// model can read `error: …` and correct itself, which is the whole point of
/// handing it tools.
pub(crate) fn execute(ctx: &ToolCtx, name: &str, raw_args: &str) -> String {
  if ctx.cancel.load(Ordering::Relaxed) {
    return "error: cancelled".into();
  }
  if !ctx.mode.is_agent() {
    return "error: tools are disabled in Ask mode".into();
  }
  if !ctx.model_allows_tools {
    return "error: this model is not declared with tool support".into();
  }
  let args: Value = match serde_json::from_str(raw_args) {
    Ok(v) => v,
    Err(e) => return format!("error: the arguments are not JSON ({e})"),
  };
  let result = match name {
    "get_status" => get_status(ctx),
    "list_modules" => list_modules(ctx, &args),
    "read_memory" => read_memory(ctx, &args),
    "write_memory" => write_memory(ctx, &args),
    "resolve_expression" => resolve_expression(ctx, &args),
    "disassemble" => disassemble(ctx, &args),
    "scan_value" => scan_value(ctx, &args),
    "scan_aob" => scan_aob(ctx, &args),
    "pause" => pause(ctx),
    "resume" => resume(ctx),
    "scroll_list" => scroll_list(ctx),
    "scroll_add" => scroll_add(ctx, &args),
    "scroll_set_value" => scroll_set_value(ctx, &args),
    "scroll_set_enabled" => scroll_set_enabled(ctx, &args),
    "recent_messages" => recent_messages(&args),
    other => Err(format!("unknown tool {other:?}")),
  };
  match result {
    Ok(v) => v.to_string(),
    Err(e) => format!("error: {e}"),
  }
}

fn get_status(ctx: &ToolCtx) -> Result<Value, String> {
  let aps = ctx.aps.read();
  let Some(proc) = aps.proc_info.as_ref() else {
    return Ok(json!({"attached": false, "message": "No process is attached."}));
  };
  let status = match aps.process_status.load(Ordering::Relaxed) {
    crate::PS_PAUSED => "paused",
    crate::PS_DEAD => "dead",
    _ => "running",
  };
  Ok(json!({
    "attached": true,
    "pid": proc.id,
    "name": proc.name,
    "path": proc.path,
    "wine": proc.wine,
    "bitness": aps.bitness,
    "endianness": format!("{:?}", aps.endianness),
    "status": status,
    "operation_mode": format!("{:?}", black_box::operation_mode()),
  }))
}

fn list_modules(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let filter = args.get("filter").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
  let proc = attached_proc(ctx)?;
  let modules = ModuleInfo::modules(proc).map_err(|e| e.to_string())?;
  let rows: Vec<Value> = modules
    .iter()
    .filter(|m| filter.is_empty() || m.name.to_ascii_lowercase().contains(&filter))
    .map(|m| json!({"name": m.name, "base": m.address as u64, "size": m.size}))
    .collect();
  Ok(json!({"count": rows.len(), "modules": rows}))
}

fn read_memory(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let addr = address(ctx, args.get("address"))?;
  let len = args.get("length").and_then(Value::as_u64).unwrap_or(64).clamp(1, READ_CAP as u64) as usize;
  let bytes = read_target(ctx, addr, len)?;
  Ok(json!({
    "address": addr,
    "length": bytes.len(),
    "hex": hex_bytes(&bytes),
    "ascii": ascii_bytes(&bytes),
  }))
}

fn write_memory(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let addr = address(ctx, args.get("address"))?;
  let hex = args.get("hex").and_then(Value::as_str).ok_or("`hex` is required")?;
  let bytes = parse_hex(hex)?;
  if bytes.is_empty() {
    return Err("there are no bytes to write".into());
  }
  write_target(ctx, addr, &bytes)?;
  Ok(json!({"address": addr, "written": bytes.len()}))
}

fn resolve_expression(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let expr = args.get("expression").and_then(Value::as_str).ok_or("`expression` is required")?;
  let value = address(ctx, Some(&Value::String(expr.to_string())))?;
  Ok(json!({"expression": expr, "address": value}))
}

fn disassemble(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let addr = address(ctx, args.get("address"))?;
  let count = args.get("count").and_then(Value::as_u64).unwrap_or(16).clamp(1, 128) as usize;
  let handle = ctx.aps.read().dbg_handle.clone().ok_or("no debugger handle is attached")?;
  let insns = handle.disassemble(addr, count).map_err(|e| e.to_string())?;
  let lines: Vec<String> = insns.iter().map(|i| format!("{:#x}  {}", i.address, i.formatted())).collect();
  Ok(json!({"address": addr, "instructions": lines}))
}

fn scan_value(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let value = args.get("value").and_then(|v| match v {
    Value::String(s) => Some(s.clone()),
    Value::Number(n) => Some(n.to_string()),
    _ => None,
  });
  let value = value.ok_or("`value` is required")?;
  if value.trim().is_empty() {
    return Err("`value` is empty".into());
  }
  let vt = vtype_from_name(args.get("type").and_then(Value::as_str).unwrap_or("u32"))?;
  let host = script_host(ctx)?;
  let hits = host.scan_value(&value, vt).map_err(|e| e.to_string())?;
  Ok(scan_result(hits))
}

fn scan_aob(ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let pattern = args.get("pattern").and_then(Value::as_str).ok_or("`pattern` is required")?;
  if pattern.trim().is_empty() {
    return Err("`pattern` is empty".into());
  }
  let host = script_host(ctx)?;
  let hits = host.scan_aob(pattern).map_err(|e| e.to_string())?;
  Ok(scan_result(hits))
}

fn pause(ctx: &ToolCtx) -> Result<Value, String> {
  request_pause(ctx, true)
}

fn resume(ctx: &ToolCtx) -> Result<Value, String> {
  request_pause(ctx, false)
}

/// Ask the worker to change the run state and wait for it to stick.
///
/// The worker owns every Pause/Resume transition (it is the only place that
/// serialises them against attach and detach), so the assistant asks rather than
/// calling the debugger handle itself.  Waiting for the cached status to move
/// means a following read sees the state the model asked for.
fn request_pause(ctx: &ToolCtx, want_paused: bool) -> Result<Value, String> {
  let at_paused = |ctx: &ToolCtx| ctx.aps.read().process_status.load(Ordering::Relaxed) == crate::PS_PAUSED;
  {
    let aps = ctx.aps.read();
    let status = aps.process_status.load(Ordering::Relaxed);
    if status == crate::PS_DEAD {
      return Err("no process is attached".into());
    }
    if (status == crate::PS_PAUSED) == want_paused {
      return Ok(json!({"paused": want_paused, "changed": false}));
    }
    let task = if want_paused { crate::WorkerTask::Pause } else { crate::WorkerTask::Resume };
    aps.tsk.ch.0.send(task).map_err(|e| format!("the worker is not accepting tasks: {e}"))?;
  }
  let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
  while std::time::Instant::now() < deadline {
    if ctx.cancel.load(Ordering::Relaxed) {
      return Err("cancelled while waiting for the target".into());
    }
    if at_paused(ctx) == want_paused {
      crate::log!("[ai] target {} by the assistant", if want_paused { "paused" } else { "resumed" });
      return Ok(json!({"paused": want_paused, "changed": true}));
    }
    std::thread::sleep(std::time::Duration::from_millis(10));
  }
  Ok(json!({"paused": want_paused, "changed": true, "pending": true}))
}

fn scroll_list(_ctx: &ToolCtx) -> Result<Value, String> {
  let guard = scroll::SCROLL_ENTRIES.lock().unwrap();
  let Some(entries) = guard.as_ref() else {
    return Ok(json!({"open": false, "rows": []}));
  };
  let rows: Vec<Value> = entries
    .read()
    .iter()
    .map(|e| {
      json!({
        "id": e.id,
        "name": e.name,
        "type": format!("{:?}", e.typ),
        "address": e.address,
        "pointer": e.pointer,
        "offsets": e.offsets,
        "value": e.value,
        "enabled": e.enabled,
      })
    })
    .collect();
  Ok(json!({"open": true, "count": rows.len(), "rows": rows}))
}

fn scroll_add(_ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let name = args.get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("`name` is required")?;
  let address = args.get("address").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("`address` is required")?;
  let typ = vtype_from_name(args.get("type").and_then(Value::as_str).unwrap_or("u32"))?;
  let value = args.get("value").and_then(Value::as_str).map(str::to_string);
  let pointer = args.get("pointer").and_then(Value::as_bool).unwrap_or(false);
  let offsets: Vec<u64> = args
    .get("offsets")
    .and_then(Value::as_array)
    .map(|a| a.iter().filter_map(Value::as_u64).collect())
    .unwrap_or_default();
  if pointer && offsets.is_empty() {
    return Err("a pointer row needs at least one offset".into());
  }
  if !pointer && !offsets.is_empty() {
    return Err("offsets were given but the row is not a pointer chain".into());
  }
  let draft = scroll::EntryDraft { name: name.to_string(), typ, address: Some(address.to_string()), value, pointer, offsets };
  scroll::add_entry(draft)?;
  Ok(json!({"added": true, "name": name, "address": address}))
}

fn scroll_set_value(_ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let id = args.get("id").and_then(Value::as_u64).ok_or("`id` is required")?;
  let value = args.get("value").and_then(Value::as_str).ok_or("`value` is required")?;
  send_row_action(id, &hotkeys::encode_action("set_value", value, ""))?;
  Ok(json!({"id": id, "requested": value}))
}

fn scroll_set_enabled(_ctx: &ToolCtx, args: &Value) -> Result<Value, String> {
  let id = args.get("id").and_then(Value::as_u64).ok_or("`id` is required")?;
  let enabled = args.get("enabled").and_then(Value::as_bool).ok_or("`enabled` is required")?;
  send_row_action(id, if enabled { "enable" } else { "disable" })?;
  Ok(json!({"id": id, "enabled": enabled}))
}

fn recent_messages(args: &Value) -> Result<Value, String> {
  let count = args.get("count").and_then(Value::as_u64).unwrap_or(40).clamp(1, 200) as usize;
  let history = notify::history();
  let start = history.len().saturating_sub(count);
  let rows: Vec<Value> = history[start..].iter().map(|e| json!({"at_ms": e.at.as_millis() as u64, "title": e.title, "body": e.body})).collect();
  Ok(json!({"count": rows.len(), "messages": rows}))
}

fn attached_proc(ctx: &ToolCtx) -> Result<black_box::Process, String> {
  ctx.aps.read().proc_info.as_ref().map(|p| p.proc).ok_or_else(|| "no process is attached".to_string())
}

fn read_target(ctx: &ToolCtx, addr: u64, len: usize) -> Result<Vec<u8>, String> {
  let (handle, proc) = {
    let aps = ctx.aps.read();
    (aps.dbg_handle.clone(), aps.proc_info.as_ref().map(|p| p.proc))
  };
  if let Some(h) = handle {
    return h.read_memory(addr as usize, len).map_err(|e| e.to_string());
  }
  let proc = proc.ok_or("no process is attached")?;
  black_box::read(&proc, addr as usize, len).map_err(|e| e.to_string())
}

fn write_target(ctx: &ToolCtx, addr: u64, bytes: &[u8]) -> Result<(), String> {
  let (handle, proc) = {
    let aps = ctx.aps.read();
    (aps.dbg_handle.clone(), aps.proc_info.as_ref().map(|p| p.proc))
  };
  if let Some(h) = handle {
    return h.write_memory(addr as usize, bytes.to_vec()).map_err(|e| e.to_string());
  }
  let proc = proc.ok_or("no process is attached")?;
  black_box::write(&proc, addr as usize, bytes).map_err(|e| e.to_string())
}

fn script_host(ctx: &ToolCtx) -> Result<Arc<black_box::Host>, String> {
  {
    let aps = ctx.aps.read();
    if let Some(h) = aps.script_host.read().clone() {
      return Ok(h);
    }
    let proc = aps.proc_info.as_ref().map(|p| p.proc).ok_or("no process is attached")?;
    let handle = aps.dbg_handle.clone();
    drop(aps);
    let host = match handle {
      Some(h) => black_box::Host::with_handle(proc, h),
      None => black_box::Host::new(proc),
    };
    return Ok(Arc::new(host));
  }
}

fn send_row_action(id: u64, action: &str) -> Result<(), String> {
  let tx = scroll::ACTION_CHANNEL.lock().unwrap().clone().ok_or_else(|| "the scroll list is not open".to_string())?;
  tx.send((id, action.to_string())).map_err(|e| format!("the scroll list is not accepting actions: {e}"))
}

fn scan_result(hits: Vec<usize>) -> Value {
  let total = hits.len();
  let addresses: Vec<u64> = hits.iter().take(SCAN_REPORT_CAP).map(|&a| a as u64).collect();
  json!({
    "count": total,
    "addresses": addresses,
    "truncated": total > SCAN_REPORT_CAP,
  })
}

fn address(ctx: &ToolCtx, value: Option<&Value>) -> Result<u64, String> {
  let text = match value {
    Some(Value::Number(n)) => return n.as_u64().ok_or_else(|| "the address is not a positive integer".to_string()),
    Some(Value::String(s)) => s.trim().to_string(),
    Some(_) => return Err("the address must be a string or an integer".into()),
    None => return Err("an address is required".into()),
  };
  if text.is_empty() {
    return Err("the address is empty".into());
  }
  if let Some(n) = parse_number(&text) {
    return Ok(n);
  }
  let aps = ctx.aps.read();
  let resolved = scroll::eval_addr(&aps, &text);
  if resolved == 0 {
    return Err(format!("cannot resolve {text:?} to an address"));
  }
  Ok(resolved)
}

fn parse_number(text: &str) -> Option<u64> {
  if let Some(h) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
    return u64::from_str_radix(h.trim(), 16).ok();
  }
  if let Ok(n) = text.parse::<u64>() {
    return Some(n);
  }
  u64::from_str_radix(text, 16).ok()
}

fn vtype_from_name(name: &str) -> Result<VType, String> {
  let n = name.trim().to_ascii_lowercase();
  match n.as_str() {
    "u8" | "byte" | "8-bit" | "8" => Ok(VType::Bit8),
    "u16" | "short" | "16-bit" | "16" => Ok(VType::Bit16),
    "u32" | "uint" | "int" | "i32" | "32-bit" | "32" => Ok(VType::Bit32),
    "u64" | "i64" | "long" | "pointer" | "ptr" | "64-bit" | "64" => Ok(VType::Bit64),
    "u128" | "128-bit" | "128" => Ok(VType::Bit128),
    "f32" | "float" | "float32" => Ok(VType::Float32),
    "f64" | "double" | "float64" => Ok(VType::Float64),
    "string" | "str" | "utf8" => Ok(VType::Str),
    "bytes" | "aob" | "byte array" => Ok(VType::ByteArray),
    other => Err(format!("unknown type {other:?}; use u8, i8, u16, i16, u32, i32, u64, i64, f32, f64 or string")),
  }
}

fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
  let cleaned: String = text.chars().filter(|c| !c.is_whitespace() && *c != ',').collect();
  let cleaned = cleaned.replace("0x", "").replace("0X", "");
  if cleaned.len() % 2 != 0 {
    return Err("the hex string has an odd number of digits".into());
  }
  let mut out = Vec::with_capacity(cleaned.len() / 2);
  let bytes = cleaned.as_bytes();
  for pair in bytes.chunks_exact(2) {
    let s = std::str::from_utf8(pair).map_err(|_| "the hex string is not ASCII".to_string())?;
    let b = u8::from_str_radix(s, 16).map_err(|_| format!("{s:?} is not a hex byte"))?;
    out.push(b);
  }
  Ok(out)
}

fn hex_bytes(bytes: &[u8]) -> String {
  let mut out = String::with_capacity(bytes.len() * 3);
  for (i, b) in bytes.iter().enumerate() {
    if i > 0 {
      out.push(' ');
    }
    out.push_str(&format!("{b:02X}"));
  }
  out
}

fn ascii_bytes(bytes: &[u8]) -> String {
  bytes.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect()
}

pub(crate) struct HostTools {
  aps: Arc<RwLock<AppState>>,
  specs: Vec<ToolSpec>,
  mode: Mode,
  model_allows_tools: bool,
}

impl HostTools {
  pub(crate) fn new(aps: Arc<RwLock<AppState>>, specs: Vec<ToolSpec>, mode: Mode, model_allows_tools: bool) -> Self {
    Self { aps, specs, mode, model_allows_tools }
  }
}

impl ToolProvider for HostTools {
  fn app_catalog(&self) -> Vec<ToolSpec> {
    self.specs.clone()
  }

  fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, ToolError> {
    let tool_ctx = ToolCtx {
      aps: self.aps.clone(),
      mode: self.mode,
      model_allows_tools: self.model_allows_tools,
      cancel: ctx.context.cancel_flag(),
    };
    let output = execute(&tool_ctx, name, &args.to_string());
    if let Some(error) = output.strip_prefix("error: ") {
      return Err(ToolError::new("tool_failed", error.trim()));
    }
    serde_json::from_str(&output).map_err(|_| ToolError::new("bad_tool_output", "the tool did not return JSON"))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn tool_ctx() -> ToolCtx {
    ToolCtx { aps: Arc::new(RwLock::new(AppState::default())), mode: Mode::Agent, model_allows_tools: true, cancel: Arc::new(AtomicBool::new(false)) }
  }

  #[test]
  fn ask_mode_refuses_every_tool() {
    let ctx = ToolCtx { mode: Mode::Chat, ..tool_ctx() };
    let out = execute(&ctx, "get_status", "{}");
    assert!(out.contains("Ask mode"));
  }

  #[test]
  fn ask_mode_sends_no_tool_specs() {
    assert!(specs_for(Mode::Chat, true).is_empty());
  }

  #[test]
  fn agent_mode_sends_tool_specs_only_when_tools_are_available() {
    assert!(specs_for(Mode::Agent, false).is_empty());
    assert_eq!(specs_for(Mode::Agent, true).len(), specs().len());
  }

  fn host_tools() -> HostTools {
    HostTools::new(Arc::new(RwLock::new(AppState::default())), specs(), Mode::Agent, true)
  }

  #[test]
  fn the_host_provider_publishes_the_configured_catalog() {
    assert_eq!(host_tools().app_catalog().len(), specs().len());
  }

  #[test]
  fn the_host_provider_reports_a_tool_failure() {
    let ctx = black_box::assistant::CallCtx { context: black_box::assistant::TurnContext::default() };
    let error = host_tools().call("no_such_tool", &json!({}), &ctx).unwrap_err();
    assert_eq!(error.code(), "tool_failed");
    assert!(error.message().contains("unknown tool"));
  }

  #[test]
  fn type_names_cover_the_aliases_a_model_uses() {
    assert_eq!(vtype_from_name("u32").unwrap(), VType::Bit32);
    assert_eq!(vtype_from_name("int").unwrap(), VType::Bit32);
    assert_eq!(vtype_from_name("float").unwrap(), VType::Float32);
    assert_eq!(vtype_from_name("double").unwrap(), VType::Float64);
    assert_eq!(vtype_from_name("string").unwrap(), VType::Str);
    assert!(vtype_from_name("nonsense").is_err());
  }

  #[test]
  fn addresses_accept_hex_decimal_and_bare_hex() {
    assert_eq!(parse_number("0x1000"), Some(0x1000));
    assert_eq!(parse_number("4096"), Some(4096));
    assert_eq!(parse_number("7ff6a000"), Some(0x7ff6a000));
    assert_eq!(parse_number("nope"), None);
  }

  #[test]
  fn hex_parsing_accepts_spaces_commas_and_a_prefix() {
    assert_eq!(parse_hex("90 90 48 8B").unwrap(), vec![0x90, 0x90, 0x48, 0x8B]);
    assert_eq!(parse_hex("0x90,0x90").unwrap(), vec![0x90, 0x90]);
    assert!(parse_hex("909").is_err());
    assert!(parse_hex("zz").is_err());
  }

  #[test]
  fn bytes_render_as_hex_and_printable_ascii() {
    assert_eq!(hex_bytes(&[0x41, 0x00, 0xFF]), "41 00 FF");
    assert_eq!(ascii_bytes(&[0x41, 0x00, 0xFF]), "A..");
  }

  #[test]
  fn a_scan_result_is_capped() {
    let hits: Vec<usize> = (0..100).collect();
    let v = scan_result(hits);
    assert_eq!(v["count"], 100);
    assert_eq!(v["addresses"].as_array().unwrap().len(), SCAN_REPORT_CAP);
    assert_eq!(v["truncated"], true);
  }

  #[test]
  fn an_unknown_tool_reports_itself() {
    let ctx = tool_ctx();
    let out = execute(&ctx, "no_such_tool", "{}");
    assert!(out.contains("unknown tool"));
  }

  #[test]
  fn status_without_a_target_says_so() {
    let ctx = tool_ctx();
    let out = execute(&ctx, "get_status", "{}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["attached"], false);
  }

  #[test]
  fn a_pointer_row_needs_offsets() {
    let ctx = tool_ctx();
    let out = execute(&ctx, "scroll_add", r#"{"name":"x","address":"0x10","pointer":true}"#);
    assert!(out.contains("at least one offset"));
  }
}
