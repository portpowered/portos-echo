const names = [
    "angry",
    "happy",
    "sad",
    "annoyed",
    "confused",
    "surprised",
] as const;
export type Mood = (typeof names)[number];

const unit = (x = 0) => (Number.isFinite(x) ? Math.max(0, Math.min(1, x)) : 0);

// Keep asymmetric cues off the VRM expression bus. The avatar has no
// "annoyed" or "confused" bindings, and imported pose channels stay intact.
type Detail = { angry: number; annoyed: number; confused: number; sad: number };
const details = new WeakMap<Record<string, number>, Detail>();

export function applyMood(
    weights: Record<string, number>,
    moods?: Partial<Record<Mood, number>>,
): Record<string, number> {
    if (!moods) return weights;
    const total = names.reduce((sum, name) => sum + unit(moods[name]), 0);
    if (!total) return weights;
    const amount = (name: Mood) => unit(moods[name]) / Math.max(1, total);
    const annoyed = amount("annoyed"),
        confused = amount("confused");
    const angry = amount("angry"),
        sad = amount("sad");
    const keep = 1 - Math.min(1, total);
    const mixed = { ...weights };
    // Fade only the authored expression, leaving the pose, either eyelid,
    // gaze and speech under their own respective controls.
    mixed.angry = keep * unit(weights.angry) + angry + 0.86 * annoyed;
    mixed.sad = keep * unit(weights.sad) + sad;
    mixed.happy = keep * unit(weights.happy) + amount("happy");
    mixed.relaxed = keep * unit(weights.relaxed) + 0.61 * confused;
    mixed.surprised = keep * unit(weights.surprised) + amount("surprised");
    if (angry || annoyed || confused || sad)
        details.set(mixed, { angry, annoyed, confused, sad });
    return mixed;
}

export function moodDetails(weights: Record<string, number>) {
    return details.get(weights);
}

// Eye offsets are in the portrait's source pixels, from inner to outer
// corner. Widening one eye reuses the rig's round eye and pupil together.
export function eyeShape(
    { angry, annoyed, confused, sad }: Detail,
    left: boolean,
) {
    return {
        round: 0.3 * sad + (left ? 0.49 : 0.09) * confused,
        narrow: 0.14 * angry + 0.43 * annoyed + (left ? 0 : 0.22) * confused,
        lift: -1.7 * angry - 2 * annoyed + (left ? 5 : -2.5) * confused,
        slope:
            4.1 * angry -
            4.1 * sad -
            4.4 * annoyed +
            (left ? -3.5 : 3.5) * confused,
        glance: 0.94 * annoyed,
    };
}

export function mouthLift(detail: Detail, u: number) {
    // The centre is attached to the nose. Leave it fixed, and pull one
    // corner higher for a skeptical or questioning expression.
    return (
        u * (detail.confused * 6.3 - detail.annoyed * 3.7) +
        u * u * (detail.annoyed * 6 - detail.sad * 4)
    );
}
