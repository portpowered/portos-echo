// What the VRM character may spend. Every Echo gets the full budget except a
// low-memory one: the Echo Show 5 2nd gen (about 1 GB, four slow cores) ran
// out of memory and lagged the call while it drew a VRoid character at full
// rate (owner, 2026-12-19). Chromium reports navigator.deviceMemory rounded
// to a power of two: 1 there, 2 on the Echo Show 8.

// Frame caps by what the character does: speaking or an emote, a sleeping
// character, the rest. The Show 5 spent about 1.6% of its CPU per frame a
// second drawing her, so the lean caps halve the speaking rate and keep the
// call audio's share. Tune them here.
export const CAPS = {
    full: { active: 30, idle: 20, sleeping: 10 },
    lean: { active: 15, idle: 10, sleeping: 5 },
} as const;

export interface Budget {
    lean: boolean;
    fps: {
        readonly active: number;
        readonly idle: number;
        readonly sleeping: number;
    };
    // A texture's longest edge once loaded; larger images are scaled down.
    maxTexture: number;
    // The portrait's contact pass multisamples its render target.
    samples: number;
}

export function budgetFor(memory: number | undefined): Budget {
    const lean = memory !== undefined && memory <= 1;
    return lean
        ? { lean, fps: CAPS.lean, maxTexture: 1024, samples: 0 }
        : { lean, fps: CAPS.full, maxTexture: Infinity, samples: 4 };
}

export function deviceBudget(): Budget {
    return budgetFor(
        (navigator as Navigator & { deviceMemory?: number }).deviceMemory,
    );
}
