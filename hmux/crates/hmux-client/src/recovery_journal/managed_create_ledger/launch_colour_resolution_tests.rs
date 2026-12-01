use super::{TerminalDefaultColors, resolved_launch_colors};

fn colours(background: u32) -> TerminalDefaultColors {
    TerminalDefaultColors::new(0xe5_e5_e5, background).unwrap()
}

#[test]
fn an_ordinary_create_uses_the_request() {
    let request = colours(0x24_27_3a);

    assert_eq!(resolved_launch_colors(None, Some(request)), Some(request));
}

#[test]
fn a_recipe_that_carries_a_seed_keeps_owning_it() {
    let stored = colours(0x1f_24_30);
    let request = colours(0x24_27_3a);

    assert_eq!(
        resolved_launch_colors(Some(Some(stored)), Some(request)),
        Some(stored),
    );
}

#[test]
fn a_recipe_without_a_seed_does_not_erase_the_request() {
    let request = colours(0x24_27_3a);

    // Erasing it left the session on TerminalDefaultColors::default() —
    // black — and every TUI that asks for the background before painting
    // picked its own dark surface (2026-09-01).
    assert_eq!(
        resolved_launch_colors(Some(None), Some(request)),
        Some(request),
    );
}

#[test]
fn nothing_anywhere_stays_nothing() {
    assert_eq!(resolved_launch_colors(Some(None), None), None);
    assert_eq!(resolved_launch_colors(None, None), None);
}
