import { existsSync, readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { versionCommitMessage } from "./lib/release-version-floor.mjs";
import { PROOF_RECIPE, windowsReleaseInputs } from "./windows-release-inputs.mjs";

const repository = "hebbianai/dure";
const root = new URL("../", import.meta.url);
const workflow = (file) => parse(readFileSync(new URL(`.github/workflows/${file}`, root), "utf8"));
const WORKFLOW_SHA = "a".repeat(40);
const RELEASE_SHA = "b".repeat(40);
const SOURCE_SHA = "d".repeat(40);

/** A GitHub with one release run (100) of v1.2.3 and the given nights, newest first.
 * `source` is how main compares with the release's source. */
function gitHub({
  nights = [{ id: 7, recipe: "same" }],
  run = {},
  supply = {},
  others = [],
  tagType = "commit",
  source = "ahead",
  published = [],
} = {}) {
  const linux = { id: 900, name: "linux-packages-v1.2.3-supply", expired: false, workflow_run: { id: 100 }, ...supply };
  const recipes = new Map([[RELEASE_SHA, "same"], ...nights.map(({ id, recipe }) => [`night-${id}`, recipe])]);
  const routes = {
    "actions/runs/100": {
      repository: { full_name: repository },
      path: ".github/workflows/release.yml",
      event: "workflow_dispatch",
      head_branch: "main",
      head_sha: "c".repeat(40),
      ...run,
    },
    "actions/artifacts?name=linux-packages-v1.2.3-supply&per_page=100": { artifacts: [...others, linux] },
    "actions/runs/200": { repository: { full_name: repository }, path: ".github/workflows/linux-desktop.yml", event: "pull_request" },
    [`compare/${"c".repeat(40)}...${WORKFLOW_SHA}`]: { status: "ahead" },
    "git/ref/tags/v1.2.3": { object: { type: tagType, sha: RELEASE_SHA } },
    "git/matching-refs/tags/v": ["v1.2.2", "v1.2.3"].map((tag) => ({ ref: `refs/tags/${tag}` })),
    [`commits/${RELEASE_SHA}`]: {
      parents: [{ sha: SOURCE_SHA }],
      commit: { message: versionCommitMessage("v1.2.3", "100").trim() },
    },
    ...Object.fromEntries(
      ["v1.2.2", "v1.2.4"].map((tag) => [`git/ref/tags/${tag}`, { object: { type: "commit", sha: "e".repeat(40) } }]),
    ),
    [`commits/${"e".repeat(40)}`]: { parents: [{ sha: "f".repeat(40) }], commit: { message: "release: another" } },
    [`compare/${SOURCE_SHA}...main`]: { status: source, base_commit: { sha: SOURCE_SHA } },
    [`compare/${"f".repeat(40)}...${SOURCE_SHA}`]: { status: "behind", base_commit: { sha: "f".repeat(40) } },
    "releases?per_page=100&page=1": published.map((tag_name) => ({ tag_name, draft: false })),
    "actions/workflows/windows-desktop.yml/runs?event=schedule&branch=main&per_page=10": {
      workflow_runs: nights.map(({ id }) => ({ id, head_sha: `night-${id}` })),
    },
    ...Object.fromEntries(
      nights.map(({ id, expired = false, name = `windows-desktop-supply-${id}` }) => [
        `actions/runs/${id}/artifacts?per_page=100`,
        { artifacts: [{ id: id * 10, name, expired }] },
      ]),
    ),
  };
  return (route) => {
    const local = route.slice(`repos/${repository}/`.length);
    const [, file, commit] = /^contents\/(.+)\?ref=(.+)$/.exec(local) ?? [];
    if (file) return { sha: `${file} ${recipes.get(commit)}` };
    if (!(local in routes)) throw new Error(`unexpected route ${route}`);
    return routes[local];
  };
}
const find = (github, asked = { releaseRun: "100" }) =>
  windowsReleaseInputs({ api: gitHub(github), repository, workflowSha: WORKFLOW_SHA, ...asked });

describe("the inputs of a release's Windows build", () => {
  const found = {
    tag: "v1.2.3",
    sha: RELEASE_SHA,
    "helpers-artifact": 900,
    "helpers-run": 100,
    "proof-artifact": 70,
    "proof-run": 7,
  };

  it("are the same for the finished release run and for its tag", () => {
    expect(find({})).toEqual(found);
    expect(find({}, { tag: "v1.2.3" })).toEqual(found);
  });

  it("take the newest night that keeps a proof of the release's own recipe", () => {
    const nights = [
      { id: 9, recipe: "changed since" },
      { id: 8, recipe: "same", expired: true },
      { id: 6, recipe: "same", name: "windows-x64-installer-6" },
      { id: 5, recipe: "same" },
      { id: 4, recipe: "same" },
    ];
    expect(find({ nights })).toMatchObject({ "proof-artifact": 50, "proof-run": 5 });
  });

  it("say what to do when no night has a proof of the recipe yet", () => {
    for (const nights of [[], [{ id: 9, recipe: "changed since" }]]) {
      expect(() => find({ nights })).toThrow("gh workflow run windows-release.yml -f tag=v1.2.3");
    }
  });

  it("refuse a supply that no release on main made", () => {
    for (const run of [{ path: ".github/workflows/linux-desktop.yml" }, { head_branch: "topic" }, { event: "push" }]) {
      expect(() => find({ run }), JSON.stringify(run)).toThrow("not a release.yml dispatch on main");
    }
    // One of the same name from another run does not hide the release's own.
    const others = [{ id: 901, name: "linux-packages-v1.2.3-supply", expired: false, workflow_run: { id: 200 } }];
    expect(find({ others }, { tag: "v1.2.3" })).toEqual(found);
  });

  it("skip a draft of a branch, also when its files are gone", () => {
    for (const supply of [{}, { expired: true }]) {
      expect(find({ source: "diverged", supply })).toEqual({ skip: expect.stringContaining("not in main's history") });
    }
    // Not a release of main that runs again after a later one was published.
    expect(find({ published: ["v1.2.4"] })).toMatchObject({ tag: "v1.2.3" });
    // Whoever names such a tag by hand is told why.
    expect(() => find({ source: "diverged" }, { tag: "v1.2.3" })).toThrow("not in main's history");
  });

  it("fail, and skip nothing, when GitHub can't be read or no tag names the run", () => {
    const api = gitHub();
    const broken = (route) => {
      if (route.includes("...main")) throw new Error("HTTP 502");
      return api(route);
    };
    const asked = { repository, workflowSha: WORKFLOW_SHA };
    expect(() => windowsReleaseInputs({ api: broken, ...asked, releaseRun: "100" })).toThrow("HTTP 502");
    const garbled = (route) => (route.includes("...main") ? { message: "?" } : api(route));
    expect(() => windowsReleaseInputs({ api: garbled, ...asked, releaseRun: "100" })).toThrow();
    expect(() => windowsReleaseInputs({ api, ...asked, releaseRun: "101" })).toThrow("No release tag names the run 101");
  });

  it("refuse an expired supply, a tag that is no commit, and anything but a run ID or a release tag", () => {
    expect(() => find({ supply: { expired: true } })).toThrow("No Linux supply of the release v1.2.3: none is kept");
    expect(() => find({ supply: { expired: true } }, { tag: "v1.2.3" })).toThrow("No Linux supply of the release v1.2.3: none is kept");
    expect(() => find({ tagType: "tag" })).toThrow("not a tag on a commit");
    for (const asked of [{}, { releaseRun: "" }, { releaseRun: "1/../2" }, { tag: "main" }, { tag: "v1.2.3&x=y" }]) {
      expect(() => find({}, asked), JSON.stringify(asked)).toThrow("Name a release run");
    }
  });

  it("compare the files that hold the pins of a proof's receipt", () => {
    const [pins, receipt] = PROOF_RECIPE.map((file) => readFileSync(new URL(file, root), "utf8"));
    expect(pins).toContain("MAC_ZIG_ARCHIVE_SHA256: &str");
    expect(receipt).toContain("const V5_EXACT_FIELDS");
    // Every pin that the check for Windows compares is one of these two files' own.
    expect(receipt.match(/^use crate::(\w+)/gm)).toEqual(["use crate::exact_pin_build"]);
  });
});

describe("the Windows build of a release", () => {
  const release = workflow("windows-release.yml");
  const build = workflow("windows-desktop-build.yml");
  const checks = workflow("windows-desktop-checks.yml");
  const evaluate = (source, context) =>
    runInNewContext(
      source
        .replace(/^\$\{\{\s*|\s*\}\}$/g, "")
        .replaceAll("needs.*.result", "results")
        // GitHub reads a missing property as null. A quoted text stays as it is.
        .replace(/'[^']*'|([\w\]])\.(?=[A-Za-z_])/g, (match, before) => (before ? `${before}?.` : match)),
      { always: () => true, contains: (list, value) => list.includes(value), ...context },
    );
  const finished = (changes = {}) => ({
    repository,
    event_name: "workflow_run",
    event: {
      workflow_run: {
        conclusion: "success",
        head_branch: "main",
        event: "workflow_dispatch",
        path: ".github/workflows/release.yml",
        head_repository: { full_name: repository },
        ...changes,
      },
    },
  });
  const starts = (github) => evaluate(release.jobs.inputs.if, { github });

  it("starts after a finished release and for a tag, and for nothing else", () => {
    expect(Object.keys(release.on)).toEqual(["workflow_run", "workflow_dispatch"]);
    expect(release.on.workflow_run).toEqual({ workflows: [workflow("release.yml").name], types: ["completed"] });
    expect(starts(finished())).toBe(true);
    expect(starts({ repository, event_name: "workflow_dispatch", event: {} })).toBe(true);
    for (const changes of [{ conclusion: "failure" }, { head_branch: "topic" }, { event: "push" }, { path: "other.yml" }]) {
      expect(starts(finished(changes)), JSON.stringify(changes)).toBe(false);
    }
    expect(starts({ ...finished(), repository: "someone/dure" })).toBe(false);
  });

  it("builds nothing for a skipped draft, and opens no issue", () => {
    const { inputs, installer, report } = release.jobs;
    const found = (tag) => ({ needs: { inputs: { outputs: { tag } } }, steps: { inputs: { outputs: { tag } } } });
    expect(evaluate(installer.if, found("v1.2.3"))).toBe(true);
    expect(evaluate(installer.if, found(""))).toBe(false);
    const after = inputs.steps.slice(inputs.steps.findIndex(({ id }) => id === "inputs") + 1);
    expect(after.length).toBeGreaterThan(0);
    for (const step of after) {
      expect(evaluate(step.if, found("v1.2.3")), step.name ?? step.uses).toBe(true);
      expect(evaluate(step.if, found("")), step.name ?? step.uses).toBe(false);
    }
    expect(evaluate(report.if, { github: finished(), results: ["success", "skipped"] })).toBe(false);
  });

  it("stays out of the release: its own group, no Mac, and nothing there waits for it", () => {
    expect(release.concurrency).toEqual({ group: "windows-release", queue: "max", "cancel-in-progress": false });
    expect(readFileSync(new URL(".github/workflows/release.yml", root), "utf8")).not.toContain("windows-");
    const runners = [release, build, checks].flatMap(({ jobs }) => Object.values(jobs)).map((job) => job["runs-on"]).filter(Boolean);
    expect(new Set(runners)).toEqual(new Set(["ubuntu-24.04", "windows-2025"]));
  });

  it("carries the list of the programs for SSH hosts, and requires it of the installed app", () => {
    const steps = ({ steps }) => steps.map(({ run }) => run ?? "").join("\n");
    expect(steps(release.jobs.inputs)).toMatch(/hmux-remote\.tar\.gz/);
    expect(release.jobs.installer.with["published-host-tools"]).toBe(true);
    // A nightly build belongs to no release that has the programs.
    expect(build.on.workflow_call.inputs["published-host-tools"].default).toBe(false);
    expect(workflow("windows-desktop.yml").jobs.installer.with).not.toHaveProperty("published-host-tools");
    const packs = build.jobs.build.steps.find(({ id }) => id === "build");
    expect(packs.env.PUBLISHED_HOST_TOOLS).toBe("${{ inputs.published-host-tools }}");
    expect(packs.run).toMatch(/host-tools\.mjs pack\n[^]*tauri\.host-tools\.conf\.json/);
    // An older release has no lists, and its build says so; the check doesn't decide by itself.
    expect(packs.run).toContain('"host-tools=true" >> $env:GITHUB_OUTPUT');
    expect(build.jobs.build.outputs["host-tools"]).toBe("${{ steps.build.outputs.host-tools }}");
    expect(build.jobs.checks.with["published-host-tools"]).toBe("${{ needs.build.outputs.host-tools }}");
    expect(checks.jobs.smoke.steps.at(-1).env.PUBLISHED_HOST_TOOLS).toBe("${{ inputs.published-host-tools }}");
    expect(existsSync(new URL("src-tauri/tauri.host-tools.conf.json", root))).toBe(true);
  });

  it("publishes nothing: it can read, holds no secret, and keeps its files for 3 days", () => {
    for (const { permissions, jobs } of [release, build, checks]) {
      expect(permissions).toEqual({ contents: "read" });
      for (const [name, job] of Object.entries(jobs)) {
        const writes = Object.entries(job.permissions ?? {}).filter(([, level]) => level === "write");
        // The report writes its issue, and signing proves to Azure which run it is.
        const allowed = { report: [["issues", "write"]], sign: [["id-token", "write"]] };
        expect(writes, name).toEqual(allowed[name] ?? []);
        expect(JSON.stringify(job), name).not.toMatch(/secrets\b/);
      }
    }
    const upload = release.jobs.inputs.steps.at(-1);
    expect(upload.with["retention-days"]).toBe(3);
    expect(release.jobs.installer.with["retention-days"]).toBe(3);
    const uploads = build.jobs.build.steps.filter(({ uses }) => uses?.startsWith("actions/upload-artifact@"));
    expect(uploads.map((step) => step.with["retention-days"])).toEqual(["${{ inputs.retention-days }}"]);
  });

  it("signs only once it is turned on, in a protected environment, what was built and tested", () => {
    const { sign } = release.jobs;
    const signs = (vars) => evaluate(sign.if, { vars });
    expect(signs({})).toBe(false);
    expect(signs({ WINDOWS_SIGNING: "on" })).toBe(true);
    // A condition without always() also needs both of these to have succeeded.
    expect(sign.needs).toEqual(["inputs", "installer"]);
    expect(sign.environment).toBe("windows-release");
    expect(Object.keys(release.on)).not.toContain("pull_request");
    const [required, ...others] = sign.steps;
    const names = [...Object.values(sign.env), ...Object.values(required.env)];
    expect(names).toHaveLength(5);
    const guide = readFileSync(new URL("docs/maintainers/ci.md", root), "utf8");
    for (const name of names) expect(guide).toContain(`\`${/vars\.(\w+)/.exec(name)[1]}\``);
    // It packs the tested programs again. A build of its own would run the
    // release's build scripts beside the right to sign.
    const commands = others.map(({ run }) => run ?? "").join("\n");
    expect(commands).toContain("tauri.js bundle --bundles nsis");
    expect(commands).not.toMatch(/tauri\.js build|app:windows:build|cargo /);
    const upload = sign.steps.at(-1);
    expect(upload.with["retention-days"]).toBe(3);
    // Signing changes the programs, so a person's first use is tried once more.
    expect(release.jobs.signed).toMatchObject({
      needs: ["installer", "sign"],
      uses: build.jobs.checks.uses,
      with: { installer: upload.with.name },
    });
  });

  it("opens an issue when a finished release's build fails, not for a skipped run or a test start", () => {
    const { report } = release.jobs;
    const reports = (github, results) => evaluate(report.if, { github, results });
    for (const results of [["failure", "skipped"], ["success", "failure"], ["success", "cancelled"]]) {
      expect(reports(finished(), results), results.join()).toBe(true);
      expect(reports({ event_name: "workflow_dispatch" }, results)).toBe(false);
    }
    for (const results of [["success", "success"], ["skipped", "skipped"]]) expect(reports(finished(), results)).toBe(false);
    expect(report.needs).toEqual(Object.keys(release.jobs).filter((name) => name !== "report"));
  });
});
