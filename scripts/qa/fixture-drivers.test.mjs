import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";

const repositoryRoot = join(dirname(fileURLToPath(import.meta.url)), "../..");

// Browser fixtures sit beside their drivers: `name.fixture.html` pages, the
// `name.fixture.ts(x)` modules they load and `name.fixture-part.ts` helpers.
const FIXTURE = /^scripts\/qa\/[^/]+\.fixture(?:-[\w-]+)?\.(?:html|[jt]sx?)$/;

function trackedScripts() {
  return execFileSync("git", ["ls-files", "-z", "--", "scripts"], {
    cwd: repositoryRoot,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
  })
    .split("\0")
    .filter(Boolean);
}

/** A file names a fixture by its file name, or by its stem in an import
 *  specifier that leaves the extension to the bundler. */
function names(text, fixture) {
  const file = basename(fixture);
  const stem = file.replace(/\.[^.]+$/, "");
  return text.includes(file) || ["\"", "'", "`"].some((quote) => text.includes(stem + quote));
}

/** Fixtures that no driver reaches, directly or through a fixture it loads. */
function unreachableFixtures(files, read) {
  const fixtures = files.filter((file) => FIXTURE.test(file));
  const sources = files.filter((file) => !FIXTURE.test(file)).map(read);
  const pending = new Set(fixtures);
  for (let found = true; found; ) {
    found = false;
    for (const fixture of pending) {
      if (!sources.some((text) => names(text, fixture))) continue;
      pending.delete(fixture);
      sources.push(read(fixture));
      found = true;
    }
  }
  return [...pending].sort();
}

describe("QA browser fixtures", () => {
  it("are each loaded by a driver or by a fixture a driver loads", () => {
    const read = (file) => readFileSync(join(repositoryRoot, file), "utf8");
    expect(unreachableFixtures(trackedScripts(), read)).toEqual([]);
  });

  it("reports a fixture only an unreached page loads", () => {
    const files = {
      "scripts/qa/live-browser.mjs": "page.goto(`/scripts/qa/live.fixture.html`)",
      "scripts/qa/live.fixture.html": '<script src="./live.fixture.tsx"></script>',
      "scripts/qa/live.fixture.tsx": 'import { data } from "./live.fixture-data";',
      "scripts/qa/live.fixture-data.ts": "export const data = 1;",
      "scripts/qa/orphan.fixture.html": '<script src="./orphan.fixture.tsx"></script>',
      "scripts/qa/orphan.fixture.tsx": "render();",
    };
    expect(unreachableFixtures(Object.keys(files), (file) => files[file])).toEqual([
      "scripts/qa/orphan.fixture.html",
      "scripts/qa/orphan.fixture.tsx",
    ]);
  });
});
