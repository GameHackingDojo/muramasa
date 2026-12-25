use std::collections::HashMap;

use black_box::studio::graph::{Graph, Node, NodeId, PortId};
use black_box::studio::StudioState;

pub const NODE_W: f64 = 190.0;
pub const HEADER_H: f64 = 30.0;
pub const ROW_H: f64 = 22.0;
pub const PAD: f64 = 10.0;
pub const PORT_R: f64 = 4.5;
pub const HIT_R: f64 = 10.0;

const COL_GAP: f64 = 70.0;
const ROW_GAP: f64 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
  Node(NodeId),
  Port(NodeId, PortId, bool),
}

pub fn rows(node: &Node) -> usize {
  node.inputs.len().max(node.outputs.len())
}

pub fn node_h(node: &Node) -> f64 {
  HEADER_H + rows(node) as f64 * ROW_H + PAD
}

pub fn node_rect(node: &Node, pan: [f32; 2], zoom: f32) -> (f64, f64, f64, f64) {
  let z = zoom as f64;
  (node.pos[0] as f64 * z + pan[0] as f64, node.pos[1] as f64 * z + pan[1] as f64, NODE_W * z, node_h(node) * z)
}

pub fn port_pos(node: &Node, is_input: bool, idx: usize, pan: [f32; 2], zoom: f32) -> (f64, f64) {
  let (x, y, w, _) = node_rect(node, pan, zoom);
  let z = zoom as f64;
  let py = y + (HEADER_H + PAD * 0.5 + (idx as f64 + 0.5) * ROW_H) * z;
  if is_input {
    (x, py)
  } else {
    (x + w, py)
  }
}

pub fn to_graph(screen: (f64, f64), pan: [f32; 2], zoom: f32) -> [f32; 2] {
  let z = zoom as f64;
  [((screen.0 - pan[0] as f64) / z) as f32, ((screen.1 - pan[1] as f64) / z) as f32]
}

pub fn arrange_layer(state: &mut StudioState, layer_id: u64) {
  let ids: Vec<NodeId> = state.graph.nodes.iter().filter(|node| node.layer_id == layer_id).map(|node| node.id).collect();
  if ids.is_empty() {
    return;
  }
  let id_set: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
  let mut rank: HashMap<NodeId, i32> = ids.iter().map(|id| (*id, 0)).collect();
  for _ in 0..ids.len() {
    let mut changed = false;
    for link in &state.graph.links {
      if !id_set.contains(&link.from_node) || !id_set.contains(&link.to_node) {
        continue;
      }
      let next = rank[&link.from_node] + 1;
      if next > rank[&link.to_node] {
        rank.insert(link.to_node, next);
        changed = true;
      }
    }
    if !changed {
      break;
    }
  }
  let mut has_incoming: HashMap<NodeId, bool> = ids.iter().map(|id| (*id, false)).collect();
  for link in &state.graph.links {
    if id_set.contains(&link.from_node) && id_set.contains(&link.to_node) {
      has_incoming.insert(link.to_node, true);
    }
  }
  for &id in &ids {
    if has_incoming[&id] {
      continue;
    }
    let min_consumer = state
      .graph
      .links
      .iter()
      .filter(|link| link.from_node == id && id_set.contains(&link.to_node))
      .map(|link| rank[&link.to_node])
      .min();
    if let Some(consumer_rank) = min_consumer {
      rank.insert(id, (consumer_rank - 1).max(0));
    }
  }
  let max_rank = ids.iter().map(|id| rank[id].max(0)).max().unwrap_or(0) as usize;
  let mut columns: Vec<Vec<NodeId>> = vec![Vec::new(); max_rank + 1];
  for &id in &ids {
    columns[rank[&id].max(0) as usize].push(id);
  }
  columns.retain(|column| !column.is_empty());
  if columns.is_empty() {
    return;
  }
  let mut column_of: HashMap<NodeId, usize> = HashMap::new();
  for (index, column) in columns.iter().enumerate() {
    for &id in column {
      column_of.insert(id, index);
    }
  }
  for _ in 0..4 {
    for c in 1..columns.len() {
      let current = columns[c].clone();
      let mut keyed: Vec<(f32, usize, NodeId)> = current
        .iter()
        .enumerate()
        .map(|(index, &id)| {
          let mut sum = 0.0;
          let mut count = 0usize;
          for link in &state.graph.links {
            if link.to_node != id {
              continue;
            }
            let Some(&from_column) = column_of.get(&link.from_node) else { continue };
            if from_column < c {
              if let Some(position) = columns[from_column].iter().position(|node| *node == link.from_node) {
                sum += position as f32;
                count += 1;
              }
            }
          }
          let barycenter = if count > 0 { sum / count as f32 } else { index as f32 };
          (barycenter, index, id)
        })
        .collect();
      keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
      columns[c] = keyed.into_iter().map(|(_, _, id)| id).collect();
    }
  }
  let mut ys: HashMap<NodeId, f64> = HashMap::new();
  for column in &columns {
    let mut y = 0.0;
    for &id in column {
      ys.insert(id, y);
      y += node_h(state.graph.node(id).expect("preset node exists")) + ROW_GAP;
    }
  }
  for _ in 0..3 {
    for c in 0..columns.len() {
      let current = columns[c].clone();
      let mut keyed: Vec<(f64, NodeId)> = current
        .iter()
        .map(|&id| {
          let mut sum = 0.0;
          let mut count = 0usize;
          for link in &state.graph.links {
            if link.to_node != id {
              continue;
            }
            let Some(&from_column) = column_of.get(&link.from_node) else { continue };
            if from_column < c {
              let from = state.graph.node(link.from_node).expect("preset link source exists");
              sum += ys[&link.from_node] + node_h(from) * 0.5;
              count += 1;
            }
          }
          let desired = if count > 0 {
            sum / count as f64
          } else {
            ys[&id] + node_h(state.graph.node(id).expect("preset node exists")) * 0.5
          };
          (desired, id)
        })
        .collect();
      keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
      let total = keyed.iter().map(|(_, id)| node_h(state.graph.node(*id).expect("preset node exists"))).sum::<f64>() + ROW_GAP * keyed.len().saturating_sub(1) as f64;
      let average = if keyed.is_empty() { 0.0 } else { keyed.iter().map(|(desired, _)| *desired).sum::<f64>() / keyed.len() as f64 };
      let mut y = if c == 0 { 0.0 } else { average - total * 0.5 };
      let mut order = Vec::with_capacity(keyed.len());
      for (_, id) in keyed {
        ys.insert(id, y);
        order.push(id);
        y += node_h(state.graph.node(id).expect("preset node exists")) + ROW_GAP;
      }
      columns[c] = order;
    }
  }
  let min_y = ys.values().copied().fold(f64::INFINITY, f64::min);
  if min_y.is_finite() {
    for y in ys.values_mut() {
      *y -= min_y;
    }
  }
  let origin_x = state.graph.nodes.iter().filter(|node| node.layer_id != layer_id).fold(40.0f64, |right, node| right.max(node.pos[0] as f64 + NODE_W + COL_GAP));
  let origin = [origin_x, 40.0f64];
  for (column_index, column) in columns.iter().enumerate() {
    let x = origin[0] + column_index as f64 * (NODE_W + COL_GAP);
    for &id in column {
      if let Some(node) = state.graph.node_mut(id) {
        node.pos = [x as f32, (origin[1] + ys[&id]) as f32];
      }
    }
  }
}

pub fn hit(graph: &Graph, screen: (f64, f64), pan: [f32; 2], zoom: f32, visible: impl Fn(&Node) -> bool) -> Option<Hit> {
  for node in graph.nodes.iter().rev().filter(|n| visible(n)) {
    for (i, _) in node.outputs.iter().enumerate() {
      if near(port_pos(node, false, i, pan, zoom), screen) {
        return Some(Hit::Port(node.id, i as PortId, true));
      }
    }
    for (i, _) in node.inputs.iter().enumerate() {
      if near(port_pos(node, true, i, pan, zoom), screen) {
        return Some(Hit::Port(node.id, i as PortId, false));
      }
    }
  }
  for node in graph.nodes.iter().rev().filter(|n| visible(n)) {
    let (x, y, w, h) = node_rect(node, pan, zoom);
    if screen.0 >= x && screen.0 <= x + w && screen.1 >= y && screen.1 <= y + h {
      return Some(Hit::Node(node.id));
    }
  }
  None
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
  (a.0 - b.0).hypot(a.1 - b.1) <= HIT_R
}

pub fn hit_input(graph: &Graph, screen: (f64, f64), pan: [f32; 2], zoom: f32, visible: impl Fn(&Node) -> bool) -> Option<(NodeId, PortId)> {
  for node in graph.nodes.iter().rev().filter(|n| visible(n)) {
    for (i, _) in node.inputs.iter().enumerate() {
      if near(port_pos(node, true, i, pan, zoom), screen) {
        return Some((node.id, i as PortId));
      }
    }
  }
  None
}

pub fn fit(bounds: Option<[f32; 4]>, width: f64, height: f64) -> Option<([f32; 2], f32)> {
  let b = bounds?;
  let w = (b[2] - b[0]) as f64 + NODE_W + 80.0;
  let h = (b[3] - b[1]) as f64 + 220.0;
  let zoom = (width / w).min(height / h).clamp(0.35, 1.6) as f32;
  let pan = [
    (width * 0.5 - (b[0] + b[2]) as f64 * 0.5 * zoom as f64) as f32,
    (height * 0.5 - (b[1] + b[3]) as f64 * 0.5 * zoom as f64) as f32,
  ];
  Some((pan, zoom))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn preset_layers_arrange_without_overlapping_nodes() {
    for preset in ["minimap", "healthbar3d", "entityinfo3d"] {
      let mut state = StudioState::new();
      let layer = state.add_layer("Preset");
      state.set_active_layer(Some(layer));
      assert!(black_box::studio::presets::apply_preset(&mut state, preset));
      arrange_layer(&mut state, layer);
      let nodes: Vec<&Node> = state.graph.nodes.iter().filter(|node| node.layer_id == layer).collect();
      assert!(nodes.len() > 1);
      assert!(nodes.iter().all(|node| node.pos.iter().all(|value| value.is_finite())));
      for i in 0..nodes.len() {
        for j in i + 1..nodes.len() {
          let a = nodes[i];
          let b = nodes[j];
          let ax = a.pos[0] as f64;
          let ay = a.pos[1] as f64;
          let bx = b.pos[0] as f64;
          let by = b.pos[1] as f64;
          let overlaps = ax < bx + NODE_W && bx < ax + NODE_W && ay < by + node_h(b) && by < ay + node_h(a);
          assert!(!overlaps, "{preset}: {} overlaps {}", a.kind, b.kind);
        }
      }
    }
  }

  #[test]
  fn consecutive_presets_arrange_clear_of_each_other() {
    let mut state = StudioState::new();
    for preset in ["minimap", "healthbar3d", "entityinfo3d"] {
      let layer = state.add_layer(preset);
      state.set_active_layer(Some(layer));
      assert!(black_box::studio::presets::apply_preset(&mut state, preset));
      arrange_layer(&mut state, layer);
      let current: Vec<&Node> = state.graph.nodes.iter().filter(|node| node.layer_id == layer).collect();
      let previous: Vec<&Node> = state.graph.nodes.iter().filter(|node| node.layer_id != layer).collect();
      for a in &current {
        for b in &previous {
          let ax = a.pos[0] as f64;
          let ay = a.pos[1] as f64;
          let bx = b.pos[0] as f64;
          let by = b.pos[1] as f64;
          let overlaps = ax < bx + NODE_W && bx < ax + NODE_W && ay < by + node_h(b) && by < ay + node_h(a);
          assert!(!overlaps, "{preset}: {} overlaps {} in another layer", a.kind, b.kind);
        }
      }
    }
  }
}
