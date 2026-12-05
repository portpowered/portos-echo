// The sign-in screens of the connections design (4.5): a ChatGPT connector,
// a device-side server, a failed connect and the Port OS link code with and
// without its complete URI. Every URL is synthetic and never resolves.
const expires = Date.parse("2026-11-21T09:45:52Z") / 1000;
const pad = (url, length) => url + "x".repeat(Math.max(0, length - url.length));
export const connect = {
    gmail: {
        state: "connect",
        attempt_id: "attempt-gmail",
        service: "Gmail",
        authorization_url: pad(
            "https://chatgpt.example.test/apps/install?app=synthetic-gmail&ref=",
            160,
        ),
        expires_at_unix: expires,
        muted: false,
    },
    notion: {
        state: "connect",
        attempt_id: "attempt-notion",
        service: "Notion",
        authorization_url: pad(
            "https://notion.example.test/oauth/authorize?response_type=code&client_id=synthetic-client&redirect_uri=https%3A%2F%2F192.0.2.10%3A8765%2Fcallback&state=synthetic-state&code_challenge=",
            600,
        ),
        expires_at_unix: expires,
        muted: false,
    },
    failed: {
        state: "connect_done",
        service: "Notion",
        connected: false,
        muted: false,
    },
    "link-code": {
        state: "link_code",
        user_code: "DEMO-CODE",
        verification_uri: "https://portos.example.test/link",
        expires_at_unix: Date.parse("2026-11-21T09:50:00Z") / 1000,
    },
    "link-code-complete": {
        state: "link_code",
        user_code: "DEMO-CODE",
        verification_uri: "https://portos.example.test/link",
        verification_uri_complete:
            "https://portos.example.test/link?code=DEMO-CODE",
        expires_at_unix: Date.parse("2026-11-21T09:50:00Z") / 1000,
    },
};
