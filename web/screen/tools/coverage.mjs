import { readFile, readdir, appendFile } from "node:fs/promises";
import { deepStrictEqual } from "node:assert/strict";
import v8ToIstanbul from "v8-to-istanbul";
import coverage from "istanbul-lib-coverage";

// The gate measures our TypeScript. Bundled packages (A2UI web_core, Lit)
// map to node_modules through the source map and are not ours to cover.
const bundled = (file) => file.includes("/node_modules/");

async function converter() {
    const loaded = v8ToIstanbul("dist/screen.js", 0);
    await loaded.load();
    return loaded;
}

// Our files' Istanbul coverage of one page's V8 coverage.
function own(loaded, functions) {
    loaded.applyCoverage(functions);
    return Object.fromEntries(
        Object.entries(loaded.toIstanbul()).filter(([file]) => !bundled(file)),
    );
}

// Loading the bundle and its source map is most of a conversion, so one
// loaded converter serves every page, put back before each page as load()
// left it. A bundled source is skipped: its file is dropped anyway.
const shared = await converter();
const skip = new Set();
for (const { source, path } of shared.covSources)
    for (const file of Object.keys(shared.getInnerIstanbul(source, path)))
        if (bundled(file)) skip.add(path).add(file);
shared.excludePath = (path) => skip.has(path);
function reset() {
    for (const { source } of shared.covSources)
        for (const line of source.lines) line.count = 1;
    shared.branches = {};
    shared.functions = {};
    shared.all = false;
}

const map = coverage.createCoverageMap({});
let checked = false;
for (const file of await readdir("test-results/coverage")) {
    for (const entry of JSON.parse(
        await readFile(`test-results/coverage/${file}`, "utf8"),
    )) {
        reset();
        const result = own(shared, entry.functions);
        // The reused converter gives exactly what a fresh one gives.
        if (!checked) {
            deepStrictEqual(result, own(await converter(), entry.functions));
            checked = true;
        }
        map.merge(result);
    }
}
const lines = map.getCoverageSummary().lines;
const summary = `Screen TypeScript lines: ${lines.covered}/${lines.total} (${lines.pct}%), required >=85%\n`;
console.log(summary);
await appendFile("test-results/summary.txt", summary);
if (lines.total === 0 || lines.pct < 85)
    throw new Error("Screen changed-line coverage below 85%");
