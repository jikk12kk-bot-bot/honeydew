//! Performance mode (0.0.38): the CTRL menu's `Performance mode`, its pads and the engine they give.

use super::*;
use crate::song::Event;
use crate::ui::views::perform;

fn note(pos: u32, key: u8) -> Event {
    Event::Note {
        pos,
        len_beats: 1.0,
        key,
        velocity: Event::DEFAULT_VELOCITY,
        pan: Event::DEFAULT_PAN,
        slide: false,
    }
}

/// Drums (1) with a clip at bar 1, MiniSynth (2) with clips at bars 1 and 2, as loaded.
fn rig() -> Rig {
    let mut rig = Rig::with_drums_and_synth();
    let song = &mut rig.app.song;
    song.channels[1].lanes[0].add_clip(0, 4.0);
    let synth = &mut song.channels[2].lanes[0];
    synth.add_clip(0, 4.0).events = vec![note(0, 60)];
    synth.add_clip(512, 4.0).events = vec![note(0, 64)];
    rig.app.song_edited(SongEdit::Replaced, 0);
    rig.frame(vec![]);
    rig
}

fn synth_clips(rig: &Rig) -> Vec<(u32, f64, Vec<Event>)> {
    let played = rig.app.solo().expect("Performance mode's engine");
    (played.channels[2].lanes[0].clips.iter())
        .map(|c| (c.start_tick, c.visible_ticks(), c.events.clone()))
        .collect()
}

#[test]
fn performance_mode_launches_clips_at_the_bar_and_closing_gives_the_song_back() {
    let mut rig = rig();
    rig.app.main_screen.playing = true;
    rig.frame(vec![]);
    rig.ctrl_pick("Performance mode");
    rig.frame(vec![]);
    assert_eq!(rig.overlays().last(), Some(&Overlay::Perform));
    assert!(!rig.app.main_screen.playing, "opening stops the song");
    let played = rig.app.solo().expect("Performance mode's engine");
    let clips = played.channels.iter().flat_map(|c| &c.lanes);
    assert!(
        clips.into_iter().all(|l| l.clips.is_empty()),
        "nothing launched yet"
    );
    // The song keeps its clips.
    assert_eq!(rig.app.song.channels[2].lanes[0].clips.len(), 2);

    // Stopped, a pad starts the transport from the start of the playhead's bar.
    let pad = rig.text_rect("Bar 2").center();
    rig.click(pad);
    rig.frame(vec![]);
    assert!(rig.app.main_screen.playing, "the launch plays");
    let open = perform::HOLD_TICKS as f64;
    assert_eq!(synth_clips(&rig), [(0, open, vec![note(0, 64)])]);

    // Playing, `Stop all` ends it at the next bar line.
    rig.rec.0.borrow_mut().tick = 100;
    rig.frame(vec![]);
    let stop = rig.text_rect(perform::STOP_ALL).center();
    rig.click(stop);
    rig.frame(vec![]);
    assert_eq!(synth_clips(&rig), [(0, 512.0, vec![note(0, 64)])]);

    // `Close` gives the engine the song again, stopped.
    let close = rig.text_rect(perform::CLOSE).center();
    rig.click(close);
    rig.frame(vec![]);
    assert!(!rig.overlays().contains(&Overlay::Perform));
    assert_eq!(rig.app.solo(), None);
    assert!(!rig.app.main_screen.playing, "closing stops it");
}
