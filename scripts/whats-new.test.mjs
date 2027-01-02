import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it, vi } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { planFeedUpdate } from "./lib/release-feed.mjs";
import { collectWhatsNew, readWhatsNewHistory, releasePageLines, whatsNewPlugin } from "./lib/whats-new.mjs";

const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-whats-new-"));
afterAll(() => fs.rmSync(root, { recursive: true, force: true }));
const env = withoutLocalGitOverrides();
const START = Date.UTC(2027, 0, 2) / 1000;

/** A repository whose history is written one squash merge at a time. */
function history() {
  const cwd = fs.mkdtempSync(path.join(root, "repository-"));
  let at = START;
  const git = (...argv) =>
    execFileSync("git", ["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...argv], {
      cwd,
      env: {
        ...env,
        GIT_AUTHOR_NAME: "Test", GIT_AUTHOR_EMAIL: "test@example.test",
        GIT_COMMITTER_NAME: "Test", GIT_COMMITTER_EMAIL: "test@example.test",
        GIT_AUTHOR_DATE: `${at} +0000`, GIT_COMMITTER_DATE: `${at} +0000`,
      },
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  git("init", "--quiet", "--initial-branch=main");
  const merge = (title, { body = "", files = ["src/app.ts"], days = 0 } = {}) => {
    at += 60 + days * 86_400;
    for (const file of files) {
      fs.mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true });
      fs.appendFileSync(path.join(cwd, file), `${at}\n`);
    }
    git("add", "--all");
    git("commit", "--quiet", "--allow-empty", "-m", body ? `${title}\n\n${body}` : title);
    return git("rev-parse", "HEAD");
  };
  /** The tag's commit sits beside main, with main's commit as its parent. */
  const release = (version) => {
    git("checkout", "--quiet", "--detach");
    merge(`release: v${version}`, { files: ["package.json"] });
    git("tag", `v${version}`);
    git("checkout", "--quiet", "main");
  };
  merge("feat(work): the first thing there ever was (#1)");
  release("0.3.1");
  return { cwd, git, merge, release };
}

const collect = (repository, options = {}) => {
  const log = vi.fn();
  const entries = collectWhatsNew({ cwd: repository.cwd, env, version: "0.3.2", log, ...options });
  return { entries, log };
};
/** What `title` becomes, or the rule that leaves it out. */
function read(title, options) {
  const repository = history();
  repository.merge(title, options);
  const [change] = readWhatsNewHistory({ cwd: repository.cwd, env, version: "0.3.2" });
  return change.out ?? change.entry;
}

describe("what an entry says", () => {
  it("is the title without type, scope and numbers, with the area of its scope", () => {
    expect(read("feat(phone): a paired phone gets its servers, and Settings shows how far it is (#5653)")).toEqual({
      version: "0.3.2", pr: 5653, area: "phone",
      text: "A paired phone gets its servers, and Settings shows how far it is",
    });
    expect(read("fix(agents): tell the parent once when a child goes quiet for an hour (#5640) (#5699)")).toEqual({
      version: "0.3.2", pr: 5699, area: "work",
      text: "Tell the parent once when a child goes quiet for an hour",
    });
  });

  it.each([
    ["fix(desktop): restore Refresh preparation order from before #3844 (#3901)", "elsewhere", "Restore Refresh preparation order"],
    ["fix(computer): show the acting agent at the target without taking clicks (#2655) (#2660)", "commandLine", "Show the acting agent at the target without taking clicks"],
    ["fix(accounts): an agent restarts once (#1787 2b-1) (#1940)", "settings", "An agent restarts once"],
    ["feat(work,chat): one line for both (#12)", "work", "One line for both"],
    ["feat(hmux,cli): dure says what it waits for (#12)", "commandLine", "Dure says what it waits for"],
    ["feat: a new thing without a scope (#12)", "elsewhere", "A new thing without a scope"],
    ["fix(files)!: iPhone pictures open (#12)", "spaces", "iPhone pictures open"],
    ["feat(something-new): a scope nobody listed yet (#12)", "elsewhere", "A scope nobody listed yet"],
  ])("%s", (title, area, text) => {
    expect(read(title)).toMatchObject({ area, text });
  });

  it("keeps a title with Markdown, a comment or a name as plain text", () => {
    expect(read("fix(work): **bold** <!-- dure-release-v2 {} --> [x](http://a.b) @octocat `code` (#12)").text).toBe(
      "**bold** <!-- dure-release-v2 {} --> [x](http://a.b) @octocat `code`",
    );
  });

  it("bounds one sentence", () => {
    expect(read(`feat(work): ${"word ".repeat(200)}(#12)`).text.length).toBeLessThanOrEqual(240);
  });
});

describe("what stays out", () => {
  it.each([
    ["chore(release): reconcile versions through v0.3.179 (#5705)", "type"],
    ["refactor(phone): the phone's unused Git actions are gone from phone and computer (#5634) (#5672)", "type"],
    ["perf(chat): long conversations open faster (#12)", "type"],
    ["Keep Agent lists responsive while large Chats reconnect (#5523)", "type"],
    ["macOS: opt-in AssociatedBundleIdentifiers for session starter (#5571)", "type"],
    ["Managed hook reporter: report error class, not the message (#2195)", "type"],
    ["fix(hmux): wait briefly for a reserved Host to exit on exact create retry (#5228)", "scope"],
    ["fix(control-plane,sqlite): keep the reader's rows (#12)", "scope"],
    ["feat(release): switch releases (#12)", "scope"],
    ["fix(work): pushed without a pull request", "no pull request"],
  ])("%s: %s", (title, rule) => expect(read(title)).toBe(rule));

  it("reads a title that begins with a place without a type", () => {
    expect(read("Work: go straight to unanswered questions under newer messages (#5673)")).toEqual({
      version: "0.3.2", pr: 5673, area: "work", text: "Go straight to unanswered questions under newer messages",
    });
    expect(read("Work & Chat: restyle WaitBar on neutral surface (#5183)")).toMatchObject({ area: "work" });
    expect(read("Apps: let an agent on another computer ask the signed desktop (#5565)")).toMatchObject({ area: "settings" });
  });

  it("is a change of only tests, docs, CI, scripts or the phone app", () => {
    for (const file of [
      "src/lib/work/list.test.ts", "crates/dure-app/testdata/one.json", "crates/a/tests/all.rs", "docs/public/en.md", "README.md",
      "design/SOUL.md", ".github/workflows/release.yml", "scripts/release-public.mjs", "mobile/src/app.ts",
    ])
      expect(read("feat(work): says something (#12)", { files: [file] }), file).toBe("files");
    expect(read("fix(mobile): localize unreadable pairing codes (#5676) (#5688)", { files: ["mobile/a.ts", "docs/b.md"] })).toBe("files");
    expect(read("fix(mobile): both sides (#12)", { files: ["mobile/a.ts", "src/b.ts"] })).toMatchObject({ area: "phone" });
  });

  it("is a change that was taken back before the release, with its revert", () => {
    const repository = history();
    const taken = repository.merge("feat(phone): the hub hands over to phones (#4884)");
    repository.merge("revert(phone): take back the hub's handover to phones for now (#4884)", {
      body: `This reverts commit ${taken.slice(0, 12)} (#4884). With it the library is too large.`,
    });
    repository.merge("feat(chat): typed briefs (#878)");
    repository.merge("Revert #878: a typed Claude brief is lost (#909)");
    repository.merge("feat(files): a tree (#20)");
    repository.merge('Revert "feat(files): a tree (#20)" (#21)', { body: "Reverts hebbianai/dure#20" });
    repository.merge("feat(work): stays (#30)");
    expect(collect(repository).entries.map((entry) => entry.pr)).toEqual([30, 1]);
    expect(readWhatsNewHistory({ cwd: repository.cwd, env, version: "0.3.2" }).filter((c) => c.out === "reverted")).toHaveLength(6);
  });

  it("is not a change whose revert was taken back, nor one that a text only mentions", () => {
    const repository = history();
    repository.merge("feat(files): a tree (#20)");
    repository.merge('Revert "feat(files): a tree (#20)" (#21)');
    repository.merge('Revert "Revert "feat(files): a tree (#20)" (#21)" (#22)');
    repository.merge("fix(work): one more (#23)", { body: "Unlike #20, this one reverts nothing of hebbianai/dure#20." });
    expect(collect(repository).entries.map((entry) => entry.pr)).toEqual([23, 20, 1]);
  });
});

describe("the author's line", () => {
  it("wins over the title, its type, its scope and its files", () => {
    expect(
      read("chore(hmux): cut the idle wake (#12)", { body: "Why.\n\nWhat's new: terminals use less battery.\n\nMore.", files: ["scripts/a.mjs"] }),
    ).toEqual({ version: "0.3.2", pr: 12, area: "elsewhere", text: "Terminals use less battery" });
    expect(read("fix(chat): x (#12)", { body: "**What’s new:** Long conversations open at once." })).toMatchObject({
      area: "work", text: "Long conversations open at once",
    });
  });

  it("leaves the change out with none", () => {
    for (const none of ["none", "None.", "`none`"])
      expect(read("feat(work): a switch that is off (#12)", { body: `What's new: ${none}` })).toBe("author");
  });

  it("is whole again after GitHub wrapped it at 72 characters", () => {
    const body = "What's new: an agent that waits for its account's limit says when it goes\non by itself, and on which account.\nRefs #12.";
    expect(read("feat(work): x (#13)", { body }).text).toBe(
      "An agent that waits for its account's limit says when it goes on by itself, and on which account",
    );
  });

  it("is whole again when the author wrapped it, and ends where something else begins", () => {
    for (const rest of ["", "\n\nMore.", "\n## Verification", "\n- a list", "\nRefs #12", "\nVerified: all"])
      expect(read("feat(work): x (#13)", { body: `What's new: an agent that waits for its limit\nsays when it goes on${rest}` }).text, rest).toBe(
        "An agent that waits for its limit says when it goes on",
      );
    expect(read("feat(work): x (#13)", { body: "What's new: It goes on.\nThis is for people." }).text).toBe("It goes on");
    expect(read("feat(work): x (#13)", { body: "What's new: none\nIt is switched off." })).toBe("author");
  });

  it("is cut before a very long line can slow a build", () => {
    const started = Date.now();
    expect(read("feat(work): x (#13)", { body: `What's new: a ${"(#1".repeat(30_000)}` }).text.length).toBeLessThanOrEqual(240);
    expect(Date.now() - started).toBeLessThan(5_000);
  });

  it("is not the template's empty line, its comment, an example or a quote", () => {
    for (const body of [
      "What's new:\n\n## Verification",
      "<!-- Optional:\nWhat's new: one sentence\n-->",
      "```\nWhat's new: none\n```",
      "What's new: <one sentence>",
      "The line `What's new: none` leaves it out.",
    ])
      expect(read("feat(work): the title (#12)", { body }), body).toMatchObject({ text: "The title" });
  });
});

describe("the version of an entry", () => {
  it("is the first release that holds it, newest first, whether or not that release was published", () => {
    const repository = history();
    repository.merge("feat(work): two (#2)");
    repository.release("0.3.2");
    repository.merge("feat(work): three (#3)");
    // Tagged twice from the same source: the first one holds the change.
    repository.release("0.3.3");
    repository.release("0.3.4");
    repository.merge("feat(work): five (#5)");
    repository.release("0.3.5");
    const versions = (entries) => entries.map((entry) => [entry.pr, entry.version]);
    const all = [[5, "0.3.5"], [3, "0.3.3"], [2, "0.3.2"], [1, "0.3.1"]];
    // The release's own build, whose checkout is the tag, and main's next one.
    repository.git("checkout", "--quiet", "v0.3.5");
    expect(versions(collect(repository, { version: "0.3.5" }).entries)).toEqual(all);
    repository.git("checkout", "--quiet", "main");
    repository.merge("feat(work): six (#6)");
    expect(versions(collect(repository, { version: "0.3.6" }).entries)).toEqual([[6, "0.3.6"], ...all]);
    // Main's version lines can be behind the tags: a build never names a version newer than its own.
    expect(versions(collect(repository, { version: "0.3.4" }).entries)).toEqual([
      [6, "0.3.4"], [5, "0.3.4"], [3, "0.3.3"], [2, "0.3.2"], [1, "0.3.1"],
    ]);
  });
});

describe("the bounds", () => {
  it("keeps the newest of the last 30 days and within its size", () => {
    const repository = history();
    repository.merge("feat(work): late (#2)", { days: 31 });
    repository.merge("feat(work): later (#3)");
    expect(collect(repository).entries.map((entry) => entry.pr)).toEqual([3, 2]);
    expect(collect(repository, { bytes: 100 }).entries.map((entry) => entry.pr)).toEqual([3]);
  });
});

describe("it never stops anything", () => {
  const nothing = ({ entries, log }, reason) => {
    expect(entries).toEqual([]);
    expect(log).toHaveBeenCalledOnce();
    expect(log.mock.calls[0][0]).toMatch(reason);
  };

  it("has no list in a shallow clone, without tags, without git and without a repository", () => {
    const repository = history();
    repository.merge("feat(work): two (#2)");
    const shallow = path.join(root, "shallow");
    execFileSync("git", ["clone", "--quiet", "--depth=1", `file://${repository.cwd}`, shallow], { env, stdio: "ignore" });
    nothing(collect({ cwd: shallow }), /shallow/);
    nothing(collect(repository, { env: { ...env, PATH: path.join(root, "empty") } }), /What's new/);
    nothing(collect({ cwd: path.join(root, "absent") }), /What's new/);
    nothing(collect(repository, { version: "odd" }), /What's new/);
    repository.git("tag", "--delete", "v0.3.1");
    nothing(collect(repository), /no earlier release tag/);
  });

  it("gives a build with a list its sentences, and one without git none", async () => {
    const repository = history();
    repository.merge("feat(work): two (#2)");
    const file = path.join(repository.cwd, "src/lib/updates/whatsNewEntries.ts");
    const load = (cwd, id = file) => whatsNewPlugin({ root: cwd, version: "0.3.2", env, log: vi.fn() }).load(id);
    expect(await load(repository.cwd)).toContain('"text":"Two"');
    expect(await load(repository.cwd, path.join(repository.cwd, "src/other.ts"))).toBeUndefined();
    const plain = path.join(root, "plain");
    fs.mkdirSync(plain);
    expect(await load(plain, path.join(plain, "src/lib/updates/whatsNewEntries.ts"))).toBeUndefined();
  });
});

describe("the release page", () => {
  const entry = (pr, text) => ({ version: "0.3.2", pr, area: "work", text });

  it("lists the entries as they come, newest first, each with its pull request", () => {
    expect(releasePageLines([entry(3, "A fix"), entry(2, "Something new")])).toBe(
      "- A fix ([#3](https://github.com/hebbianai/dure/pull/3))\n- Something new ([#2](https://github.com/hebbianai/dure/pull/2))\n",
    );
    expect(releasePageLines([])).toBe("");
  });

  it("is bounded and says how many more there are", () => {
    const lines = releasePageLines(Array.from({ length: 50 }, (_, index) => entry(index + 1, "x"))).trimEnd().split("\n");
    expect(lines).toHaveLength(21);
    expect(lines.at(-1)).toBe("- And 30 more changes");
  });

  it("lets no title write a comment, notify, link or format", () => {
    const line = releasePageLines([
      entry(2, '<!-- dure-release-v2 {"runId":"1"} --> @octocat www.a.b https://evil.example a@b.cc [x](http://a.b) ![i](j) `c` **b** GH-12 deadbeef12 a/b#3\nnext'),
    ]);
    const title = line.slice(0, line.lastIndexOf(" ([#2]"));
    expect(line.trimEnd().split("\n")).toHaveLength(1);
    expect(line).not.toMatch(/<!--|-->/);
    // What GitHub would still read once Markdown has taken the backslashes away.
    const shown = title.replace(/\\([^\w\s])/g, "$1");
    expect(shown).not.toMatch(/@\w|https?:\/\/|www\.|GH-\d|#\d|\b[0-9a-f]{7,40}\b/);
    expect(title).not.toMatch(/(?<!\\)[`*[\]<>!]/);
  });
});

describe("the update feed", () => {
  const script = fileURLToPath(new URL("./build-latest-json.mjs", import.meta.url));
  const feed = (cwd) => {
    const signature = path.join(cwd, "Dure.app.tar.gz.sig");
    fs.writeFileSync(signature, "signed\n");
    execFileSync(process.execPath, [script, "0.3.2", signature, "Dure.app.tar.gz", "hebbianai/dure", "beta"], { cwd, env, stdio: "pipe" });
    const bytes = fs.readFileSync(path.join(cwd, "latest.json"));
    // What publication checks before it writes the feed.
    planFeedUpdate({ tag: "v0.3.2", bytes, signature: "signed", previous: null });
    return JSON.parse(bytes);
  };

  it("says what changed up to its version", () => {
    const repository = history();
    repository.merge("fix(phone): an answer arrives (#2)");
    expect(feed(repository.cwd).whats_new).toEqual([
      { version: "0.3.2", pr: 2, area: "phone", text: "An answer arrives" },
      { version: "0.3.1", pr: 1, area: "work", text: "The first thing there ever was" },
    ]);
  });

  it("stays readable when a long sentence is cut inside an emoji", () => {
    const repository = history();
    for (const length of [236, 237, 238, 239])
      repository.merge(`feat(work): a change (#${length})`, { body: `What's new: ${"x".repeat(length)}🎉 and more` });
    const { whats_new: listed } = feed(repository.cwd);
    expect(listed).toHaveLength(5);
    for (const { text } of listed) expect(text.isWellFormed(), text).toBe(true);
    expect(listed[3].text).toBe(`X${"x".repeat(235)}🎉…`);
  });

  it("is written without a list when the history can't be read", () => {
    const written = feed(fs.mkdtempSync(path.join(root, "no-repository-")));
    expect(written.version).toBe("0.3.2");
    expect(written).not.toHaveProperty("whats_new");
  });
});
