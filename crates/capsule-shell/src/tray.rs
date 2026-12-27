// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The menu-bar, tray, or status-notifier icon and its menu.
//!
//! The menu layout and the state rules live here as plain data so both
//! backends and the tests share them. The icon is drawn in code.

use capsule_core::{Display, Settings};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    ToggleSongTitles,
    ToggleLens,
    ToggleDownloads,
    ToggleMeetings,
    /// Not on macOS, which has its own calendar to ask.
    SetCalendarLink,
    ToggleUpdates,
    ToggleAutoUpdate,
    /// To the newer version.
    Update,
    ToggleOpenAtLogin,
    Quit,
}

/// Rounds of work, named after their length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Short,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
}

/// One line of a menu, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Item(TrayAction, &'static str),
    Submenu(&'static str, &'static [Entry]),
    /// The app's name and version, which cannot be clicked.
    Version,
    Separator,
}

const VERSION: &str = concat!("LiveCapsule ", env!("CARGO_PKG_VERSION"));

const ENTRIES: &[Entry] = &[
    Entry::Item(TrayAction::PlayPause, "Play or Pause"),
    Entry::Item(TrayAction::Next, "Next Track"),
    Entry::Item(TrayAction::Previous, "Previous Track"),
    Entry::Separator,
    Entry::Submenu("Start Timer", TIMERS),
    Entry::Submenu("Start Focus", FOCUS),
    Entry::Item(TrayAction::SkipPhase, "Skip Round or Break"),
    Entry::Item(TrayAction::CancelTimer, "Cancel Timer"),
    Entry::Separator,
    Entry::Item(TrayAction::OpenShelf, "Open Shelf"),
    Entry::Item(TrayAction::ClearShelf, "Clear Shelf"),
    Entry::Item(TrayAction::ToggleMicrophone, "Mute Microphone"),
    Entry::Item(TrayAction::JoinMeeting, "Join Meeting"),
    Entry::Separator,
    Entry::Item(TrayAction::ToggleIsland, "Show Island"),
    Entry::Submenu("Show On", DISPLAYS),
    Entry::Submenu("Options", OPTIONS),
    Entry::Separator,
    Entry::Version,
    Entry::Item(TrayAction::Update, "Update Now"),
    Entry::Item(TrayAction::Quit, "Quit LiveCapsule"),
];

const TIMERS: &[Entry] = &[
    Entry::Item(TrayAction::StartTimer(1), "1 Minute"),
    Entry::Item(TrayAction::StartTimer(3), "3 Minutes"),
    Entry::Item(TrayAction::StartTimer(5), "5 Minutes"),
    Entry::Item(TrayAction::StartTimer(10), "10 Minutes"),
    Entry::Item(TrayAction::StartTimer(15), "15 Minutes"),
    Entry::Item(TrayAction::StartTimer(25), "25 Minutes"),
    Entry::Item(TrayAction::StartTimer(45), "45 Minutes"),
    Entry::Item(TrayAction::StartTimer(60), "1 Hour"),
];

const FOCUS: &[Entry] = &[
    Entry::Item(TrayAction::StartFocus(Focus::Short), "4 \u{d7} 25 Minutes"),
    Entry::Item(TrayAction::StartFocus(Focus::Long), "2 \u{d7} 50 Minutes"),
];

const DISPLAYS: &[Entry] = &[
    Entry::Item(TrayAction::ShowOn(Display::Main), "Main Display"),
    Entry::Item(TrayAction::ShowOn(Display::Pointer), "Display with Pointer"),
];

const OPTIONS: &[Entry] = &[
    Entry::Item(TrayAction::ToggleHideWhenIdle, "Hide When Idle"),
    Entry::Item(TrayAction::ToggleHideInFullscreen, "Hide in Fullscreen"),
    Entry::Item(TrayAction::ToggleSongTitles, "Show Song Titles"),
    Entry::Item(TrayAction::ToggleLens, "Show Camera Lens"),
    Entry::Separator,
    Entry::Item(TrayAction::ToggleDownloads, "Show Downloads"),
    Entry::Item(TrayAction::ToggleMeetings, "Show Meetings"),
    #[cfg(not(target_os = "macos"))]
    Entry::Item(TrayAction::SetCalendarLink, "Set Calendar Link\u{2026}"),
    Entry::Separator,
    Entry::Item(TrayAction::ToggleUpdates, "Check for Updates"),
    Entry::Item(TrayAction::ToggleAutoUpdate, "Update Automatically"),
    Entry::Item(TrayAction::ToggleOpenAtLogin, "Open at Login"),
];

/// Every item of a menu and its submenus.
#[cfg(any(target_os = "macos", windows, test))]
fn actions(entries: &'static [Entry]) -> Vec<TrayAction> {
    entries
        .iter()
        .flat_map(|entry| match entry {
            Entry::Item(action, _) => vec![*action],
            Entry::Submenu(_, inside) => actions(inside),
            Entry::Version | Entry::Separator => Vec::new(),
        })
        .collect()
}

/// Icon edge in physical pixels. The menu bar and status area scale it.
const ICON_SIZE: usize = 36;

#[cfg(any(target_os = "macos", windows, test))]
fn id(action: TrayAction) -> String {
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
        TrayAction::ToggleSongTitles => "song_titles".into(),
        TrayAction::ToggleLens => "lens".into(),
        TrayAction::ToggleDownloads => "downloads".into(),
        TrayAction::ToggleMeetings => "meetings".into(),
        TrayAction::SetCalendarLink => "calendar_link".into(),
        TrayAction::ToggleUpdates => "updates".into(),
        TrayAction::ToggleAutoUpdate => "auto_update".into(),
        TrayAction::Update => "update".into(),
        TrayAction::ToggleOpenAtLogin => "open_at_login".into(),
        TrayAction::Quit => "quit".into(),
    }
}

/// Exact match only, so a malformed id such as "timer-05" or "timer-7"
/// (not a listed duration) maps to `None`.
#[cfg(any(target_os = "macos", windows, test))]
fn action_for_id(id: &str) -> Option<TrayAction> {
    actions(ENTRIES)
        .into_iter()
        .find(|action| self::id(*action) == id)
}

/// Transport items need a session, and Next and Previous need their flags.
/// What shapes the island means nothing while it is off altogether.
fn enabled(action: TrayAction, state: &TrayState) -> bool {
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
        TrayAction::ToggleAutoUpdate => state.settings.check_for_updates,
        TrayAction::OpenShelf
        | TrayAction::ShowOn(_)
        | TrayAction::ToggleHideWhenIdle
        | TrayAction::ToggleHideInFullscreen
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

/// The check mark of a toggle, or `None` for an ordinary item.
fn checked(action: TrayAction, state: &TrayState) -> Option<bool> {
    let settings = &state.settings;
    match action {
        TrayAction::ToggleIsland => Some(settings.show_island),
        TrayAction::ShowOn(display) => Some(settings.display == display),
        TrayAction::ToggleHideWhenIdle => Some(settings.hide_when_idle),
        TrayAction::ToggleHideInFullscreen => Some(settings.hide_in_fullscreen),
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
    pub fn update(&mut self, state: TrayState) {
        if self.last == Some(state) && self.in_sync(&state) {
            return;
        }
        for kind in items(self.menu.items()) {
            apply(&kind, &state);
        }
        self.last = Some(state);
    }

    fn in_sync(&self, state: &TrayState) -> bool {
        self.menu.items().iter().all(|kind| {
            let Some(action) = kind_action(kind) else {
                return true;
            };
            let enabled_now = kind_enabled(kind);
            let checked_now = kind_checked(kind);
            enabled_now == enabled(action, state) && checked_now == checked(action, state)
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
    for entry in ENTRIES {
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
    Ok(match *entry {
        Entry::Separator => Box::new(PredefinedMenuItem::separator()),
        Entry::Version => Box::new(MenuItem::new(VERSION, false, None)),
        Entry::Submenu(label, inside) => {
            let submenu = Submenu::new(label, true);
            for entry in inside {
                let item = build_item(entry, state)?;
                submenu.append(item.as_ref()).map_err(|e| e.to_string())?;
            }
            Box::new(submenu)
        }
        Entry::Item(action, label) => {
            let enabled = enabled(action, state);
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
        MenuItemKind::MenuItem(item) => item.set_enabled(enabled(action, state)),
        MenuItemKind::Check(item) => {
            item.set_enabled(enabled(action, state));
            if let Some(on) = checked(action, state) {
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
        self.build(ENTRIES)
    }
}

#[cfg(target_os = "linux")]
impl LinuxTray {
    fn build(&self, entries: &[Entry]) -> Vec<ksni::MenuItem<Self>> {
        entries.iter().map(|entry| self.item(entry)).collect()
    }

    fn item(&self, entry: &Entry) -> ksni::MenuItem<Self> {
        use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
        let (action, label) = match *entry {
            Entry::Separator => return ksni::MenuItem::Separator,
            Entry::Version => {
                return StandardItem {
                    label: VERSION.into(),
                    enabled: false,
                    ..Default::default()
                }
                .into()
            }
            Entry::Submenu(label, inside) => {
                return SubMenu {
                    label: label.into(),
                    submenu: self.build(inside),
                    ..Default::default()
                }
                .into()
            }
            Entry::Item(action, label) => (action, label),
        };
        let on_action = Arc::clone(&self.on_action);
        let activate = Box::new(move |_: &mut Self| on_action(action));
        let enabled = enabled(action, &self.state);
        match checked(action, &self.state) {
            Some(checked) => CheckmarkItem {
                label: label.into(),
                enabled,
                checked,
                activate,
                ..Default::default()
            }
            .into(),
            None => StandardItem {
                label: label.into(),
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
        let handle = LinuxTray { state, on_action }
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
        self.last = state;
        self.handle.update(|tray| tray.state = state);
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

    fn labels(entries: &[Entry]) -> Vec<&'static str> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Item(_, label) | Entry::Submenu(label, _) => *label,
                Entry::Version => VERSION,
                Entry::Separator => "---",
            })
            .collect()
    }

    #[test]
    fn menu_order_and_capitalization_match_the_spec() {
        assert_eq!(
            labels(ENTRIES),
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
                "---",
                concat!("LiveCapsule ", env!("CARGO_PKG_VERSION")),
                "Update Now",
                "Quit LiveCapsule",
            ]
        );
        let link = labels(OPTIONS).contains(&"Set Calendar Link\u{2026}");
        assert_eq!(link, cfg!(not(target_os = "macos")));
    }

    #[test]
    fn transport_items_follow_media_and_flags() {
        let none = TrayState::default();
        assert!(!enabled(TrayAction::PlayPause, &none));
        assert!(!enabled(TrayAction::Next, &none));

        let media = TrayState {
            has_media: true,
            can_next: false,
            can_previous: true,
            ..TrayState::default()
        };
        assert!(enabled(TrayAction::PlayPause, &media));
        assert!(!enabled(TrayAction::Next, &media));
        assert!(enabled(TrayAction::Previous, &media));
        assert!(enabled(TrayAction::Quit, &none));
    }

    #[test]
    fn toggles_show_their_state_as_checks() {
        let mut state = TrayState {
            open_at_login: true,
            ..TrayState::default()
        };
        state.settings.show_lens = false;
        state.settings.display = Display::Pointer;
        let shows = |action| checked(action, &state);
        assert_eq!(shows(TrayAction::ToggleIsland), Some(true));
        assert_eq!(shows(TrayAction::ToggleLens), Some(false));
        assert_eq!(shows(TrayAction::ToggleOpenAtLogin), Some(true));
        assert_eq!(shows(TrayAction::ToggleHideWhenIdle), Some(false));
        assert_eq!(shows(TrayAction::ToggleHideInFullscreen), Some(true));
        assert_eq!(shows(TrayAction::ShowOn(Display::Main)), Some(false));
        assert_eq!(shows(TrayAction::ShowOn(Display::Pointer)), Some(true));
        assert_eq!(shows(TrayAction::Quit), None);
        assert!(enabled(TrayAction::ToggleHideWhenIdle, &state));
        state.settings.show_island = false;
        assert!(!enabled(TrayAction::ToggleHideWhenIdle, &state));
        assert!(!enabled(TrayAction::ShowOn(Display::Main), &state));
    }

    #[test]
    fn items_wait_for_something_to_act_on() {
        let mut state = TrayState::default();
        assert_eq!(checked(TrayAction::ToggleMeetings, &state), Some(true));
        assert_eq!(checked(TrayAction::ToggleUpdates, &state), Some(true));
        assert_eq!(checked(TrayAction::ToggleDownloads, &state), Some(true));
        assert_eq!(checked(TrayAction::ToggleMicrophone, &state), Some(false));
        state.settings.show_meetings = false;
        let waiting = [
            TrayAction::JoinMeeting,
            TrayAction::SetCalendarLink,
            TrayAction::Update,
            TrayAction::SkipPhase,
            TrayAction::ClearShelf,
            TrayAction::ToggleMicrophone,
        ];
        for action in waiting {
            assert!(!enabled(action, &state), "{action:?}");
        }
        state.can_join = true;
        state.has_update = true;
        state.has_focus = true;
        state.has_files = true;
        state.microphone = Some(true);
        state.settings.show_meetings = true;
        for action in waiting {
            assert!(enabled(action, &state), "{action:?}");
        }
        assert_eq!(checked(TrayAction::ToggleMicrophone, &state), Some(true));
    }

    #[test]
    fn updating_unasked_needs_the_check_for_updates() {
        let mut state = TrayState::default();
        let auto = TrayAction::ToggleAutoUpdate;
        assert_eq!(checked(auto, &state), Some(false));
        assert!(enabled(auto, &state));
        state.settings.update_automatically = true;
        state.settings.check_for_updates = false;
        assert_eq!(checked(auto, &state), Some(true));
        assert!(!enabled(auto, &state));
        let at = |wanted| {
            OPTIONS
                .iter()
                .position(|e| matches!(e, Entry::Item(a, _) if *a == wanted))
        };
        assert_eq!(at(auto), at(TrayAction::ToggleUpdates).map(|i| i + 1));
    }

    #[test]
    fn every_action_has_a_distinct_id_that_maps_back() {
        let actions = actions(ENTRIES);
        let ids: Vec<String> = actions.iter().map(|action| id(*action)).collect();
        for (i, a) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(a), "duplicate id {a}");
        }
        for action in &actions {
            assert_eq!(action_for_id(&id(*action)), Some(*action));
        }
        assert_eq!(action_for_id("missing"), None);
    }

    #[test]
    fn malformed_timer_ids_are_rejected() {
        for bad in [
            "",
            "timer",
            "timer-",
            "timer-0",
            "timer-2",
            "timer-7",
            "timer-05",
            "timer--5",
            "timer-+5",
            "timer-5 ",
            "timer-5x",
            "timer-99999999999999999999",
            "Timer-5",
            "cancel-timer-",
            "cancel_timer",
        ] {
            assert_eq!(action_for_id(bad), None, "{bad:?} should not map");
        }
    }

    #[test]
    fn cancel_timer_needs_a_running_timer() {
        let idle = TrayState::default();
        let running = TrayState {
            has_timer: true,
            ..TrayState::default()
        };
        assert!(!enabled(TrayAction::CancelTimer, &idle));
        assert!(enabled(TrayAction::CancelTimer, &running));
        assert!(enabled(TrayAction::StartTimer(5), &idle));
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
