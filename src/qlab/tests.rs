//! The QLab-shaped OSC: every address asked, the replies' JSON, updates and
//! the 61 s rule on a clock the test owns, SLIP, and a round trip over
//! loopback UDP and TCP (no real Companion here: what it sends was read from
//! its QLab module's source).

use super::run::Qlab;
use super::server::{Event, OscServer};
use super::*;
use crate::output::OscArg;
use crate::remote::fixtures;
use crate::show::{CueType, Show};
use crate::ui::UiState;
use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::Arc;

fn text(s: &str) -> OscValue {
    OscValue::Text(s.into())
}
fn num(n: f64) -> OscValue {
    OscValue::Number(n)
}

fn get(cue: &str, key: &str) -> Option<Ask> {
    Some(Ask::Get {
        cue: cue.into(),
        key: key.into(),
    })
}

fn set(cue: &str, sets: Vec<(ValueTarget, f32)>, relative: bool) -> Option<Ask> {
    Some(Ask::Set {
        cue: cue.into(),
        sets,
        relative,
    })
}

#[test]
fn every_address_is_understood() {
    use Command as C;
    let cases: Vec<(&str, Vec<OscValue>, Option<Ask>)> = vec![
        ("/go", vec![], Some(Ask::Do(C::Go))),
        ("/stop", vec![], Some(Ask::Do(C::StopAll))),
        ("/panic", vec![], Some(Ask::Do(C::Panic))),
        ("/pause", vec![], Some(Ask::Do(C::Pause))),
        ("/resume", vec![], Some(Ask::Do(C::Resume))),
        ("/reset", vec![], Some(Ask::Do(C::Reset))),
        ("/togglePause", vec![], Some(Ask::TogglePause)),
        (
            "/playhead/2.5",
            vec![],
            Some(Ask::Do(C::Select("2.5".into()))),
        ),
        ("/select/7", vec![], Some(Ask::Do(C::Select("7".into())))),
        ("/cue/3/start", vec![], Some(Ask::Do(C::Fire("3".into())))),
        ("/cue/3/stop", vec![], Some(Ask::Do(C::Stop("3".into())))),
        (
            "/cue/3/pause",
            vec![],
            Some(Ask::Do(C::PauseCue("3".into()))),
        ),
        (
            "/cue/3/resume",
            vec![],
            Some(Ask::Do(C::ResumeCue("3".into()))),
        ),
        ("/cue/3/load", vec![], Some(Ask::Do(C::LoadCue("3".into())))),
        (
            "/cue/3/armed",
            vec![num(0.0)],
            Some(Ask::Do(C::Disarm("3".into()))),
        ),
        ("/cue/3/armed", vec![], get("3", "armed")),
        // TODO(audition): `/cue/<n>/preview` once Audition lands.
        ("/cue/3/preview", vec![], None),
        ("/cue/3/name", vec![], get("3", "name")),
        ("/cue/3/number", vec![], get("3", "number")),
        ("/cue/3/notes", vec![], get("3", "notes")),
        ("/cue/3/type", vec![], get("3", "type")),
        ("/cue/3/colorName", vec![], get("3", "colorname")),
        ("/cue/3/isRunning", vec![], get("3", "isrunning")),
        ("/cue/3/isPaused", vec![], get("3", "ispaused")),
        ("/cue/3/duration", vec![], get("3", "duration")),
        ("/cue/3/actionElapsed", vec![], get("3", "actionelapsed")),
        (
            "/cue/3/percentActionElapsed",
            vec![],
            get("3", "percentactionelapsed"),
        ),
        ("/cue/selected/name", vec![], get("selected", "name")),
        ("/cue/Playhead/number", vec![], get("playhead", "number")),
        ("/cue_id/12/uniqueID", vec![], get("#12", "uniqueid")),
        (
            "/cue/active/valuesForKeys",
            vec![text("[\"number\",\"isRunning\"]")],
            Some(Ask::Values {
                cue: "active".into(),
                keys: vec!["number".into(), "isRunning".into()],
            }),
        ),
        (
            "/cue/1/valuesForKeys",
            vec![text("number")],
            Some(Ask::Bad("valuesForKeys wants a JSON array of keys".into())),
        ),
        (
            "/cue_id/5/children",
            vec![],
            Some(Ask::Children("#5".into())),
        ),
        ("/workspaces", vec![], Some(Ask::Workspaces)),
        ("/workspace/abc/go", vec![], Some(Ask::Do(C::Go))),
        ("/workspace/abc/cueLists", vec![], Some(Ask::CueLists)),
        (
            "/workspace/abc/connect",
            vec![text("pass")],
            Some(Ask::Connect),
        ),
        ("/workspace/abc/thump", vec![], Some(Ask::Thump)),
        ("/cueLists", vec![], Some(Ask::CueLists)),
        ("/runningCues", vec![], Some(Ask::RunningCues)),
        (
            "/runningOrPausedCues",
            vec![],
            Some(Ask::RunningOrPausedCues),
        ),
        ("/selectedCues", vec![], Some(Ask::SelectedCues)),
        ("/version", vec![], Some(Ask::Version)),
        ("/updates", vec![num(1.0)], Some(Ask::Updates(Some(true)))),
        ("/updates", vec![num(0.0)], Some(Ask::Updates(Some(false)))),
        ("/updates", vec![], Some(Ask::Updates(None))),
        ("/thump", vec![], Some(Ask::Thump)),
        ("/connect", vec![], Some(Ask::Connect)),
        ("/disconnect", vec![], Some(Ask::Disconnect)),
        ("/alwaysReply", vec![num(1.0)], Some(Ask::AlwaysReply(true))),
        ("/udpKeepAlive", vec![num(1.0)], Some(Ask::KeepAlive)),
        ("/playheadID", vec![], Some(Ask::PlayheadId(None))),
        ("/playheadId", vec![], Some(Ask::PlayheadId(None))),
        (
            "/cue_id/L0/playheadID",
            vec![],
            Some(Ask::PlayheadId(Some("#L0".into()))),
        ),
        ("/cue_id/L2/go", vec![], Some(Ask::ListGo(2))),
        ("/cue_id/L0/stop", vec![], Some(Ask::Do(C::StopAll))),
        ("/showMode", vec![], Some(Ask::Setting("showmode".into()))),
        (
            "/settings/general/minGoTime",
            vec![],
            Some(Ask::Setting("mingotime".into())),
        ),
        // Values from outside.
        (
            "/cue/3/sliderLevel/0",
            vec![num(-6.0)],
            set("3", vec![(ValueTarget::Level, -6.0)], false),
        ),
        ("/cue/3/sliderLevel/0", vec![], get("3", "sliderlevel")),
        (
            "/cue/3/sliderLevel/0/+",
            vec![num(3.0)],
            set("3", vec![(ValueTarget::Level, 3.0)], true),
        ),
        (
            "/cue/3/sliderLevel/0/-",
            vec![num(3.0)],
            set("3", vec![(ValueTarget::Level, -3.0)], true),
        ),
        (
            "/cue/3/sliderLevel/2",
            vec![num(-6.0)],
            Some(Ask::Bad(
                "NewQ sets the main level only (sliderLevel/0)".into(),
            )),
        ),
        (
            "/cue/3/level",
            vec![text("-12")],
            set("3", vec![(ValueTarget::Level, -12.0)], false),
        ),
        (
            "/cue/3/opacity",
            vec![num(0.5)],
            set("3", vec![(ValueTarget::Opacity, 0.5)], false),
        ),
        ("/cue/3/opacity", vec![], get("3", "opacity")),
        (
            "/cue/3/translation",
            vec![num(0.1), num(-0.2)],
            set(
                "3",
                vec![(ValueTarget::X, 0.1), (ValueTarget::Y, -0.2)],
                false,
            ),
        ),
        (
            "/cue/3/translation",
            vec![num(0.1)],
            Some(Ask::Bad("translation wants 2 numbers".into())),
        ),
        (
            "/cue/3/translationX",
            vec![num(0.1)],
            set("3", vec![(ValueTarget::X, 0.1)], false),
        ),
        (
            "/cue/3/translationY/+",
            vec![num(0.1)],
            set("3", vec![(ValueTarget::Y, 0.1)], true),
        ),
        (
            "/cue/3/scale",
            vec![num(2.0)],
            set("3", vec![(ValueTarget::Scale, 2.0)], false),
        ),
        (
            "/cue/3/scale",
            vec![num(2.0), num(0.5)],
            set(
                "3",
                vec![(ValueTarget::ScaleX, 2.0), (ValueTarget::ScaleY, 0.5)],
                false,
            ),
        ),
        (
            "/cue/3/scaleY",
            vec![num(0.5)],
            set("3", vec![(ValueTarget::ScaleY, 0.5)], false),
        ),
        (
            "/cue/selected/opacity",
            vec![num(1.0)],
            set("selected", vec![(ValueTarget::Opacity, 1.0)], false),
        ),
        (
            "/workspace/x/cue/3/opacity",
            vec![num(0.0)],
            set("3", vec![(ValueTarget::Opacity, 0.0)], false),
        ),
        (
            "/cue/3/opacity",
            vec![num(f64::NAN)],
            Some(Ask::Bad("opacity wants 1 number".into())),
        ),
        ("/nothing/here", vec![], None),
        ("/cue/3/flying", vec![], None),
    ];
    for (address, args, want) in cases {
        assert_eq!(ask(address, &args), want, "{address} {args:?}");
    }
}

#[test]
fn every_argument_is_read_and_bundles_open() {
    let msg = osc_message(
        "/cue/1/translation",
        &[
            OscArg::Float(0.25),
            OscArg::Int(-1),
            OscArg::Text("x".into()),
        ],
    );
    let got = messages(&msg);
    assert_eq!(
        got,
        vec![(
            "/cue/1/translation".to_string(),
            vec![num(0.25), num(-1.0), text("x")]
        )]
    );
    let mut bundle = b"#bundle\0\0\0\0\0\0\0\0\x01".to_vec();
    for m in [osc_message("/go", &[]), msg.clone()] {
        bundle.extend_from_slice(&(m.len() as i32).to_be_bytes());
        bundle.extend_from_slice(&m);
    }
    assert_eq!(messages(&bundle).len(), 2);
    assert!(messages(b"junk").is_empty());
    assert!(
        messages(&msg[..msg.len() - 3]).len() == 1,
        "a cut-short argument is left out"
    );
}

#[test]
fn slip_frames_survive_any_bytes_and_any_split() {
    let packets = vec![
        vec![1, 0xC0, 2, 0xDB, 3],
        osc_message("/go", &[]),
        vec![0xDB, 0xDC],
    ];
    let mut stream = Vec::new();
    for p in &packets {
        stream.extend(slip(p));
    }
    for split in [1, 2, 3, 7, stream.len()] {
        let mut u = Unslip::default();
        let got: Vec<Vec<u8>> = stream.chunks(split).flat_map(|c| u.push(c)).collect();
        assert_eq!(got, packets, "in pieces of {split}");
    }
    // A frame too long is dropped, and the next is read.
    let mut u = Unslip::default();
    let mut big = vec![0xC0];
    big.extend(std::iter::repeat_n(7u8, MAX_FRAME + 10));
    big.extend(slip(&[9]));
    assert_eq!(u.push(&big), vec![vec![9]]);
}

/// A show with a video "1" named "Opening" (red), a group "2" with a sound
/// "2.1", and a second list "Act 2" with a text "10".
fn show() -> Show {
    let mut show = Show::default();
    let mut v = show.make_cue(CueType::Video, None, 0);
    v.number = "1".into();
    v.name = "Opening".into();
    v.notes = "House to half".into();
    v.color = Some(crate::show::CueColor::Red);
    show.cues.push(v);
    let mut g = show.make_cue(CueType::Group, None, 1);
    g.number = "2".into();
    let gid = g.id;
    show.cues.push(g);
    let mut a = show.make_cue(CueType::Audio, None, 2);
    a.number = "2.1".into();
    a.parent = Some(gid);
    show.cues.push(a);
    let l = show.add_list("Act 2");
    let mut t = fixtures::text(&mut show, 5.0);
    t.number = "10".into();
    t.list = l;
    show.cues.push(t);
    show.normalize_lists();
    show
}

fn answer_of(
    show: &Show,
    engine: &mut Engine,
    address: &str,
    args: Vec<OscValue>,
) -> Result<Value, String> {
    let a = ask(address, &args).expect("understood");
    let mut w = World {
        show,
        engine,
        selected: show.cues.first().map(|c| c.id),
        show_mode: true,
        workspace: "ws",
        port: 53000,
        reply_port: Some(53001),
    };
    answer(&a, &mut w).expect("a query")
}

#[test]
fn queries_are_answered_as_qlab_would() {
    let show = show();
    let mut e = Engine::for_tests();
    e.playhead = show.cues.first().map(|c| c.id);
    let id1 = unique_id(show.cues[0].id);
    let q = |e: &mut Engine, a: &str| answer_of(&show, e, a, vec![]);
    assert_eq!(q(&mut e, "/cue/1/name"), Ok(json!("Opening")));
    assert_eq!(q(&mut e, "/cue/1/number"), Ok(json!("1")));
    assert_eq!(q(&mut e, "/cue/1/notes"), Ok(json!("House to half")));
    assert_eq!(q(&mut e, "/cue/1/type"), Ok(json!("Video")));
    assert_eq!(q(&mut e, "/cue/2.1/type"), Ok(json!("Audio")));
    assert_eq!(q(&mut e, "/cue/1/colorName"), Ok(json!("red")));
    assert_eq!(q(&mut e, "/cue/2/colorName"), Ok(json!("none")));
    assert_eq!(q(&mut e, "/cue/1/isRunning"), Ok(json!(false)));
    assert_eq!(q(&mut e, "/cue/1/isPaused"), Ok(json!(false)));
    assert_eq!(q(&mut e, "/cue/1/actionElapsed"), Ok(json!(0.0)));
    assert_eq!(q(&mut e, "/cue/1/percentActionElapsed"), Ok(json!(0.0)));
    assert_eq!(q(&mut e, "/cue/1/opacity"), Ok(json!(1.0)));
    assert_eq!(q(&mut e, "/cue/1/translation"), Ok(json!([0.0, 0.0])));
    assert_eq!(q(&mut e, "/cue/2.1/sliderLevel/0"), Ok(json!(0.0)));
    assert!(
        q(&mut e, "/cue/2.1/opacity").is_err(),
        "a sound has no opacity"
    );
    assert_eq!(q(&mut e, "/cue/selected/uniqueID"), Ok(json!(id1)));
    assert_eq!(q(&mut e, "/cue/playhead/name"), Ok(json!("Opening")));
    assert_eq!(q(&mut e, "/cue_id/L0/name"), Ok(json!("Main")));
    assert_eq!(q(&mut e, "/cue/99/name"), Err("there is no cue 99".into()));
    assert_eq!(q(&mut e, "/playheadID"), Ok(json!(id1)));
    assert_eq!(q(&mut e, "/cue_id/L1/playheadID"), Ok(json!("none")));
    assert_eq!(q(&mut e, "/showMode"), Ok(json!(true)));
    assert_eq!(q(&mut e, "/version"), Ok(json!(version_text())));
    assert!(version_text().starts_with("5 (NewQ "));
    assert_eq!(q(&mut e, "/connect"), Ok(json!("ok:")));
    assert_eq!(q(&mut e, "/udpReplyPort"), Ok(json!(53001)));
    assert_eq!(q(&mut e, "/thump"), Ok(json!("thump")));
    assert_eq!(q(&mut e, "/runningCues"), Ok(json!([])));
    assert_eq!(q(&mut e, "/selectedCues").unwrap()[0]["number"], json!("1"));

    let ws = q(&mut e, "/workspaces").unwrap();
    assert_eq!(ws[0]["uniqueID"], json!("ws"));
    assert_eq!(ws[0]["displayName"], json!(show.name));
    assert_eq!(ws[0]["hasPasscode"], json!(false));

    // Companion reads each list's cues, a group's within it, by these keys.
    let lists = q(&mut e, "/cueLists").unwrap();
    assert_eq!(lists.as_array().unwrap().len(), 2);
    assert_eq!(lists[0]["type"], json!("Cue List"));
    assert_eq!(lists[0]["uniqueID"], json!("L0"));
    assert_eq!(lists[1]["name"], json!("Act 2"));
    let first = &lists[0]["cues"][0];
    for k in [
        "uniqueID",
        "number",
        "name",
        "listName",
        "type",
        "colorName",
        "flagged",
        "armed",
    ] {
        assert!(first.get(k).is_some(), "{k} in {first}");
    }
    assert_eq!(lists[0]["cues"][1]["cues"][0]["number"], json!("2.1"));
    assert_eq!(lists[1]["cues"][0]["type"], json!("Text"));

    let v = answer_of(
        &show,
        &mut e,
        "/cue/1/valuesForKeys",
        vec![text(
            "[\"number\",\"colorName\",\"isRunning\",\"parent\",\"duration\",\"bogus\"]",
        )],
    )
    .unwrap();
    assert_eq!(v["number"], json!("1"));
    assert_eq!(v["colorName"], json!("red"));
    assert_eq!(v["parent"], json!("L0"));
    assert!(v.get("bogus").is_none());
    let kids = q(&mut e, "/cue/2/children").unwrap();
    assert_eq!(kids[0]["number"], json!("2.1"));
    assert!(
        q(&mut e, "/cue/active/valuesForKeys").is_err(),
        "no keys given"
    );
}

#[test]
fn a_reply_is_qlabs_json_on_reply_and_the_address() {
    let r = reply("ws", "/cue/1/name", Ok(Some(json!("Opening"))));
    let got = messages(&r);
    assert_eq!(got[0].0, "/reply/cue/1/name");
    let OscValue::Text(body) = &got[0].1[0] else {
        panic!("a string");
    };
    let v: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        v,
        json!({"workspace_id":"ws","address":"/cue/1/name","status":"ok","data":"Opening"})
    );
    let r = reply("ws", "/cue/9/name", Err("there is no cue 9".into()));
    let OscValue::Text(body) = &messages(&r)[0].1[0] else {
        panic!()
    };
    let v: Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["status"], json!("error"));
}

#[test]
fn the_workspace_id_stays_while_the_show_is_open_and_changes_with_another() {
    // Saving (first time, or as another file) or renaming doesn't open
    // another show: the epoch, and so the id, stay.
    let a = workspace_id(3);
    assert_eq!(a, workspace_id(3));
    assert_ne!(a, workspace_id(4));
    assert!(a.starts_with("newq-"));
    // The updates start afresh with another workspace.
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t0 = Instant::now();
    let p = Peer::Tcp(1);
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        p,
        &[("/updates", vec![num(1.0)])],
    );
    tick(&mut q, &show, &mut e, &st, t0);
    st.show_epoch += 1;
    show.cues[0].name = "Other".into();
    st.json_stale = true;
    assert!(
        tick(&mut q, &show, &mut e, &st, t0 + UPDATE_EVERY).is_empty(),
        "another show: its first look tells nothing"
    );
}

fn addresses(packets: &[Vec<u8>]) -> Vec<String> {
    packets
        .iter()
        .flat_map(|p| messages(p))
        .map(|m| m.0)
        .collect()
}

/// Run messages from `peer` through `q`, as the main thread does; what was sent.
fn drive(
    q: &mut Qlab,
    show: &mut Show,
    e: &mut Engine,
    st: &mut UiState,
    now: Instant,
    from: Peer,
    msgs: &[(&str, Vec<OscValue>)],
) -> Vec<(Peer, Vec<u8>)> {
    let mut sent = Vec::new();
    let mut send = |p: Peer, b: &[u8]| {
        sent.push((p, b.to_vec()));
        Ok(())
    };
    for (a, args) in msgs {
        let m = Incoming {
            peer: from,
            address: (*a).into(),
            args: args.clone(),
        };
        q.handle(m, show, e, st, 53000, now, &mut send);
    }
    sent
}

fn tick(
    q: &mut Qlab,
    show: &Show,
    e: &mut Engine,
    st: &UiState,
    now: Instant,
) -> Vec<(Peer, Vec<u8>)> {
    let mut sent = Vec::new();
    let mut send = |p: Peer, b: &[u8]| {
        sent.push((p, b.to_vec()));
        Ok(())
    };
    q.tick(show, e, st, 53000, now, &mut send);
    sent
}

#[test]
fn updates_go_to_those_who_ask_and_stop_after_a_silent_minute() {
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t0 = Instant::now();
    let a = Peer::Udp("127.0.0.1:53001".parse().unwrap());
    let b = Peer::Udp("127.0.0.1:9000".parse().unwrap());
    // `b` only sends a GO: no reply (QLab's rule for actions), no updates.
    assert!(
        drive(
            &mut q,
            &mut show,
            &mut e,
            &mut st,
            t0,
            b,
            &[("/stop", vec![])]
        )
        .is_empty()
    );
    let sent = drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/updates", vec![num(1.0)])],
    );
    assert_eq!(
        addresses(&sent.iter().map(|s| s.1.clone()).collect::<Vec<_>>()),
        ["/reply/updates"]
    );
    // The first look tells nothing; a change after it is told.
    assert!(tick(&mut q, &show, &mut e, &st, t0).is_empty());
    let id = show.cues[0].id;
    e.playhead = Some(id);
    show.cues[0].name = "Renamed".into();
    st.json_stale = true;
    let t1 = t0 + UPDATE_EVERY;
    let sent = tick(&mut q, &show, &mut e, &st, t1);
    assert!(
        sent.iter().all(|(p, _)| *p == a),
        "only to the client that asked"
    );
    st.json_stale = false;
    let ws = workspace_id(st.show_epoch);
    let told = addresses(&sent.into_iter().map(|s| s.1).collect::<Vec<_>>());
    assert_eq!(
        told,
        [
            format!("/update/workspace/{ws}/cueList/L0/playbackPosition"),
            format!("/update/workspace/{ws}/cue_id/{}", unique_id(id)),
        ]
    );
    // Paced: a change within `UPDATE_EVERY` waits for the next look.
    st.selected = Some(id);
    assert!(tick(&mut q, &show, &mut e, &st, t1 + UPDATE_EVERY / 2).is_empty());
    let told = tick(&mut q, &show, &mut e, &st, t1 + UPDATE_EVERY);
    assert_eq!(
        addresses(&[told[0].1.clone()]),
        [format!("/update/workspace/{ws}/dashboard")]
    );
    // A thump keeps it; a minute of silence after it ends it.
    let t2 = t1 + Duration::from_secs(50);
    let sent = drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t2,
        a,
        &[("/thump", vec![])],
    );
    assert_eq!(sent.len(), 1);
    st.selected = None;
    assert_eq!(
        tick(&mut q, &show, &mut e, &st, t2 + Duration::from_secs(60)).len(),
        1
    );
    st.selected = Some(id);
    let late = t2 + SILENCE;
    assert!(
        tick(&mut q, &show, &mut e, &st, late).is_empty(),
        "silent for 61 s: forgotten"
    );
    assert!(q.clients.get(a).is_none() && q.clients.get(b).is_none());
    // `/updates 0` ends it at once.
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        late,
        a,
        &[("/updates", vec![num(1.0)])],
    );
    tick(&mut q, &show, &mut e, &st, late + UPDATE_EVERY);
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        late,
        a,
        &[("/updates", vec![num(0.0)])],
    );
    st.selected = None;
    assert!(tick(&mut q, &show, &mut e, &st, late + UPDATE_EVERY * 3).is_empty());
}

#[test]
fn a_tcp_client_is_never_dropped_for_silence_and_the_list_is_bounded() {
    let mut c = Clients::default();
    let t0 = Instant::now();
    assert!(c.ask_for(Peer::Tcp(1), t0, Some(true), None));
    assert!(c.drop_silent(t0 + SILENCE * 10).is_empty());
    for i in 0..(MAX_CLIENTS as u16 + 5) {
        let at = t0 + Duration::from_secs(1 + u64::from(i));
        c.ask_for(
            Peer::Udp(([127, 0, 0, 1], 1000 + i).into()),
            at,
            None,
            Some(true),
        );
    }
    assert_eq!(c.len(), MAX_CLIENTS);
    assert!(
        c.get(Peer::Tcp(1)).is_some(),
        "an open TCP connection is never made room by"
    );
    assert!(
        c.get(Peer::Udp(([127, 0, 0, 1], 1000).into())).is_none(),
        "the oldest UDP one is"
    );
    // A client that asks for nothing more is forgotten.
    assert!(!c.ask_for(Peer::Tcp(1), t0, Some(false), None));
    assert!(c.get(Peer::Tcp(1)).is_none());
}

#[test]
fn forty_one_shot_senders_leave_a_subscribed_client_its_updates() {
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t0 = Instant::now();
    let sub = Peer::Udp("127.0.0.1:53001".parse().unwrap());
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        sub,
        &[("/updates", vec![num(1.0)])],
    );
    tick(&mut q, &show, &mut e, &st, t0);
    for i in 0..40u16 {
        let p = Peer::Udp(([10, 0, 0, 1], 2000 + i).into());
        drive(
            &mut q,
            &mut show,
            &mut e,
            &mut st,
            t0,
            p,
            &[("/version", vec![]), ("/stop", vec![])],
        );
    }
    assert_eq!(q.clients.len(), 1, "one-shot senders aren't remembered");
    e.playhead = show.cues.first().map(|c| c.id);
    let sent = tick(&mut q, &show, &mut e, &st, t0 + UPDATE_EVERY);
    assert!(!sent.is_empty() && sent.iter().all(|(p, _)| *p == sub));
}

#[test]
fn a_faders_sweep_in_one_pass_is_one_set_and_other_messages_keep_their_order() {
    use super::run::coalesce;
    let p = Peer::Tcp(3);
    let m = |a: &str, args: Vec<OscValue>| {
        Event::Message(Incoming {
            peer: p,
            address: a.into(),
            args,
        })
    };
    let mut events: Vec<Event> = (0..100)
        .map(|i| m("/cue/1/opacity", vec![num(f64::from(i) / 100.0)]))
        .collect();
    events.insert(50, m("/go", vec![]));
    events.push(m("/cue/1/opacity/+", vec![num(0.1)]));
    events.push(m("/cue/2/opacity", vec![num(0.5)]));
    let out = coalesce(events, &Clients::default(), &|c| match c {
        "1" => vec![CueId(1)],
        "2" => vec![CueId(2)],
        _ => vec![],
    });
    let addrs: Vec<_> = out
        .iter()
        .map(|e| match e {
            Event::Message(m) => (m.address.clone(), m.args.clone()),
            Event::Closed(_) => panic!(),
        })
        .collect();
    assert_eq!(
        addrs,
        vec![
            // A /go ends a run: the last set before it is kept.
            ("/cue/1/opacity".to_string(), vec![num(0.49)]),
            ("/go".to_string(), vec![]),
            ("/cue/1/opacity".to_string(), vec![num(0.99)]),
            ("/cue/1/opacity/+".to_string(), vec![num(0.1)]),
            ("/cue/2/opacity".to_string(), vec![num(0.5)]),
        ]
    );
}

#[test]
fn a_pass_takes_at_most_its_share_and_the_rest_wait() {
    use super::server::{Inbox, PER_PASS, take_pass};
    let (inbox, rx) = Inbox::new();
    let n = PER_PASS + 10;
    for _ in 0..n {
        inbox.message_for_test(Incoming {
            peer: Peer::Tcp(1),
            address: "/thump".into(),
            args: Vec::new(),
        });
    }
    assert_eq!(take_pass(&rx).len(), PER_PASS);
    assert_eq!(take_pass(&rx).len(), 10, "the rest the next pass");
    assert!(take_pass(&rx).is_empty());
}

#[test]
fn the_cues_are_looked_at_again_only_when_the_show_changed() {
    let show = show();
    let mut e = Engine::for_tests();
    let mut w = World {
        show: &show,
        engine: &mut e,
        selected: None,
        show_mode: false,
        workspace: "ws",
        port: 0,
        reply_port: None,
    };
    let first = watch(&w, None, true);
    let mut other = show.clone();
    other.cues[0].name = "Other".into();
    w.show = &other;
    // Not known to have changed: the last look's settings are kept.
    assert_eq!(watch(&w, Some(&first), false), first);
    assert_ne!(watch(&w, Some(&first), true), first);
}

#[test]
fn always_reply_answers_actions_and_sets_too() {
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t = Instant::now();
    let p = Peer::Tcp(7);
    assert!(
        drive(
            &mut q,
            &mut show,
            &mut e,
            &mut st,
            t,
            p,
            &[("/cue/1/opacity", vec![num(0.5)])]
        )
        .is_empty()
    );
    assert_eq!(
        show.cues[0].kind.media().unwrap().opacity,
        0.5,
        "the cue itself is changed"
    );
    let sent = drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t,
        p,
        &[
            ("/alwaysReply", vec![num(1.0)]),
            ("/cue/1/opacity/-", vec![num(0.25)]),
            ("/cue/2.1/opacity", vec![num(0.25)]),
            ("/no/such", vec![]),
        ],
    );
    let bodies: Vec<Value> = sent
        .iter()
        .map(|(_, b)| match &messages(b)[0].1[0] {
            OscValue::Text(t) => serde_json::from_str(t).unwrap(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(bodies.len(), 4, "{bodies:?}");
    assert_eq!(bodies[1]["data"], json!(0.25));
    assert_eq!(bodies[2]["status"], json!("error"));
    assert_eq!(bodies[3]["status"], json!("error"));
    // In Show mode the cue is left alone (the playing cue alone would take it).
    st.show_mode = true;
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t,
        p,
        &[("/cue/1/opacity", vec![num(1.0)])],
    );
    assert_eq!(show.cues[0].kind.media().unwrap().opacity, 0.25);
    // A cue list's GO works the list.
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t,
        p,
        &[("/cue_id/L1/go", vec![])],
    );
    let ten = show.cues.iter().find(|c| c.number == "10").unwrap().id;
    assert!(
        e.active.iter().any(|a| a.cue_id == ten) || e.pending.iter().any(|p| p.cue_id == ten),
        "its first cue was fired"
    );
}

fn read_reply(bytes: &[u8]) -> (String, Value) {
    let m = messages(bytes).remove(0);
    let OscValue::Text(t) = &m.1[0] else {
        panic!("{m:?}")
    };
    (m.0, serde_json::from_str(t).unwrap())
}

/// Serve what the server hears until `done` says so (ten seconds at most).
fn serve_until(
    server: &OscServer,
    rx: &crossbeam_channel::Receiver<Event>,
    q: &mut Qlab,
    show: &mut Show,
    mut done: impl FnMut(&Qlab) -> bool,
) {
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let t0 = Instant::now();
    while !done(q) {
        assert!(t0.elapsed() < Duration::from_secs(10), "timed out");
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(20)) {
            let mut send = |p, b: &[u8]| server.send(p, b);
            match ev {
                Event::Message(m) => q.handle(
                    m,
                    show,
                    &mut e,
                    &mut st,
                    server.port,
                    Instant::now(),
                    &mut send,
                ),
                Event::Closed(p) => q.closed(p),
            }
        }
    }
}

#[test]
fn replies_go_back_to_the_sender_over_udp_and_tcp() {
    let (inbox, rx) = super::server::Inbox::new();
    let server = OscServer::start(0, inbox, Arc::new(|| {})).unwrap();
    let mut show = show();
    let mut q = Qlab::default();

    // UDP: the reply comes back to the port it was sent from.
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    client
        .send_to(&osc_message("/version", &[]), ("127.0.0.1", server.port))
        .unwrap();
    let mut buf = vec![0u8; 65536];
    let mut got = None;
    serve_until(&server, &rx, &mut q, &mut show, |_| {
        if let Ok((n, _)) = client.recv_from(&mut buf) {
            got = Some(buf[..n].to_vec());
        }
        got.is_some()
    });
    let (address, body) = read_reply(&got.unwrap());
    assert_eq!(address, "/reply/version");
    assert_eq!(body["data"], json!(version_text()));

    // TCP, SLIP framed, on the same port (if it was free).
    let Ok(tcp_port) = server.tcp.clone() else {
        panic!("TCP: {:?}", server.tcp);
    };
    let mut stream = TcpStream::connect(("127.0.0.1", tcp_port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let mut out = slip(&osc_message("/updates", &[OscArg::Int(1)]));
    out.extend(slip(&osc_message("/connect", &[])));
    out.extend(slip(&osc_message("/cueLists", &[])));
    stream.write_all(&out).unwrap();
    let mut unslip = Unslip::default();
    let mut frames = Vec::new();
    serve_until(&server, &rx, &mut q, &mut show, |_| {
        if let Ok(n) = stream.read(&mut buf) {
            frames.extend(unslip.push(&buf[..n]));
        }
        frames.len() >= 3
    });
    assert_eq!(q.clients.len(), 1, "it asked for updates");
    let (a, body) = read_reply(&frames[1]);
    assert_eq!(
        (a.as_str(), &body["data"]),
        ("/reply/connect", &json!("ok:"))
    );
    let (a, body) = read_reply(&frames[2]);
    assert_eq!(a, "/reply/cueLists");
    assert_eq!(body["data"][1]["name"], json!("Act 2"));
    assert_eq!(server.connections(), 1);
    // Closing it is noticed, and its client forgotten.
    drop(stream);
    let mut closed = false;
    serve_until(&server, &rx, &mut q, &mut show, |q| {
        closed = closed || server.connections() == 0;
        closed && q.clients.len() == 0
    });
}

#[test]
fn sets_of_the_selected_cue_either_side_of_a_select_are_both_kept() {
    use super::run::coalesce;
    use crate::show::CueId;
    let p = Peer::Tcp(3);
    let m = |a: &str, args: Vec<OscValue>| {
        Event::Message(Incoming {
            peer: p,
            address: a.into(),
            args,
        })
    };
    // "selected" is resolved before the pass runs: cue 1 then, cue 2 once
    // `/select/next` has run. A word is never taken for a number's cue.
    let resolve = |c: &str| match c {
        "selected" | "1" => vec![CueId(1)],
        "2" => vec![CueId(2)],
        _ => vec![],
    };
    let addrs = |events: Vec<Event>| -> Vec<(String, Vec<OscValue>)> {
        coalesce(events, &Clients::default(), &resolve)
            .iter()
            .map(|e| match e {
                Event::Message(m) => (m.address.clone(), m.args.clone()),
                Event::Closed(_) => panic!(),
            })
            .collect()
    };
    let events = vec![
        m("/cue/selected/opacity", vec![num(0.2)]),
        m("/select/next", vec![]),
        m("/cue/selected/opacity", vec![num(0.4)]),
        m("/cue/1/opacity", vec![num(0.5)]),
    ];
    assert_eq!(addrs(events.clone()).len(), 4, "nothing is lost");
    let events = vec![
        m("/select/next", vec![]),
        m("/cue/selected/opacity", vec![num(0.4)]),
        m("/cue/1/opacity", vec![num(0.5)]),
    ];
    assert_eq!(
        addrs(events.clone()).len(),
        3,
        "the selected cue's set is kept"
    );
    // The same word twice in a run is one set, the last.
    let events = vec![
        m("/cue/selected/opacity", vec![num(0.4)]),
        m("/cue/selected/opacity", vec![num(0.6)]),
        m("/cue/2/opacity", vec![num(0.1)]),
        m("/cue/2/opacity", vec![num(0.3)]),
    ];
    assert_eq!(
        addrs(events),
        vec![
            ("/cue/selected/opacity".to_string(), vec![num(0.6)]),
            ("/cue/2/opacity".to_string(), vec![num(0.3)]),
        ]
    );
}

#[test]
fn a_set_that_fails_is_said_once_until_one_works() {
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t = Instant::now();
    let p = Peer::Tcp(9);
    let said = |e: &Engine, what: &str| e.messages.iter().filter(|m| m.1.contains(what)).count();
    for i in 0..10 {
        drive(
            &mut q,
            &mut show,
            &mut e,
            &mut st,
            t,
            p,
            &[("/cue/99/opacity", vec![num(f64::from(i) / 10.0)])],
        );
    }
    assert_eq!(said(&e, "there is no cue 99"), 1);
    // In Show mode a cue not playing takes nothing: said once too.
    st.show_mode = true;
    for _ in 0..10 {
        drive(
            &mut q,
            &mut show,
            &mut e,
            &mut st,
            t,
            p,
            &[("/cue/1/opacity", vec![num(0.5)])],
        );
    }
    assert_eq!(said(&e, "isn't playing"), 1);
    // Once one works it is said again the next time.
    st.show_mode = false;
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t,
        p,
        &[("/cue/1/opacity", vec![num(0.5)])],
    );
    st.show_mode = true;
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t,
        p,
        &[("/cue/1/opacity", vec![num(0.6)])],
    );
    assert_eq!(said(&e, "isn't playing"), 2);
}

/// A group's mode as QLab 5 numbers it, and a playlist's Loop and Shuffle by
/// both of QLab's spellings (read only).
#[test]
fn a_groups_mode_and_a_playlists_loop_and_shuffle_are_answered_as_qlab_numbers_them() {
    use crate::show::GroupMode;
    let mut show = show();
    let mut e = Engine::for_tests();
    let gi = show.cues.iter().position(|c| c.number == "2").unwrap();
    let set = |show: &mut Show, mode, looping, shuffle| {
        if let CueKind::Group(g) = &mut show.cues[gi].kind {
            g.mode = mode;
            g.looping = looping;
            g.shuffle = shuffle;
        }
    };
    let cases = [
        (GroupMode::Enter, 1),
        (GroupMode::Timeline, 3),
        (GroupMode::Random, 4),
        (GroupMode::Playlist, 6),
    ];
    for (mode, n) in cases {
        set(&mut show, mode, false, false);
        assert_eq!(
            answer_of(&show, &mut e, "/cue/2/mode", vec![]),
            Ok(json!(n))
        );
    }
    assert_eq!(
        answer_of(&show, &mut e, "/cue/1/mode", vec![]),
        Ok(json!(0))
    );
    set(&mut show, GroupMode::Playlist, true, false);
    for (address, want) in [
        ("/cue/2/playlist/doLoop", true),
        ("/cue/2/playlistLoop", true),
        ("/cue/2/playlist/doShuffle", false),
        ("/cue/2/playlistShuffle", false),
        ("/cue/1/playlistLoop", false),
    ] {
        assert_eq!(
            answer_of(&show, &mut e, address, vec![]),
            Ok(json!(want)),
            "{address}"
        );
    }
    // Loop and Shuffle mean nothing outside a playlist.
    set(&mut show, GroupMode::Random, true, true);
    assert_eq!(
        answer_of(&show, &mut e, "/cue/2/playlist/doShuffle", vec![]),
        Ok(json!(false))
    );
}

#[test]
fn slice_markers_are_answered_as_qlab_5_gives_them_and_not_set() {
    use crate::show::SliceMarker;
    let mut show = show();
    let mut e = Engine::for_tests();
    let m = show.cues[0].kind.media_mut().unwrap();
    m.slice_markers = vec![
        SliceMarker { at: 1.5, plays: 1 },
        SliceMarker { at: 4.0, plays: 0 },
    ];
    m.loop_media = true;
    m.loop_count = 3;
    let mut a = |address: &str, args: Vec<OscValue>| answer_of(&show, &mut e, address, args);
    assert_eq!(
        a("/cue/1/sliceMarkers", vec![]),
        Ok(json!([{"time": 1.5, "playCount": 1}, {"time": 4.0, "playCount": -1}]))
    );
    assert_eq!(
        a("/cue/1/sliceMarker/1", vec![]),
        Ok(json!([{"time": 4.0, "playCount": -1}]))
    );
    assert_eq!(
        a("/cue/1/sliceMarker", vec![num(0.0)]),
        Ok(json!([{"time": 1.5, "playCount": 1}]))
    );
    assert_eq!(a("/cue/1/sliceMarker/1/time", vec![]), Ok(json!(4.0)));
    assert_eq!(a("/cue/1/sliceMarker/0/playCount", vec![]), Ok(json!(1)));
    // The last slice is the cue's Loop.
    assert_eq!(a("/cue/1/lastSlicePlayCount", vec![]), Ok(json!(3)));
    assert_eq!(a("/cue/1/lastSliceInfiniteLoop", vec![]), Ok(json!(false)));
    // A cue with none: an empty list.
    assert_eq!(a("/cue/2.1/sliceMarkers", vec![]), Ok(json!([])));
    // Read only: a set is said so.
    for (address, args) in [
        ("/cue/1/lastSlicePlayCount", vec![num(2.0)]),
        ("/cue/1/addSliceMarker", vec![num(2.0)]),
        ("/cue/1/sliceMarker/0/time", vec![num(2.0)]),
        ("/cue/1/deleteSliceMarkers", vec![]),
    ] {
        assert!(
            matches!(ask(address, &args), Some(Ask::Bad(_))),
            "{address}: {:?}",
            ask(address, &args)
        );
    }
}

#[test]
fn slice_markers_are_answered_as_played_sorted_and_without_the_ones_left_out() {
    use crate::show::SliceMarker;
    let mut show = show();
    let mut e = Engine::for_tests();
    let m = show.cues[0].kind.media_mut().unwrap();
    m.end = Some(10.0);
    // Out of order, and one 50 ms from another (under the shortest slice).
    m.slice_markers = vec![
        SliceMarker { at: 6.0, plays: 0 },
        SliceMarker { at: 2.0, plays: 2 },
        SliceMarker { at: 2.05, plays: 1 },
    ];
    assert_eq!(
        answer_of(&show, &mut e, "/cue/1/sliceMarkers", vec![]),
        Ok(json!([{"time": 2.0, "playCount": 2}, {"time": 6.0, "playCount": -1}]))
    );
    assert_eq!(
        answer_of(&show, &mut e, "/cue/1/sliceMarker/1/time", vec![]),
        Ok(json!(6.0))
    );
}

#[test]
fn a_cues_flag_is_read_and_set_as_qlab_5_does_and_told_to_who_asks() {
    use Command as C;
    // QLab 5's booleans: a number (0 false), a word by its first letter, toggle.
    let flag = |b: Option<bool>| Some(Ask::Do(C::Flag("12".into(), b)));
    for (args, want) in [
        (vec![text("Yes")], flag(Some(true))),
        (vec![text("yippee")], flag(Some(true))),
        (vec![text("you betcha")], flag(Some(true))),
        (vec![num(1.0)], flag(Some(true))),
        (vec![num(0.5)], flag(Some(true))),
        (vec![text("true")], flag(Some(true))),
        (vec![text("7")], flag(Some(true))),
        (vec![text("No")], flag(Some(false))),
        (vec![text("never")], flag(Some(false))),
        (vec![text("forget it")], flag(Some(false))),
        (vec![num(0.0)], flag(Some(false))),
        (vec![text("00")], flag(Some(false))),
        (vec![text("false")], flag(Some(false))),
        (vec![text("toggle")], flag(None)),
    ] {
        assert_eq!(ask("/cue/12/flagged", &args), want, "{args:?}");
    }
    assert_eq!(ask("/cue/12/flagged/toggle", &[]), flag(None));
    assert_eq!(
        ask("/workspace/x/cue/12/flagged", &[num(1.0)]),
        flag(Some(true))
    );
    assert_eq!(ask("/cue/12/flagged", &[]), get("12", "flagged"));
    assert_eq!(
        ask("/cue/12/isChildFlagged", &[]),
        get("12", "ischildflagged")
    );
    assert!(matches!(
        ask("/cue/12/flagged", &[text("maybe")]),
        Some(Ask::Bad(_))
    ));

    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t0 = Instant::now();
    let a = Peer::Udp("127.0.0.1:53001".parse().unwrap());
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/updates", vec![num(1.0)])],
    );
    assert!(tick(&mut q, &show, &mut e, &st, t0).is_empty());
    // Read: not flagged; set from outside; read again.
    assert_eq!(
        answer_of(&show, &mut e, "/cue/1/flagged", vec![]),
        Ok(json!(false))
    );
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/cue/1/flagged", vec![text("yes")])],
    );
    assert!(show.cues[0].flagged, "the cue itself is flagged");
    assert_eq!(
        answer_of(&show, &mut e, "/cue/1/flagged", vec![]),
        Ok(json!(true))
    );
    // The two-way half: a client that asked for updates is told the cue
    // changed (the set itself marks the show as changed).
    let ws = workspace_id(st.show_epoch);
    let told = tick(&mut q, &show, &mut e, &st, t0 + UPDATE_EVERY);
    let told = addresses(&told.into_iter().map(|s| s.1).collect::<Vec<_>>());
    assert!(
        told.contains(&format!(
            "/update/workspace/{ws}/cue_id/{}",
            unique_id(show.cues[0].id)
        )),
        "{told:?}"
    );
    // Its summary (Companion's cue lists) says so too.
    let lists = answer_of(&show, &mut e, "/cueLists", vec![]).unwrap();
    assert_eq!(lists[0]["cues"][0]["flagged"], json!(true));
    // Toggled off, by the address's form.
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/cue/1/flagged/toggle", vec![])],
    );
    assert!(!show.cues[0].flagged);
    // A group (and a list) says whether one of its cues is flagged; another
    // cue has no such key.
    let group = |show: &Show, e: &mut Engine| answer_of(show, e, "/cue/2/isChildFlagged", vec![]);
    assert_eq!(group(&show, &mut e), Ok(json!(false)));
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/cue/2.1/flagged", vec![num(1.0)])],
    );
    assert_eq!(group(&show, &mut e), Ok(json!(true)));
    assert_eq!(
        answer_of(&show, &mut e, "/cue_id/L0/isChildFlagged", vec![]),
        Ok(json!(true))
    );
    assert_eq!(
        answer_of(&show, &mut e, "/cue_id/L1/isChildFlagged", vec![]),
        Ok(json!(false))
    );
    assert!(answer_of(&show, &mut e, "/cue/1/isChildFlagged", vec![]).is_err());
    // In Show mode too (they run the show: QLab lets a remote arm, and a
    // stage manager flags during a run).
    st.show_mode = true;
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[
            ("/cue/1/flagged", vec![num(1.0)]),
            ("/cue/1/armed", vec![num(0.0)]),
        ],
    );
    assert!(show.cues[0].flagged, "flagged in Show mode");
    assert!(!show.cues[0].armed, "disarmed in Show mode");
    // What isn't done is answered with an error (to a client that asks
    // every reply): no such cue, a test's show in place.
    let bodies = |sent: Vec<(Peer, Vec<u8>)>| -> Vec<Value> {
        sent.iter()
            .map(|(_, b)| match &messages(b)[0].1[0] {
                OscValue::Text(t) => serde_json::from_str(t).unwrap(),
                _ => panic!(),
            })
            .collect()
    };
    let sent = drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[
            ("/alwaysReply", vec![num(1.0)]),
            ("/cue/99/flagged", vec![num(1.0)]),
            ("/cue/1/flagged", vec![num(0.0)]),
        ],
    );
    let b = bodies(sent);
    assert_eq!(b[1]["status"], json!("error"), "{b:?}");
    assert_eq!(b[2]["status"], json!("ok"), "{b:?}");
    assert!(!show.cues[0].flagged);
    st.test_locked = true;
    let b = bodies(drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/cue/1/flagged", vec![num(1.0)])],
    ));
    assert_eq!(b[0]["status"], json!("error"), "{b:?}");
    assert!(!show.cues[0].flagged, "never in a test's show");
}

#[test]
fn a_flag_from_outside_is_a_step_of_its_own_beside_the_operators_edit() {
    let mut show = show();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut q = Qlab::default();
    let t0 = Instant::now();
    let a = Peer::Udp("127.0.0.1:53001".parse().unwrap());
    st.history.reset(serde_json::to_string(&show).unwrap());
    // The operator is typing a name (a burst under way, seen).
    show.cues[0].name = "Renamed".into();
    st.history
        .observe(&serde_json::to_string(&show).unwrap(), 1.0);
    drive(
        &mut q,
        &mut show,
        &mut e,
        &mut st,
        t0,
        a,
        &[("/cue/1/flagged", vec![num(1.0)])],
    );
    // The operator types on.
    show.cues[0].name = "Renamed again".into();
    st.history
        .observe(&serde_json::to_string(&show).unwrap(), 1.1);
    // One undo takes the operator's second burst, the next the flag alone,
    // the next the first rename.
    let undo = |st: &mut UiState| -> Show {
        serde_json::from_str(&st.history.undo().expect("a step")).unwrap()
    };
    let back = undo(&mut st);
    assert_eq!(
        (back.cues[0].name.as_str(), back.cues[0].flagged),
        ("Renamed", true)
    );
    let back = undo(&mut st);
    assert_eq!(
        (back.cues[0].name.as_str(), back.cues[0].flagged),
        ("Renamed", false)
    );
    let back = undo(&mut st);
    assert_eq!(
        (back.cues[0].name.as_str(), back.cues[0].flagged),
        ("Opening", false)
    );
}
