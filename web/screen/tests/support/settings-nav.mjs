// Finding a Settings row and the tab it lives in. Settings is a category rail
// and collapsed rows (docs/design/2026-12-13-settings-structure.md); these
// helpers import nothing, so any test page can use them.
const exact = (text) =>
    new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);

/** A row, by its title: its summary and, once open, its body. */
export const row = (page, title) =>
    page.locator(".settings-panel details.settings-section").filter({
        has: page.locator(":scope > summary > .settings-summary-title", {
            hasText: exact(title),
        }),
    });

/** A row's summary, by the row's title. */
export const section = (page, title) =>
    row(page, title).locator(":scope > summary");

/** A category tab of the rail, by its name. */
export const tab = (page, name) => page.getByRole("tab", { name, exact: true });

/** Shows a category. */
export async function openTab(page, name) {
    await tab(page, name).click();
}

/** Shows the row's tab and opens the row; returns its summary. */
export async function openSection(page, title) {
    const summary = section(page, title);
    const id = await summary.evaluate((node) =>
        node.closest('[role="tabpanel"]').getAttribute("aria-labelledby"),
    );
    await page.locator(`[id="${id}"]`).click();
    if (!(await summary.evaluate((node) => node.parentElement.open)))
        await summary.click();
    return summary;
}
