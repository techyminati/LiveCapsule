// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! `render <out.png> <state> [scale] [notch|WxH]`: draws one state over a striped wallpaper.

use capsule_core::*;
use capsule_ui::IslandView;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, PixmapPaint, Rect as Area, Transform};

/// A 13-inch MacBook Air, what "notch" stands for.
const NOTCH: Notch = Notch {
    width: 179.0,
    height: 32.0,
};
const STATES: &str = "idle compact expanded paused charging low home home24 homehover homemuted homebare expanding longtitle \
     volume muted output unplugged full mic micidle camera timer timercard timerdone timermusic \
     titles meeting meetingsoon meetingcard update updating updated updatefailed outputbattery focus focuscard break breakcard \
     focusdone longtimer download downloadunknown downloadalert downloaded downloadmusic shelf \
     shelfcard shelfhover shelfempty shelfdrop shelfdropmore shelffull shelfmusic micmuted \
     micmutedidle micmutedtimer micmutedcard michover micalert micalerton playhover \
     facewait faceslide faceswing facescan facebreath facehover facerings facedrawing faceunlocked facefail faceshake \
     facefailed faceclosing miniscan miniunlocked minifailed facehidden faceaway faceawayopening enrollstart enrollfirst enrollring \
     enrollturn enrollback enrollcloser enrollmerge enrolldone \
     sudo sudo-scan sudo-allowed sudo-failed";

fn block(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, rgb: (u8, u8, u8), ts: Transform) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(rgb.0, rgb.1, rgb.2, 255);
    if let Some(area) = Area::from_xywh(x, y, w, h) {
        pixmap.fill_rect(area, &paint, ts, None);
    }
}

/// A rider under a blue sky, roughly, so the accent color has something to find.
fn artwork() -> Option<Arc<[u8]>> {
    let mut art = Pixmap::new(216, 216)?;
    let id = Transform::identity();
    art.fill(Color::from_rgba8(0x7d, 0x93, 0xc4, 255));
    let mut ridge = PathBuilder::new();
    ridge.move_to(0.0, 120.0);
    ridge.line_to(70.0, 70.0);
    ridge.line_to(130.0, 125.0);
    ridge.line_to(216.0, 80.0);
    ridge.line_to(216.0, 216.0);
    ridge.line_to(0.0, 216.0);
    ridge.close();
    let mut paint = Paint::default();
    paint.set_color_rgba8(0x56, 0x63, 0x8a, 255);
    art.fill_path(&ridge.finish()?, &paint, Default::default(), id, None);
    block(&mut art, 0.0, 180.0, 216.0, 36.0, (0xb4, 0x4a, 0x3a), id);
    block(&mut art, 45.0, 115.0, 115.0, 45.0, (0xe4, 0xdc, 0xcc), id);
    block(&mut art, 148.0, 75.0, 30.0, 60.0, (0xe4, 0xdc, 0xcc), id);
    for x in [52.0, 78.0, 130.0, 150.0] {
        block(&mut art, x, 155.0, 10.0, 40.0, (0xd0, 0xc6, 0xb4), id);
    }
    block(&mut art, 92.0, 60.0, 28.0, 70.0, (0x96, 0x2f, 0x2a), id);
    block(&mut art, 92.0, 38.0, 28.0, 24.0, (0xd8, 0xa8, 0x88), id);
    block(&mut art, 78.0, 34.0, 56.0, 8.0, (0xee, 0xe6, 0xd6), id);
    art.encode_png().ok().map(Arc::from)
}

fn track(state: &str) -> NowPlaying {
    let long = state == "longtitle";
    NowPlaying {
        track_id: "babble".into(),
        title: if long {
            "Going to Babble On and On Until the Morning Comes".into()
        } else {
            "Going to Babble On".into()
        },
        artist: "The Strokes".into(),
        album: String::new(),
        source: "Music".into(),
        artwork: artwork(),
        duration_ms: Some(246_000),
        position_ms: 155_000,
        // In the future, so slow rendering cannot move the clock off 2:35.
        position_at_ms: now_ms() + 60_000,
        playing: state != "paused",
        rate: 1.0,
        can_next: true,
        can_previous: true,
        can_seek: true,
    }
}

type Run<'a> = dyn FnMut(&mut IslandView, u64) -> Instant + 'a;

/// Takes the face unlock to the moment that `state` names.
fn face(view: &mut IslandView, state: &str, run: &mut Run<'_>) {
    let style = match state {
        "facehidden" => FaceStyle::Hidden,
        _ if state.starts_with("mini") => FaceStyle::Minimal,
        _ => FaceStyle::Full,
    };
    let now = run(view, 1000);
    view.set_face(FaceScan::Waiting, style, now);
    if state == "faceslide" {
        run(view, 96);
        return;
    }
    let now = run(view, 800);
    if state == "facewait" {
        return;
    }
    if state.starts_with("faceaway") {
        view.set_face(FaceScan::Away, style, now);
        // The slash starts 610 ms after it is asked for.
        run(view, if state == "faceaway" { 1500 } else { 450 });
        return;
    }
    view.set_face(FaceScan::Scanning, style, now);
    let until = match state {
        "faceswing" => 260,
        // The dim end of a breath, which starts 760 ms in.
        "facebreath" => 1180,
        _ => 1650,
    };
    let now = run(view, until);
    let (scan, after) = match state {
        "facerings" => (FaceScan::Unlocked, 350),
        "facedrawing" => (FaceScan::Unlocked, 830),
        "faceunlocked" | "miniunlocked" => (FaceScan::Unlocked, 1300),
        "faceclosing" => (FaceScan::Unlocked, 1840),
        "facefail" => (FaceScan::Failed, 640),
        "faceshake" => (FaceScan::Failed, 1090),
        "facefailed" | "minifailed" => (FaceScan::Failed, 1800),
        "facehover" => {
            view.pointer(PointerEvent::Moved { x: 210.0, y: 40.0 }, now);
            run(view, 400);
            return;
        }
        _ => return,
    };
    view.set_face(scan, style, now);
    run(view, after);
}

/// A head and shoulders, roughly, as the camera would see them.
fn preview() -> Option<Arc<Preview>> {
    let mut picture = Pixmap::new(240, 240)?;
    let id = Transform::identity();
    picture.fill(Color::from_rgba8(0x8a, 0x80, 0x74, 255));
    for (x, y, r, rgb) in [
        (120.0, 270.0, 100.0, (0x2e, 0x3a, 0x4e)),
        (120.0, 112.0, 62.0, (0xc9, 0x9a, 0x7c)),
        (120.0, 80.0, 52.0, (0x3c, 0x2a, 0x20)),
        (99.0, 112.0, 6.0, (0x30, 0x22, 0x1c)),
        (141.0, 112.0, 6.0, (0x30, 0x22, 0x1c)),
    ] {
        let mut paint = Paint::default();
        paint.set_color_rgba8(rgb.0, rgb.1, rgb.2, 255);
        let circle = PathBuilder::from_circle(x, y, r)?;
        picture.fill_path(&circle, &paint, Default::default(), id, None);
    }
    let rgb = picture.data().chunks(4).flat_map(|p| [p[0], p[1], p[2]]);
    Some(Arc::new(Preview {
        side: 240,
        rgb: rgb.collect(),
    }))
}

fn enroll(view: &mut IslandView, state: &str, run: &mut Run<'_>) {
    let mut card = Enrolling {
        center: false,
        directions: [false; 8],
        toward: None,
        hint: FaceHint::LookStraight,
        preview: None,
    };
    let now = run(view, 16);
    view.set_enrolling(Some(card.clone()), now);
    let now = run(view, 900);
    if state == "enrollstart" {
        return;
    }
    card.preview = preview();
    view.set_enrolling(Some(card.clone()), now);
    let now = run(view, 900);
    if state == "enrollfirst" {
        return;
    }
    card.center = true;
    card.hint = FaceHint::TurnAround;
    view.set_enrolling(Some(card.clone()), now);
    let now = run(view, 1500);
    match state {
        "enrollring" => {
            card.directions = [true, true, false, false, false, false, false, true];
        }
        "enrollturn" => {
            card.directions = [true, true, false, false, false, false, false, true];
            card.toward = Some((0.8, 0.35));
        }
        "enrollback" => {
            card.toward = Some((-1.4, 0.3));
            card.hint = FaceHint::TurnBack;
        }
        "enrollcloser" => card.hint = FaceHint::MoveCloser,
        _ => {
            card.directions = [true; 8];
            card.hint = FaceHint::Done;
        }
    }
    view.set_enrolling(Some(card), now);
    run(
        view,
        match state {
            "enrollmerge" => 800,
            "enrolldone" => 2200,
            _ => 700,
        },
    );
}

fn sudo(view: &mut IslandView, state: &str, run: &mut Run<'_>) {
    let mut ask = SudoAsk {
        command: "apt-get install --yes build-essential libssl-dev pkg-config cmake ninja-build"
            .into(),
        step: SudoStep::Asking,
    };
    let now = run(view, 16);
    view.set_sudo(Some(ask.clone()), now);
    let now = run(view, 1200);
    ask.step = match state {
        "sudo-scan" => SudoStep::Scanning,
        "sudo-allowed" => SudoStep::Allowed,
        "sudo-failed" => SudoStep::Failed,
        _ => return,
    };
    view.set_sudo(Some(ask), now);
    run(view, 1500);
}

fn render(state: &str, scale: f32, notched: Option<Notch>) -> Option<Pixmap> {
    let (width, height) = (
        (WINDOW_WIDTH * scale) as u32,
        (WINDOW_HEIGHT * scale) as u32,
    );
    let mut island = Pixmap::new(width, height)?;
    let mut now = Instant::now();
    let mut view = IslandView::new(Settings::default(), false, now);
    view.set_notch(notched, now);
    let mut run = |view: &mut IslandView, millis: u64| {
        for _ in 0..millis / 16 {
            now += Duration::from_millis(16);
            let mut canvas = Canvas {
                width,
                height,
                scale,
                pixels: island.data_mut(),
            };
            view.draw(&mut canvas, now);
        }
        now
    };
    let start = run(&mut view, 16);
    let power = |percent, plugged_in| {
        Some(PowerState {
            percent,
            plugged_in,
            charging: plugged_in,
        })
    };
    let click = |view: &mut IslandView, at| {
        view.pointer(PointerEvent::Down { x: 210.0, y: 20.0 }, at);
        view.pointer(PointerEvent::Up { x: 210.0, y: 20.0 }, at);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 40.0 }, at);
    };
    // Set music going first, to show that none of it gets through.
    if state.starts_with("face") || state.starts_with("mini") {
        view.set_media(Some(track("face")), start);
        face(&mut view, state, &mut run);
    } else if state.starts_with("enroll") {
        enroll(&mut view, state, &mut run);
    } else if state.starts_with("sudo") {
        sudo(&mut view, state, &mut run);
    } else {
        match state {
            "idle" => {}
            "longtimer" => view.start_timer(Duration::from_secs(5400), start),
            "focus" | "focuscard" | "break" | "breakcard" | "focusdone" => {
                let rounds = if state == "focusdone" { 1 } else { 4 };
                let minutes = |m: u64| Duration::from_secs(m * 60);
                let work = if rounds == 1 {
                    Duration::from_millis(100)
                } else {
                    minutes(25)
                };
                view.start_focus(work, minutes(5), rounds, start);
                if state.starts_with("break") {
                    view.skip_phase(start);
                }
            }
            "download" | "downloadunknown" | "downloadalert" | "downloadmusic" => {
                if state == "downloadmusic" {
                    view.set_media(Some(track(state)), start);
                }
                let download = Download {
                    id: "a".into(),
                    name: "ubuntu-26.04-desktop.iso".into(),
                    received: 452_000_000,
                    total: (state != "downloadunknown").then_some(1_000_000_000),
                };
                view.set_downloads(vec![download], start);
            }
            "downloaded" => {
                let file = Downloaded {
                    name: "Boarding pass.pdf".into(),
                    path: "/nowhere/Boarding pass.pdf".into(),
                };
                view.set_downloaded(file, start);
            }
            "shelf" | "shelfcard" | "shelfhover" | "shelfdropmore" | "shelffull" | "shelfmusic" => {
                if state == "shelfmusic" {
                    view.set_media(Some(track(state)), start);
                }
                let drops: &[&[&str]] = &[
                    &["Boarding pass.pdf"],
                    &["IMG_2041.heic", "IMG_2042.heic", "IMG_2043.heic"],
                    &["/usr"],
                    &["Budget.xlsx"],
                    &["notes.txt"],
                    &["one more.txt"],
                ];
                let count = if state == "shelffull" { 6 } else { 4 };
                for drop in &drops[..count] {
                    let files = drop.iter().map(Into::into).collect();
                    view.files(
                        FileDrag::Dropped {
                            x: 210.0,
                            y: 20.0,
                            files,
                        },
                        start,
                    );
                }
                if state == "shelfdropmore" {
                    view.files(FileDrag::Over { x: 210.0, y: 20.0 }, start);
                }
            }
            "shelfempty" => view.open_shelf(start),
            "shelfdrop" => view.files(FileDrag::Over { x: 210.0, y: 20.0 }, start),
            "micalert" | "micalerton" => {
                let muted = state == "micalert";
                view.set_microphone(Some(!muted), start);
                view.set_microphone(Some(muted), start);
            }
            "micmuted" | "micmutedidle" | "micmutedtimer" | "micmutedcard" | "michover" => {
                match state {
                    "micmutedidle" => {}
                    "micmutedtimer" => view.start_timer(Duration::from_secs(300), start),
                    _ => view.set_media(Some(track(state)), start),
                }
                view.set_microphone(Some(state != "michover"), start);
                let privacy = Privacy {
                    microphone: true,
                    camera: false,
                };
                view.set_privacy(privacy, start);
            }
            "timer" | "timercard" => view.start_timer(Duration::from_secs(300), start),
            "timerdone" => view.start_timer(Duration::from_millis(100), start),
            "timermusic" => {
                view.set_media(Some(track(state)), start);
                view.start_timer(Duration::from_secs(300), start);
            }
            "charging" => {
                view.set_power(power(64, false), start);
                view.set_power(power(64, true), start);
            }
            "low" => view.set_power(power(20, false), start),
            "unplugged" => {
                view.set_power(power(64, true), start);
                view.set_power(power(64, false), start);
            }
            "full" => {
                view.set_power(power(99, true), start);
                view.set_power(power(100, true), start);
            }
            "volume" | "muted" => {
                let muted = state == "muted";
                let volume = |percent, muted| Some(Volume { percent, muted });
                view.set_volume(volume(40, false), start);
                view.set_volume(volume(62, muted), start);
            }
            "titles" => {
                view.set_media(Some(track("babble")), start);
                let mut next = track(state);
                next.track_id = "next".into();
                view.set_media(Some(next), start);
            }
            "meeting" | "meetingsoon" | "meetingcard" => {
                let starts_at_ms = now_ms() + 8 * 60_000 - 1000;
                let meeting = Meeting {
                    id: "standup".into(),
                    title: "Design standup".into(),
                    starts_at_ms,
                    ends_at_ms: starts_at_ms + 30 * 60_000,
                    day: 15,
                    link: Some("https://meet.google.com/abc".into()),
                };
                view.set_clock(start, now_ms());
                view.set_meeting(Some(meeting), start);
            }
            "update" => {
                let release = Release {
                    version: "1.3.0".into(),
                    url: String::new(),
                };
                view.set_release(Some(release), start);
                view.remind(start);
            }
            "updating" => view.set_updating(Some(0.64), start),
            "updated" => view.set_updated("1.3.0", start),
            "updatefailed" => view.update_failed(start),
            "output" | "outputbattery" => {
                let output = |name: &str, kind, wireless| {
                    Some(AudioOutput {
                        name: name.into(),
                        kind,
                        wireless,
                        battery: (state == "outputbattery").then_some(80),
                    })
                };
                view.set_output(
                    output("MacBook Speakers", OutputKind::BuiltIn, false),
                    start,
                );
                view.set_output(output("AirPods Pro", OutputKind::Headphones, true), start);
            }
            "mic" | "micidle" | "camera" => {
                if state != "micidle" {
                    view.set_media(Some(track(state)), start);
                }
                let privacy = Privacy {
                    microphone: state != "camera",
                    camera: state == "camera",
                };
                view.set_privacy(privacy, start);
            }
            "home" | "home24" | "homehover" | "homemuted" | "homebare" => {
                let half = if state == "home24" { "" } else { "AM" };
                view.set_today(Today {
                    time: if half.is_empty() { "21:41" } else { "9:41" }.into(),
                    half: half.into(),
                    date: "Wednesday, September 30".into(),
                });
                if state != "homebare" {
                    view.set_power(power(80, state == "homemuted"), start);
                    view.set_microphone(Some(state == "homemuted"), start);
                    // Past the alert about the charger.
                    run(&mut view, 4000);
                }
            }
            _ => view.set_media(Some(track(state)), start),
        }
    }
    let long = matches!(
        state,
        "meeting" | "meetingcard" | "break" | "breakcard" | "shelf" | "shelfmusic"
    );
    let still = ["face", "mini", "enroll", "sudo"]
        .iter()
        .any(|kind| state.starts_with(kind));
    let wait = match state {
        _ if still => 0,
        _ if long => 8000,
        _ => 1000,
    };
    let settled = run(&mut view, wait);
    let mut last = settled;
    if matches!(
        state,
        "expanded"
            | "paused"
            | "expanding"
            | "longtitle"
            | "camera"
            | "timercard"
            | "meetingcard"
            | "focuscard"
            | "breakcard"
            | "longtimer"
            | "downloadalert"
            | "micmutedcard"
            | "playhover"
            | "home"
            | "home24"
            | "homehover"
            | "homemuted"
            | "homebare"
    ) {
        click(&mut view, settled);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 60.0 }, settled);
        last = run(&mut view, if state == "expanding" { 128 } else { 900 });
    }
    let hover = match state {
        "playhover" => Some((210.0, 137.0)),
        "michover" => Some((264.0, 20.0)),
        "homehover" => Some((110.0, 102.0)),
        "shelfhover" => Some((153.0, 45.0)),
        _ => None,
    };
    if let Some((x, y)) = hover {
        view.pointer(PointerEvent::Moved { x, y }, last);
        run(&mut view, 300);
    }

    let mut wallpaper = Pixmap::new(width, height)?;
    let ts = Transform::from_scale(scale, scale);
    for i in 0..WINDOW_WIDTH as u32 / 3 {
        let wave = ((i as f32 * 1.7).sin() + (i as f32 * 0.43).sin()) * 0.25 + 0.5;
        let mix = |a: f32, b: f32| (a + (b - a) * wave) as u8;
        let rgb = (mix(122.0, 232.0), mix(150.0, 240.0), mix(184.0, 250.0));
        block(
            &mut wallpaper,
            i as f32 * 3.0,
            0.0,
            3.0,
            WINDOW_HEIGHT,
            rgb,
            ts,
        );
    }
    let paint = PixmapPaint::default();
    wallpaper.draw_pixmap(0, 0, island.as_ref(), &paint, Transform::identity(), None);
    if let Some(notch) = notched {
        // The housing itself, in gray so that the island shows around it.
        let x = (WINDOW_WIDTH - notch.width) / 2.0;
        let gray = (0x3a, 0x3a, 0x3c);
        block(&mut wallpaper, x, 0.0, notch.width, notch.height, gray, ts);
    }
    Some(wallpaper)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(out), Some(state)) = (args.first(), args.get(1)) else {
        eprintln!("usage: render <out.png> <{STATES}> [scale] [notch]");
        return ExitCode::FAILURE;
    };
    let scale = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(4.0f32);
    // "notch", or a housing's size such as "221x39".
    let notched = args.get(3).and_then(|s| {
        if s == "notch" {
            return Some(NOTCH);
        }
        let (width, height) = s.split_once('x')?;
        Some(Notch {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
        })
    });
    if !STATES.split(' ').any(|s| s == state) || !(0.5..=8.0).contains(&scale) {
        eprintln!("unknown state or scale");
        return ExitCode::FAILURE;
    }
    match render(state, scale, notched).map(|p| p.save_png(out)) {
        Some(Ok(())) => ExitCode::SUCCESS,
        _ => {
            eprintln!("could not write {out}");
            ExitCode::FAILURE
        }
    }
}
