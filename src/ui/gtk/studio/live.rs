use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use black_box::studio::graph::MemorySource;

use crate::AppState;

const RESOLVE_TTL: Duration = Duration::from_millis(500);

pub struct StudioMemory {
  aps: Arc<RwLock<AppState>>,
  resolved: Mutex<HashMap<(usize, String), (Instant, u64)>>,
}

impl StudioMemory {
  pub fn new(aps: Arc<RwLock<AppState>>) -> Self {
    Self { aps, resolved: Mutex::new(HashMap::new()) }
  }
}

impl MemorySource for StudioMemory {
  fn read(&self, address: u64, length: usize) -> Result<Vec<u8>, String> {
    if length == 0 {
      return Ok(Vec::new());
    }
    let accessor = self.aps.read().d.clone().ok_or_else(|| "no process attached".to_string())?;
    accessor.read().read_memory(address as usize, length).map_err(|err| err.to_string())
  }

  fn resolve(&self, expression: &str) -> Result<u64, String> {
    let expression = expression.trim();
    if expression.is_empty() {
      return Err("empty address".into());
    }
    if let Ok(address) = black_box::script_address::parse_plain(expression) {
      return Ok(address);
    }
    let host = {
      let host = self.aps.read().script_host.clone();
      host.read().clone().ok_or_else(|| "no symbols available before attach".to_string())?
    };
    let key = (Arc::as_ptr(&host) as usize, expression.to_string());
    if let Some((stamp, address)) = self.resolved.lock().get(&key) {
      if stamp.elapsed() < RESOLVE_TTL {
        return Ok(*address);
      }
    }
    let address = black_box::script_address::resolve(host.as_ref(), expression)?;
    self.resolved.lock().insert(key, (Instant::now(), address));
    Ok(address)
  }

  fn pointer_size(&self) -> usize {
    let Some(accessor) = self.aps.read().d.clone() else { return std::mem::size_of::<usize>() };
    let accessor = accessor.read();
    accessor.bitness().map(|bits| (bits / 8) as usize).unwrap_or(std::mem::size_of::<usize>()).clamp(4, 8)
  }

  fn is_little_endian(&self) -> bool {
    let Some(accessor) = self.aps.read().d.clone() else { return true };
    let accessor = accessor.read();
    matches!(accessor.endianness(), black_box::Endian::Little)
  }
}
