import { describe, expect, it } from "vitest";
import {
  contributorDocProblems,
  mainChecks,
  namedPnpmScripts,
  repositoryMapRows,
} from "./contributor-docs.mjs";

const fence = "```";

const guide = (mapRows) => `# Guide

Run \`pnpm typecheck && pnpm lint\`, then \`pnpm --dir mobile android:dev\`.
The pnpm setup in prose is not a command.

${fence}sh
corepack enable
pnpm install --frozen-lockfile
nice -n 10 pnpm verify:push:desktop    # src-tauri
pnpm exec vitest run src/lib/i18n.test.ts
${fence}

## Repository map

| Directory | What it holds | Its main check |
| --- | --- | --- |
${mapRows.join("\n")}

## Next
`;

// A classifier that selects by top-level directory, as the real one mostly does.
const classify = ([path]) =>
  ({ "src/": ["frontend"], "src-tauri/": ["desktop"], "cli/": ["script-tests", "app-core"] })[
    path.slice(0, path.indexOf("/") + 1)
  ] ?? [];

const packageScripts = {
  ".": Object.fromEntries(
    [
      "typecheck",
      "lint",
      "disk:status",
      "disk:gc",
      "verify:frontend",
      "verify:push:frontend",
      "verify:push:desktop",
      "verify:push:app-core",
    ].map((name) => [name, ""]),
  ),
  mobile: { "android:dev": "" },
};
const trackedPaths = ["src/a.ts", "src/b.ts", "src-tauri/c.rs", "cli/d.mjs", "docs/e.md", "docs/f.md"];

const problems = (markdown) =>
  contributorDocProblems({
    documents: { "GUIDE.md": markdown },
    packageScripts,
    trackedPaths,
    classify,
  });

describe("namedPnpmScripts", () => {
  it("reads package scripts from code spans and blocks, not prose or pnpm's own commands", () => {
    expect(namedPnpmScripts(guide([]))).toEqual([
      { directory: ".", name: "verify:push:desktop" },
      { directory: ".", name: "typecheck" },
      { directory: ".", name: "lint" },
      { directory: "mobile", name: "android:dev" },
    ]);
  });
});

describe("repositoryMapRows", () => {
  it("reads each directory and its check, or null for none", () => {
    expect(
      repositoryMapRows(
        guide([
          "| [src/](src/) | The frontend | `pnpm verify:push:frontend` |",
          "| [docs/](docs/) | The docs | None; CI checks links |",
        ]),
      ),
    ).toEqual([
      { directory: "src/", script: "verify:push:frontend" },
      { directory: "docs/", script: null },
    ]);
  });

  it("finds no rows without the section", () => {
    expect(repositoryMapRows("# Guide\n\n| [src/](src/) | x | `pnpm a` |\n")).toEqual([]);
  });
});

describe("mainChecks", () => {
  it("keeps every check that the most paths select, and none for unselected paths", () => {
    expect(mainChecks(["cli/a.mjs", "cli/b.mjs"], classify)).toEqual(
      new Set(["script-tests", "app-core"]),
    );
    expect(mainChecks(["docs/a.md", "src/b.ts", "docs/c.md"], classify)).toEqual(
      new Set(["none"]),
    );
  });
});

describe("contributorDocProblems", () => {
  const goodMap = [
    "| [src/](src/) | The frontend | `pnpm verify:push:frontend` |",
    "| [cli/](cli/) | The CLI | `pnpm verify:push:app-core` |",
    "| [docs/](docs/) | The docs | None |",
  ];

  it("accepts a guide that matches the repository", () => {
    expect(problems(guide(goodMap))).toEqual([]);
  });

  it("names a command that is no script of its package", () => {
    expect(problems(guide(goodMap).replace("pnpm lint", "pnpm lint:all"))).toEqual([
      "GUIDE.md: `pnpm lint:all` is not a script in package.json.",
    ]);
    expect(problems("`pnpm --dir mobile ios:dev` and `pnpm --dir web dev`")).toEqual([
      "GUIDE.md: `pnpm ios:dev` is not a script in mobile/package.json.",
      "GUIDE.md: `pnpm --dir web` names no package of this repository.",
    ]);
  });

  it("matches a wildcard against the package's scripts", () => {
    expect(problems("the `pnpm disk:*` commands")).toEqual([]);
    expect(problems("the `pnpm cache:*` commands")).toEqual([
      "GUIDE.md: `pnpm cache:*` is not a script in package.json.",
    ]);
  });

  it("names a map row whose check is not what most of its files select", () => {
    expect(
      problems(
        guide([
          "| [src/](src/) | The frontend | `pnpm verify:push:desktop` |",
          "| [docs/](docs/) | The docs | `pnpm verify:push:frontend` |",
        ]),
      ),
    ).toEqual([
      "GUIDE.md: the repository map gives src/ the main check pnpm verify:push:desktop, but most of its files select pnpm verify:push:frontend.",
      "GUIDE.md: the repository map gives docs/ the main check pnpm verify:push:frontend, but most of its files select None.",
    ]);
  });

  it("names a map row with an unknown check or an empty directory", () => {
    expect(
      problems(
        guide([
          "| [src/](src/) | The frontend | `pnpm verify:frontend` |",
          "| [tools/](tools/) | Tools | None |",
        ]),
      ),
    ).toEqual([
      "GUIDE.md: the repository map gives src/ `pnpm verify:frontend`, which is not a check `pnpm gate:scope` lists.",
      "GUIDE.md: the repository map lists tools/, which holds no tracked file.",
    ]);
  });
});
