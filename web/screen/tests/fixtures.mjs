export const states = [
    '{"state":"ready","message":"Echo Live ready"}',
    ...[
        "connecting",
        "connected",
        "listening",
        "thinking",
        "speaking",
        "muted",
    ].map((state) => JSON.stringify({ state })),
    '{"state":"link_code","user_code":"DEMO-CODE","verification_uri":"https://example.invalid/verify","expires_at_unix":1700000000}',
    '{"state":"approval","id":"approval-1","prompt":"Continue?","accept_label":"Allow","deny_label":"Deny"}',
    '{"state":"emotion","name":"happy","frame_ms":80,"frames":["frame-a","frame-b"]}',
    '{"state":"error","message":"Please relink","relink":true}',
    '{"state":"error","message":"Please relink","relink":false}',
];
export const recoveryStates = [
    '{"state":"open_ai_relink","message":"Relink to sign in to ChatGPT.","starting":false,"muted":true}',
    '{"state":"open_ai_signin","attempt_id":"attempt-1","user_code":"DEMO-CODE","verification_uri":"https://example.invalid/verify","expires_at_unix":1800000300,"muted":true}',
];
export const actionWires = [
    '{"action":"tap","target":"primary"}',
    '{"action":"approve","id":"approval-1"}',
    '{"action":"deny","id":"approval-1"}',
    '{"action":"relink"}',
    '{"action":"dismiss"}',
];
export const recoveryActions = [
    '{"action":"cancel_open_ai_signin","attempt_id":"attempt-1"}',
    '{"action":"renew_open_ai_signin","attempt_id":"attempt-1"}',
];
// A synthetic authorization URL as long as a real one (600 bytes).
const AUTHORIZE =
    "https://example.test/oauth/authorize?response_type=code&client_id=synthetic-client&redirect_uri=https%3A%2F%2F127.0.0.1%3A8765%2Fcallback&code_challenge_method=S256&state=synthetic-state&code_challenge=";
export const connectUrl = AUTHORIZE + "x".repeat(600 - AUTHORIZE.length);
export const connectState = (expires_at_unix, muted = false) =>
    JSON.stringify({
        state: "connect",
        attempt_id: "attempt-1",
        service: "Notion",
        authorization_url: connectUrl,
        expires_at_unix,
        muted,
    });
export const frame = (seq, state = states[0]) =>
    `{"seq":${seq},"state":${state}}`;
