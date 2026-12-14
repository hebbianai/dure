import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import {
  parseUiCaptureArguments,
  UI_CAPTURE_FIXTURES,
  uiCaptureFileName,
  uiCaptureFixtureList,
} from "./ui-capture-plan.mjs";

const repoRoot = resolve(import.meta.dirname, "../../..");

describe("ui:capture arguments", () => {
  it("captures a fixture alone, or before and after a change", () => {
    expect(parseUiCaptureArguments(["app"])).toEqual({ fixture: "app", before: null });
    expect(parseUiCaptureArguments(["app", "--before"])).toEqual({
      fixture: "app",
      before: { ref: null },
    });
    expect(parseUiCaptureArguments(["app", "--before", "v0.2.120"])).toEqual({
      fixture: "app",
      before: { ref: "v0.2.120" },
    });
  });

  it("lists the fixtures and explains itself", () => {
    expect(parseUiCaptureArguments(["--list"])).toEqual({ list: true });
    expect(parseUiCaptureArguments(["--help"])).toEqual({ help: true });
    expect(uiCaptureFixtureList().split("\n")).toHaveLength(
      Object.keys(UI_CAPTURE_FIXTURES).length,
    );
    expect(uiCaptureFixtureList()).toMatch(/^app {2,}The whole app/);
  });

  it("refuses what it cannot capture, naming what it can", () => {
    expect(() => parseUiCaptureArguments([])).toThrow(/Name a fixture/);
    expect(() => parseUiCaptureArguments(["--before"])).toThrow(/Name a fixture/);
    expect(() => parseUiCaptureArguments(["settings"])).toThrow(
      /no fixture named settings\. Fixtures: app, /,
    );
    expect(() => parseUiCaptureArguments(["toString"])).toThrow(/no fixture named/);
    expect(() => parseUiCaptureArguments(["app", "--after"])).toThrow(/Unexpected arguments/);
    expect(() => parseUiCaptureArguments(["app", "--before", "--list"])).toThrow(
      /Unexpected arguments/,
    );
    expect(() => parseUiCaptureArguments(["app", "--before", "a", "b"])).toThrow(
      /Unexpected arguments/,
    );
  });
});

describe("ui:capture fixtures", () => {
  it("are pages of this checkout", () => {
    for (const [name, { page, viewport }] of Object.entries(UI_CAPTURE_FIXTURES)) {
      expect(existsSync(resolve(repoRoot, page)), name).toBe(true);
      expect(viewport.width * viewport.height, name).toBeGreaterThan(0);
    }
  });

  it("name a single capture by theme and a comparison by stage", () => {
    expect(uiCaptureFileName(null, "dark")).toBe("dark.png");
    expect(uiCaptureFileName("before", "light")).toBe("before-light.png");
    expect(uiCaptureFileName("after", "dark")).toBe("after-dark.png");
  });
});
