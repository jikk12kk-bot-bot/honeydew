//! Linked clips (0.0.38): clips that share a link id ([`super::ClipFileState::link`]) play the same content, wherever
//! they sit (any position, any track of the same kind). Each keeps its own place, length, window into the content and
//! mute; an edit to the content of one (its notes, hits, points and their shapes, its loop length, its sample) is made to
//! all of them.
//!
//! The editors edit one clip as ever; [`sync`] runs before each song edit is kept and copies the edited member's content
//! to the rest. It finds the edited one against what it saw last ([`Seen`]): a member whose content changed since. A
//! clip that joins a link (a copy of a linked clip) stays linked when it plays the same content, and leaves the link when
//! it does not (a clip made from part of another). A link with one clip left is none.
//!
//! Saved as an `HDLk` chunk in the clip (`flm`), which FL Studio Mobile skips: there each clip keeps its own copy of the
//! content, so an old reader and an old song lose nothing.

use std::collections::HashMap;

use super::file::Raw;
use super::lane::{Clip, Event, LaneKind};
use super::{SamplerSlot, Song};

/// What linked clips share.
#[derive(Clone, Debug, PartialEq)]
pub struct Content {
    events: Vec<Event>,
    loop_len_beats: f64,
    shapes: Vec<(u32, honeydew_audio::automation::Shape)>,
    sample: Option<Box<SamplerSlot>>,
    source_len_beats: f64,
}

impl Content {
    pub fn of(clip: &Clip) -> Self {
        Self {
            events: clip.events.clone(),
            loop_len_beats: clip.loop_len_beats,
            shapes: clip.file.shapes.clone(),
            sample: clip.file.sample.clone(),
            source_len_beats: clip.file.source_len_beats,
        }
    }

    /// Whether `clip` plays this content.
    fn plays_in(&self, clip: &Clip) -> bool {
        self.events == clip.events
            && self.loop_len_beats == clip.loop_len_beats
            && self.shapes == clip.file.shapes
            && same_sample(self.sample.as_deref(), clip.file.sample.as_deref())
            && self.source_len_beats == clip.file.source_len_beats
    }

    /// `clip` plays this content from now on. Its kept event bytes go: they were another content's.
    fn put(&self, clip: &mut Clip) {
        clip.events.clone_from(&self.events);
        clip.loop_len_beats = self.loop_len_beats;
        clip.file.shapes.clone_from(&self.shapes);
        // A sample keeps the clip's own slot id, which a load gives each clip.
        let id = clip.file.sample.as_ref().map(|s| s.file.id);
        clip.file.sample.clone_from(&self.sample);
        if let (Some(id), Some(slot)) = (id, clip.file.sample.as_mut()) {
            slot.file.id = id;
        }
        clip.file.source_len_beats = self.source_len_beats;
        clip.file.raw_events = Raw::default();
    }
}

/// Whether two clips play the same sample, whatever slot ids a load gave them.
fn same_sample(a: Option<&SamplerSlot>, b: Option<&SamplerSlot>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if a.file.id != b.file.id => {
            let mut b = b.clone();
            b.file.id = a.file.id;
            *a == b
        }
        _ => a == b,
    }
}

/// A clip by its channel id, lane index and clip id.
type Member = (i32, usize, u32);

/// What [`sync`] saw of each link last: its members and their content.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    links: HashMap<u32, (Vec<Member>, Content)>,
}

impl Seen {
    /// Forgets every link (another song).
    pub fn clear(&mut self) {
        self.links.clear();
    }
}

/// A link id no clip of `song` has.
pub fn new_link(song: &Song) -> u32 {
    let most = (song.channels.iter())
        .flat_map(|c| &c.lanes)
        .flat_map(|l| &l.clips)
        .map(|c| c.file.link)
        .max()
        .unwrap_or(0);
    most.saturating_add(1)
}

/// Makes every link's clips play the same content again (see the module docs); whether a clip changed.
pub fn sync(song: &mut Song, seen: &mut Seen) -> bool {
    // Each link's clips as (channel index, lane index, clip index), in song order.
    let mut groups: HashMap<u32, Vec<(usize, usize, usize)>> = HashMap::new();
    for (c, channel) in song.channels.iter().enumerate() {
        for (l, lane) in channel.lanes.iter().enumerate() {
            for (k, clip) in lane.clips.iter().enumerate() {
                if clip.file.link != 0 {
                    groups.entry(clip.file.link).or_default().push((c, l, k));
                }
            }
        }
    }
    let mut changed = false;
    let mut links: Vec<u32> = groups.keys().copied().collect();
    links.sort_unstable();
    for link in links {
        let mut members = groups.remove(&link).unwrap_or_default();
        let member = |song: &Song, (c, l, k): (usize, usize, usize)| -> Member {
            (
                song.channels[c].id,
                l,
                song.channels[c].lanes[l].clips[k].id,
            )
        };
        let content = |song: &Song, (c, l, k): (usize, usize, usize)| -> Content {
            Content::of(&song.channels[c].lanes[l].clips[k])
        };
        let plays = |song: &Song, source: &Content, (c, l, k): (usize, usize, usize)| {
            source.plays_in(&song.channels[c].lanes[l].clips[k])
        };
        let unlink = |song: &mut Song, (c, l, k): (usize, usize, usize)| {
            song.channels[c].lanes[l].clips[k].file.link = 0;
        };
        // One kind of track: a clip on a track of another kind than the first leaves.
        let kind: LaneKind = {
            let (c, l, _) = members[0];
            song.channels[c].lanes[l].kind
        };
        let (same, other): (Vec<_>, Vec<_>) = (members.iter().copied())
            .partition(|&(c, l, _)| song.channels[c].lanes[l].kind == kind);
        for at in other {
            unlink(song, at);
        }
        members = same;
        let source = match seen.links.get(&link) {
            Some((before, last)) => {
                // A newcomer that plays other content was made from part of a clip: it leaves.
                let (kept, gone): (Vec<_>, Vec<_>) = (members.iter().copied())
                    .partition(|&at| before.contains(&member(song, at)) || plays(song, last, at));
                for at in gone {
                    unlink(song, at);
                }
                members = kept;
                match members.iter().find(|&&at| !plays(song, last, at)) {
                    Some(&at) => content(song, at),
                    None => last.clone(),
                }
            }
            // A link not seen yet (a song just loaded): its first clip's content. A clip that plays other content
            // (edited where links are not known) leaves it, so nothing a file holds is lost.
            None => {
                let source = content(song, members[0]);
                let (same, other): (Vec<_>, Vec<_>) =
                    (members.iter().copied()).partition(|&at| plays(song, &source, at));
                for at in other {
                    unlink(song, at);
                }
                members = same;
                source
            }
        };
        if members.len() < 2 {
            for &at in &members {
                unlink(song, at);
            }
            seen.links.remove(&link);
            continue;
        }
        for &(c, l, k) in &members {
            let target = &mut song.channels[c].lanes[l].clips[k];
            if !source.plays_in(target) {
                source.put(target);
                changed = true;
            }
        }
        let keys = members.iter().map(|&at| member(song, at)).collect();
        seen.links.insert(link, (keys, source));
    }
    // Links no clip has any more.
    let present: Vec<u32> = (song.channels.iter())
        .flat_map(|c| &c.lanes)
        .flat_map(|l| &l.clips)
        .map(|c| c.file.link)
        .filter(|&l| l != 0)
        .collect();
    seen.links.retain(|link, _| present.contains(link));
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::ChannelKind;

    fn note(pos: u32, key: u8) -> Event {
        Event::Note {
            pos,
            len_beats: 1.0,
            key,
            velocity: 200,
            pan: 127,
            slide: false,
        }
    }

    /// A song with an instrument channel holding clips at bars 0, 1 and 2, the first two linked.
    fn song() -> Song {
        let mut song = Song::default();
        song.add_channel(ChannelKind::Instrument);
        let lane = &mut song.channels[1].lanes[0];
        for (bar, link) in [(0, 1), (1, 1), (2, 0)] {
            let clip = lane.add_clip(bar * 4 * crate::song::PPQ, 4.0);
            clip.events.push(note(0, 60));
            clip.file.link = link;
        }
        song
    }

    fn clips(song: &mut Song) -> &mut Vec<Clip> {
        &mut song.channels[1].lanes[0].clips
    }

    #[test]
    fn an_edit_to_one_linked_clip_is_made_to_the_others_only() {
        let (mut song, mut seen) = (song(), Seen::default());
        assert!(!sync(&mut song, &mut seen));
        clips(&mut song)[1].events.push(note(96, 64));
        clips(&mut song)[1].loop_len_beats = 8.0;
        assert!(sync(&mut song, &mut seen));
        let clips = clips(&mut song);
        assert_eq!(clips[0].events, [note(0, 60), note(96, 64)]);
        assert_eq!(clips[0].loop_len_beats, 8.0);
        assert_eq!(clips[2].events, [note(0, 60)], "not linked");
        // Each keeps its own place.
        assert_eq!(clips[0].start_tick, 0);
    }

    #[test]
    fn a_copy_stays_linked_and_a_part_of_one_leaves() {
        let (mut song, mut seen) = (song(), Seen::default());
        sync(&mut song, &mut seen);
        let lane = &mut song.channels[1].lanes[0];
        let mut copy = lane.clips[0].clone();
        lane.last_clip_id += 1;
        copy.id = lane.last_clip_id;
        let mut part = copy.clone();
        lane.last_clip_id += 1;
        part.id = lane.last_clip_id;
        part.events.clear();
        lane.clips.push(copy);
        lane.clips.push(part);
        assert!(!sync(&mut song, &mut seen));
        let links: Vec<u32> = clips(&mut song).iter().map(|c| c.file.link).collect();
        assert_eq!(links, [1, 1, 0, 1, 0]);
    }

    #[test]
    fn a_link_of_one_clip_is_none() {
        let (mut song, mut seen) = (song(), Seen::default());
        sync(&mut song, &mut seen);
        clips(&mut song).remove(1);
        sync(&mut song, &mut seen);
        assert_eq!(clips(&mut song)[0].file.link, 0);
        assert_eq!(new_link(&song), 1);
    }

    #[test]
    fn links_are_saved_apart_and_each_clip_keeps_its_content() {
        let mut song = song();
        let bytes = crate::flm::write(&song).unwrap();
        let hdlk = |b: &[u8]| b.windows(4).filter(|w| *w == b"HDLk").count();
        assert_eq!(hdlk(&bytes), 2, "one a linked clip");
        let mut read = crate::flm::read(&bytes).unwrap();
        let kept = |song: &mut Song| -> Vec<(u32, Vec<Event>, u32)> {
            (clips(song).iter())
                .map(|c| (c.start_tick, c.events.clone(), c.file.link))
                .collect()
        };
        assert_eq!(kept(&mut read), kept(&mut song));
        clips(&mut song).iter_mut().for_each(|c| c.file.link = 0);
        assert_eq!(hdlk(&crate::flm::write(&song).unwrap()), 0);
    }

    #[test]
    fn linked_audio_clips_stay_linked_whatever_their_slot_ids() {
        let (mut song, mut seen) = (song(), Seen::default());
        for (k, clip) in clips(&mut song).iter_mut().enumerate() {
            let slot = SamplerSlot {
                name: "Loop".into(),
                ..SamplerSlot::default()
            };
            clip.file.sample = Some(Box::new(slot));
            clip.file.sample.as_mut().unwrap().file.id = k as u32 + 1;
        }
        assert!(!sync(&mut song, &mut seen));
        assert_eq!(clips(&mut song)[1].file.link, 1, "still linked");
        clips(&mut song)[0].file.sample.as_mut().unwrap().name = "Other".into();
        assert!(sync(&mut song, &mut seen));
        let slot = clips(&mut song)[1].file.sample.clone().unwrap();
        assert_eq!((slot.name.as_str(), slot.file.id), ("Other", 2));
    }

    #[test]
    fn a_loaded_song_s_clip_that_plays_other_content_leaves_its_link() {
        let (mut song, mut seen) = (song(), Seen::default());
        clips(&mut song)[1].events.clear();
        assert!(!sync(&mut song, &mut seen));
        assert_eq!(clips(&mut song)[1].events, []);
        let links: Vec<u32> = clips(&mut song).iter().map(|c| c.file.link).collect();
        assert_eq!(links, [0, 0, 0], "a link of one is none");
    }
}
