// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A warm light around the edges of the screen, so that the camera sees a face
//! in the dark. Brighter than white where the display can do that.

use super::{lock_screen, with_host, Host};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSColor, NSPanel,
    NSScreen, NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    kCGColorSpaceExtendedLinearSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace,
    CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGImageComponentInfo,
    CGShieldingWindowLevel,
};
use objc2_foundation::NSRect;
use objc2_quartz_core::{kCAGravityResize, CALayer};
use std::ptr::NonNull;

const FADE: f64 = 0.35;
/// Points from the edge that are fully lit, and those over which it fades.
const SOLID: f64 = 25.0;
const FALLOFF: f64 = 100.0;
/// In linear light, about 4500 K. Plain white looks harsh in a dark room.
const WARM: [f32; 3] = [1.0, 0.8, 0.6];
/// Times the brightness of white. More hurts the eyes up close.
const BRIGHTEST: f64 = 4.0;
/// Points for each pixel: it is a smooth gradient, so few are enough.
const COARSE: f64 = 4.0;

pub struct EdgeLight {
    panel: Retained<NSPanel>,
    layer: Retained<CALayer>,
    lit: bool,
    on_lock_screen: bool,
    /// The size and brightness the layer's picture was made for.
    drawn: Option<(f64, f64, f64)>,
}

impl EdgeLight {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::ZERO,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: the window is owned by `Retained`, so closing must not release it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setIgnoresMouseEvents(true);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        // Right below the island on the lock screen.
        panel.setLevel(CGShieldingWindowLevel() as isize);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let view = NSView::new(mtm);
        let layer = CALayer::new();
        // SAFETY: a system gravity constant.
        layer.setContentsGravity(unsafe { kCAGravityResize });
        // A layer of our own reaches full brightness at once; one that AppKit
        // makes takes seconds.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        panel.setContentView(Some(&view));
        Self {
            panel,
            layer,
            lit: false,
            on_lock_screen: false,
            drawn: None,
        }
    }

    pub fn light(&mut self, screen: &NSScreen) {
        if self.lit {
            return;
        }
        self.lit = true;
        self.panel.setFrame_display(screen.frame(), false);
        self.draw(screen);
        if !self.panel.isVisible() {
            self.panel.setAlphaValue(0.0);
        }
        self.panel.orderFrontRegardless();
        if !self.on_lock_screen && lock_screen::screen_locked() {
            if let Some(space) = lock_screen::Space::get() {
                space.add(self.panel.windowNumber());
                self.on_lock_screen = true;
            }
        }
        self.fade(1.0, None);
    }

    pub fn dim(&mut self) {
        if !self.lit {
            return;
        }
        self.lit = false;
        self.fade(
            0.0,
            Some(&RcBlock::new(|| with_host(Host::edge_light_faded))),
        );
    }

    /// Takes the window away, unless it was lit again meanwhile.
    pub fn faded(&mut self) {
        if self.lit {
            return;
        }
        if std::mem::take(&mut self.on_lock_screen) {
            if let Some(space) = lock_screen::Space::get() {
                space.remove(self.panel.windowNumber());
            }
        }
        self.panel.orderOut(None);
    }

    fn fade(&self, alpha: f64, done: Option<&RcBlock<dyn Fn()>>) {
        let panel = self.panel.clone();
        let changes = RcBlock::new(move |context: NonNull<NSAnimationContext>| {
            // SAFETY: AppKit passes the current context, which lives through
            // the call.
            unsafe { context.as_ref() }.setDuration(FADE);
            panel.animator().setAlphaValue(alpha);
        });
        NSAnimationContext::runAnimationGroup_completionHandler(&changes, done.map(|b| &**b));
    }

    fn draw(&mut self, screen: &NSScreen) {
        let size = screen.frame().size;
        let bright = sel!(setWantsExtendedDynamicRangeContent:);
        let headroom = if self.layer.respondsToSelector(bright) {
            screen
                .maximumPotentialExtendedDynamicRangeColorComponentValue()
                .clamp(1.0, BRIGHTEST)
        } else {
            1.0
        };
        let key = (size.width, size.height, headroom);
        if self.drawn == Some(key) {
            return;
        }
        let Some(image) = image(size.width, size.height, headroom) else {
            log::warn!("could not draw the edge light");
            return;
        };
        // SAFETY: CGImage is a documented type for layer contents.
        unsafe {
            self.layer
                .setContents(Some(AsRef::<AnyObject>::as_ref(&*image)))
        };
        if headroom > 1.0 {
            // Its successor is missing before macOS 26.
            #[allow(deprecated)]
            self.layer.setWantsExtendedDynamicRangeContent(true);
        }
        self.drawn = Some(key);
    }
}

fn image(width: f64, height: f64, brightness: f64) -> Option<CFRetained<CGImage>> {
    let (columns, rows, pixels) = glow(width, height, brightness);
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&bytes)))?;
    // SAFETY: a system color space name.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceExtendedLinearSRGB }))?;
    let info = CGBitmapInfo(
        CGImageAlphaInfo::PremultipliedLast.0
            | CGImageComponentInfo::Float.0
            | CGImageByteOrderInfo::Order32Little.0,
    );
    // SAFETY: the provider holds `rows` rows of `columns` pixels, each of four
    // 32-bit floats.
    unsafe {
        CGImage::new(
            columns,
            rows,
            32,
            128,
            columns * 16,
            Some(&space),
            info,
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

/// Premultiplied RGBA in linear light for a screen of this size in points.
fn glow(width: f64, height: f64, brightness: f64) -> (usize, usize, Vec<f32>) {
    let count = |points: f64| ((points / COARSE).ceil() as usize).max(2);
    let (columns, rows) = (count(width), count(height));
    // 1 at the edge, easing to 0 further in.
    let lit = |at: usize, points: f64| {
        let position = (at as f64 + 0.5) * COARSE;
        let distance = position.min(points - position);
        let t = ((distance - SOLID) / FALLOFF).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    };
    let across: Vec<f64> = (0..columns).map(|x| lit(x, width)).collect();
    let mut pixels = Vec::with_capacity(columns * rows * 4);
    for y in 0..rows {
        let down = lit(y, height);
        for x in &across {
            // Both edges together, so that the corners come out round.
            let alpha = (1.0 - (1.0 - x) * (1.0 - down)) as f32;
            pixels.extend(WARM.map(|channel| channel * brightness as f32 * alpha));
            pixels.push(alpha);
        }
    }
    (columns, rows, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glows_at_the_edges_and_not_in_the_middle() {
        let (columns, rows, pixels) = glow(1440.0, 900.0, 4.0);
        assert_eq!((columns, rows), (360, 225));
        assert_eq!(pixels.len(), columns * rows * 4);
        let at = |x: usize, y: usize| &pixels[(y * columns + x) * 4..][..4];
        for (x, y) in [
            (0, 0),
            (columns / 2, 0),
            (0, rows / 2),
            (columns - 1, rows - 1),
        ] {
            let pixel = at(x, y);
            assert!((pixel[3] - 1.0).abs() < 1e-4 && (pixel[0] - 4.0).abs() < 1e-3);
            assert!(pixel[0] > pixel[1] && pixel[1] > pixel[2], "warm");
        }
        assert_eq!(at(columns / 2, rows / 2), [0.0; 4]);
        // Darker with every step inward.
        let row: Vec<f32> = (0..columns / 2).map(|x| at(x, rows / 2)[3]).collect();
        assert!(row.windows(2).all(|pair| pair[0] >= pair[1]));
        assert!(image(1440.0, 900.0, 4.0).is_some());
        assert!(image(1.0, 1.0, 1.0).is_some());
    }
}
