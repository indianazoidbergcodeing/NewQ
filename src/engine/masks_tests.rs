//! A playing cue's blend mode and masks: copied from its cue as it plays,
//! its mask file read where this computer has it (R20: not before the show
//! network's finder says it is here and whole), a track matte found among
//! the display's layers and kept off it.

use super::*;
use crate::net::media::{Finder, Local, Transfer};
use crate::show::{BlendMode, CueType, MaskChannel, MaskPicture, MaskShape, Show};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn tick_until(e: &mut Engine, show: &Show, what: &str, mut cond: impl FnMut(&Engine) -> bool) {
    let t0 = Instant::now();
    while !cond(e) {
        assert!(t0.elapsed() < Duration::from_secs(10), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
        e.tick(show, 0.005);
    }
}

fn shape_cue(show: &mut Show) -> CueId {
    let mut c = show.make_cue(CueType::Shape, None, show.cues.len());
    let m = c.kind.media_mut().unwrap();
    m.transition = crate::show::Transition::Cut;
    m.fade_in = 0.0;
    let id = c.id;
    show.cues.push(c);
    id
}

/// A grey ramp across, written as a PNG.
fn ramp_png(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("ramp.png");
    let img = image::RgbaImage::from_fn(64, 8, |x, _| {
        let v = (x * 4) as u8;
        image::Rgba([v, v, v, 255])
    });
    img.save(&path).unwrap();
    path
}

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("newq_mask_{name}_{}", std::process::id()))
}

#[test]
fn a_mask_file_is_read_and_follows_the_cue_and_edits_show_at_once() {
    let mut e = Engine::for_tests();
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let png = ramp_png(&temp("read"));
    let id = shape_cue(&mut show);
    {
        let m = show.cue_mut(id).unwrap().kind.media_mut().unwrap();
        m.blend = BlendMode::Screen;
        m.mask.picture = Some(MaskPicture::file(png.clone()));
    }
    e.fire(&show, id);
    tick_until(&mut e, &show, "the mask read", |e| {
        e.layers(out)
            .first()
            .is_some_and(|l| l.mix.image.is_ready())
    });
    let layers = e.layers(out);
    let l = &layers[0];
    assert_eq!(l.mix.blend, BlendMode::Screen);
    let img = l.mix.image.image.as_ref().unwrap();
    assert_eq!((img.width, img.height), (64, 8));
    // Its light as written: the ramp.
    assert_eq!(img.data[4 * 10], 40);
    let v = l.mix.image.version;
    drop(layers);
    // Edited while it plays: a shape mask and another mode, at the next tick.
    {
        let m = show.cue_mut(id).unwrap().kind.media_mut().unwrap();
        m.blend = BlendMode::Multiply;
        m.mask.shape = Some(MaskShape::default());
        m.mask.picture.as_mut().unwrap().channel = MaskChannel::Alpha;
    }
    e.tick(&show, 0.005);
    let layers = e.layers(out);
    assert_eq!(layers[0].mix.blend, BlendMode::Multiply);
    assert!(layers[0].mix.mask.shape.is_some());
    assert_eq!(
        layers[0].mix.image.version, v,
        "the same file isn't read again"
    );
}

/// The first time a cue is on its display it already has its blend mode
/// and shape mask: never a frame in Normal or unmasked at GO.
#[test]
fn a_cue_is_blended_and_masked_from_its_first_frame() {
    let mut e = Engine::for_tests();
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let id = shape_cue(&mut show);
    {
        let m = show.cue_mut(id).unwrap().kind.media_mut().unwrap();
        m.blend = BlendMode::Difference;
        m.mask.shape = Some(MaskShape::default());
    }
    e.fire(&show, id);
    let t0 = Instant::now();
    while e.layers(out).is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "never up");
        std::thread::sleep(Duration::from_millis(1));
        e.tick(&show, 0.001);
    }
    let layers = e.layers(out);
    assert_eq!(layers[0].mix.blend, BlendMode::Difference);
    assert!(layers[0].mix.mask.shape.is_some());
}

#[test]
fn a_mask_file_that_cant_be_read_is_said_and_shows_nothing_through_it() {
    let mut e = Engine::for_tests();
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let dir = temp("bad");
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("not-a-picture.png");
    std::fs::write(&bad, b"these are words").unwrap();
    let id = shape_cue(&mut show);
    show.cue_mut(id)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::file(bad.clone()));
    e.fire(&show, id);
    // Said, and its picture up (either may come first).
    tick_until(&mut e, &show, "said and up", |e| {
        e.messages
            .iter()
            .any(|(_, p)| p.contains("mask file") && p.contains("can't be read"))
            && !e.layers(out).is_empty()
    });
    assert!(
        e.layers(out)
            .first()
            .is_some_and(|l| !l.mix.image.is_ready())
    );
}

/// A show network's finder: the mask file isn't here until `arrive`.
struct Fake {
    here: AtomicBool,
    generation: AtomicU64,
    copy: PathBuf,
}

impl Finder for Fake {
    fn local(&self, _: &Path) -> Local {
        if self.here.load(Ordering::SeqCst) {
            Local::Here(self.copy.clone())
        } else {
            Local::Transferring(Transfer::WAITING)
        }
    }
    fn facts(&self, _: &Path) -> Option<crate::net::store::manifest::Facts> {
        None
    }
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}

#[test]
fn a_mask_file_on_its_way_is_read_only_once_it_is_here_and_from_where_it_is() {
    let mut e = Engine::for_tests();
    let copy = ramp_png(&temp("net"));
    let fake = Arc::new(Fake {
        here: AtomicBool::new(false),
        generation: AtomicU64::new(1),
        copy,
    });
    e.set_media_finder(Some(fake.clone()));
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let id = shape_cue(&mut show);
    // The primary's path, which this computer doesn't have.
    show.cue_mut(id)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::file(PathBuf::from("/on/the/primary/ramp.png")));
    e.fire(&show, id);
    // Not here: the "not here yet" card in its place (shown whole), said once.
    tick_until(&mut e, &show, "its card up", |e| !e.layers(out).is_empty());
    for _ in 0..20 {
        e.tick(&show, 0.005);
    }
    let layers = e.layers(out);
    assert!(
        !layers[0].mix.image.is_ready(),
        "not read before it is here"
    );
    assert!(layers[0].carded, "the card is up in its place");
    assert!(matches!(layers[0].source, LayerSource::Image(..)));
    drop(layers);
    let said = |e: &Engine| {
        e.messages
            .iter()
            .filter(|(_, m)| m.contains("isn't on this computer yet"))
            .count()
    };
    assert_eq!(said(&e), 1);
    fake.here.store(true, Ordering::SeqCst);
    fake.generation.fetch_add(1, Ordering::SeqCst);
    tick_until(&mut e, &show, "read once here", |e| {
        e.layers(out)
            .first()
            .is_some_and(|l| l.mix.image.is_ready() && !l.carded)
    });
    // The masked picture in the card's place.
    assert!(matches!(e.layers(out)[0].source, LayerSource::Image(..)));
    assert_eq!(said(&e), 1, "said once");
}

#[test]
fn a_track_matte_is_found_on_the_display_and_kept_off_it() {
    let mut e = Engine::for_tests();
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let matte = shape_cue(&mut show);
    let shown = shape_cue(&mut show);
    // On a layer of its own, so neither replaces the other.
    show.cue_mut(matte).unwrap().kind.media_mut().unwrap().layer = 1;
    show.cue_mut(shown)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(matte));
    // Before its matte plays: masked by nothing there.
    e.fire(&show, shown);
    tick_until(&mut e, &show, "up", |e| !e.layers(out).is_empty());
    let layers = e.layers(out);
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].matte, None);
    drop(layers);
    e.fire(&show, matte);
    tick_until(&mut e, &show, "both up", |e| e.layers(out).len() == 2);
    let layers = e.layers(out);
    let m = layers.iter().find(|l| l.cue == matte).unwrap();
    let s = layers.iter().find(|l| l.cue == shown).unwrap();
    assert!(m.is_matte && !s.is_matte);
    assert_eq!(s.matte, Some(m.instance));
    // A cue naming itself has no matte, and isn't one.
    drop(layers);
    show.cue_mut(shown)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(shown));
    e.tick(&show, 0.005);
    let layers = e.layers(out);
    assert!(layers.iter().all(|l| !l.is_matte && l.matte.is_none()));
}

fn file_media(path: &Path, invert: bool) -> MediaCue {
    let mut m = MediaCue::new(PathBuf::new(), None);
    m.mask.picture = Some(MaskPicture {
        invert,
        ..MaskPicture::file(path.to_path_buf())
    });
    m
}

/// Follow until its reader has answered (`now` stands still meanwhile).
fn settle(mix: &mut CueMix, m: &MediaCue, now: Instant) -> usize {
    let t0 = Instant::now();
    let mut said = mix.follow(m, None, now).len();
    while mix.image.loader.is_some() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the reader never answered"
        );
        std::thread::sleep(Duration::from_millis(2));
        said += mix.follow(m, None, now).len();
    }
    said
}

/// A file that can't be read is tried again every few seconds (it may be
/// put right), and said once.
#[test]
fn an_unreadable_mask_file_is_tried_again_and_said_once() {
    let dir = temp("unreadable");
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"not a picture").unwrap();
    let m = file_media(&bad, false);
    let mut mix = CueMix::default();
    let t0 = Instant::now();
    let mut said = 0;
    for step in 0..=120u64 {
        said += settle(&mut mix, &m, t0 + Duration::from_millis(step * 100));
    }
    assert_eq!(said, 1, "said once over 12 s");
    assert!(
        mix.image.reads >= 3,
        "tried again: {} reads",
        mix.image.reads
    );
    assert!(!mix.image.is_ready());
}

/// A reader that stopped without an answer (a panic) is a failed read: no
/// new reader each tick.
#[test]
fn a_reader_that_stopped_is_not_started_again_each_tick() {
    let dir = temp("stopped");
    let png = ramp_png(&dir);
    let m = file_media(&png, false);
    let mut mix = CueMix::default();
    let now = Instant::now();
    mix.follow(&m, None, now);
    assert_eq!(mix.image.reads, 1);
    let (tx, rx) = crossbeam_channel::bounded(1);
    drop(tx);
    mix.image.loader = Some(rx);
    for k in 0..20u64 {
        mix.follow(&m, None, now + Duration::from_millis(k * 10));
    }
    assert_eq!(mix.image.reads, 1, "no new reader every tick");
    // Tried again later.
    settle(&mut mix, &m, now + READ_AGAIN + Duration::from_millis(1));
    assert_eq!(mix.image.reads, 2);
    assert!(mix.image.is_ready());
}

/// A mask file that changes on disk is read again (the old picture stays
/// until the new one is read).
#[test]
fn a_mask_file_changed_on_disk_is_read_again() {
    let dir = temp("changed");
    let png = ramp_png(&dir);
    let m = file_media(&png, false);
    let mut mix = CueMix::default();
    let t0 = Instant::now();
    settle(&mut mix, &m, t0);
    let v = mix.image.version;
    assert!(mix.image.is_ready());
    image::RgbaImage::from_fn(32, 32, |_, _| image::Rgba([9, 9, 9, 255]))
        .save(&png)
        .unwrap();
    // Looked at again (on a thread) and read again.
    let waited = Instant::now();
    while mix.image.version == v {
        assert!(
            waited.elapsed() < Duration::from_secs(10),
            "never read again"
        );
        std::thread::sleep(Duration::from_millis(2));
        settle(&mut mix, &m, t0 + LOOK_EVERY);
    }
    assert_eq!(mix.image.image.as_ref().unwrap().width, 32);
}

/// A preloaded cue's mask file is read with its preload: its first frame
/// is masked.
#[test]
fn a_preloaded_cues_mask_file_is_ready_at_its_first_frame() {
    let Some((ff, still)) = crate::media::test_media("color_red.png") else {
        return;
    };
    let mut e = Engine::for_tests();
    e.ff = Some(ff);
    let mut show = Show::default();
    let out = show.outputs[0].id;
    let png = ramp_png(&temp("preload"));
    let mut c = show.make_cue(CueType::Image, Some(still), 0);
    {
        let m = c.kind.media_mut().unwrap();
        m.transition = crate::show::Transition::Cut;
        m.fade_in = 0.0;
        m.mask.picture = Some(MaskPicture::file(png));
    }
    let id = c.id;
    show.cues.push(c);
    e.playhead = Some(id);
    tick_until(&mut e, &show, "the mask read ahead", |e| {
        e.mask_preloads.get(&id).is_some_and(|m| m.image.is_ready())
    });
    e.fire(&show, id);
    let t0 = Instant::now();
    while e.layers(out).is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "never up");
        std::thread::sleep(Duration::from_millis(1));
        e.tick(&show, 0.001);
    }
    assert!(
        e.layers(out)[0].mix.image.is_ready(),
        "masked from its first frame"
    );
}

/// At GO a track matte that can't work is said: a cue no longer in the
/// show, or two cues that take each other.
#[test]
fn a_dangling_or_circular_track_matte_is_said_at_go() {
    let mut e = Engine::for_tests();
    let mut show = Show::default();
    let a = shape_cue(&mut show);
    let b = shape_cue(&mut show);
    show.cue_mut(b).unwrap().kind.media_mut().unwrap().layer = 1;
    show.cue_mut(a)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(CueId(4242)));
    e.fire(&show, a);
    assert!(
        e.messages
            .iter()
            .any(|(_, m)| m.contains("track matte cue isn't in the show"))
    );
    // A ring of three.
    let c = shape_cue(&mut show);
    let set = |show: &mut Show, who: CueId, to: CueId| {
        show.cue_mut(who)
            .unwrap()
            .kind
            .media_mut()
            .unwrap()
            .mask
            .picture = Some(MaskPicture::cue(to));
    };
    show.cue_mut(c).unwrap().kind.media_mut().unwrap().layer = 2;
    set(&mut show, a, b);
    set(&mut show, b, c);
    set(&mut show, c, a);
    assert!(show.matte_would_cycle(a, b) && show.matte_would_cycle(c, a));
    e.fire(&show, b);
    assert!(
        e.messages
            .iter()
            .any(|(_, m)| m.contains("comes back round to it"))
    );
}

fn plain_layer(instance: u64, cue: u64, mix: &CueMix) -> LayerRef<'_> {
    LayerRef {
        instance,
        opacity: 1.0,
        fit: Fit::Stretch,
        transform: LayerTransform::default(),
        color: ColorAdjust::default(),
        fx: VideoFx::default(),
        source: LayerSource::Solid([0, 0, 0, 255]),
        cue: CueId(cue),
        mix,
        carded: false,
        mask_card: false,
        matte_cycle: false,
        matte: None,
        is_matte: false,
        wipe: None,
    }
}

fn takes(cue: u64) -> CueMix {
    let mut m = CueMix::default();
    m.mask.picture = Some(MaskPicture::cue(CueId(cue)));
    m
}

/// Cards and track mattes: a layer showing a card still keeps its matte
/// off the display; a matte showing a card counts as not there (and isn't
/// drawn); two cues that take each other are neither's matte.
#[test]
fn cards_and_cycles_among_track_mattes() {
    let none = CueMix::default();
    // A (a card) takes B: B is still kept off the display.
    let a_takes_b = takes(2);
    let mut ls = vec![plain_layer(1, 1, &a_takes_b), plain_layer(2, 2, &none)];
    ls[0].carded = true;
    find_mattes(&mut ls);
    assert!(
        ls[1].is_matte,
        "the matte film isn't shown though A is a card"
    );
    // B is a card: not there as a matte (A shows nothing), and not drawn.
    let mut ls = vec![plain_layer(1, 1, &a_takes_b), plain_layer(2, 2, &none)];
    ls[1].carded = true;
    find_mattes(&mut ls);
    assert_eq!(ls[0].matte, None);
    assert!(ls[1].is_matte);
    // A and B take each other: neither masks, both are drawn plain.
    let b_takes_a = takes(1);
    let mut ls = vec![plain_layer(1, 1, &a_takes_b), plain_layer(2, 2, &b_takes_a)];
    find_mattes(&mut ls);
    assert!(
        ls.iter()
            .all(|l| l.matte.is_none() && !l.is_matte && l.matte_cycle)
    );
    // A ring of three: the same; a cue outside it that takes one of it has
    // no matte (the ring's cues are drawn plain, no one's matte).
    let b_takes_c = takes(3);
    let c_takes_a = takes(1);
    let d_takes_a = takes(1);
    let mut ls = vec![
        plain_layer(1, 1, &a_takes_b),
        plain_layer(2, 2, &b_takes_c),
        plain_layer(3, 3, &c_takes_a),
        plain_layer(4, 4, &d_takes_a),
    ];
    find_mattes(&mut ls);
    assert!(ls[..3].iter().all(|l| l.matte.is_none() && l.matte_cycle));
    assert!(!ls[3].matte_cycle && ls[3].matte.is_none());
    assert!(ls.iter().all(|l| !l.is_matte), "all drawn");
    // A cue taking itself: drawn plain.
    let self_taker = takes(5);
    let mut ls = vec![plain_layer(5, 5, &self_taker)];
    find_mattes(&mut ls);
    assert!(ls[0].matte_cycle && !ls[0].is_matte);
}

/// Held while `blocking_look` blocks, as a share gone away would hold a
/// stat; how many looks gave up waiting.
static BLOCKED: AtomicBool = AtomicBool::new(true);
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

fn blocking_look(p: &Path) -> Stood {
    let t0 = Instant::now();
    while BLOCKED.load(Ordering::SeqCst) {
        if t0.elapsed() > Duration::from_secs(10) {
            GAVE_UP.fetch_add(1, Ordering::SeqCst);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    stood(p)
}

/// A stat that blocks (a share gone away) never holds the tick: the file
/// is looked at on a thread, and follow goes on returning meanwhile.
#[test]
fn a_stat_that_blocks_never_holds_the_tick() {
    let png = ramp_png(&temp("blocked"));
    let m = file_media(&png, false);
    let mut mix = CueMix::default();
    mix.image.set_look(blocking_look);
    let t0 = Instant::now();
    for k in 0..50u64 {
        // Well past `LOOK_EVERY`: a look is due again and again.
        mix.follow(&m, None, t0 + Duration::from_millis(k * 200));
    }
    assert_eq!(GAVE_UP.load(Ordering::SeqCst), 0, "no look held follow");
    assert!(!mix.image.is_ready(), "the read waits on its own thread");
    BLOCKED.store(false, Ordering::SeqCst);
    let waited = Instant::now();
    while !mix.image.is_ready() {
        assert!(waited.elapsed() < Duration::from_secs(10), "never read");
        std::thread::sleep(Duration::from_millis(2));
        mix.follow(&m, None, t0 + Duration::from_secs(20));
    }
}

/// What a preload's read of a mask file came to is said at GO: one that
/// can't be read, one not on this computer yet.
#[test]
fn a_preloaded_masks_trouble_is_said_at_go() {
    for away in [false, true] {
        let mut e = Engine::for_tests();
        let dir = temp(if away { "pre_away" } else { "pre_bad" });
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a picture").unwrap();
        if away {
            e.set_media_finder(Some(Arc::new(Fake {
                here: AtomicBool::new(false),
                generation: AtomicU64::new(1),
                copy: bad.clone(),
            })));
        }
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Image, Some(dir.join("still.png")), 0);
        c.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::file(bad.clone()));
        let id = c.id;
        show.cues.push(c);
        e.playhead = Some(id);
        tick_until(&mut e, &show, "the preload's read came to something", |e| {
            e.mask_preloads.get(&id).is_some_and(|m| {
                if away {
                    m.image.away.is_some()
                } else {
                    m.image.failed.is_some()
                }
            })
        });
        let words = if away {
            "isn't on this computer yet"
        } else {
            "can't be read"
        };
        assert!(
            !e.messages.iter().any(|(_, m)| m.contains(words)),
            "a preload says nothing"
        );
        e.fire(&show, id);
        assert!(
            e.messages.iter().any(|(_, m)| m.contains(words)),
            "said at GO ({words})"
        );
    }
}

/// A finder whose file is on its way at a percentage the test sets, its
/// generation standing still.
struct Arriving {
    done: AtomicU64,
}

impl Finder for Arriving {
    fn local(&self, _: &Path) -> Local {
        Local::Transferring(Transfer {
            done: self.done.load(Ordering::SeqCst),
            total: 100,
            eta_secs: None,
            known: true,
        })
    }
    fn facts(&self, _: &Path) -> Option<crate::net::store::manifest::Facts> {
        None
    }
    fn generation(&self) -> u64 {
        7
    }
}

/// While its mask file is on its way, its card's words follow the
/// transfer, though the finder's generation stands.
#[test]
fn a_mask_cards_words_follow_the_transfer() {
    let arriving = Arc::new(Arriving {
        done: AtomicU64::new(10),
    });
    let finder: Arc<dyn Finder> = arriving.clone();
    let m = file_media(Path::new("/on/the/primary/oval.png"), false);
    let mut mix = CueMix::default();
    let t0 = Instant::now();
    mix.follow(&m, Some(&finder), t0);
    let done = |mix: &CueMix| match &mix.image.away {
        Some(Local::Transferring(t)) => t.done,
        other => panic!("{other:?}"),
    };
    assert_eq!(done(&mix), 10);
    arriving.done.store(60, Ordering::SeqCst);
    mix.follow(&m, Some(&finder), t0 + Duration::from_millis(100));
    assert_eq!(done(&mix), 10, "not asked every tick");
    mix.follow(&m, Some(&finder), t0 + AWAY_EVERY);
    assert_eq!(done(&mix), 60, "asked again");
}

/// Cues sharing a mask file share its picture: one copy.
#[test]
fn cues_sharing_a_mask_file_share_its_picture() {
    let png = ramp_png(&temp("shared"));
    let m = file_media(&png, false);
    let (mut a, mut b) = (CueMix::default(), CueMix::default());
    let now = Instant::now();
    settle(&mut a, &m, now);
    settle(&mut b, &m, now);
    assert!(Arc::ptr_eq(
        a.image.image.as_ref().unwrap(),
        b.image.image.as_ref().unwrap()
    ));
}
