// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The menu-bar, tray, or status-notifier icon and its menu.
//!
//! The menu layout and the state rules live here as plain data so both
//! backends and the tests share them. The icon is drawn in code.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    /// Minutes.
    StartTimer(u32),
    CancelTimer,
    ToggleIsland,
    ToggleHideWhenIdle,
    ToggleLens,
    ToggleOpenAtLogin,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrayState {
    pub has_media: bool,
    pub playing: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub show_island: bool,
    pub hide_when_idle: bool,
    pub show_lens: bool,
    pub open_at_login: bool,
    pub has_timer: bool,
}

/// Timer lengths in minutes with their menu labels. Both backends build the
/// Start Timer submenu from this list, so they cannot drift apart.
const TIMER_DURATIONS: &[(u32, &str)] = &[
    (1, "1 Minute"),
    (3, "3 Minutes"),
    (5, "5 Minutes"),
    (10, "10 Minutes"),
    (15, "15 Minutes"),
    (25, "25 Minutes"),
    (45, "45 Minutes"),
    (60, "1 Hour"),
];

/// One line of the menu, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Item(TrayAction, &'static str),
    /// The Start Timer submenu, built from `TIMER_DURATIONS`.
    TimerSubmenu,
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
    Entry::TimerSubmenu,
    Entry::Item(TrayAction::CancelTimer, "Cancel Timer"),
    Entry::Separator,
    Entry::Item(TrayAction::ToggleIsland, "Show Island"),
    Entry::Item(TrayAction::ToggleHideWhenIdle, "Hide When Idle"),
    Entry::Item(TrayAction::ToggleLens, "Show Camera Lens"),
    Entry::Item(TrayAction::ToggleOpenAtLogin, "Open at Login"),
    Entry::Separator,
    Entry::Version,
    Entry::Item(TrayAction::Quit, "Quit LiveCapsule"),
];

/// Icon edge in physical pixels. The menu bar and status area scale it.
const ICON_SIZE: usize = 36;

#[cfg(any(target_os = "macos", windows, test))]
fn id(action: TrayAction) -> String {
    match action {
        TrayAction::PlayPause => "play_pause".into(),
        TrayAction::Next => "next".into(),
        TrayAction::Previous => "previous".into(),
        TrayAction::StartTimer(minutes) => format!("timer-{minutes}"),
        TrayAction::CancelTimer => "cancel-timer".into(),
        TrayAction::ToggleIsland => "island".into(),
        TrayAction::ToggleHideWhenIdle => "hide_when_idle".into(),
        TrayAction::ToggleLens => "lens".into(),
        TrayAction::ToggleOpenAtLogin => "open_at_login".into(),
        TrayAction::Quit => "quit".into(),
    }
}

/// Exact match only, so a malformed id such as "timer-05" or "timer-7"
/// (not a listed duration) maps to `None`.
#[cfg(any(target_os = "macos", windows, test))]
fn action_for_id(id: &str) -> Option<TrayAction> {
    [
        TrayAction::PlayPause,
        TrayAction::Next,
        TrayAction::Previous,
        TrayAction::CancelTimer,
        TrayAction::ToggleIsland,
        TrayAction::ToggleHideWhenIdle,
        TrayAction::ToggleLens,
        TrayAction::ToggleOpenAtLogin,
        TrayAction::Quit,
    ]
    .into_iter()
    .chain(
        TIMER_DURATIONS
            .iter()
            .map(|&(minutes, _)| TrayAction::StartTimer(minutes)),
    )
    .find(|action| self::id(*action) == id)
}

/// Transport items need a session, and Next and Previous need their flags.
/// Cancel Timer needs a running timer; the other timer item is always on.
/// Hide When Idle means nothing while the island is off altogether.
fn enabled(action: TrayAction, state: &TrayState) -> bool {
    match action {
        TrayAction::PlayPause => state.has_media,
        TrayAction::Next => state.has_media && state.can_next,
        TrayAction::Previous => state.has_media && state.can_previous,
        TrayAction::CancelTimer => state.has_timer,
        TrayAction::ToggleHideWhenIdle => state.show_island,
        TrayAction::StartTimer(_)
        | TrayAction::ToggleIsland
        | TrayAction::ToggleLens
        | TrayAction::ToggleOpenAtLogin
        | TrayAction::Quit => true,
    }
}

/// The check mark of a toggle, or `None` for an ordinary item.
fn checked(action: TrayAction, state: &TrayState) -> Option<bool> {
    match action {
        TrayAction::ToggleIsland => Some(state.show_island),
        TrayAction::ToggleHideWhenIdle => Some(state.hide_when_idle),
        TrayAction::ToggleLens => Some(state.show_lens),
        TrayAction::ToggleOpenAtLogin => Some(state.open_at_login),
        TrayAction::PlayPause
        | TrayAction::Next
        | TrayAction::Previous
        | TrayAction::StartTimer(_)
        | TrayAction::CancelTimer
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
        for kind in self.menu.items() {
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

#[cfg(any(target_os = "macos", windows))]
fn build_menu(state: &TrayState) -> Result<tray_icon::menu::Menu, String> {
    use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};

    let menu = Menu::new();
    for entry in ENTRIES {
        let item: Box<dyn IsMenuItem> = match *entry {
            Entry::Separator => Box::new(PredefinedMenuItem::separator()),
            Entry::Version => Box::new(MenuItem::new(VERSION, false, None)),
            Entry::TimerSubmenu => {
                let submenu = Submenu::new("Start Timer", true);
                for &(minutes, label) in TIMER_DURATIONS {
                    let action = TrayAction::StartTimer(minutes);
                    submenu
                        .append(&MenuItem::with_id(id(action), label, true, None))
                        .map_err(|e| e.to_string())?;
                }
                Box::new(submenu)
            }
            Entry::Item(action, label) => match checked(action, state) {
                Some(on) => Box::new(CheckMenuItem::with_id(
                    id(action),
                    label,
                    enabled(action, state),
                    on,
                    None,
                )),
                None => Box::new(MenuItem::with_id(
                    id(action),
                    label,
                    enabled(action, state),
                    None,
                )),
            },
        };
        menu.append(item.as_ref()).map_err(|e| e.to_string())?;
    }
    Ok(menu)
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
        use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
        ENTRIES
            .iter()
            .map(|entry| match *entry {
                Entry::Separator => ksni::MenuItem::Separator,
                Entry::Version => StandardItem {
                    label: VERSION.into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                Entry::TimerSubmenu => {
                    let timers = TIMER_DURATIONS
                        .iter()
                        .map(|&(minutes, label)| {
                            let on_action = Arc::clone(&self.on_action);
                            let activate = Box::new(move |_: &mut Self| {
                                on_action(TrayAction::StartTimer(minutes))
                            });
                            StandardItem {
                                label: label.into(),
                                activate,
                                ..Default::default()
                            }
                            .into()
                        })
                        .collect();
                    SubMenu {
                        label: "Start Timer".into(),
                        submenu: timers,
                        ..Default::default()
                    }
                    .into()
                }
                Entry::Item(action, label) => {
                    let on_action = Arc::clone(&self.on_action);
                    let activate = Box::new(move |_: &mut Self| on_action(action));
                    match checked(action, &self.state) {
                        Some(checked) => CheckmarkItem {
                            label: label.into(),
                            enabled: enabled(action, &self.state),
                            checked,
                            activate,
                            ..Default::default()
                        }
                        .into(),
                        None => StandardItem {
                            label: label.into(),
                            enabled: enabled(action, &self.state),
                            activate,
                            ..Default::default()
                        }
                        .into(),
                    }
                }
            })
            .collect()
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

    fn labels() -> Vec<&'static str> {
        ENTRIES
            .iter()
            .map(|entry| match entry {
                Entry::Item(_, label) => *label,
                Entry::TimerSubmenu => "Start Timer",
                Entry::Version => VERSION,
                Entry::Separator => "---",
            })
            .collect()
    }

    #[test]
    fn menu_order_and_capitalization_match_the_spec() {
        assert_eq!(
            labels(),
            [
                "Play or Pause",
                "Next Track",
                "Previous Track",
                "---",
                "Start Timer",
                "Cancel Timer",
                "---",
                "Show Island",
                "Hide When Idle",
                "Show Camera Lens",
                "Open at Login",
                "---",
                concat!("LiveCapsule ", env!("CARGO_PKG_VERSION")),
                "Quit LiveCapsule",
            ]
        );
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
        let state = TrayState {
            show_island: true,
            show_lens: false,
            open_at_login: true,
            ..TrayState::default()
        };
        assert_eq!(checked(TrayAction::ToggleIsland, &state), Some(true));
        assert_eq!(checked(TrayAction::ToggleLens, &state), Some(false));
        assert_eq!(checked(TrayAction::ToggleOpenAtLogin, &state), Some(true));
        assert_eq!(checked(TrayAction::Quit, &state), None);
        assert_eq!(checked(TrayAction::ToggleHideWhenIdle, &state), Some(false));
        assert!(enabled(TrayAction::ToggleHideWhenIdle, &state));
        let off = TrayState::default();
        assert!(!enabled(TrayAction::ToggleHideWhenIdle, &off));
    }

    #[test]
    fn every_action_has_a_distinct_id_that_maps_back() {
        let mut actions = Vec::new();
        for entry in ENTRIES {
            if let Entry::Item(action, _) = entry {
                actions.push(*action);
            }
        }
        actions.extend(
            TIMER_DURATIONS
                .iter()
                .map(|&(minutes, _)| TrayAction::StartTimer(minutes)),
        );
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
    fn every_duration_round_trips_through_its_id() {
        for &(minutes, _) in TIMER_DURATIONS {
            let action = TrayAction::StartTimer(minutes);
            assert_eq!(action_for_id(&id(action)), Some(action));
        }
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
