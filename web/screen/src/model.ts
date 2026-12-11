// Generated from schemas/screen/*.json by tools/screen-schema.mjs.
// Schema SHA-256: 6c91dda01d2bc65b5ba2bc52c5b1e7cfa1df04dc6d33bfa5cc3ab7b4eba18421
export type UiState =
    | { state: "ready"; message: string }
    | {
          state: "setup";
          wifi: Step;
          chatgpt: Step;
          portos: Step;
          muted?: boolean;
      }
    | { state: "connecting" }
    | { state: "connected" }
    | { state: "listening" }
    | { state: "thinking" }
    | { state: "speaking" }
    | { state: "muted" }
    | {
          state: "link_code";
          user_code: string;
          verification_uri: string;
          expires_at_unix: bigint;
          attempt_id?: string;
          verification_uri_complete?: string;
      }
    | {
          state: "approval";
          id: string;
          prompt: string;
          accept_label: string;
          deny_label: string;
      }
    | {
          state: "emotion";
          name: string;
          frame_ms: bigint;
          frames: Array<string>;
      }
    | { state: "error"; message: string; relink: boolean }
    | {
          state: "open_ai_relink";
          message: string;
          starting: boolean;
          muted: boolean;
      }
    | {
          state: "open_ai_signin";
          attempt_id: string;
          user_code: string;
          verification_uri: string;
          expires_at_unix: bigint;
          muted: boolean;
      }
    | {
          state: "connect";
          attempt_id: string;
          service: string;
          authorization_url: string;
          expires_at_unix: bigint;
          muted: boolean;
      }
    | {
          state: "connect_done";
          service: string;
          connected: boolean;
          muted: boolean;
      };
export type UiAction =
    | { action: "tap"; target: string }
    | { action: "approve"; id: string }
    | { action: "deny"; id: string }
    | { action: "setup_wifi" }
    | { action: "setup_chatgpt" }
    | { action: "setup_portos" }
    | { action: "relink" }
    | { action: "dismiss" }
    | { action: "cancel_open_ai_signin"; attempt_id: string }
    | { action: "renew_open_ai_signin"; attempt_id: string }
    | { action: "cancel_portos_link"; attempt_id: string }
    | { action: "cancel_connect"; attempt_id: string };
export type ScreenFrame = {
    seq: bigint;
    state: UiState;
    hide_clock?: boolean;
    self_view?: SelfView;
};
export type MouthBatch = { sent_ms: bigint; samples: Array<MouthSample> };
export type CaptionEvent = {
    sent_ms: bigint;
    at_ms: bigint;
    body: CaptionBody;
};
export type Step = "todo" | "done" | "unavailable";
export type MouthSample = { at_ms: bigint; open: number; vowel: MouthVowel };
export type MouthVowel = "none" | "a" | "i" | "u" | "e" | "o";
export type CaptionBody =
    | {
          kind: "line";
          line: bigint;
          lang: CaptionLang;
          segments: Array<CaptionSegment>;
          done: boolean;
      }
    | { kind: "clear" };
export type CaptionLang = "und" | "ja" | "zh-hans" | "zh-hant" | "ko";
export type CaptionSegment =
    | { kind: "text"; text: string }
    | { kind: "ruby"; text: string; reading: string };
export type Corner = "top_left" | "top_right" | "bottom_left" | "bottom_right";
export type SelfView = { visible: boolean; corner: Corner; size: SelfViewSize };
export type SelfViewSize = "small" | "medium";
export const models = {
    UiState: {
        variants: [
            {
                fields: {
                    state: { literal: "ready" },
                    message: { type: "string" },
                },
            },
            {
                fields: {
                    state: { literal: "setup" },
                    wifi: { ref: "Step" },
                    chatgpt: { ref: "Step" },
                    portos: { ref: "Step" },
                    muted: { type: "boolean" },
                },
                optional: ["muted"],
            },
            { fields: { state: { literal: "connecting" } } },
            { fields: { state: { literal: "connected" } } },
            { fields: { state: { literal: "listening" } } },
            { fields: { state: { literal: "thinking" } } },
            { fields: { state: { literal: "speaking" } } },
            { fields: { state: { literal: "muted" } } },
            {
                fields: {
                    state: { literal: "link_code" },
                    user_code: { type: "string" },
                    verification_uri: { type: "string" },
                    expires_at_unix: { type: "u64" },
                    attempt_id: { type: "string" },
                    verification_uri_complete: { type: "string" },
                },
                optional: ["attempt_id", "verification_uri_complete"],
            },
            {
                fields: {
                    state: { literal: "approval" },
                    id: { type: "string" },
                    prompt: { type: "string" },
                    accept_label: { type: "string" },
                    deny_label: { type: "string" },
                },
            },
            {
                fields: {
                    state: { literal: "emotion" },
                    name: { type: "string" },
                    frame_ms: { type: "u64" },
                    frames: { array: { type: "string" } },
                },
            },
            {
                fields: {
                    state: { literal: "error" },
                    message: { type: "string" },
                    relink: { type: "boolean" },
                },
            },
            {
                fields: {
                    state: { literal: "open_ai_relink" },
                    message: { type: "string" },
                    starting: { type: "boolean" },
                    muted: { type: "boolean" },
                },
            },
            {
                fields: {
                    state: { literal: "open_ai_signin" },
                    attempt_id: { type: "string" },
                    user_code: { type: "string" },
                    verification_uri: { type: "string" },
                    expires_at_unix: { type: "u64" },
                    muted: { type: "boolean" },
                },
            },
            {
                fields: {
                    state: { literal: "connect" },
                    attempt_id: { type: "string" },
                    service: { type: "string" },
                    authorization_url: { type: "string" },
                    expires_at_unix: { type: "u64" },
                    muted: { type: "boolean" },
                },
            },
            {
                fields: {
                    state: { literal: "connect_done" },
                    service: { type: "string" },
                    connected: { type: "boolean" },
                    muted: { type: "boolean" },
                },
            },
        ],
    },
    UiAction: {
        variants: [
            {
                fields: {
                    action: { literal: "tap" },
                    target: { type: "string" },
                },
            },
            {
                fields: {
                    action: { literal: "approve" },
                    id: { type: "string" },
                },
            },
            { fields: { action: { literal: "deny" }, id: { type: "string" } } },
            { fields: { action: { literal: "setup_wifi" } } },
            { fields: { action: { literal: "setup_chatgpt" } } },
            { fields: { action: { literal: "setup_portos" } } },
            { fields: { action: { literal: "relink" } } },
            { fields: { action: { literal: "dismiss" } } },
            {
                fields: {
                    action: { literal: "cancel_open_ai_signin" },
                    attempt_id: { type: "string" },
                },
            },
            {
                fields: {
                    action: { literal: "renew_open_ai_signin" },
                    attempt_id: { type: "string" },
                },
            },
            {
                fields: {
                    action: { literal: "cancel_portos_link" },
                    attempt_id: { type: "string" },
                },
            },
            {
                fields: {
                    action: { literal: "cancel_connect" },
                    attempt_id: { type: "string" },
                },
            },
        ],
    },
    ScreenFrame: {
        fields: {
            seq: { type: "u64" },
            state: { ref: "UiState" },
            hide_clock: { type: "boolean" },
            self_view: { ref: "SelfView" },
        },
        optional: ["hide_clock", "self_view"],
    },
    MouthBatch: {
        fields: {
            sent_ms: { type: "u64" },
            samples: { array: { ref: "MouthSample" } },
        },
    },
    CaptionEvent: {
        fields: {
            sent_ms: { type: "u64" },
            at_ms: { type: "u64" },
            body: { ref: "CaptionBody" },
        },
    },
    Step: {
        variants: [
            { literal: "todo" },
            { literal: "done" },
            { literal: "unavailable" },
        ],
    },
    MouthSample: {
        fields: {
            at_ms: { type: "u64" },
            open: { type: "u8" },
            vowel: { ref: "MouthVowel" },
        },
    },
    MouthVowel: {
        variants: [
            { literal: "none" },
            { literal: "a" },
            { literal: "i" },
            { literal: "u" },
            { literal: "e" },
            { literal: "o" },
        ],
    },
    CaptionBody: {
        variants: [
            {
                fields: {
                    kind: { literal: "line" },
                    line: { type: "u64" },
                    lang: { ref: "CaptionLang" },
                    segments: { array: { ref: "CaptionSegment" } },
                    done: { type: "boolean" },
                },
            },
            { fields: { kind: { literal: "clear" } } },
        ],
    },
    CaptionLang: {
        variants: [
            { literal: "und" },
            { literal: "ja" },
            { literal: "zh-hans" },
            { literal: "zh-hant" },
            { literal: "ko" },
        ],
    },
    CaptionSegment: {
        variants: [
            { fields: { kind: { literal: "text" }, text: { type: "string" } } },
            {
                fields: {
                    kind: { literal: "ruby" },
                    text: { type: "string" },
                    reading: { type: "string" },
                },
            },
        ],
    },
    Corner: {
        variants: [
            { literal: "top_left" },
            { literal: "top_right" },
            { literal: "bottom_left" },
            { literal: "bottom_right" },
        ],
    },
    SelfView: {
        fields: {
            visible: { type: "boolean" },
            corner: { ref: "Corner" },
            size: { ref: "SelfViewSize" },
        },
    },
    SelfViewSize: { variants: [{ literal: "small" }, { literal: "medium" }] },
} as const;
