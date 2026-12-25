use crate::ui::gtk::scroll::ScrollEntry;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropZone {
  Above,
  Onto,
  Below,
}

fn live_ids(entries: &[ScrollEntry]) -> HashSet<u64> {
  entries.iter().map(|e| e.id).collect()
}

/// Every entry exactly once, in the order the model will show it.
///
/// `flatten_tree` deliberately drops collapsed children and unreachable
/// cycles. Ordering needs the opposite property: every entry must receive a
/// slot, otherwise two rows can share an index and reordering moves the wrong
/// one. Roots and siblings sort by their old index; anything unreachable is
/// appended rather than discarded.
pub(crate) fn order_all(entries: &[ScrollEntry]) -> Vec<usize> {
  fn walk(idx: usize, entries: &[ScrollEntry], children: &HashMap<u64, Vec<usize>>, visited: &mut [bool], out: &mut Vec<usize>) {
    if visited[idx] {
      return;
    }
    visited[idx] = true;
    out.push(idx);
    if let Some(kids) = children.get(&entries[idx].id) {
      for &kid in kids {
        walk(kid, entries, children, visited, out);
      }
    }
  }

  let ids = live_ids(entries);
  let mut children: HashMap<u64, Vec<usize>> = HashMap::new();
  for (i, e) in entries.iter().enumerate() {
    if let Some(parent) = e.child && parent != e.id && ids.contains(&parent) {
      children.entry(parent).or_default().push(i);
    }
  }
  for kids in children.values_mut() {
    kids.sort_by_key(|&i| entries[i].index);
  }

  let mut roots: Vec<usize> = (0..entries.len())
    .filter(|&i| entries[i].child.map_or(true, |parent| parent == entries[i].id || !ids.contains(&parent)))
    .collect();
  roots.sort_by_key(|&i| entries[i].index);

  let mut visited = vec![false; entries.len()];
  let mut order = Vec::with_capacity(entries.len());
  for root in roots {
    walk(root, entries, &children, &mut visited, &mut order);
  }
  let mut rest: Vec<usize> = (0..entries.len()).filter(|&i| !visited[i]).collect();
  rest.sort_by_key(|&i| entries[i].index);
  for idx in rest {
    walk(idx, entries, &children, &mut visited, &mut order);
  }
  order
}

pub(crate) fn renumber(entries: &mut [ScrollEntry]) {
  for (pos, &idx) in order_all(entries).iter().enumerate() {
    entries[idx].index = pos as u64;
  }
}

/// Follow `child` links upward. `true` means `candidate` sits inside
/// `ancestor`'s subtree, so making `ancestor` a child of `candidate` would
/// build a cycle and hide both subtrees from `flatten_tree`.
fn is_descendant_of(entries: &[ScrollEntry], ancestor: u64, candidate: u64) -> bool {
  let ids = live_ids(entries);
  let mut current = entries.iter().find(|e| e.id == candidate).and_then(|e| e.child);
  for _ in 0..entries.len() {
    let Some(parent) = current else { return false };
    if parent == ancestor {
      return true;
    }
    if !ids.contains(&parent) {
      return false;
    }
    current = entries.iter().find(|e| e.id == parent).and_then(|e| e.child);
  }
  false
}

pub(crate) fn can_drop(entries: &[ScrollEntry], moved: &[u64], target_id: u64, zone: DropZone) -> bool {
  if moved.is_empty() || !entries.iter().any(|e| e.id == target_id) {
    return false;
  }
  let ids: HashSet<u64> = moved.iter().copied().collect();
  if ids.contains(&target_id) {
    return false;
  }
  if zone == DropZone::Onto {
    return !ids.iter().any(|&id| is_descendant_of(entries, id, target_id));
  }
  true
}

pub(crate) fn group(entries: &mut Vec<ScrollEntry>, dragged: &[u64], target_id: u64) -> bool {
  if !can_drop(entries, dragged, target_id, DropZone::Onto) {
    return false;
  }

  let target_idx = entries.iter().position(|e| e.id == target_id).unwrap();
  let mut next = entries
    .iter()
    .filter(|e| e.child == Some(target_id))
    .map(|e| e.index)
    .max()
    .unwrap_or(0)
    + 1;
  for &id in dragged {
    if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
      entry.child = Some(target_id);
      entry.index = next;
      next += 1;
    }
  }
  entries[target_idx].expanded = true;
  renumber(entries);
  true
}

pub(crate) fn move_siblings(entries: &mut Vec<ScrollEntry>, dragged: &[u64], target_id: u64, zone: DropZone) -> bool {
  if !can_drop(entries, dragged, target_id, zone) {
    return false;
  }
  let ids: HashSet<u64> = dragged.iter().copied().collect();
  let target_idx = entries.iter().position(|e| e.id == target_id).unwrap();
  let target_parent = entries[target_idx].child.filter(|parent| !ids.contains(parent) && entries.iter().any(|e| e.id == *parent));
  for &id in &ids {
    if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
      entry.child = target_parent;
    }
  }

  let mut order = order_all(entries);
  let moved: Vec<usize> = order.iter().copied().filter(|&i| ids.contains(&entries[i].id)).collect();
  order.retain(|&i| !ids.contains(&entries[i].id));
  let Some(at) = order.iter().position(|&i| entries[i].id == target_id) else { return false };
  let insert_at = if zone == DropZone::Above { at } else { (at + 1).min(order.len()) };
  for (offset, &idx) in moved.iter().enumerate() {
    order.insert(insert_at + offset, idx);
  }
  for (pos, &idx) in order.iter().enumerate() {
    entries[idx].index = pos as u64;
  }
  true
}

/// The drop moves the dragged row and, when it was part of the selection, the
/// whole selection. `HashSet` has no order, so order by the model's order to
/// keep a multi-row drop stable.
pub(crate) fn moved_ids(entries: &[ScrollEntry], dragged_id: u64, selected: &HashSet<u64>) -> Vec<u64> {
  let ids = if selected.contains(&dragged_id) {
    selected.clone()
  } else {
    HashSet::from([dragged_id])
  };
  order_all(entries)
    .into_iter()
    .map(|i| entries[i].id)
    .filter(|id| ids.contains(id))
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sample() -> Vec<ScrollEntry> {
    (1..=5)
      .map(|id| {
        let mut e = ScrollEntry::default();
        e.id = id;
        e.index = id - 1;
        e.name = format!("row-{id}");
        e
      })
      .collect()
  }

  fn set_child(entries: &mut [ScrollEntry], id: u64, parent: Option<u64>) {
    entries.iter_mut().find(|e| e.id == id).unwrap().child = parent;
  }

  fn count_children(entries: &[ScrollEntry], parent: u64) -> usize {
    entries.iter().filter(|e| e.child == Some(parent)).count()
  }

  fn has_cycle(entries: &[ScrollEntry]) -> bool {
    entries.iter().any(|e| is_descendant_of(entries, e.id, e.id))
  }

  #[test]
  fn grouping_never_removes_an_entry_and_rejects_a_cycle() {
    let mut entries = sample();
    set_child(&mut entries, 2, Some(1));
    let before = entries.len();
    assert!(!group(&mut entries, &[1], 2), "a parent under its own child is a cycle");
    assert_eq!(entries.len(), before);
    assert!(!group(&mut entries, &[1], 1), "self grouping is rejected");
    assert_eq!(entries.len(), before);
    assert!(!has_cycle(&entries));
  }

  #[test]
  fn grouping_moves_the_dragged_and_selected_rows() {
    let mut entries = sample();
    let moved = moved_ids(&entries, 4, &HashSet::from([3, 4, 5]));
    assert_eq!(moved, vec![3, 4, 5]);
    assert!(group(&mut entries, &moved, 2));
    assert_eq!(entries.len(), 5);
    assert_eq!(count_children(&entries, 2), 3);
    assert!(entries.iter().filter(|e| [3, 4, 5].contains(&e.id)).all(|e| e.child == Some(2)));
  }

  #[test]
  fn above_below_ungroups_to_a_root_and_keeps_every_entry() {
    let mut entries = sample();
    set_child(&mut entries, 2, Some(1));
    assert!(move_siblings(&mut entries, &[2], 3, DropZone::Below));
    assert_eq!(entries.len(), 5);
    assert_eq!(entries.iter().find(|e| e.id == 2).unwrap().child, None);
    let order: Vec<u64> = order_all(&entries).into_iter().map(|i| entries[i].id).collect();
    assert_eq!(order, vec![1, 3, 2, 4, 5]);
  }

  #[test]
  fn above_below_inside_a_group_keeps_the_sibling_parent() {
    let mut entries = sample();
    set_child(&mut entries, 2, Some(1));
    set_child(&mut entries, 3, Some(1));
    assert!(move_siblings(&mut entries, &[4], 2, DropZone::Above));
    assert_eq!(entries.iter().find(|e| e.id == 4).unwrap().child, Some(1));
    assert_eq!(entries.len(), 5);
    assert!(!has_cycle(&entries));
  }

  #[test]
  fn ordering_includes_unreachable_entries_instead_of_dropping_them() {
    let mut entries = sample();
    set_child(&mut entries, 1, Some(2));
    set_child(&mut entries, 2, Some(1));
    let order = order_all(&entries);
    let mut sorted: Vec<usize> = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 1, 2, 3, 4], "every entry must get a slot");
    assert_eq!(entries[0].child, Some(2), "ordering must not repair user data");
  }

  #[test]
  fn dragging_an_unselected_row_moves_only_that_row() {
    let entries = sample();
    assert_eq!(moved_ids(&entries, 4, &HashSet::from([1, 2])), vec![4]);
  }

  #[test]
  fn can_drop_rejects_self_and_missing_targets_for_every_zone() {
    let entries = sample();
    for zone in [DropZone::Above, DropZone::Onto, DropZone::Below] {
      assert!(!can_drop(&entries, &[1], 1, zone));
      assert!(!can_drop(&entries, &[], 2, zone));
      assert!(!can_drop(&entries, &[1], 99, zone));
    }
  }

  #[test]
  fn can_drop_rejects_an_ancestor_under_its_descendant() {
    let mut entries = sample();
    set_child(&mut entries, 2, Some(1));
    assert!(!can_drop(&entries, &[1], 2, DropZone::Onto));
    assert!(can_drop(&entries, &[1], 2, DropZone::Below));
    assert!(can_drop(&entries, &[3], 2, DropZone::Onto));
  }

  #[test]
  fn renumber_gives_every_entry_a_unique_index() {
    let mut entries = sample();
    set_child(&mut entries, 2, Some(1));
    for e in &mut entries {
      e.index = 7;
    }
    renumber(&mut entries);
    let mut indices: Vec<u64> = entries.iter().map(|e| e.index).collect();
    indices.sort_unstable();
    assert_eq!(indices, vec![0, 1, 2, 3, 4]);
  }
}
