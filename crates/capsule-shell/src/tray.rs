// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The menu-bar, tray, or status-notifier icon and its menu.
//!
//! The menu layout and the state rules live here as plain data so both
//! backends and the tests share them. The icon is drawn in code.

use capsule_core::{
    Display, FaceDarkness, FaceDistance, FaceLiveness, FaceMatch, FaceSettings, FaceStyle, Settings,
};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    /// Minutes.
    StartTimer(u32),
    StartFocus(Focus),
    SkipPhase,
    CancelTimer,
    JoinMeeting,
    OpenShelf,
    ClearShelf,
    ToggleMicrophone,
    ToggleIsland,
    ShowOn(Display),
    ToggleHideWhenIdle,
    ToggleHideInFullscreen,
    ToggleOpenOnHover,
    ToggleSongTitles,
    ToggleLens,
    ToggleDownloads,
    ToggleMeetings,
    /// Not on macOS, which has its own calendar to ask.
    SetCalendarLink,
    CheckForUpdates,
    ToggleUpdates,
    ToggleAutoUpdate,
    /// To the newer version.
    Update,
    ToggleOpenAtLogin,
    Face(FaceAction),
    Quit,
}

/// Rounds of work, named after their length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Short,
    Long,
}

/// Items of the Face Unlock submenu. Settings are changed by the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceAction {
    /// Turns the face unlock on or off.
    Toggle,
    AddFace,
    RemoveAllFaces,
    /// Uses the face to unlock, or stops using it.
    UseFace(u64),
    /// Replaces what was learned of it.
    LearnFace(u64),
    RenameFace(u64),
    RemoveFace(u64),
    /// Deletes everything the face unlock keeps, and what it installed.
    Reset,
    SetPassword,
    /// Asks the person to prove who they are, to open the vault.
    UnlockVault,
    SetUp,
    /// Lets the face answer `sudo` in a terminal. Only on macOS.
    Sudo,
    OnWake,
    OnLock,
    /// On macOS, and on Linux under X11.
    OnSpace,
    Matching(FaceMatch),
    Liveness(FaceLiveness),
    Distance(FaceDistance),
    Style(FaceStyle),
    /// Seconds a scan looks for a face.
    Seconds(u8),
    RetryOnce,
    RetryOnHover,
    EdgeLight,
    /// Only on macOS, where the edge light can show.
    Darkness(FaceDarkness),
    Sound,
    /// Only on macOS.
    Haptics,
    /// Days before the person must prove who they are again. 0 for never.
    IdleDays(u8),
    /// The camera by id, or `None` for automatic.
    Camera(Option<String>),
    /// Only unlock when the place is trusted.
    PlacesOnly,
    /// Trusts the network the computer is on.
    TrustNetwork,
    /// Trusts the place the computer is at.
    TrustLocation,
    ForgetNetwork(String),
    ForgetLocation(String),
    /// Only on macOS, which can say so on the lock screen.
    PlacesNotice,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayState {
    pub has_media: bool,
    pub playing: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub settings: Settings,
    pub open_at_login: bool,
    pub has_timer: bool,
    /// The timer has rounds of focus and breaks.
    pub has_focus: bool,
    pub has_files: bool,
    /// Whether the microphone is muted, if it can be.
    pub microphone: Option<bool>,
    /// A meeting with a video call is about to start.
    pub can_join: bool,
    /// A newer version is there, and not on its way yet.
    pub has_update: bool,
    pub updates: Updates,
    pub face: FaceState,
}

/// What is known about newer versions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Updates {
    /// Nobody has looked since the app started.
    #[default]
    Unknown,
    Looking,
    /// This is the newest version.
    Newest,
    /// GitHub could not be reached.
    Unreachable,
    Found(String),
    /// It is on its way.
    Installing,
}

/// What the face unlock can do right now, from the system and the vault.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FaceState {
    /// The camera and the system can run a scan.
    pub supported: bool,
    /// The learned faces, in the order they were learned.
    pub faces: Vec<FaceEntry>,
    /// The vault is open, so its secrets are available.
    pub vault_open: bool,
    /// Setup has steps left.
    pub needs_setup: bool,
    /// What keeps the face unlock from working, in a few words.
    pub note: Option<String>,
    /// The learned faces cannot be read, so all that is left is to remove them.
    pub damaged: bool,
    /// The cameras the system can see.
    pub cameras: Vec<CameraEntry>,
    /// The chosen camera by id, or `None` for automatic.
    pub camera: Option<String>,
    pub places: PlacesState,
}

impl FaceState {
    /// How many faces are learned.
    pub fn enrolled(&self) -> usize {
        self.faces.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceEntry {
    pub id: u64,
    pub name: String,
    /// The face is the one used to unlock.
    pub enabled: bool,
    /// The face was learned by an older version and has to be learned again.
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraEntry {
    pub id: String,
    pub name: String,
}

/// Where the face unlock is allowed to work.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlacesState {
    /// Unlocks only at a trusted place.
    pub on: bool,
    /// The network the computer is on now, if it is known.
    pub network: Option<String>,
    pub networks: Vec<String>,
    pub locations: Vec<String>,
    /// The lock screen says that the face unlock is waiting for a trusted place.
    pub notice: bool,
}

/// One line of a menu, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Item(TrayAction, String),
    Submenu(String, Vec<Entry>),
    /// Text that cannot be clicked, such as the version or a note.
    Text(String),
    Separator,
}

const VERSION: &str = concat!("LiveCapsule ", env!("CARGO_PKG_VERSION"));

/// Names from people and devices are cut to this many characters in titles.
const TITLE_CHARS: usize = 40;

/// The whole menu for this state.
fn entries(state: &TrayState) -> Vec<Entry> {
    vec![
        entry(TrayAction::PlayPause, "Play or Pause"),
        entry(TrayAction::Next, "Next Track"),
        entry(TrayAction::Previous, "Previous Track"),
        Entry::Separator,
        submenu("Start Timer", timers()),
        submenu("Start Focus", focus()),
        entry(TrayAction::SkipPhase, "Skip Round or Break"),
        entry(TrayAction::CancelTimer, "Cancel Timer"),
        Entry::Separator,
        entry(TrayAction::OpenShelf, "Open Shelf"),
        entry(TrayAction::ClearShelf, "Clear Shelf"),
        entry(TrayAction::ToggleMicrophone, "Mute Microphone"),
        entry(TrayAction::JoinMeeting, "Join Meeting"),
        Entry::Separator,
        entry(TrayAction::ToggleIsland, "Show Island"),
        submenu("Show On", displays()),
        submenu("Options", options()),
        submenu("Face Unlock", face_entries(state)),
        Entry::Separator,
        Entry::Text(VERSION.into()),
        submenu("Updates", updates(state)),
        entry(TrayAction::Quit, "Quit LiveCapsule"),
    ]
}

fn entry(action: TrayAction, label: &str) -> Entry {
    Entry::Item(action, label.into())
}

fn submenu(label: &str, inside: Vec<Entry>) -> Entry {
    Entry::Submenu(label.into(), inside)
}

fn face_entry(action: FaceAction, label: &str) -> Entry {
    entry(TrayAction::Face(action), label)
}

fn timers() -> Vec<Entry> {
    [
        (1, "1 Minute"),
        (3, "3 Minutes"),
        (5, "5 Minutes"),
        (10, "10 Minutes"),
        (15, "15 Minutes"),
        (25, "25 Minutes"),
        (45, "45 Minutes"),
        (60, "1 Hour"),
    ]
    .into_iter()
    .map(|(minutes, label)| entry(TrayAction::StartTimer(minutes), label))
    .collect()
}

fn focus() -> Vec<Entry> {
    vec![
        entry(TrayAction::StartFocus(Focus::Short), "4 \u{d7} 25 Minutes"),
        entry(TrayAction::StartFocus(Focus::Long), "2 \u{d7} 50 Minutes"),
    ]
}

fn displays() -> Vec<Entry> {
    vec![
        entry(TrayAction::ShowOn(Display::Main), "Main Display"),
        entry(TrayAction::ShowOn(Display::Pointer), "Display with Pointer"),
    ]
}

fn options() -> Vec<Entry> {
    let mut entries = vec![
        entry(TrayAction::ToggleHideWhenIdle, "Hide When Idle"),
        entry(TrayAction::ToggleHideInFullscreen, "Hide in Fullscreen"),
        entry(TrayAction::ToggleOpenOnHover, "Open on Hover"),
        entry(TrayAction::ToggleSongTitles, "Show Song Titles"),
        entry(TrayAction::ToggleLens, "Show Camera Lens"),
        Entry::Separator,
        entry(TrayAction::ToggleDownloads, "Show Downloads"),
        entry(TrayAction::ToggleMeetings, "Show Meetings"),
    ];
    if cfg!(not(target_os = "macos")) {
        entries.push(entry(
            TrayAction::SetCalendarLink,
            "Set Calendar Link\u{2026}",
        ));
    }
    entries.extend([
        Entry::Separator,
        entry(TrayAction::ToggleOpenAtLogin, "Open at Login"),
    ]);
    entries
}

fn updates(state: &TrayState) -> Vec<Entry> {
    let note = match &state.updates {
        Updates::Unknown => None,
        Updates::Looking => Some("Checking\u{2026}".into()),
        Updates::Newest => Some("Up to Date".into()),
        Updates::Unreachable => Some("Couldn't Reach GitHub".into()),
        Updates::Found(version) => Some(format!("Version {version} Is Available")),
        Updates::Installing => Some("Installing\u{2026}".into()),
    };
    let mut entries: Vec<Entry> = note.map(Entry::Text).into_iter().collect();
    entries.extend([
        entry(TrayAction::CheckForUpdates, "Check for Updates Now"),
        entry(TrayAction::Update, "Update Now"),
        Entry::Separator,
        entry(TrayAction::ToggleUpdates, "Check Automatically"),
        entry(TrayAction::ToggleAutoUpdate, "Update Automatically"),
    ]);
    entries
}

fn face_entries(state: &TrayState) -> Vec<Entry> {
    let mut entries = Vec::new();
    if let Some(note) = &state.face.note {
        entries.push(Entry::Text(note.clone()));
    }
    entries.push(face_entry(FaceAction::Toggle, "Use Face Unlock"));
    entries.push(submenu("Faces", faces(state)));
    entries.push(submenu("Camera", cameras(state)));
    entries.push(submenu("Trusted Places", places(state)));
    entries.push(Entry::Separator);
    if cfg!(not(target_os = "linux")) {
        entries.push(face_entry(FaceAction::SetPassword, "Set Password\u{2026}"));
    }
    entries.push(face_entry(
        FaceAction::UnlockVault,
        "Confirm It's You\u{2026}",
    ));
    entries.push(face_entry(FaceAction::SetUp, "Set Up\u{2026}"));
    entries.push(Entry::Separator);
    if cfg!(target_os = "macos") {
        entries.push(face_entry(FaceAction::Sudo, "Use for sudo in Terminal"));
        entries.push(Entry::Separator);
    }
    entries.push(submenu("Scan On", scan_on()));
    entries.push(submenu("Match", matching()));
    entries.push(submenu("Spoof Check", liveness()));
    entries.push(submenu("Animation", animation()));
    entries.push(submenu("Scan For", seconds()));
    entries.push(submenu("Distance", distance()));
    entries.push(Entry::Separator);
    entries.push(face_entry(FaceAction::RetryOnce, "Try Once More"));
    entries.push(face_entry(FaceAction::RetryOnHover, "Point to Try Again"));
    if cfg!(target_os = "macos") {
        entries.push(submenu("Edge Light", edge_light()));
    }
    entries.push(face_entry(FaceAction::Sound, "Play Sound"));
    if cfg!(target_os = "macos") {
        entries.push(face_entry(FaceAction::Haptics, "Haptics"));
    }
    entries.push(submenu("Turn Off If Unused For", idle()));
    entries.push(Entry::Separator);
    entries.push(face_entry(FaceAction::Reset, "Reset Face Unlock\u{2026}"));
    entries
}

/// A face is a submenu named after it. The list ends with the actions for all faces.
fn faces(state: &TrayState) -> Vec<Entry> {
    let mut entries = Vec::new();
    for face in &state.face.faces {
        let name = title(&face.name);
        let label = if face.stale {
            format!("{name} (Learn Again)")
        } else {
            name
        };
        entries.push(submenu(
            &label,
            vec![
                face_entry(FaceAction::UseFace(face.id), "Use This Face"),
                Entry::Separator,
                face_entry(FaceAction::RenameFace(face.id), "Rename\u{2026}"),
                face_entry(FaceAction::LearnFace(face.id), "Learn Again\u{2026}"),
                face_entry(FaceAction::RemoveFace(face.id), "Remove\u{2026}"),
            ],
        ));
    }
    if !state.face.faces.is_empty() {
        entries.push(Entry::Separator);
    }
    entries.push(face_entry(FaceAction::AddFace, "Add a Face\u{2026}"));
    entries.push(face_entry(
        FaceAction::RemoveAllFaces,
        "Remove All Faces\u{2026}",
    ));
    entries
}

fn cameras(state: &TrayState) -> Vec<Entry> {
    let mut entries = vec![
        face_entry(FaceAction::Camera(None), "Automatic"),
        Entry::Separator,
    ];
    if let Some(chosen) = &state.face.camera {
        if !state.face.cameras.iter().any(|camera| &camera.id == chosen) {
            entries.push(face_entry(
                FaceAction::Camera(Some(chosen.clone())),
                "Chosen Camera Not Connected",
            ));
        }
    }
    for camera in &state.face.cameras {
        entries.push(face_entry(
            FaceAction::Camera(Some(camera.id.clone())),
            &title(&camera.name),
        ));
    }
    entries
}

fn places(state: &TrayState) -> Vec<Entry> {
    let places = &state.face.places;
    let mut entries = vec![
        face_entry(FaceAction::PlacesOnly, "Only Unlock at Trusted Places"),
        Entry::Separator,
    ];
    if let Some(network) = &places.network {
        if !places.networks.contains(network) {
            entries.push(face_entry(
                FaceAction::TrustNetwork,
                &format!("Trust \u{201c}{}\u{201d}", title(network)),
            ));
        }
    }
    entries.push(face_entry(FaceAction::TrustLocation, "Trust This Location"));
    let forget: Vec<Entry> = places
        .networks
        .iter()
        .map(|name| {
            let label = format!("Forget \u{201c}{}\u{201d}", title(name));
            face_entry(FaceAction::ForgetNetwork(name.clone()), &label)
        })
        .chain(places.locations.iter().map(|name| {
            let label = format!("Forget \u{201c}{}\u{201d}", title(name));
            face_entry(FaceAction::ForgetLocation(name.clone()), &label)
        }))
        .collect();
    if !forget.is_empty() {
        entries.push(Entry::Separator);
        entries.extend(forget);
    }
    if cfg!(target_os = "macos") {
        entries.push(Entry::Separator);
        entries.push(face_entry(
            FaceAction::PlacesNotice,
            "Say So on the Lock Screen",
        ));
    }
    entries
}

fn scan_on() -> Vec<Entry> {
    let mut entries = vec![
        face_entry(FaceAction::OnWake, "Wake"),
        face_entry(FaceAction::OnLock, "Lock"),
    ];
    if has_space_bar() {
        entries.push(face_entry(FaceAction::OnSpace, "Space Bar"));
    }
    entries
}

fn matching() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::Matching(FaceMatch::Relaxed), "Relaxed"),
        face_entry(FaceAction::Matching(FaceMatch::Standard), "Standard"),
        face_entry(FaceAction::Matching(FaceMatch::Strict), "Strict"),
    ]
}

fn liveness() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::Liveness(FaceLiveness::Off), "Off"),
        face_entry(FaceAction::Liveness(FaceLiveness::Light), "Light"),
        face_entry(FaceAction::Liveness(FaceLiveness::Heavy), "Heavy"),
    ]
}

fn animation() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::Style(FaceStyle::Hidden), "None"),
        face_entry(FaceAction::Style(FaceStyle::Minimal), "Small"),
        face_entry(FaceAction::Style(FaceStyle::Full), "Full"),
    ]
}

fn distance() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::Distance(FaceDistance::Close), "Close"),
        face_entry(FaceAction::Distance(FaceDistance::Standard), "Default"),
        face_entry(FaceAction::Distance(FaceDistance::Far), "Far"),
        face_entry(FaceAction::Distance(FaceDistance::Farther), "Farther"),
    ]
}

fn seconds() -> Vec<Entry> {
    [3, 5, 8, 10]
        .into_iter()
        .map(|seconds| {
            let label = format!("{seconds} Seconds");
            face_entry(FaceAction::Seconds(seconds), &label)
        })
        .collect()
}

fn edge_light() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::EdgeLight, "Light Up in the Dark"),
        Entry::Separator,
        face_entry(
            FaceAction::Darkness(FaceDarkness::VeryDark),
            "Only When Very Dark",
        ),
        face_entry(FaceAction::Darkness(FaceDarkness::Standard), "Default"),
        face_entry(FaceAction::Darkness(FaceDarkness::Dim), "Also When Dim"),
    ]
}

fn idle() -> Vec<Entry> {
    vec![
        face_entry(FaceAction::IdleDays(7), "7 Days"),
        face_entry(FaceAction::IdleDays(14), "14 Days"),
        face_entry(FaceAction::IdleDays(30), "30 Days"),
        face_entry(FaceAction::IdleDays(0), "Never"),
    ]
}

/// The space bar can start a scan on macOS, and on Linux under X11.
fn has_space_bar() -> bool {
    cfg!(target_os = "macos")
        || (cfg!(target_os = "linux")
            && std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "x11"))
}

/// A name cut to the title length. Cuts between characters, never inside one.
fn title(name: &str) -> String {
    if name.chars().count() <= TITLE_CHARS {
        return name.to_string();
    }
    let mut cut: String = name.chars().take(TITLE_CHARS).collect();
    cut.push('\u{2026}');
    cut
}

/// The native menus read "&" as the mark of a shortcut letter, and "&&" as a "&".
#[cfg(any(target_os = "macos", windows, test))]
fn native_text(text: &str) -> String {
    text.replace('&', "&&")
}

/// The D-Bus menu reads "_" as the mark of a shortcut letter, and "__" as a "_".
#[cfg(any(target_os = "linux", test))]
fn dbus_text(text: &str) -> String {
    text.replace('_', "__")
}

/// Every item of a menu and its submenus.
#[cfg(test)]
fn actions(entries: &[Entry]) -> Vec<TrayAction> {
    entries
        .iter()
        .flat_map(|entry| match entry {
            Entry::Item(action, _) => vec![action.clone()],
            Entry::Submenu(_, inside) => actions(inside),
            Entry::Text(_) | Entry::Separator => Vec::new(),
        })
        .collect()
}

/// Icon edge in physical pixels. The menu bar and status area scale it.
const ICON_SIZE: usize = 36;

/// Every action whose id is fixed. The ids with numbers or names are in `action_for_id`.
#[cfg(any(target_os = "macos", windows, test))]
fn fixed_actions() -> Vec<TrayAction> {
    use FaceAction as F;
    let mut actions = vec![
        TrayAction::PlayPause,
        TrayAction::Next,
        TrayAction::Previous,
        TrayAction::StartFocus(Focus::Short),
        TrayAction::StartFocus(Focus::Long),
        TrayAction::SkipPhase,
        TrayAction::CancelTimer,
        TrayAction::OpenShelf,
        TrayAction::ClearShelf,
        TrayAction::ToggleMicrophone,
        TrayAction::JoinMeeting,
        TrayAction::ToggleIsland,
        TrayAction::ShowOn(Display::Main),
        TrayAction::ShowOn(Display::Pointer),
        TrayAction::ToggleHideWhenIdle,
        TrayAction::ToggleHideInFullscreen,
        TrayAction::ToggleOpenOnHover,
        TrayAction::ToggleSongTitles,
        TrayAction::ToggleLens,
        TrayAction::ToggleDownloads,
        TrayAction::ToggleMeetings,
        TrayAction::SetCalendarLink,
        TrayAction::CheckForUpdates,
        TrayAction::ToggleUpdates,
        TrayAction::ToggleAutoUpdate,
        TrayAction::Update,
        TrayAction::ToggleOpenAtLogin,
        TrayAction::Quit,
    ];
    actions.extend(
        [1, 3, 5, 10, 15, 25, 45, 60]
            .into_iter()
            .map(TrayAction::StartTimer),
    );
    let face = [
        F::Toggle,
        F::AddFace,
        F::RemoveAllFaces,
        F::SetPassword,
        F::UnlockVault,
        F::SetUp,
        F::Sudo,
        F::OnWake,
        F::OnLock,
        F::OnSpace,
        F::Matching(FaceMatch::Relaxed),
        F::Matching(FaceMatch::Standard),
        F::Matching(FaceMatch::Strict),
        F::Liveness(FaceLiveness::Off),
        F::Liveness(FaceLiveness::Light),
        F::Liveness(FaceLiveness::Heavy),
        F::Distance(FaceDistance::Close),
        F::Distance(FaceDistance::Standard),
        F::Distance(FaceDistance::Far),
        F::Distance(FaceDistance::Farther),
        F::Style(FaceStyle::Hidden),
        F::Style(FaceStyle::Minimal),
        F::Style(FaceStyle::Full),
        F::Seconds(3),
        F::Seconds(5),
        F::Seconds(8),
        F::Seconds(10),
        F::RetryOnce,
        F::RetryOnHover,
        F::EdgeLight,
        F::Darkness(FaceDarkness::VeryDark),
        F::Darkness(FaceDarkness::Standard),
        F::Darkness(FaceDarkness::Dim),
        F::Sound,
        F::Haptics,
        F::IdleDays(7),
        F::IdleDays(14),
        F::IdleDays(30),
        F::IdleDays(0),
        F::Camera(None),
        F::PlacesOnly,
        F::TrustNetwork,
        F::TrustLocation,
        F::PlacesNotice,
        F::Reset,
    ];
    actions.extend(face.into_iter().map(TrayAction::Face));
    actions
}

#[cfg(any(target_os = "macos", windows, test))]
fn id(action: &TrayAction) -> String {
    match action {
        TrayAction::PlayPause => "play_pause".into(),
        TrayAction::Next => "next".into(),
        TrayAction::Previous => "previous".into(),
        TrayAction::StartTimer(minutes) => format!("timer-{minutes}"),
        TrayAction::StartFocus(Focus::Short) => "focus-short".into(),
        TrayAction::StartFocus(Focus::Long) => "focus-long".into(),
        TrayAction::SkipPhase => "skip".into(),
        TrayAction::CancelTimer => "cancel-timer".into(),
        TrayAction::OpenShelf => "open_shelf".into(),
        TrayAction::ClearShelf => "clear_shelf".into(),
        TrayAction::ToggleMicrophone => "microphone".into(),
        TrayAction::JoinMeeting => "join".into(),
        TrayAction::ToggleIsland => "island".into(),
        TrayAction::ShowOn(Display::Main) => "display-main".into(),
        TrayAction::ShowOn(Display::Pointer) => "display-pointer".into(),
        TrayAction::ToggleHideWhenIdle => "hide_when_idle".into(),
        TrayAction::ToggleHideInFullscreen => "hide_in_fullscreen".into(),
        TrayAction::ToggleOpenOnHover => "open_on_hover".into(),
        TrayAction::ToggleSongTitles => "song_titles".into(),
        TrayAction::ToggleLens => "lens".into(),
        TrayAction::ToggleDownloads => "downloads".into(),
        TrayAction::ToggleMeetings => "meetings".into(),
        TrayAction::SetCalendarLink => "calendar_link".into(),
        TrayAction::CheckForUpdates => "check_for_updates".into(),
        TrayAction::ToggleUpdates => "updates".into(),
        TrayAction::ToggleAutoUpdate => "auto_update".into(),
        TrayAction::Update => "update".into(),
        TrayAction::ToggleOpenAtLogin => "open_at_login".into(),
        TrayAction::Face(face) => face_id(face),
        TrayAction::Quit => "quit".into(),
    }
}

#[cfg(any(target_os = "macos", windows, test))]
fn face_id(action: &FaceAction) -> String {
    match action {
        FaceAction::Toggle => "face-use".into(),
        FaceAction::AddFace => "face-add".into(),
        FaceAction::RemoveAllFaces => "face-remove".into(),
        FaceAction::UseFace(face) => format!("face-pick-{face}"),
        FaceAction::RemoveFace(face) => format!("face-drop-{face}"),
        FaceAction::LearnFace(face) => format!("face-learn-{face}"),
        FaceAction::RenameFace(face) => format!("face-name-{face}"),
        FaceAction::Reset => "face-reset".into(),
        FaceAction::SetPassword => "face-password".into(),
        FaceAction::UnlockVault => "face-unlock".into(),
        FaceAction::SetUp => "face-setup".into(),
        FaceAction::Sudo => "face-sudo".into(),
        FaceAction::OnWake => "face-wake".into(),
        FaceAction::OnLock => "face-lock".into(),
        FaceAction::OnSpace => "face-space".into(),
        FaceAction::Matching(FaceMatch::Relaxed) => "face-match-relaxed".into(),
        FaceAction::Matching(FaceMatch::Standard) => "face-match-standard".into(),
        FaceAction::Matching(FaceMatch::Strict) => "face-match-strict".into(),
        FaceAction::Liveness(FaceLiveness::Off) => "face-spoof-off".into(),
        FaceAction::Liveness(FaceLiveness::Light) => "face-spoof-light".into(),
        FaceAction::Liveness(FaceLiveness::Heavy) => "face-spoof-heavy".into(),
        FaceAction::Distance(FaceDistance::Close) => "face-distance-close".into(),
        FaceAction::Distance(FaceDistance::Standard) => "face-distance-standard".into(),
        FaceAction::Distance(FaceDistance::Far) => "face-distance-far".into(),
        FaceAction::Distance(FaceDistance::Farther) => "face-distance-farther".into(),
        FaceAction::Style(FaceStyle::Hidden) => "face-animation-none".into(),
        FaceAction::Style(FaceStyle::Minimal) => "face-animation-small".into(),
        FaceAction::Style(FaceStyle::Full) => "face-animation-full".into(),
        FaceAction::Seconds(seconds) => format!("face-seconds-{seconds}"),
        FaceAction::RetryOnce => "face-retry-once".into(),
        FaceAction::RetryOnHover => "face-retry-hover".into(),
        FaceAction::EdgeLight => "face-edge-light".into(),
        FaceAction::Darkness(FaceDarkness::VeryDark) => "face-darkness-very-dark".into(),
        FaceAction::Darkness(FaceDarkness::Standard) => "face-darkness-standard".into(),
        FaceAction::Darkness(FaceDarkness::Dim) => "face-darkness-dim".into(),
        FaceAction::Sound => "face-sound".into(),
        FaceAction::Haptics => "face-haptics".into(),
        FaceAction::IdleDays(days) => format!("face-idle-{days}"),
        FaceAction::Camera(None) => "camera-auto".into(),
        FaceAction::Camera(Some(camera)) => format!("camera-{}", hex(camera)),
        FaceAction::PlacesOnly => "places-only".into(),
        FaceAction::TrustNetwork => "places-trust-network".into(),
        FaceAction::TrustLocation => "places-trust-location".into(),
        FaceAction::ForgetNetwork(network) => format!("places-forget-network-{}", hex(network)),
        FaceAction::ForgetLocation(location) => {
            format!("places-forget-location-{}", hex(location))
        }
        FaceAction::PlacesNotice => "places-notice".into(),
    }
}

/// Names become ids as hex, so any text is safe and ids stay unique.
#[cfg(any(target_os = "macos", windows, test))]
fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

/// The text of a hex id. Only the lowercase form that `hex` writes is accepted.
#[cfg(any(target_os = "macos", windows, test))]
fn unhex(text: &str) -> Option<String> {
    let digits = |byte: &u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte);
    if !text.len().is_multiple_of(2) || !text.as_bytes().iter().all(digits) {
        return None;
    }
    let bytes = text
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// A number written the way `format!` writes it, so "07" and "+7" are refused.
#[cfg(any(target_os = "macos", windows, test))]
fn number(text: &str) -> Option<u64> {
    text.parse::<u64>()
        .ok()
        .filter(|number| number.to_string() == text)
}

/// Exact match only, so a malformed id such as "timer-05" or "timer-7"
/// (not a listed duration) maps to `None`.
#[cfg(any(target_os = "macos", windows, test))]
fn action_for_id(id: &str) -> Option<TrayAction> {
    let face = |action| Some(TrayAction::Face(action));
    if let Some(number) = id.strip_prefix("face-pick-").and_then(number) {
        return face(FaceAction::UseFace(number));
    }
    if let Some(number) = id.strip_prefix("face-drop-").and_then(number) {
        return face(FaceAction::RemoveFace(number));
    }
    if let Some(number) = id.strip_prefix("face-learn-").and_then(number) {
        return face(FaceAction::LearnFace(number));
    }
    if let Some(number) = id.strip_prefix("face-name-").and_then(number) {
        return face(FaceAction::RenameFace(number));
    }
    if let Some(camera) = id.strip_prefix("camera-").and_then(unhex) {
        return face(FaceAction::Camera(Some(camera)));
    }
    if let Some(network) = id.strip_prefix("places-forget-network-").and_then(unhex) {
        return face(FaceAction::ForgetNetwork(network));
    }
    if let Some(location) = id.strip_prefix("places-forget-location-").and_then(unhex) {
        return face(FaceAction::ForgetLocation(location));
    }
    fixed_actions()
        .into_iter()
        .find(|action| self::id(action) == id)
}

/// Transport items need a session, and Next and Previous need their flags.
/// What shapes the island means nothing while it is off altogether.
fn enabled(action: &TrayAction, state: &TrayState) -> bool {
    match action {
        TrayAction::PlayPause => state.has_media,
        TrayAction::Next => state.has_media && state.can_next,
        TrayAction::Previous => state.has_media && state.can_previous,
        TrayAction::SkipPhase => state.has_focus,
        TrayAction::CancelTimer => state.has_timer,
        TrayAction::ClearShelf => state.has_files,
        TrayAction::ToggleMicrophone => state.microphone.is_some(),
        TrayAction::JoinMeeting => state.can_join,
        TrayAction::SetCalendarLink => state.settings.show_meetings,
        TrayAction::Update => state.has_update,
        TrayAction::CheckForUpdates => {
            !matches!(state.updates, Updates::Looking | Updates::Installing)
        }
        TrayAction::Face(face) => face_enabled(face, state),
        TrayAction::ToggleAutoUpdate => state.settings.check_for_updates,
        TrayAction::OpenShelf
        | TrayAction::ShowOn(_)
        | TrayAction::ToggleHideWhenIdle
        | TrayAction::ToggleHideInFullscreen
        | TrayAction::ToggleOpenOnHover
        | TrayAction::ToggleSongTitles
        | TrayAction::ToggleLens => state.settings.show_island,
        TrayAction::StartTimer(_)
        | TrayAction::StartFocus(_)
        | TrayAction::ToggleIsland
        | TrayAction::ToggleDownloads
        | TrayAction::ToggleMeetings
        | TrayAction::ToggleUpdates
        | TrayAction::ToggleOpenAtLogin
        | TrayAction::Quit => true,
    }
}

/// Nothing works without the system's support. The settings wait for the
/// switch, and the last Scan On item stays on so a scan always has a trigger.
/// Faces and cameras can be managed on their own, but a camera that is not
/// connected cannot be chosen.
fn face_enabled(action: &FaceAction, state: &TrayState) -> bool {
    let face = &state.face;
    let settings = state.settings.face;
    if !face.supported {
        return false;
    }
    let known = |id: u64| face.faces.iter().find(|entry| entry.id == id);
    match action {
        // Switching it on asks for whatever is missing.
        FaceAction::Toggle => true,
        FaceAction::AddFace | FaceAction::SetPassword | FaceAction::Reset => true,
        FaceAction::RemoveAllFaces => face.enrolled() > 0 || face.damaged,
        FaceAction::LearnFace(id) | FaceAction::RenameFace(id) | FaceAction::RemoveFace(id) => {
            known(*id).is_some()
        }
        FaceAction::UseFace(id) => settings.enabled && known(*id).is_some_and(|f| !f.stale),
        FaceAction::UnlockVault => settings.enabled && !face.vault_open,
        FaceAction::SetUp => face.needs_setup,
        FaceAction::OnWake | FaceAction::OnLock | FaceAction::OnSpace => {
            let on = face_checked(action, state) == Some(true);
            settings.enabled && !(on && scan_on_count(&settings) == 1)
        }
        FaceAction::Camera(Some(id)) => {
            settings.enabled && face.cameras.iter().any(|camera| &camera.id == id)
        }
        _ => settings.enabled,
    }
}

/// How many Scan On items are on.
fn scan_on_count(face: &FaceSettings) -> usize {
    [face.on_wake, face.on_lock, has_space_bar() && face.on_space]
        .into_iter()
        .filter(|on| *on)
        .count()
}

/// The check mark of a face item, or `None` for an ordinary one.
fn face_checked(action: &FaceAction, state: &TrayState) -> Option<bool> {
    let settings = &state.settings.face;
    let face = &state.face;
    Some(match action {
        FaceAction::Toggle => settings.enabled,
        FaceAction::Sudo => settings.sudo,
        FaceAction::OnWake => settings.on_wake,
        FaceAction::OnLock => settings.on_lock,
        FaceAction::OnSpace => settings.on_space,
        FaceAction::Matching(matching) => settings.matching == *matching,
        FaceAction::Liveness(liveness) => settings.liveness == *liveness,
        FaceAction::Distance(distance) => settings.distance == *distance,
        FaceAction::Style(style) => settings.style == *style,
        FaceAction::Seconds(seconds) => settings.seconds == *seconds,
        FaceAction::RetryOnce => settings.retry_once,
        FaceAction::RetryOnHover => settings.retry_on_hover,
        FaceAction::EdgeLight => settings.edge_light,
        FaceAction::Darkness(darkness) => settings.darkness == *darkness,
        FaceAction::Sound => settings.sound,
        FaceAction::Haptics => settings.haptics,
        FaceAction::IdleDays(days) => settings.idle_days == *days,
        FaceAction::UseFace(id) => face
            .faces
            .iter()
            .any(|entry| entry.id == *id && entry.enabled),
        FaceAction::Camera(camera) => face.camera == *camera,
        FaceAction::PlacesOnly => face.places.on,
        FaceAction::PlacesNotice => face.places.notice,
        FaceAction::AddFace
        | FaceAction::RemoveAllFaces
        | FaceAction::LearnFace(_)
        | FaceAction::RenameFace(_)
        | FaceAction::RemoveFace(_)
        | FaceAction::Reset
        | FaceAction::SetPassword
        | FaceAction::UnlockVault
        | FaceAction::SetUp
        | FaceAction::TrustNetwork
        | FaceAction::TrustLocation
        | FaceAction::ForgetNetwork(_)
        | FaceAction::ForgetLocation(_) => return None,
    })
}

/// The check mark of a toggle, or `None` for an ordinary item.
fn checked(action: &TrayAction, state: &TrayState) -> Option<bool> {
    let settings = &state.settings;
    match action {
        TrayAction::Face(face) => face_checked(face, state),
        TrayAction::ToggleIsland => Some(settings.show_island),
        TrayAction::ShowOn(display) => Some(settings.display == *display),
        TrayAction::ToggleHideWhenIdle => Some(settings.hide_when_idle),
        TrayAction::ToggleHideInFullscreen => Some(settings.hide_in_fullscreen),
        TrayAction::ToggleOpenOnHover => Some(settings.open_on_hover),
        TrayAction::ToggleSongTitles => Some(settings.show_song_titles),
        TrayAction::ToggleLens => Some(settings.show_lens),
        TrayAction::ToggleMicrophone => Some(state.microphone == Some(true)),
        TrayAction::ToggleDownloads => Some(settings.show_downloads),
        TrayAction::ToggleMeetings => Some(settings.show_meetings),
        TrayAction::ToggleUpdates => Some(settings.check_for_updates),
        TrayAction::ToggleAutoUpdate => Some(settings.update_automatically),
        TrayAction::ToggleOpenAtLogin => Some(state.open_at_login),
        TrayAction::PlayPause
        | TrayAction::Next
        | TrayAction::Previous
        | TrayAction::StartTimer(_)
        | TrayAction::StartFocus(_)
        | TrayAction::SkipPhase
        | TrayAction::CancelTimer
        | TrayAction::OpenShelf
        | TrayAction::ClearShelf
        | TrayAction::JoinMeeting
        | TrayAction::SetCalendarLink
        | TrayAction::Update
        | TrayAction::CheckForUpdates
        | TrayAction::Quit => None,
    }
}

/// Coverage and color of the pill at one pixel. Coverage is the anti-aliased
/// alpha; `white` is how far the pixel is from the dark outline toward the fill.
fn pill_pixel(x: usize, y: usize) -> (f32, f32) {
    // A capsule is a segment with round caps. Its radius is 6 px, so the
    // pill is 12 px tall and 28 px wide, centered in the 36 px icon.
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let (left, right, centre_y, radius) = (10.0_f32, 26.0_f32, 18.0_f32, 6.0_f32);
    let dx = px - px.clamp(left, right);
    let dy = py - centre_y;
    // Positive inside, in pixels, so a one-pixel band along the edge is the outline.
    let depth = radius - (dx * dx + dy * dy).sqrt();
    let coverage = (depth + 0.5).clamp(0.0, 1.0);
    let white = (depth - 1.0).clamp(0.0, 1.0);
    (coverage, white)
}

/// The tray icon as RGBA, rows top to bottom. A template image is black
/// and the system tints it; otherwise it is white with a thin dark outline so
/// it stays visible on light and dark panels.
pub fn pill_rgba(template: bool) -> Vec<u8> {
    const DARK: f32 = 24.0;
    let mut pixels = Vec::with_capacity(ICON_SIZE * ICON_SIZE * 4);
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let (coverage, white) = pill_pixel(x, y);
            let shade = if template {
                0.0
            } else {
                DARK + (255.0 - DARK) * white
            };
            let alpha = (coverage * 255.0).round() as u8;
            let shade = shade.round() as u8;
            pixels.extend_from_slice(&[shade, shade, shade, alpha]);
        }
    }
    pixels
}

/// Converts RGBA to the ARGB32 byte order in network order that status
/// notifiers expect.
#[cfg(any(target_os = "linux", test))]
fn argb_network(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[3], px[0], px[1], px[2]])
        .collect()
}

/// Call on the window's thread. `on_action` may run on any thread.
#[cfg(any(target_os = "macos", windows))]
pub struct Tray {
    _icon: tray_icon::TrayIcon,
    menu: tray_icon::menu::Menu,
    last: Option<TrayState>,
}

#[cfg(any(target_os = "macos", windows))]
impl Tray {
    /// Call on the window's thread. `on_action` may run on any thread.
    pub fn new(
        state: TrayState,
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) -> Result<Self, String> {
        use tray_icon::menu::MenuEvent;
        use tray_icon::{Icon, TrayIconBuilder};

        let menu = build_menu(&state)?;
        let icon = Icon::from_rgba(
            pill_rgba(cfg!(target_os = "macos")),
            ICON_SIZE as u32,
            ICON_SIZE as u32,
        )
        .map_err(|e| e.to_string())?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_icon(icon)
            .with_icon_as_template(cfg!(target_os = "macos"))
            .with_tooltip("LiveCapsule")
            .build()
            .map_err(|e| e.to_string())?;
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some(action) = action_for_id(event.id.as_ref()) {
                on_action(action);
            }
        }));
        Ok(Self {
            _icon: tray,
            menu,
            last: Some(state),
        })
    }

    /// Does nothing when the state is unchanged and the check marks already
    /// show it. The second half matters because the menu toggles a check
    /// mark by itself when clicked, even if the app then refuses the change.
    /// A change in the list of faces, cameras, or places builds the menu again.
    pub fn update(&mut self, state: TrayState) {
        if self.last.as_ref() == Some(&state) && self.in_sync(&state) {
            return;
        }
        let shape_changed = self
            .last
            .as_ref()
            .is_none_or(|last| entries(last) != entries(&state));
        if shape_changed {
            if let Ok(menu) = build_menu(&state) {
                self._icon.set_menu(Some(Box::new(menu.clone())));
                self.menu = menu;
            }
        } else {
            for kind in items(self.menu.items()) {
                apply(&kind, &state);
            }
        }
        self.last = Some(state);
    }

    fn in_sync(&self, state: &TrayState) -> bool {
        items(self.menu.items()).iter().all(|kind| {
            let Some(action) = kind_action(kind) else {
                return true;
            };
            let enabled_now = kind_enabled(kind);
            let checked_now = kind_checked(kind);
            enabled_now == enabled(&action, state) && checked_now == checked(&action, state)
        })
    }
}

/// The items of a menu and its submenus.
#[cfg(any(target_os = "macos", windows))]
fn items(kinds: Vec<tray_icon::menu::MenuItemKind>) -> Vec<tray_icon::menu::MenuItemKind> {
    use tray_icon::menu::MenuItemKind;
    kinds
        .into_iter()
        .flat_map(|kind| match kind {
            MenuItemKind::Submenu(submenu) => items(submenu.items()),
            other => vec![other],
        })
        .collect()
}

#[cfg(any(target_os = "macos", windows))]
fn build_menu(state: &TrayState) -> Result<tray_icon::menu::Menu, String> {
    let menu = tray_icon::menu::Menu::new();
    for entry in &entries(state) {
        let item = build_item(entry, state)?;
        menu.append(item.as_ref()).map_err(|e| e.to_string())?;
    }
    Ok(menu)
}

#[cfg(any(target_os = "macos", windows))]
fn build_item(
    entry: &Entry,
    state: &TrayState,
) -> Result<Box<dyn tray_icon::menu::IsMenuItem>, String> {
    use tray_icon::menu::{CheckMenuItem, MenuItem, PredefinedMenuItem, Submenu};
    Ok(match entry {
        Entry::Separator => Box::new(PredefinedMenuItem::separator()),
        Entry::Text(text) => Box::new(MenuItem::new(native_text(text), false, None)),
        Entry::Submenu(label, inside) => {
            let submenu = Submenu::new(native_text(label), true);
            for entry in inside {
                let item = build_item(entry, state)?;
                submenu.append(item.as_ref()).map_err(|e| e.to_string())?;
            }
            Box::new(submenu)
        }
        Entry::Item(action, label) => {
            let enabled = enabled(action, state);
            let label = native_text(label);
            match checked(action, state) {
                Some(on) => Box::new(CheckMenuItem::with_id(id(action), label, enabled, on, None)),
                None => Box::new(MenuItem::with_id(id(action), label, enabled, None)),
            }
        }
    })
}

#[cfg(any(target_os = "macos", windows))]
fn kind_action(kind: &tray_icon::menu::MenuItemKind) -> Option<TrayAction> {
    use tray_icon::menu::MenuItemKind;
    match kind {
        MenuItemKind::MenuItem(item) => action_for_id(item.id().as_ref()),
        MenuItemKind::Check(item) => action_for_id(item.id().as_ref()),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn kind_enabled(kind: &tray_icon::menu::MenuItemKind) -> bool {
    use tray_icon::menu::MenuItemKind;
    match kind {
        MenuItemKind::MenuItem(item) => item.is_enabled(),
        MenuItemKind::Check(item) => item.is_enabled(),
        _ => true,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn kind_checked(kind: &tray_icon::menu::MenuItemKind) -> Option<bool> {
    use tray_icon::menu::MenuItemKind;
    match kind {
        MenuItemKind::Check(item) => Some(item.is_checked()),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn apply(kind: &tray_icon::menu::MenuItemKind, state: &TrayState) {
    use tray_icon::menu::MenuItemKind;
    let Some(action) = kind_action(kind) else {
        return;
    };
    match kind {
        MenuItemKind::MenuItem(item) => item.set_enabled(enabled(&action, state)),
        MenuItemKind::Check(item) => {
            item.set_enabled(enabled(&action, state));
            if let Some(on) = checked(&action, state) {
                item.set_checked(on);
            }
        }
        _ => {}
    }
}

/// Call on the window's thread. `on_action` may run on any thread.
#[cfg(target_os = "linux")]
pub struct Tray {
    handle: ksni::blocking::Handle<LinuxTray>,
    last: TrayState,
}

#[cfg(target_os = "linux")]
struct LinuxTray {
    state: TrayState,
    on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
}

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        "livecapsule".into()
    }

    fn title(&self) -> String {
        "LiveCapsule".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![ksni::Icon {
            width: ICON_SIZE as i32,
            height: ICON_SIZE as i32,
            data: argb_network(&pill_rgba(false)),
        }]
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        self.build(&entries(&self.state))
    }
}

#[cfg(target_os = "linux")]
impl LinuxTray {
    fn build(&self, entries: &[Entry]) -> Vec<ksni::MenuItem<Self>> {
        entries.iter().map(|entry| self.item(entry)).collect()
    }

    fn item(&self, entry: &Entry) -> ksni::MenuItem<Self> {
        use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
        let (action, label) = match entry {
            Entry::Separator => return ksni::MenuItem::Separator,
            Entry::Text(text) => {
                return StandardItem {
                    label: dbus_text(text),
                    enabled: false,
                    ..Default::default()
                }
                .into()
            }
            Entry::Submenu(label, inside) => {
                return SubMenu {
                    label: dbus_text(label),
                    submenu: self.build(inside),
                    ..Default::default()
                }
                .into()
            }
            Entry::Item(action, label) => (action.clone(), dbus_text(label)),
        };
        let enabled = enabled(&action, &self.state);
        let check = checked(&action, &self.state);
        let on_action = Arc::clone(&self.on_action);
        let activate = Box::new(move |_: &mut Self| on_action(action.clone()));
        match check {
            Some(checked) => CheckmarkItem {
                label,
                enabled,
                checked,
                activate,
                ..Default::default()
            }
            .into(),
            None => StandardItem {
                label,
                enabled,
                activate,
                ..Default::default()
            }
            .into(),
        }
    }
}

#[cfg(target_os = "linux")]
impl Tray {
    /// Call on the window's thread. `on_action` may run on any thread.
    pub fn new(
        state: TrayState,
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) -> Result<Self, String> {
        use ksni::blocking::TrayMethods;
        let handle = LinuxTray {
            state: state.clone(),
            on_action,
        }
        .spawn()
        .map_err(|e| e.to_string())?;
        Ok(Self {
            handle,
            last: state,
        })
    }

    pub fn update(&mut self, state: TrayState) {
        if self.last == state {
            return;
        }
        self.last = state.clone();
        self.handle.update(move |tray| tray.state = state);
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub struct Tray {}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
impl Tray {
    pub fn new(
        _state: TrayState,
        _on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) -> Result<Self, String> {
        Err("no tray on this system".into())
    }

    pub fn update(&mut self, _state: TrayState) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Item(_, label) | Entry::Submenu(label, _) | Entry::Text(label) => {
                    label.as_str()
                }
                Entry::Separator => "---",
            })
            .collect()
    }

    /// Every item with its label, at any depth.
    fn rows(entries: &[Entry]) -> Vec<(&TrayAction, &str)> {
        entries
            .iter()
            .flat_map(|entry| match entry {
                Entry::Item(action, label) => vec![(action, label.as_str())],
                Entry::Submenu(_, inside) => rows(inside),
                Entry::Text(_) | Entry::Separator => Vec::new(),
            })
            .collect()
    }

    /// The inside of the submenu with this label.
    fn submenu_of<'a>(entries: &'a [Entry], label: &str) -> &'a [Entry] {
        entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Submenu(name, inside) if name == label => Some(inside.as_slice()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {label:?}"))
    }

    fn face(id: u64, name: &str, enabled: bool, stale: bool) -> FaceEntry {
        FaceEntry {
            id,
            name: name.into(),
            enabled,
            stale,
        }
    }

    fn camera(id: &str, name: &str) -> CameraEntry {
        CameraEntry {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn menu_order_and_capitalization_match_the_spec() {
        assert_eq!(
            labels(&entries(&TrayState::default())),
            [
                "Play or Pause",
                "Next Track",
                "Previous Track",
                "---",
                "Start Timer",
                "Start Focus",
                "Skip Round or Break",
                "Cancel Timer",
                "---",
                "Open Shelf",
                "Clear Shelf",
                "Mute Microphone",
                "Join Meeting",
                "---",
                "Show Island",
                "Show On",
                "Options",
                "Face Unlock",
                "---",
                VERSION,
                "Updates",
                "Quit LiveCapsule",
            ]
        );
        let link = labels(&options()).contains(&"Set Calendar Link\u{2026}");
        assert_eq!(link, cfg!(not(target_os = "macos")));
    }

    #[test]
    fn transport_items_follow_media_and_flags() {
        let none = TrayState::default();
        assert!(!enabled(&TrayAction::PlayPause, &none));
        assert!(!enabled(&TrayAction::Next, &none));

        let media = TrayState {
            has_media: true,
            can_next: false,
            can_previous: true,
            ..TrayState::default()
        };
        assert!(enabled(&TrayAction::PlayPause, &media));
        assert!(!enabled(&TrayAction::Next, &media));
        assert!(enabled(&TrayAction::Previous, &media));
        assert!(enabled(&TrayAction::Quit, &none));
    }

    #[test]
    fn toggles_show_their_state_as_checks() {
        let mut state = TrayState {
            open_at_login: true,
            ..TrayState::default()
        };
        state.settings.show_lens = false;
        state.settings.display = Display::Pointer;
        let shows = |action| checked(&action, &state);
        assert_eq!(shows(TrayAction::ToggleIsland), Some(true));
        assert_eq!(shows(TrayAction::ToggleLens), Some(false));
        assert_eq!(shows(TrayAction::ToggleOpenAtLogin), Some(true));
        assert_eq!(shows(TrayAction::ToggleHideWhenIdle), Some(false));
        assert_eq!(shows(TrayAction::ToggleHideInFullscreen), Some(true));
        assert_eq!(shows(TrayAction::ToggleOpenOnHover), Some(false));
        assert_eq!(shows(TrayAction::ShowOn(Display::Main)), Some(false));
        assert_eq!(shows(TrayAction::ShowOn(Display::Pointer)), Some(true));
        assert_eq!(shows(TrayAction::Quit), None);
        assert!(enabled(&TrayAction::ToggleHideWhenIdle, &state));
        state.settings.show_island = false;
        assert!(!enabled(&TrayAction::ToggleHideWhenIdle, &state));
        assert!(!enabled(&TrayAction::ShowOn(Display::Main), &state));
    }

    #[test]
    fn items_wait_for_something_to_act_on() {
        let mut state = TrayState::default();
        assert_eq!(checked(&TrayAction::ToggleMeetings, &state), Some(true));
        assert_eq!(checked(&TrayAction::ToggleUpdates, &state), Some(true));
        assert_eq!(checked(&TrayAction::ToggleDownloads, &state), Some(true));
        assert_eq!(checked(&TrayAction::ToggleMicrophone, &state), Some(false));
        state.settings.show_meetings = false;
        let waiting = [
            TrayAction::JoinMeeting,
            TrayAction::SetCalendarLink,
            TrayAction::Update,
            TrayAction::SkipPhase,
            TrayAction::ClearShelf,
            TrayAction::ToggleMicrophone,
        ];
        for action in &waiting {
            assert!(!enabled(action, &state), "{action:?}");
        }
        state.can_join = true;
        state.has_update = true;
        state.has_focus = true;
        state.has_files = true;
        state.microphone = Some(true);
        state.settings.show_meetings = true;
        for action in &waiting {
            assert!(enabled(action, &state), "{action:?}");
        }
        assert_eq!(checked(&TrayAction::ToggleMicrophone, &state), Some(true));
    }

    /// A menu with every kind of face item and names that need escaping.
    fn full_state() -> TrayState {
        let mut state = supported();
        state.face.faces = vec![
            face(1, "Ana", true, false),
            face(2, "Bo & \"_\" \u{1f3a5}", false, true),
        ];
        state.face.cameras = vec![
            camera("cam-1", "FaceTime HD"),
            camera("usb:&_/%", &"\u{dc}nicode \u{1f3a5} ".repeat(8)),
        ];
        state.face.camera = Some("gone/%&".into());
        state.face.places = PlacesState {
            on: true,
            network: Some("Caf\u{e9}_&".into()),
            networks: vec!["Home _ &".into()],
            locations: vec!["Desk\n\"x\"".into()],
            notice: true,
        };
        state.face.note = Some("Not at a Trusted Place".into());
        state.settings.face.enabled = true;
        state
    }

    #[test]
    fn updating_unasked_needs_the_check_for_updates() {
        let mut state = TrayState::default();
        let auto = TrayAction::ToggleAutoUpdate;
        assert_eq!(checked(&auto, &state), Some(false));
        assert!(enabled(&auto, &state));
        state.settings.update_automatically = true;
        state.settings.check_for_updates = false;
        assert_eq!(checked(&auto, &state), Some(true));
        assert!(!enabled(&auto, &state));
        let at = |wanted| {
            updates(&TrayState::default())
                .iter()
                .position(|e| matches!(e, Entry::Item(a, _) if *a == wanted))
        };
        assert_eq!(at(auto), at(TrayAction::ToggleUpdates).map(|i| i + 1));
    }

    #[test]
    fn the_updates_menu_says_where_things_stand() {
        let mut state = TrayState::default();
        let plain = [
            "Check for Updates Now",
            "Update Now",
            "---",
            "Check Automatically",
            "Update Automatically",
        ];
        assert_eq!(labels(&updates(&state)), plain);
        for (known, note, can_look) in [
            (Updates::Looking, "Checking\u{2026}", false),
            (Updates::Newest, "Up to Date", true),
            (Updates::Unreachable, "Couldn't Reach GitHub", true),
            (Updates::Installing, "Installing\u{2026}", false),
            (
                Updates::Found("1.6.0".into()),
                "Version 1.6.0 Is Available",
                true,
            ),
        ] {
            state.updates = known;
            let menu = updates(&state);
            assert_eq!(labels(&menu)[0], note);
            assert_eq!(labels(&menu)[1..], plain);
            assert_eq!(enabled(&TrayAction::CheckForUpdates, &state), can_look);
        }
        // Whoever has switched the automatic one off can still ask.
        state.settings.check_for_updates = false;
        assert!(enabled(&TrayAction::CheckForUpdates, &state));
    }

    #[test]
    fn every_action_has_a_distinct_id_that_maps_back() {
        let menu = actions(&entries(&full_state()));
        let ids: Vec<String> = menu.iter().map(id).collect();
        for (i, a) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(a), "duplicate id {a}");
        }
        for action in menu.iter().chain(&fixed_actions()) {
            assert_eq!(action_for_id(&id(action)), Some(action.clone()));
        }
        let fixed: Vec<String> = fixed_actions().iter().map(id).collect();
        for (i, a) in fixed.iter().enumerate() {
            assert!(!fixed[..i].contains(a), "duplicate id {a}");
        }
        assert_eq!(action_for_id("missing"), None);
    }

    #[test]
    fn names_make_safe_ids() {
        let menu = actions(&entries(&full_state()));
        for action in &menu {
            let id = id(action);
            assert!(
                id.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b)),
                "{id:?}"
            );
        }
        let odd = "a&_\"%\u{1f3a5}/ \n";
        assert_eq!(unhex(&hex(odd)).as_deref(), Some(odd));
        assert_eq!(
            action_for_id(&id(&TrayAction::Face(FaceAction::ForgetNetwork(
                odd.into()
            )))),
            Some(TrayAction::Face(FaceAction::ForgetNetwork(odd.into())))
        );
        for bad in ["zz", "0", "4A", "+1", "g0"] {
            assert_eq!(unhex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn titles_cut_long_names_without_splitting_characters() {
        let forty = "a".repeat(40);
        assert_eq!(title(&forty), forty);
        let long = format!("{}b", forty);
        assert_eq!(title(&long), format!("{forty}\u{2026}"));
        let accents = "\u{e9}".repeat(50);
        let cut = title(&accents);
        assert_eq!(cut.chars().count(), 41);
        assert!(cut.starts_with(&"\u{e9}".repeat(40)));
    }

    #[test]
    fn native_menus_escape_ampersands_and_dbus_escapes_underscores() {
        assert_eq!(native_text("Save & Quit"), "Save && Quit");
        assert_eq!(native_text("plain"), "plain");
        assert_eq!(dbus_text("a_b & c"), "a__b & c");
        assert_eq!(dbus_text("plain"), "plain");
    }

    #[test]
    fn face_menu_order_matches_the_spec() {
        let mut expected = vec![
            "Use Face Unlock",
            "Faces",
            "Camera",
            "Trusted Places",
            "---",
        ];
        if cfg!(not(target_os = "linux")) {
            expected.push("Set Password\u{2026}");
        }
        expected.extend(["Confirm It's You\u{2026}", "Set Up\u{2026}", "---"]);
        if cfg!(target_os = "macos") {
            expected.extend(["Use for sudo in Terminal", "---"]);
        }
        expected.extend([
            "Scan On",
            "Match",
            "Spoof Check",
            "Animation",
            "Scan For",
            "Distance",
            "---",
            "Try Once More",
            "Point to Try Again",
        ]);
        if cfg!(target_os = "macos") {
            expected.extend(["Edge Light", "Play Sound", "Haptics"]);
        } else {
            expected.push("Play Sound");
        }
        expected.extend(["Turn Off If Unused For", "---", "Reset Face Unlock\u{2026}"]);
        assert_eq!(labels(&face_entries(&TrayState::default())), expected);

        let menu = face_entries(&TrayState::default());
        let scan_on = labels(submenu_of(&menu, "Scan On"));
        assert_eq!(scan_on.len(), 2 + has_space_bar() as usize);
        assert_eq!(
            labels(submenu_of(&face_entries(&TrayState::default()), "Scan For")),
            ["3 Seconds", "5 Seconds", "8 Seconds", "10 Seconds"]
        );
        assert_eq!(
            labels(submenu_of(
                &face_entries(&TrayState::default()),
                "Turn Off If Unused For"
            )),
            ["7 Days", "14 Days", "30 Days", "Never"]
        );
        assert_eq!(
            labels(submenu_of(&face_entries(&TrayState::default()), "Distance")),
            ["Close", "Default", "Far", "Farther"]
        );
        if cfg!(target_os = "macos") {
            assert_eq!(labels(submenu_of(&menu, "Edge Light")).len(), 5);
        }
    }

    #[test]
    fn edge_light_darkness_is_only_on_macos() {
        let state = supported();
        let menu = face_entries(&state);
        let darkness = rows(&menu)
            .into_iter()
            .filter(|(action, _)| matches!(action, TrayAction::Face(FaceAction::Darkness(_))))
            .map(|(_, label)| label)
            .collect::<Vec<_>>();
        if cfg!(target_os = "macos") {
            assert_eq!(
                darkness,
                ["Only When Very Dark", "Default", "Also When Dim"]
            );
        } else {
            assert!(darkness.is_empty());
        }
    }

    #[test]
    fn what_is_missing_leads_the_face_menu_and_cannot_be_clicked() {
        let mut state = supported();
        state.face.note = Some("Not at a Trusted Place".into());
        let menu = face_entries(&state);
        assert_eq!(menu[0], Entry::Text("Not at a Trusted Place".into()));
        assert_eq!(labels(&menu)[1], "Use Face Unlock");
        state.face.note = None;
        assert_eq!(labels(&face_entries(&state))[0], "Use Face Unlock");
    }

    #[test]
    fn faces_list_each_face_with_its_actions() {
        let state = full_state();
        let menu = face_entries(&state);
        let faces = submenu_of(&menu, "Faces");
        assert_eq!(
            labels(faces),
            [
                "Ana",
                "Bo & \"_\" \u{1f3a5} (Learn Again)",
                "---",
                "Add a Face\u{2026}",
                "Remove All Faces\u{2026}",
            ]
        );
        let ana = submenu_of(faces, "Ana");
        assert_eq!(
            labels(ana),
            [
                "Use This Face",
                "---",
                "Rename\u{2026}",
                "Learn Again\u{2026}",
                "Remove\u{2026}"
            ]
        );
        let ana_use = TrayAction::Face(FaceAction::UseFace(1));
        assert_eq!(checked(&ana_use, &state), Some(true));
        assert!(enabled(&ana_use, &state));
        let stale_use = TrayAction::Face(FaceAction::UseFace(2));
        assert!(!enabled(&stale_use, &state));
        assert!(enabled(
            &TrayAction::Face(FaceAction::RemoveFace(2)),
            &state
        ));
        assert_eq!(
            rows(faces)
                .into_iter()
                .filter(|(action, _)| **action == stale_use)
                .count(),
            1
        );
        let mut none = state.clone();
        none.face.faces.clear();
        assert_eq!(
            labels(submenu_of(&face_entries(&none), "Faces")),
            ["Add a Face\u{2026}", "Remove All Faces\u{2026}"]
        );
        assert!(!enabled(
            &TrayAction::Face(FaceAction::RemoveAllFaces),
            &none
        ));
    }

    #[test]
    fn camera_menu_marks_the_chosen_camera() {
        let mut state = supported();
        state.settings.face.enabled = true;
        state.face.cameras = vec![camera("cam-1", "FaceTime HD")];
        let auto = TrayAction::Face(FaceAction::Camera(None));
        let hd = TrayAction::Face(FaceAction::Camera(Some("cam-1".into())));
        assert_eq!(checked(&auto, &state), Some(true));
        assert_eq!(checked(&hd, &state), Some(false));
        assert!(enabled(&hd, &state));

        state.face.camera = Some("cam-1".into());
        assert_eq!(checked(&auto, &state), Some(false));
        assert_eq!(checked(&hd, &state), Some(true));

        state.face.camera = Some("gone".into());
        let gone = TrayAction::Face(FaceAction::Camera(Some("gone".into())));
        let menu = camera_entries_for_test(&state);
        let shown = rows(&menu);
        assert!(shown
            .iter()
            .any(|(action, label)| **action == gone && *label == "Chosen Camera Not Connected"));
        assert_eq!(checked(&gone, &state), Some(true));
        assert!(!enabled(&gone, &state));
        assert_eq!(checked(&auto, &state), Some(false));
    }

    fn camera_entries_for_test(state: &TrayState) -> Vec<Entry> {
        submenu_of(&face_entries(state), "Camera").to_vec()
    }

    #[test]
    fn trusted_places_offer_new_places_and_forget_known_ones() {
        let mut state = supported();
        state.settings.face.enabled = true;
        state.face.places.on = true;
        state.face.places.network = Some("Home & Office".into());
        let place_labels = |state: &TrayState| {
            let menu = face_entries(state);
            labels(submenu_of(&menu, "Trusted Places"))
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<String>>()
        };
        let before = place_labels(&state);
        assert!(before.contains(&"Trust \u{201c}Home & Office\u{201d}".to_string()));
        assert!(before.contains(&"Trust This Location".to_string()));
        assert_eq!(
            before.contains(&"Say So on the Lock Screen".to_string()),
            cfg!(target_os = "macos")
        );
        assert!(!before.iter().any(|label| label.starts_with("Forget")));

        state.face.places.networks = vec!["Home & Office".into(), "Cafe".into()];
        state.face.places.locations = vec!["Desk".into()];
        let after = place_labels(&state);
        assert!(!after
            .iter()
            .any(|label| label.starts_with("Trust \u{201c}")));
        assert!(after.contains(&"Forget \u{201c}Home & Office\u{201d}".to_string()));
        assert!(after.contains(&"Forget \u{201c}Cafe\u{201d}".to_string()));
        assert!(after.contains(&"Forget \u{201c}Desk\u{201d}".to_string()));

        let forget = TrayAction::Face(FaceAction::ForgetLocation("Desk".into()));
        assert!(enabled(&forget, &state));
        state.settings.face.enabled = false;
        assert!(!enabled(&forget, &state));
        let only = TrayAction::Face(FaceAction::PlacesOnly);
        assert_eq!(checked(&only, &state), Some(true));
    }

    #[test]
    fn distance_and_darkness_show_their_settings() {
        let mut state = supported();
        state.settings.face.enabled = true;
        state.settings.face.distance = FaceDistance::Far;
        state.settings.face.darkness = FaceDarkness::Dim;
        let shows = |action| checked(&TrayAction::Face(action), &state);
        assert_eq!(shows(FaceAction::Distance(FaceDistance::Far)), Some(true));
        assert_eq!(
            shows(FaceAction::Distance(FaceDistance::Standard)),
            Some(false)
        );
        assert_eq!(shows(FaceAction::Darkness(FaceDarkness::Dim)), Some(true));
        assert_eq!(
            shows(FaceAction::Darkness(FaceDarkness::Standard)),
            Some(false)
        );
        state.settings.face.enabled = false;
        assert!(!enabled(
            &TrayAction::Face(FaceAction::Distance(FaceDistance::Close)),
            &state
        ));
    }

    #[test]
    fn notice_is_only_on_macos() {
        let state = full_state();
        let notice = TrayAction::Face(FaceAction::PlacesNotice);
        assert_eq!(
            actions(&entries(&state)).contains(&notice),
            cfg!(target_os = "macos")
        );
        assert_eq!(checked(&notice, &state), Some(true));
    }

    fn face_actions() -> Vec<TrayAction> {
        let mut actions: Vec<TrayAction> = fixed_actions()
            .into_iter()
            .filter(|action| matches!(action, TrayAction::Face(_)))
            .collect();
        actions.extend(
            [
                FaceAction::UseFace(1),
                FaceAction::LearnFace(1),
                FaceAction::RenameFace(1),
                FaceAction::RemoveFace(1),
                FaceAction::Camera(Some("Cam".into())),
                FaceAction::ForgetNetwork("Home".into()),
                FaceAction::ForgetLocation("Desk".into()),
            ]
            .map(TrayAction::Face),
        );
        actions
    }

    fn supported() -> TrayState {
        TrayState {
            face: FaceState {
                supported: true,
                faces: vec![face(1, "Ana", false, false)],
                ..FaceState::default()
            },
            ..TrayState::default()
        }
    }

    #[test]
    fn face_items_need_support_first() {
        let unsupported = TrayState::default();
        for action in face_actions() {
            assert!(!enabled(&action, &unsupported), "{action:?}");
        }
        let mut on = supported();
        on.settings.face.enabled = true;
        on.face.needs_setup = false;
        on.face.supported = false;
        for action in face_actions() {
            assert!(!enabled(&action, &on), "{action:?}");
        }
    }

    #[test]
    fn the_switch_only_needs_support() {
        let toggle = TrayAction::Face(FaceAction::Toggle);
        let mut state = supported();
        assert!(enabled(&toggle, &state));
        // Nobody knows the faces while the vault is closed, and switching it on
        // is how a first face gets learned.
        state.face.faces.clear();
        state.face.needs_setup = true;
        assert!(enabled(&toggle, &state));
        state.settings.face.enabled = true;
        assert!(enabled(&toggle, &state));
    }

    #[test]
    fn faces_that_cannot_be_read_can_only_be_removed() {
        let mut state = supported();
        state.face.faces.clear();
        let remove = TrayAction::Face(FaceAction::RemoveAllFaces);
        assert!(!enabled(&remove, &state));
        state.face.damaged = true;
        assert!(enabled(&remove, &state));
    }

    #[test]
    fn face_setup_and_faces_follow_their_state() {
        let mut state = supported();
        assert!(enabled(&TrayAction::Face(FaceAction::AddFace), &state));
        assert!(enabled(&TrayAction::Face(FaceAction::SetPassword), &state));
        assert!(enabled(
            &TrayAction::Face(FaceAction::RemoveAllFaces),
            &state
        ));
        assert!(!enabled(&TrayAction::Face(FaceAction::SetUp), &state));
        state.face.faces.clear();
        assert!(!enabled(
            &TrayAction::Face(FaceAction::RemoveAllFaces),
            &state
        ));
        state.face.needs_setup = true;
        assert!(enabled(&TrayAction::Face(FaceAction::SetUp), &state));
    }

    #[test]
    fn face_settings_wait_for_the_switch() {
        let state = supported();
        for action in face_actions() {
            let only_switch = matches!(
                action,
                TrayAction::Face(
                    FaceAction::Toggle
                        | FaceAction::AddFace
                        | FaceAction::RemoveAllFaces
                        | FaceAction::LearnFace(_)
                        | FaceAction::RenameFace(_)
                        | FaceAction::RemoveFace(_)
                        | FaceAction::Reset
                        | FaceAction::SetPassword
                        | FaceAction::SetUp
                )
            );
            if !only_switch {
                assert!(!enabled(&action, &state), "{action:?} while off");
            }
        }
        let mut on = supported();
        on.settings.face.enabled = true;
        assert!(enabled(
            &TrayAction::Face(FaceAction::Style(FaceStyle::Full)),
            &on
        ));
        assert!(enabled(&TrayAction::Face(FaceAction::IdleDays(0)), &on));
        assert!(enabled(&TrayAction::Face(FaceAction::UseFace(1)), &on));
    }

    #[test]
    fn vault_asks_only_while_it_is_closed() {
        let mut state = supported();
        state.settings.face.enabled = true;
        let unlock = TrayAction::Face(FaceAction::UnlockVault);
        assert!(enabled(&unlock, &state));
        state.face.vault_open = true;
        assert!(!enabled(&unlock, &state));
        state.face.vault_open = false;
        state.settings.face.enabled = false;
        assert!(!enabled(&unlock, &state));
    }

    #[test]
    fn last_scan_on_item_stays_checked() {
        let mut state = supported();
        state.settings.face.enabled = true;
        let wake = TrayAction::Face(FaceAction::OnWake);
        let lock = TrayAction::Face(FaceAction::OnLock);
        assert!(enabled(&wake, &state));
        assert!(enabled(&lock, &state));
        state.settings.face.on_lock = false;
        assert!(!enabled(&wake, &state));
        assert!(enabled(&lock, &state));
        state.settings.face.on_lock = true;
        assert!(enabled(&wake, &state));
    }

    #[test]
    fn face_items_show_their_settings() {
        let mut state = supported();
        let shows = |action| checked(&TrayAction::Face(action), &state);
        assert_eq!(shows(FaceAction::Toggle), Some(false));
        assert_eq!(shows(FaceAction::OnWake), Some(true));
        assert_eq!(shows(FaceAction::OnLock), Some(true));
        assert_eq!(shows(FaceAction::Matching(FaceMatch::Standard)), Some(true));
        assert_eq!(shows(FaceAction::Matching(FaceMatch::Strict)), Some(false));
        assert_eq!(shows(FaceAction::Liveness(FaceLiveness::Light)), Some(true));
        assert_eq!(shows(FaceAction::Style(FaceStyle::Minimal)), Some(true));
        assert_eq!(shows(FaceAction::Seconds(5)), Some(true));
        assert_eq!(shows(FaceAction::Seconds(3)), Some(false));
        assert_eq!(shows(FaceAction::RetryOnce), Some(false));
        assert_eq!(shows(FaceAction::RetryOnHover), Some(true));
        assert_eq!(shows(FaceAction::EdgeLight), Some(true));
        assert_eq!(shows(FaceAction::Sound), Some(false));
        assert_eq!(shows(FaceAction::Haptics), Some(true));
        assert_eq!(shows(FaceAction::IdleDays(30)), Some(true));
        assert_eq!(shows(FaceAction::IdleDays(0)), Some(false));
        assert_eq!(shows(FaceAction::AddFace), None);
        assert_eq!(shows(FaceAction::UnlockVault), None);

        state.settings.face.enabled = true;
        state.settings.face.matching = FaceMatch::Strict;
        let now = |action| checked(&TrayAction::Face(action), &state);
        assert_eq!(now(FaceAction::Toggle), Some(true));
        assert_eq!(now(FaceAction::Matching(FaceMatch::Strict)), Some(true));
        assert_eq!(now(FaceAction::Matching(FaceMatch::Standard)), Some(false));
    }

    #[test]
    fn face_ids_parse_back_exactly() {
        for bad in [
            "face-seconds-4",
            "face-seconds-03",
            "face-idle-7x",
            "face-idle-",
            "face-use-",
            "face-pick-",
            "face-pick-07",
            "face-pick-+7",
            "face-drop-",
            "camera-0",
            "camera-A1",
            "places-forget-network-zz",
            "Face-use",
        ] {
            assert_eq!(action_for_id(bad), None, "{bad:?} should not map");
        }
        assert_eq!(
            action_for_id("face-seconds-8"),
            Some(TrayAction::Face(FaceAction::Seconds(8)))
        );
        assert_eq!(
            action_for_id("face-idle-0"),
            Some(TrayAction::Face(FaceAction::IdleDays(0)))
        );
        assert_eq!(
            action_for_id("face-pick-12"),
            Some(TrayAction::Face(FaceAction::UseFace(12)))
        );
        assert_eq!(
            action_for_id("camera-auto"),
            Some(TrayAction::Face(FaceAction::Camera(None)))
        );
    }

    #[test]
    fn space_bar_is_listed_where_the_system_can_use_it() {
        let menu = face_entries(&TrayState::default());
        let scan_on = labels(submenu_of(&menu, "Scan On"));
        assert_eq!(scan_on.contains(&"Space Bar"), has_space_bar());
        assert_eq!(
            has_space_bar(),
            cfg!(target_os = "macos")
                || (cfg!(target_os = "linux")
                    && std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s == "x11"))
        );
    }

    #[test]
    fn cancel_timer_needs_a_running_timer() {
        let idle = TrayState::default();
        let running = TrayState {
            has_timer: true,
            ..TrayState::default()
        };
        assert!(!enabled(&TrayAction::CancelTimer, &idle));
        assert!(enabled(&TrayAction::CancelTimer, &running));
        assert!(enabled(&TrayAction::StartTimer(5), &idle));
    }

    #[test]
    fn icon_is_36_square_rgba() {
        let rgba = pill_rgba(true);
        assert_eq!(rgba.len(), ICON_SIZE * ICON_SIZE * 4);
        let centre = (ICON_SIZE / 2 * ICON_SIZE + ICON_SIZE / 2) * 4;
        assert_eq!(rgba[centre + 3], 255);
        // The margin is empty.
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn template_is_black_and_plain_icon_is_white_inside() {
        let template = pill_rgba(true);
        assert!(template
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0));

        let plain = pill_rgba(false);
        let centre = (ICON_SIZE / 2 * ICON_SIZE + ICON_SIZE / 2) * 4;
        assert_eq!(&plain[centre..centre + 3], &[255, 255, 255]);
        // A pixel on the pill's outline is dark rather than white.
        let outline = (ICON_SIZE / 2 * ICON_SIZE + 4) * 4;
        assert!(plain[outline] < 128);
    }

    #[test]
    fn argb_puts_alpha_first() {
        assert_eq!(argb_network(&[1, 2, 3, 4]), vec![4, 1, 2, 3]);
    }
}
