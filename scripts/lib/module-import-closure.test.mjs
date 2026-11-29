import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  localModuleReferences,
  moduleImportClosure,
  payloadClosureDrift,
} from "./module-import-closure.mjs";

let root;

function write(relativePath, contents = "") {
  const pathname = join(root, relativePath);
  mkdirSync(dirname(pathname), { recursive: true });
  writeFileSync(pathname, contents);
}

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "module-import-closure-"));
});

afterEach(() => {
  rmSync(root, { recursive: true, force: true });
});

describe("local module references", () => {
  it("follows every way a module loads a file beside it", () => {
    const source = `
      import "./side-effect.mjs";
      import fs from "node:fs";
      import { a } from "./a.mjs";
      import {
        b,
      } from "../shared/b.mjs";
      export { c } from "./c.mjs";
      export * from "./d.mjs";
      import limits from "./limits.json" with { type: "json" };
      const lazy = await import("./lazy.mjs");
      const contract = new URL(
        "../../contracts/operation.json",
        import.meta.url,
      );
      const child = fileURLToPath(new URL("../child.mjs", import.meta.url));
    `;
    expect(localModuleReferences("cli/lib/entry.mjs", source)).toEqual([
      "cli/child.mjs",
      "cli/lib/a.mjs",
      "cli/lib/c.mjs",
      "cli/lib/d.mjs",
      "cli/lib/lazy.mjs",
      "cli/lib/limits.json",
      "cli/lib/side-effect.mjs",
      "cli/shared/b.mjs",
      "contracts/operation.json",
    ]);
  });

  it("ignores packages, computed paths, comments and string contents", () => {
    const source = `
      import ts from "typescript";
      // import { stale } from "./commented.mjs";
      const runner = \`import { x } from "./runner-only.mjs";
        new URL("./request.json", import.meta.url);\`;
      const named = "./named-only.mjs";
      await import(named);
      await import(\`./\${named}\`);
      new URL("./not-relative-to-module.json", base);
      new URL(named, import.meta.url);
    `;
    expect(localModuleReferences("scripts/entry.mjs", source)).toEqual([]);
  });

  it("names the module whose syntax it cannot read", () => {
    expect(() => localModuleReferences("scripts/broken.mjs", "import {")).toThrow(
      "module syntax invalid: scripts/broken.mjs",
    );
  });
});

describe("module import closure", () => {
  it("walks modules transitively and keeps other files as leaves", () => {
    write(
      "scripts/entry.mjs",
      `import "./lib/a.mjs";
       const scripts = new URL("./", import.meta.url);`,
    );
    write(
      "scripts/lib/a.mjs",
      `import "./b.mjs";
       const sourceRoot = new URL("../..", import.meta.url);
       new URL("../native/tool.py", import.meta.url);`,
    );
    write("scripts/lib/b.mjs", `import "./a.mjs";`);
    write("scripts/native/tool.py", `import "./not-followed.mjs"`);
    write("crates/tool/Cargo.toml");

    const closure = moduleImportClosure(root, [
      "scripts/entry.mjs",
      "crates/tool/Cargo.toml",
    ]);

    expect([...closure.importers]).toEqual([
      ["scripts/entry.mjs", null],
      ["crates/tool/Cargo.toml", null],
      ["scripts/lib/a.mjs", "scripts/entry.mjs"],
      ["scripts/lib/b.mjs", "scripts/lib/a.mjs"],
      ["scripts/native/tool.py", "scripts/lib/a.mjs"],
    ]);
    expect(closure.missing).toEqual([]);
  });

  it("reports a reference to an absent file with the module naming it", () => {
    write("cli/lib/client.mjs", `import "./contracts/health.mjs";`);
    write("cli/lib/escape.mjs", `import "../../../outside.mjs";`);

    expect(
      moduleImportClosure(root, ["cli/lib/client.mjs", "cli/lib/escape.mjs"])
        .missing,
    ).toEqual([
      { path: "cli/lib/contracts/health.mjs", importer: "cli/lib/client.mjs" },
      { path: "../outside.mjs", importer: "cli/lib/escape.mjs" },
    ]);
  });
});

describe("payload closure drift", () => {
  beforeEach(() => {
    write("cli/lib/server.mjs", `import "./client.mjs";`);
    write("cli/lib/client.mjs", `import "./contracts/health.mjs";`);
    write("cli/lib/contracts/health.mjs");
    write("cli/lib/retired.mjs");
  });

  it("accepts a list that is exactly the closure of its roots", () => {
    expect(
      payloadClosureDrift(root, {
        roots: ["cli/lib/server.mjs"],
        listed: [
          "cli/lib/server.mjs",
          "cli/lib/client.mjs",
          "cli/lib/contracts/health.mjs",
        ],
      }),
    ).toEqual({});
  });

  it("names unlisted imports, unreachable and duplicated entries", () => {
    expect(
      payloadClosureDrift(root, {
        roots: ["cli/lib/server.mjs"],
        listed: [
          "cli/lib/server.mjs",
          "cli/lib/client.mjs",
          "cli/lib/retired.mjs",
          "cli/lib/server.mjs",
        ],
      }),
    ).toEqual({
      unlisted: [
        { path: "cli/lib/contracts/health.mjs", importer: "cli/lib/client.mjs" },
      ],
      unreachable: ["cli/lib/retired.mjs"],
      duplicated: ["cli/lib/server.mjs"],
    });
  });
});
