// Where the camera stands to frame the character (ADR 0054): a bust with the
// head near the top. On a wide stage the figure stands left of centre, as the
// portrait packs draw theirs, so the right side stays free for the clock and
// cards.

/** The rest pose, measured once the model loads: head position and torso, in metres. */
export interface Figure {
    x: number;
    z: number;
    /** The head bone's height. */
    head: number;
    /** Head bone to hips, at least 0.3. */
    torso: number;
}

/** A stage at least this much wider than tall places the figure left of centre. */
export const WIDE_ASPECT = 1.25;
/** The figure's centre on a wide stage, as a fraction of the stage's width. */
export const WIDE_X = 0.3;

/**
 * The camera's position for a stage of `aspect` (width / height) and a
 * vertical field of view of `fov` degrees. The camera looks straight down
 * -Z, at its own x and y.
 */
export function frameBust(
    figure: Figure,
    aspect: number,
    fov: number,
): { x: number; y: number; z: number } {
    // A bust: shoulders stay inside a narrow stage.
    const height = Math.max(figure.torso * 1.2, (figure.torso * 1.1) / aspect);
    const distance = height / 2 / Math.tan((fov * Math.PI) / 360);
    // Moving the camera right moves the figure left on the stage.
    const shift = aspect >= WIDE_ASPECT ? height * aspect * (0.5 - WIDE_X) : 0;
    return {
        x: figure.x + shift,
        y: figure.head - figure.torso * 0.1,
        z: figure.z + distance,
    };
}
