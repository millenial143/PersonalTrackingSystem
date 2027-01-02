use super::*;

#[test]
fn unavailable_host_never_hides_the_window() {
    let state = Visibility::default();
    assert_eq!(state.check_hide(state.generation(), false), Err(NO_HOST));
    assert!(state.check_hide(state.generation(), true).is_ok());
}

#[test]
fn opening_or_closing_supersedes_an_inflight_hide() {
    let state = Visibility::default();
    let request = state.generation();
    state.cancel_pending_hide();
    assert!(state.check_hide(request, true).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn restore_only_for_the_hidden_window_whose_host_was_lost() {
    let state = Visibility::default();
    let generation = state.generation();
    assert!(!state.restore_on_host_loss(generation, false));
    state.hidden_to_tray.store(true, Relaxed);
    assert!(state.restore_on_host_loss(generation, false));
    assert!(!state.restore_on_host_loss(generation, true));
    state.cancel_pending_hide();
    assert!(!state.restore_on_host_loss(generation, false));
    assert!(state.restore_on_host_loss(state.generation(), false));
    state.mark_revealed();
    assert!(!state.restore_on_host_loss(state.generation(), false));
}
