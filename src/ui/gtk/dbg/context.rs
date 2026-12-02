pub(super) fn context_values<T>(selected: Vec<T>, fallback: Option<T>) -> Vec<T> {
  if selected.is_empty() {
    fallback.into_iter().collect()
  } else {
    selected
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn selection_wins_over_right_click_target() {
    assert_eq!(context_values(vec![1, 2], Some(9)), vec![1, 2]);
  }

  #[test]
  fn right_click_target_is_used_when_nothing_is_selected() {
    assert_eq!(context_values(Vec::<u64>::new(), Some(9)), vec![9]);
    assert!(context_values(Vec::<u64>::new(), None).is_empty());
  }
}
