//! Keyboard navigation helpers shared by all screens.

use ratatui::widgets::ListState;

/// Move the list selection by `delta`, clamped to bounds.
pub fn scroll(state: &mut ListState, len: usize, delta: i32) {
    if len == 0 {
        state.select(None);
        return;
    }
    let current = state.selected().unwrap_or(0) as i32;
    let next = (current + delta).clamp(0, len as i32 - 1);
    state.select(Some(next as usize));
}

/// First item selected by default for a fresh list.
pub fn initial_state(len: usize) -> ListState {
    let mut state = ListState::default();
    if len > 0 {
        state.select(Some(0));
    }
    state
}
