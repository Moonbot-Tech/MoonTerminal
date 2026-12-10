// Telegram haptic feedback, feature-detected.
//
// Owns: nothing.
// Exports: hapticSelection, hapticImpact, haptic.
// Must not: throw on a client without HapticFeedback: every call checks first.

import { webapp } from "./telegram.js";

function hapticFeedback() {
    return webapp && webapp.HapticFeedback;
}

export function hapticSelection() {
    var feedback = hapticFeedback();
    if (feedback && typeof feedback.selectionChanged === "function") {
        feedback.selectionChanged();
    }
}

// A sent money command is a medium impact; other taps pass their own style.
export function hapticImpact(style) {
    var feedback = hapticFeedback();
    if (!feedback || typeof feedback.impactOccurred !== "function") return;
    if (style) feedback.impactOccurred(style);
    else feedback.impactOccurred("medium");
}

export function haptic(kind) {
    var feedback = hapticFeedback();
    if (!feedback || typeof feedback.notificationOccurred !== "function") return;
    if (kind === "success" || kind === "error") feedback.notificationOccurred(kind);
}
