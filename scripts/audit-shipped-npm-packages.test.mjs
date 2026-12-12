import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  hidingSettings,
  judgeAdvisories,
  parseArguments,
  parseReport,
} from "./audit-shipped-npm-packages.mjs";

function advisory(id, severity) {
  return {
    findings: [{ version: "1.2.3", paths: [".>parent>child"] }],
    github_advisory_id: id,
    module_name: "child",
    patched_versions: ">=1.2.4",
    severity,
    title: "a title",
  };
}

const high = "GHSA-hhhh-hhhh-hhhh";
const critical = "GHSA-cccc-cccc-cccc";
const moderate = "GHSA-mmmm-mmmm-mmmm";
const report = {
  advisories: {
    1: advisory(high, "high"),
    2: advisory(critical, "critical"),
    3: advisory(moderate, "moderate"),
  },
  metadata: { totalDependencies: 3 },
};
const ids = (advisories) => advisories.map(({ id }) => id);

describe("npm advisories of shipped packages", () => {
  it("blocks on high and critical ones and only lists the others", () => {
    const { blocking, others } = judgeAdvisories(report, new Set());
    expect(ids(blocking)).toEqual([high, critical]);
    expect(ids(others)).toEqual([moderate]);
    expect(blocking[0].line).toContain("child@1.2.3 (fixed in >=1.2.4): a title");
    expect(blocking[0].line).toContain(".>parent>child");
  });

  it("lets an exception cover its own advisory alone, and names one nothing needs", () => {
    const { blocking, unneeded } = judgeAdvisories(
      report,
      new Set([critical, "GHSA-gone-gone-gone"]),
    );
    expect(ids(blocking)).toEqual([high]);
    expect(unneeded).toEqual(["GHSA-gone-gone-gone"]);
  });

  it("never takes a registry's error for a clean report", () => {
    expect(parseReport(JSON.stringify(report))).toEqual(report);
    for (const output of [
      "",
      "upstream timed out",
      "null",
      JSON.stringify({ error: { code: "ERR_PNPM_AUDIT_BAD_RESPONSE" } }),
      JSON.stringify({ advisories: {} }),
      // A report about no package at all says nothing either.
      JSON.stringify({ advisories: {}, metadata: { totalDependencies: 0 } }),
    ]) {
      expect(parseReport(output), output).toBeNull();
    }
  });

  it.each([
    ["pnpm-workspace.yaml", "auditConfig:\n  ignoreGhsas:\n    - GHSA-hhhh-hhhh-hhhh\n"],
    ["package.json", '{ "pnpm": { "auditConfig": { "ignoreCves": [] } } }'],
  ])("refuses a tree whose %s hides advisories", (name, contents) => {
    const directory = mkdtempSync(join(tmpdir(), "dure-npm-audit-"));
    try {
      writeFileSync(join(directory, "package.json"), "{}");
      expect(hidingSettings(directory)).toBeUndefined();
      writeFileSync(join(directory, name), contents);
      expect(hidingSettings(directory)).toBe(join(directory, name));
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it("refuses an exception that names no advisory", () => {
    expect(parseArguments(["mobile", "--ignore", high])).toEqual({
      directory: "mobile",
      ignored: new Set([high]),
    });
    for (const input of [
      [],
      ["--ignore", high],
      ["mobile", "--ignore"],
      ["mobile", "--ignore", "high"],
      ["mobile", "--allow", high],
    ]) {
      expect(() => parseArguments(input), input.join(" ")).toThrow();
    }
  });
});
