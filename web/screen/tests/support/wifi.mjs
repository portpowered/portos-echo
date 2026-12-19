// A Settings page whose Wi-Fi requests answer from `window.wifiResults`, one
// result per operation, each request recorded in `window.wifiCalls`.
import { pageFor } from "../browser.mjs";
import { snapshot } from "./settings.mjs";

const query =
    "?events=%2Fevents%3Ftoken%3Dsynthetic-screen-pair&actions=%2Factions%3Ftoken%3Dsynthetic-screen-pair";

function answerWifi({ status, scan, snapshot }) {
    const meta = document.createElement("meta");
    meta.name = "echo-wifi";
    meta.content = "v1";
    document.head.append(meta);
    window.responseBody = snapshot;
    window.postStatus = 200;
    window.wifiCalls = [];
    window.wifiResults = { status, scan };
    const fetch = window.fetch;
    window.fetch = (url, options) => {
        if (new URL(url).pathname !== "/_screen/wifi")
            return fetch(url, options);
        const frame = JSON.parse(options.body);
        window.wifiCalls.push({
            url: url.href,
            method: options.method,
            frame,
        });
        const op = frame.data.op;
        if (op === "join" && window.deferWifiJoin)
            return window.deferWifiJoin.promise;
        return Promise.resolve({
            ok: true,
            json: async () => ({
                type: "wifi-result",
                data: { version: 1, op, ...window.wifiResults[op] },
            }),
        });
    };
}

export async function wifiPage(
    t,
    status,
    scan,
    openSettings = true,
    contextOptions = {},
) {
    const page = await pageFor(
        t,
        query,
        true,
        (page) => page.evaluate(answerWifi, { status, scan, snapshot }),
        contextOptions,
    );
    if (openSettings) {
        await page
            .getByRole("button", { name: "Settings", exact: true })
            .click();
        await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    }
    return page;
}
