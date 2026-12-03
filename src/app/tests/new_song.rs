//! SONGS `New` through the Song options dialog, and what it writes.

use eframe::egui::Shape;

use super::*;
use crate::song::TimeSig;
use crate::ui::song_options::{ID, TITLE};

/// Clicks the dialog's widget `part`, then lets a popup it opens show.
fn click_part(rig: &mut Rig, part: &str) {
    rig.click_id(egui::Id::new(ID).with(part));
    rig.frame(vec![]);
}

/// Clicks where the last frame painted `text` last (a popup item over what it covers).
fn click_painted(rig: &mut Rig, text: &str) {
    let at = (rig.out.shapes.iter().rev())
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{text:?} not painted"));
    rig.click(at);
    rig.frame(vec![]);
}

/// #124, #138: the dialog's name field holds `New Song`, selected, so typing replaces it; `OK` names the song so.
#[test]
fn the_typed_name_is_the_new_songs_title() {
    let mut rig = Rig::new();
    rig.open_menu(MenuTab::Songs);
    rig.click_id(songs_id(("big", 0_usize)));
    rig.frame(vec![egui::Event::Text("Beat".into())]);
    click_part(&mut rig, "ok");
    assert_eq!(rig.app.song.title, "Beat");
}
