import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

// A job that calls a reusable workflow grants it at most its own token
// permissions. GitHub refuses to start the whole run, on every event, when the
// called workflow asks for more, also only at its top level: "requesting
// 'contents: read', but is only allowed 'contents: none'" (#1910).
const directory = new URL("../.github/workflows/", import.meta.url);
const workflows = Object.fromEntries(
  readdirSync(directory)
    .filter((file) => file.endsWith(".yml"))
    .map((file) => [file, parse(readFileSync(new URL(file, directory), "utf8"))]),
);
const LEVELS = ["none", "read", "write"];
const level = (permissions, scope) => LEVELS.indexOf(permissions?.[scope] ?? "none");

const calls = Object.entries(workflows).flatMap(([file, workflow]) =>
  Object.entries(workflow.jobs ?? {})
    .filter(([, job]) => job.uses?.startsWith("./.github/workflows/"))
    .map(([name, job]) => [`${file} ${name}`, job.permissions ?? workflow.permissions, job.uses.split("/").at(-1)]),
);

describe("permissions of called workflows", () => {
  it("finds every call of a reusable workflow", () => {
    expect(calls.map(([caller]) => caller)).toEqual(
      expect.arrayContaining(["windows-desktop.yml report", "public-repository.yml dependency-advisories"]),
    );
  });

  it.each(calls)("%s grants what the called workflow asks for", (_, granted, called) => {
    const workflow = workflows[called];
    expect(workflow, called).toBeDefined();
    expect(typeof granted, "granted as a map of scopes").toBe("object");
    const requests = [workflow.permissions, ...Object.values(workflow.jobs).map((job) => job.permissions)].filter(Boolean);
    expect(requests.length, called).toBeGreaterThan(0);
    for (const requested of requests) {
      for (const scope of Object.keys(requested)) {
        expect(level(granted, scope), `${called} asks for ${scope}: ${requested[scope]}`).toBeGreaterThanOrEqual(
          level(requested, scope),
        );
      }
    }
  });
});
