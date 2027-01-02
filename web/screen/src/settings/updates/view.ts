import { actions, element, refreshSummaries, settingsSection } from "../forms";
import { confirmStrip } from "../layout/confirm";
import { exchange, type Command, type Status } from "./api";

const desktop =
    "To enable updates, use a computer to install a signed Port OS release on this Echo.";
const errors = new Map([
    ["offline", "Check your Wi-Fi connection and try again."],
    ["timeout", "The update service took too long to respond."],
    ["unauthorized", "Update access needs to be set up on a computer."],
    ["signature", "This Echo could not verify the release signature."],
    ["checksum", "The download failed its integrity check."],
    [
        "version_changed",
        "The available version changed. Check again before installing.",
    ],
    ["no_space", "There is not enough free space for this update."],
    ["download", "The download stopped. Check Wi-Fi and try again."],
    ["install", "The update could not be installed."],
    ["restart", "The update could not restart Port OS."],
    ["unavailable", "The update service is unavailable."],
    ["incompatible", "This release requires an upgrade from a computer."],
    ["unsupported", desktop],
]);

const working = new Map([
    ["checking", "Checking for updates…"],
    ["downloading", "Downloading the update…"],
    ["verifying", "Verifying the download…"],
    ["installing", "Installing the update. Keep your Echo plugged in."],
    ["restarting", "Restarting Port OS. Keep your Echo plugged in."],
]);

function button(label: string, run: () => void) {
    const control = element("button", label);
    control.type = "button";
    control.addEventListener("click", run);
    return control;
}

function size(bytes: number | null) {
    if (!bytes) return "";
    const mb = bytes / 1_000_000;
    return mb < 0.1 ? " · under 0.1 MB" : " · " + mb.toFixed(1) + " MB";
}

export function softwareUpdate(
    endpoint: string,
    bridge: string,
    lifetime: AbortSignal,
    hasEdits: () => boolean,
) {
    if (!document.querySelector('meta[name="echo-updates"][content="v1"]'))
        return element("p", "Version: " + bridge);

    let installed: string | null = null;
    const body = element("section");
    const section = settingsSection("Software update", body, {
        hint: "Signed releases from the stable channel.",
        value: () =>
            installed ? "Installed " + installed : "Bridge " + bridge,
    });
    const message = element("p");
    message.setAttribute("aria-live", "polite");
    const controls = actions();
    body.append(message, controls);
    const check = button(
        "Check for updates",
        () => void run({ action: "check" }),
    );
    const refresh = button(
        "Refresh status",
        () => void run({ action: "status" }),
    );
    let confirmation: ReturnType<typeof confirmStrip> | undefined;
    let poll: ReturnType<typeof setTimeout> | undefined;
    let pending = false;
    let attempts = 0;
    let misses = 0;

    function show(text: string, ...buttons: HTMLButtonElement[]) {
        confirmation?.element.remove();
        confirmation = undefined;
        message.textContent = text;
        controls.hidden = false;
        controls.replaceChildren(...buttons);
    }

    function offer(version: string, bytes: number | null) {
        const ready = () => {
            if (!hasEdits()) return true;
            message.textContent =
                "Save or discard your Settings changes before updating.";
            return false;
        };
        const review = button("Update", () => {
            if (!ready()) return;
            message.textContent =
                "Version " + version + " is available" + size(bytes);
            controls.hidden = true;
            confirmation?.ask(
                "Install version " +
                    version +
                    "?\nPort OS will restart and pause voice and display.\nKeep your Echo plugged in until the update finishes.",
                review,
                () => {
                    if (ready()) void run({ action: "install", version });
                },
            );
        });
        show(
            "Version " + version + " is available" + size(bytes),
            check,
            review,
        );
        confirmation = confirmStrip("Install " + version, () => {
            controls.hidden = false;
        });
        confirmation.element.classList.add("settings-actions");
        body.append(confirmation.element);
    }

    // Only status may repeat. An interrupted install request may already
    // have reached the updater, including during the bridge's own restart.
    function follow(text: string) {
        if (++attempts > 300 || misses >= 30) {
            show(
                "Update status is unknown. Keep your Echo plugged in and refresh status.",
                refresh,
            );
            return;
        }
        show(text);
        poll = setTimeout(() => void run({ action: "status" }, true), 2000);
    }

    function render(status: Status) {
        installed = status.installed ?? installed;
        refreshSummaries(section);
        const { phase, error } = status;
        if (phase === "unsupported") return show(desktop, refresh);
        if (phase === "rolled_back")
            return show(
                "The update failed. Port OS restored the previous version.",
                check,
            );
        if (error === "busy")
            return follow("An update is already in progress…");
        if (error || phase === "failed") {
            const reason =
                errors.get(error ?? "") ??
                "The update failed. Check again to retry.";
            return show(
                reason,
                error === "incompatible" || error === "unsupported"
                    ? refresh
                    : check,
            );
        }
        const progress = working.get(phase);
        if (progress) return follow(progress);
        if (phase === "available" && status.available)
            return offer(status.available, status.bytes);
        if (phase === "current") return show("Your Echo is up to date.", check);
        if (phase === "updated")
            return show("Update installed successfully.", check);
        show("You choose when to download and install an update.", check);
    }

    async function run(command: Command, following = false) {
        if (lifetime.aborted || pending) return;
        pending = true;
        if (!following) {
            misses = attempts = 0;
            show(
                command.action === "install"
                    ? "Starting the update…"
                    : command.action === "check"
                      ? "Checking for updates…"
                      : "Reading update status…",
            );
        }
        const result = await exchange(endpoint, command, lifetime);
        pending = false;
        if (lifetime.aborted) return;
        if (result === "unreachable") {
            if (following || command.action !== "status") {
                misses++;
                return follow(
                    "Waiting for update status. Keep your Echo plugged in.",
                );
            }
            return show("Could not reach the update service.", refresh);
        }
        misses = 0;
        if (result === "invalid")
            return show("Could not read update status.", refresh);
        if (result === "pairing")
            return show("Pairing is unavailable. Reopen the paired screen.");
        if (result === "unsupported") return show(desktop, refresh);
        render(result);
    }

    section.addEventListener("toggle", () => {
        if (!section.open) confirmation?.dismiss();
    });
    lifetime.addEventListener("abort", () => clearTimeout(poll), {
        once: true,
    });
    void run({ action: "status" });
    return section;
}
