// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use objc2_app_kit::{
    NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
    NSHapticFeedbackPerformer,
};

/// A tap on the trackpad: strong when something was unlocked, light when the
/// pointer finds the island. Callable from any thread.
pub fn haptic(strong: bool) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let pattern = if strong {
            NSHapticFeedbackPattern::LevelChange
        } else {
            NSHapticFeedbackPattern::Generic
        };
        NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
            pattern,
            NSHapticFeedbackPerformanceTime::Default,
        );
    });
}
