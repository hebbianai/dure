import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { issueTitles, teamProgress } from "../work-side.fixture-issues.ts";
import {
  parseUiCaptureArguments,
  UI_CAPTURE_FIXTURES,
  uiCaptureFileName,
  uiCaptureFixtureList,
  uiCaptureViews,
} from "./ui-capture-plan.mjs";

const repoRoot = resolve(import.meta.dirname, "../../..");

describe("ui:capture arguments", () => {
  it("shows a project awaiting renewed server access in both widths", () => {
    for (const fixture of ["apps-server", "apps-server-narrow"]) {
      const views = uiCaptureViews(UI_CAPTURE_FIXTURES[fixture]);
      for (const scene of ["server-key-changed", "server-key-changed-ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  });

  it("shows push decisions and the company notice in English and Korean", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["git-push"]);
    for (const state of ["public", "unknown", "internal", "force", "force-checking"]) {
      for (const lang of ["en", "ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene: `${state}-${lang}`, theme });
      }
    }
  });

  it("shows what an update brought in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["whats-new"]);
    for (const scene of ["line", "three", "internal", "narrow", "settings"]) {
      for (const lang of ["", "-ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene: scene + lang, theme });
      }
    }
  });

  it("captures phone access in English and Korean in the dark", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["phone-access"]);
    for (const scene of ["en", "ko"]) expect(views).toContainEqual({ scene, theme: "dark" });
  });

  it("shows one and five findings and the longest translations in narrow New", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-new"]);
    for (const scene of ["cloud-one", "cloud-five", ...["en", "es", "fr", "ja", "ko", "pt", "zh"].map((lang) => `cloud-five-narrow-${lang}`)]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

  it("shows a refused cloud start in Work New in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-new"]);
    for (const scene of ["cloud-refused", "cloud-refused-long-ko"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

  it("shows removal pauses after setup in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["backend-setup-paused"]);
    for (const lang of ["en", "ko"]) {
      for (const state of ["one", "many"]) {
        const scene = `setup-paused-${state}-${lang}`;
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  });

  it("captures the single interface in both languages and themes", () => {
    const fixture = UI_CAPTURE_FIXTURES["one-interface"];
    const views = uiCaptureViews(fixture);
    for (const lang of ["en", "ko"]) {
      expect(fixture.viewportForScene(`narrow-${lang}`)).toEqual(fixture.viewportForScene(`menu-${lang}`));
    }
    for (const scene of [
      "toolbar", "narrow", "menu", "new", "other", "windows", "title", "more", "schedule",
      "environment", "terminal", "appearance", "general", "goal", "empty-goal", "goal-menu", "work-goal-menu",
    ]) {
      for (const lang of ["en", "ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene: `${scene}-${lang}`, theme });
      }
    }
  });

  it("captures each restart decision in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["pane-restart"]);
    for (const state of ["rest", "working", "ssh", "turn", "background", "older", "terminal"]) {
      for (const lang of ["en", "ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene: "restart-" + state + "-" + lang, theme });
      }
    }
  });

  it("shows the Work digest deadline in English and Korean, wide and narrow", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-digest"]);
    for (const scene of ["digest", "digest-ko", "digest-narrow", "digest-narrow-ko"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

  it("captures provider rules and a saved Hermes bypass in both themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["permission-words"]);
    for (const scene of ["settings-off", "settings-on", "permissions-goose", "permissions-claude", "permissions-oh-my-pi"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

  it("shows a slow server in the agent transcript in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-conversation-wait"]);
    for (const scene of ["transcript", "transcript-ko"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

  it("shows the first screen before the backend answers, after it, and after a failed start", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-backend-start"]);
    for (const scene of ["starting", "up", "failed"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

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

it("shows schedule pauses and their runs in both languages, widths and themes", () => {
  for (const [name, width] of [["schedule-pauses", 1000], ["schedule-pauses-narrow", 360]]) {
    const fixture = UI_CAPTURE_FIXTURES[name];
    expect(fixture?.viewport.width).toBe(width);
    expect(uiCaptureViews(fixture)).toEqual(
      ["schedules", "schedules-ko", "runs", "runs-ko"]
        .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
    );
  }
});

it.each([960, 360])("shows Gemini setup at %i in both languages and themes", (width) => {
  const fixture = UI_CAPTURE_FIXTURES[`gemini-extension-${width}`];
  expect(fixture?.viewport.width).toBe(width);
  expect(uiCaptureViews(fixture)).toEqual(
    ["en", "ko"].flatMap((lang) => ["local", "server", "terminal", "cancelled", "installed", "settings"]
      .flatMap((state) => ["light", "dark"].map((theme) => ({ scene: `${state}-${lang}`, theme })))),
  );
});

describe("ui:capture fixtures", () => {
  it("captures given and declined secret replies in English and Korean", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-secret"]);
    for (const scene of ["held", "declined", "held-ko", "declined-ko"]) {
      expect(views).toContainEqual({ scene, theme: "dark" });
    }
  });

  it("shows short, folded, open and notice queues in a full and a small chat pane", () => {
    for (const [name, width, height] of [["chat-queue", 760, 480], ["chat-queue-narrow", 320, 400]]) {
      const fixture = UI_CAPTURE_FIXTURES[name];
      expect(fixture?.viewport).toEqual({ width, height });
      expect(uiCaptureViews(fixture)).toEqual(
        ["queue-3", "queue-12", "queue-12-open", "queue-120-open", "queue-notice"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("captures both faster model offers and a CPU default in both themes", () => {
    for (const [name, scenes] of [
      ["chat-dictation", ["download", "installed"]],
      ["settings-dictation", ["cpu"]],
    ]) {
      const views = uiCaptureViews(UI_CAPTURE_FIXTURES[name]);
      for (const scene of scenes) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  });

  it("captures Work suggested replies at both widths and in both themes", () => {
    const fixture = UI_CAPTURE_FIXTURES["work-questions"];
    const views = uiCaptureViews(fixture);
    for (const state of ["choices", "choices-long", "choices-sent", "choices-refused", "choices-ko"]) {
      for (const scene of [state, `${state}-narrow`]) {
        const viewport = fixture.viewportForScene?.(scene) ?? fixture.viewport;
        expect(viewport.width).toBe(scene === state ? 900 : 400);
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  });

  it("shows the Work limit warning beside a folder question at three window widths", () => {
    for (const width of [1440, 1000, 720]) {
      const fixture = UI_CAPTURE_FIXTURES[`work-corner-${width}`];
      expect(fixture?.viewport.width).toBe(width);
      expect(uiCaptureViews(fixture)).toEqual(
        ["light", "dark"].map((theme) => ({ scene: "limit-corner", theme })),
      );
    }
  });

  it("shows setup and its terminal in both themes, including narrow French accounts", () => {
    for (const width of [720, 320]) {
      const fixture = UI_CAPTURE_FIXTURES[width === 320 ? "accounts-setup-narrow" : "accounts-setup"];
      expect(fixture?.viewport.width).toBe(width);
      expect(uiCaptureViews(fixture)).toEqual(
        (width === 320 ? ["en", "ko", "fr"] : ["en", "ko", "dialog", "keep", "keep-ko", "keep-menu", "keep-menu-ko"]).flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows the context ring and its tooltip in wide and narrow Chats", () => {
    for (const width of [760, 320]) {
      const fixture = UI_CAPTURE_FIXTURES[width === 320 ? "chat-context-narrow" : "chat-context"];
      expect(fixture?.viewport.width).toBe(width);
      expect(uiCaptureViews(fixture)).toEqual(
        ["context-none", "context-12", "context-62", "context-85", "context-100", "context-tooltip"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows the messages behind a handover, at 380 px in every language", () => {
    const { viewport, scenes } = UI_CAPTURE_FIXTURES["agent-kept-messages-narrow"];
    expect(viewport.width).toBe(380);
    for (const lang of ["en", "es", "fr", "ja", "ko", "pt", "zh"]) {
      expect(scenes).toContain(`uncertain-${lang}`);
      expect(scenes).toContain(`other-${lang}`);
    }
    expect(UI_CAPTURE_FIXTURES["agent-kept-messages"].scenes).toContain("long");
  });

  it("shows the Markdown diagram and source at both panel widths in both themes", () => {
    for (const width of [380, 960]) {
      const fixture = UI_CAPTURE_FIXTURES[width === 380 ? "markdown-svg-narrow" : "markdown-svg"];
      expect(fixture?.viewport.width).toBe(width);
      expect(uiCaptureViews(fixture)).toEqual(
        ["picture", "source", "wide", "tall"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows the old Host update in the large window in both languages, widths and themes", () => {
    for (const width of [1100, 720]) {
      const fixture = UI_CAPTURE_FIXTURES[`agent-update-${width}`];
      expect(fixture?.viewport.width).toBe(width);
      expect(uiCaptureViews(fixture)).toEqual(
        ["large-update-en", "large-update-ko"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows the hint on hiding the agent update progress, running and stopped, in both languages, widths and themes", () => {
    for (const name of ["agent-update-progress", "agent-update-progress-narrow"]) {
      const fixture = UI_CAPTURE_FIXTURES[name];
      expect(fixture?.viewport.width).toBe(name.endsWith("narrow") ? 380 : 1100);
      expect(uiCaptureViews(fixture)).toEqual(
        ["update-running-en", "update-stopped-en", "update-running-ko", "update-stopped-ko"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows unstaffed issues and claimed jobs in Work in both themes", () => {
    for (const [fixture, scenes] of Object.entries({
      "work-unfinished": ["claim", "claim-four", "claim-interrupted", "claim-ended", "claim-long", "claim-four-ko"],
      "work-side": ["team-progress", "team-progress-narrow", "team-progress-ko", "team-solo"],
    })) {
      const views = uiCaptureViews(UI_CAPTURE_FIXTURES[fixture]);
      for (const scene of scenes) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  });

  it("pairs an unstaffed title with the claimed agent that asks a question in team-progress", () => {
    const lead = { id: "lead" };
    const waiting = { id: "token-migration" };
    const { agents, items } = teamProgress(false, 1, lead, { id: "runner" }, waiting);
    expect(agents).toContain(waiting);
    expect(items).toContainEqual(expect.objectContaining({ issue: "410", lead: lead.id, owner: waiting.id }));
    const unstaffed = items.find((item) => item.state === "no_worker");
    expect(issueTitles[unstaffed.issue]).toBe("Refresh expired tokens");
  });

  it("shows command messages in both languages at the minimum and a wider window size", () => {
    for (const width of [900, 1200]) {
      const fixture = UI_CAPTURE_FIXTURES[width === 900 ? "backend-commands-narrow" : "backend-commands"];
      expect(fixture?.viewport.width).toBe(width);
      for (const lang of ["en", "ko"]) {
        for (const state of ["on", "off", "shared", "shared-off", "paired", "absent"]) {
          expect(uiCaptureViews(fixture)).toContainEqual({ scene: `commands-${lang}-${state}`, theme: "dark" });
        }
      }
    }
  });

  it("covers both transcript lengths, languages, widths and themes for resting terminals in Work", () => {
    for (const name of ["work-resting", "work-resting-narrow"]) {
      const fixture = UI_CAPTURE_FIXTURES[name];
      expect(fixture?.viewport.width).toBe(name.endsWith("narrow") ? 440 : 1100);
      expect(uiCaptureViews(fixture)).toEqual(
        ["work-resting-short", "work-resting-long", "work-resting-short-ko", "work-resting-long-ko"]
          .flatMap((scene) => ["light", "dark"].map((theme) => ({ scene, theme }))),
      );
    }
  });

  it("shows unlisted namesakes in Work search in both languages and themes", () => {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES["work-search"]);
    for (const scene of ["unlisted", "unlisted-ko", "same-day", "same-day-ko"]) {
      for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
    }
  });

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

  it("capture each scene a page names, by its name, and a page of one once", () => {
    expect(uiCaptureViews(UI_CAPTURE_FIXTURES.app)).toEqual([
      { scene: null, theme: "light" },
      { scene: null, theme: "dark" },
    ]);
    expect(uiCaptureViews(UI_CAPTURE_FIXTURES["ssh-config-routes"])).toContainEqual({
      scene: "dialog-refused",
      theme: "dark",
    });
    expect(uiCaptureViews(UI_CAPTURE_FIXTURES["chat-cloud"])).toContainEqual({
      scene: "cloud_refused_followup",
      theme: "light",
    });
    for (const scene of ["cloud_private", "cloud_private_all", "cloud_left_out"])
      for (const variant of ["", "-ko", "-narrow", "-narrow-ko"])
        for (const theme of ["light", "dark"])
          expect(uiCaptureViews(UI_CAPTURE_FIXTURES["chat-cloud-private"])).toContainEqual({ scene: scene + variant, theme });
    expect(uiCaptureFileName(null, "light", "few")).toBe("few-light.png");
    expect(uiCaptureFileName("before", "dark", "few")).toBe("before-few-dark.png");
    for (const [name, fixture] of Object.entries(UI_CAPTURE_FIXTURES)) {
      const files = uiCaptureViews(fixture).map(({ scene, theme }) =>
        uiCaptureFileName("after", theme, scene),
      );
      expect(new Set(files).size, name).toBe(files.length);
    }
  });
});

it("shows the waiting conversation and every review card at both widths in English and Korean", () => {
  for (const [name, width] of [["project-readers", 720], ["project-readers-narrow", 380]]) {
    const fixture = UI_CAPTURE_FIXTURES[name];
    expect(fixture.viewport.width).toBe(width);
    const views = uiCaptureViews(fixture);
    for (const scene of ["files", "long", "reason", "moved", "refused", "read-only", "list"]) {
      for (const lang of ["en", "ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene: scene + "-" + lang, theme });
      }
    }
  }
});

it("shows project readers and Team reviews at both widths", () => {
  for (const [name, width] of [["project-readers", 720], ["project-readers-narrow", 380]]) {
    const fixture = UI_CAPTURE_FIXTURES[name];
    expect(fixture.viewport.width).toBe(width);
    for (const scene of ["settings-en", "team-en", "settings-ko", "team-ko"]) {
      expect(fixture.scenes).toContain(scene);
    }
  }
});

it("covers Add by address at both widths in English and Korean", () => {
  for (const fixture of ["apps-custom", "apps-custom-narrow"]) {
    const views = uiCaptureViews(UI_CAPTURE_FIXTURES[fixture]);
    for (const state of ["custom-preview", "custom-granted", "custom-rule", "custom-refused", "custom-signin-host"]) {
      for (const scene of [state, state + "-ko"]) {
        for (const theme of ["light", "dark"]) expect(views).toContainEqual({ scene, theme });
      }
    }
  }
});

it("captures Work Pinned drag reorder, drag-to-pin, and row menu in light and dark", () => {
  const fixture = UI_CAPTURE_FIXTURES["work-pinned-reorder"];
  expect(fixture?.viewport).toEqual({ width: 304, height: 500 });
  expect(fixture?.viewportForScene("menu")).toEqual({ width: 520, height: 560 });
  expect(uiCaptureViews(fixture)).toEqual(
    ["drag-reorder", "drag-pin", "menu"].flatMap((scene) =>
      ["light", "dark"].map((theme) => ({ scene, theme })),
    ),
  );
});
