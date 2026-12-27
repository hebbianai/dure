import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { projectWords, selectProject, wholeProjectId } from "../cli/lib/project-selector.mjs";

const hex = (seed) => seed.repeat(8).slice(0, 64);
const project = (id, displayName) => ({ id, displayName, rootId: `root_${"a".repeat(32)}`, repositoryId: `repo_${"b".repeat(32)}` });
const APP = hex("711e9f4d");
const DOCS = hex("4cce086b");
const TOOLS = hex("4cce08ff");
const PROJECTS = [project(DOCS, "docs"), project(TOOLS, "tools"), project(APP, "app"), project("dure", "Dure")];

describe("selectProject", () => {
  it.each([
    ["its whole ID", APP, APP],
    ["a slug ID", "dure", "dure"],
    ["its name", "tools", TOOLS],
    ["the name of a slug ID", "Dure", "dure"],
    ["a beginning of 6 or more characters", "711e9f", APP],
    ["a longer beginning", DOCS.slice(0, 20), DOCS],
  ])("selects a project by %s", (_, typed, projectId) => {
    expect(selectProject(PROJECTS, typed).projectId).toBe(projectId);
  });

  it("keeps what fits none, and a beginning shorter than 6 characters, as typed", () => {
    expect(selectProject(PROJECTS, "gone")).toEqual({ projectId: "gone", word: "gone" });
    expect(selectProject(PROJECTS, "711e9")).toEqual({ projectId: "711e9", word: "711e9" });
  });

  it("takes a name before a beginning, and a whole ID before a name", () => {
    const named = [...PROJECTS, project(hex("0abc1234"), "711e9f4d")];
    expect(selectProject(named, "711e9f4d").projectId).toBe(hex("0abc1234"));
    const impostor = [...PROJECTS, project(hex("0abc1234"), APP)];
    expect(selectProject(impostor, APP).projectId).toBe(APP);
  });

  it("refuses a name two projects share, and a beginning that fits two, naming each by its ID", () => {
    const twins = [...PROJECTS, project(hex("0abc1234"), "app")];
    expect(selectProject(twins, "app")).toEqual({ error: { code: "backend_projects_request_invalid",
      message: "2 projects are named app. Retry with one of them:\n  711e9f4d  app\n  0abc1234  app" } });
    expect(selectProject(PROJECTS, "4cce08").error?.message).toBe(
      "2 projects begin with 4cce08. Retry with one of them:\n  4cce086b  docs\n  4cce08ff  tools");
  });
});

describe("projectWords", () => {
  it("names a project by its name, or by its ID where the name doesn't select it alone", () => {
    const word = projectWords([...PROJECTS, project(hex("0abc1234"), "docs"), project(hex("99990000"), "--all")]);
    expect(word(APP)).toBe("app");
    expect(word(DOCS)).toBe("4cce086b");
    expect(word(hex("99990000"))).toBe("99990000");
    expect(word("dure")).toBe("Dure");
  });

  it("shows a beginning long enough to tell two IDs apart, and an ID it can't shorten whole", () => {
    const close = [project(hex("4cce086b"), "x"), project(`4cce086b${"0".repeat(56)}`, "x"), project("project-0123456789ab", "x")];
    const word = projectWords(close);
    expect(word(close[0].id)).toBe("4cce086b4");
    expect(word(close[1].id)).toBe("4cce086b0");
    expect(word("project-0123456789ab")).toBe("project-0123456789ab");
  });
});

describe("wholeProjectId", () => {
  const listing = (capabilities) => {
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, complete: true,
      projects: [...PROJECTS].sort((one, other) => one.id.localeCompare(other.id)) } }));
    return { backend: { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } }, requestBackend };
  };

  it("reads the backend's projects once to select one by name", async () => {
    const scope = listing(["projects.list"]);
    expect(await wholeProjectId("tools", scope)).toEqual({ projectId: TOOLS, word: "tools" });
    expect(scope.requestBackend).toHaveBeenCalledOnce();
    expect(scope.requestBackend.mock.calls[0][1].operation).toBe("projects.list");
  });

  it("keeps what was typed, asking nothing, from a backend that can't list its projects or for no project", async () => {
    const scope = listing([]);
    expect(await wholeProjectId("tools", scope)).toEqual({ projectId: "tools", word: "tools" });
    expect(await wholeProjectId(undefined, listing(["projects.list"]))).toEqual({ projectId: undefined, word: undefined });
    expect(scope.requestBackend).not.toHaveBeenCalled();
  });

  it("still falls back after 2.5 seconds outside Run previews", async () => {
    const scope = listing(["projects.list"]);
    scope.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_timeout"));
    expect(await wholeProjectId("tools", scope)).toEqual({ projectId: "tools", word: "tools" });
    expect(scope.requestBackend.mock.calls[0][2].deadlineMs).toBe(2_500);
  });

  it("keeps what was typed when the list can't be read", async () => {
    const scope = listing(["projects.list"]);
    scope.requestBackend.mockRejectedValue(new Error("unreachable"));
    expect(await wholeProjectId("tools", scope)).toEqual({ projectId: "tools", word: "tools" });
  });
});
