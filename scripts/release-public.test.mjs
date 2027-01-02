import fs from "node:fs";
import { createHash } from "node:crypto";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import {
  createPublicReleaseFixture,
  PUBLIC_CI_JOB_NAMES,
} from "./fixtures/public-release-cli.mjs";
import { RELEASE_CARGO_INVENTORY_PATH } from "./lib/release-candidate.mjs";
import { OLDER_READER_LIMITS } from "../cli/lib/older-readers.mjs";

const script = path.resolve("scripts/release-public.mjs"),
  roots = [];
afterEach(() => {
  for (const root of roots.splice(0))
    fs.rmSync(root, { recursive: true, force: true });
});
function fixture(options) {
  const value = createPublicReleaseFixture(options);
  roots.push(value.root);
  return value;
}
function stage(value) {
  return value.run(
    script,
    "stage",
    "v0.2.29",
    value.original,
    value.sourceSha,
    "full",
  );
}
// A successful public run whose plan skipped every frontend and script job.
const skippedCodeJobs = Object.fromEntries(
  PUBLIC_CI_JOB_NAMES.filter((name) => /^(?:Frontend|Script) checks/.test(name)).map(
    (name) => [name, "skipped"],
  ),
);
function success(result) {
  expect(result.status, result.stdout + result.stderr).toBe(0);
}
const writes = (value) =>
  value
    .calls()
    .filter(
      (args) =>
        (args[0] === "release" &&
          ["create", "upload", "edit"].includes(args[1])) ||
        args.includes("PUT"),
    );

test("stages exactly four immutable assets once and observes a repeated stage without writes", () => {
  const value = fixture();
  success(stage(value));
  const assets = value.state().release.assets;
  expect(assets).toHaveLength(4);
  expect(writes(value).filter((args) => args[1] === "upload")).toHaveLength(4);
  success(stage(value));
  expect(value.state().release.assets).toEqual(assets);
  expect(writes(value)).toHaveLength(5);
});

test("finds an authenticated draft when the published-by-tag endpoint returns 404", () => {
  const value = fixture();
  value.change({ draftByTagMissing: true });
  success(stage(value));
  success(value.run(script, "verify", "v0.2.29"));
  expect(value.state().release.assets).toHaveLength(4);
  expect(writes(value).filter((args) => args[1] === "create")).toHaveLength(1);
});

test("refreshes an incomplete draft listing before verification, staging or publication", () => {
  const value = fixture();
  success(stage(value));
  const released = value.state().release;
  value.change({
    draftByTagMissing: true,
    releasePages: [[{ ...released, assets: [] }]],
  });
  const before = writes(value).length;
  success(value.run(script, "verify", "v0.2.29"));
  success(stage(value));
  expect(writes(value)).toHaveLength(before);
  success(value.run(script, "publish", "v0.2.29"));
  expect(value.state().release.assets).toEqual(released.assets);
  expect(value.state().release.draft).toBe(false);
});

test("observes a just-created draft that the listing still omits", () => {
  const value = fixture();
  value.change({ draftByTagMissing: true, hiddenListings: 1 });
  success(stage(value));
  expect(value.state().hiddenListings).toBe(0);
  expect(value.state().release.assets).toHaveLength(4);
  expect(writes(value).filter((args) => args[1] === "create")).toHaveLength(1);
}, 30_000);

test.each([403, 404, 500])("refuses draft detail HTTP %s without writes", (status) => {
  const value = fixture();
  success(stage(value));
  value.change({ draftByTagMissing: true, releaseDetailError: status });
  const before = writes(value).length;
  expect(stage(value).status).toBe(1);
  expect(writes(value)).toHaveLength(before);
});

test.each([{ id: 92 }, { tag_name: "v0.2.30" }])("refuses changed draft detail identity: %j", (change) => {
  const value = fixture();
  success(stage(value));
  value.change({
    draftByTagMissing: true,
    releaseDetail: { ...value.state().release, ...change },
  });
  const before = writes(value).length;
  expect(stage(value).stderr).toContain("release_draft_identity_mismatch");
  expect(writes(value)).toHaveLength(before);
});

test("paginates authenticated drafts and refuses ambiguous matches or failed listing", () => {
  const value = fixture();
  success(stage(value));
  const released = value.state().release;
  const page = Array.from({ length: 100 }, (_, id) => ({ id, tag_name: `v0.1.${id}` }));
  value.change({ draftByTagMissing: true, releasePages: [page, [released]] });
  success(value.run(script, "verify", "v0.2.29"));
  const before = writes(value).length;
  value.change({ releasePages: [[released, { ...released, id: 92 }]] });
  expect(stage(value).stderr).toContain("release_draft_ambiguous");
  value.change({ releaseListError: 403 });
  expect(stage(value).status).toBe(1);
  expect(writes(value)).toHaveLength(before);
});

function failedDraft(value) {
  value.change({ failedUpload: "Dure_0.2.29_aarch64.dmg", draftByTagMissing: true });
  expect(stage(value).status).toBe(1);
  value.change({ failedUpload: null, runConclusion: "failure", jobConclusions: { draft: "failure" } });
}

test("recovers only missing original assets, retains the failed run, and permits verified publication", () => {
  const value = fixture();
  failedDraft(value);
  const existing = value.state().release.assets;
  const feed = value.state().previous;
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain("release_run_not_successful");
  value.change({ lostUpload: "Dure_0.2.29_aarch64.dmg", lostNotesResponse: true });
  success(value.run(script, "recover-draft", "v0.2.29"));
  const recovered = value.state();
  expect(recovered.runConclusion).toBe("failure");
  expect(recovered.release.draft).toBe(true);
  expect(recovered.previous).toEqual(feed);
  expect(recovered.release.assets.slice(0, 2)).toEqual(existing);
  expect(recovered.release.body).toContain("dure-draft-recovery-v1");
  const before = writes(value).length;
  success(value.run(script, "recover-draft", "v0.2.29"));
  success(value.run(script, "verify", "v0.2.29"));
  expect(writes(value)).toHaveLength(before);
  success(value.run(script, "publish", "v0.2.29"));
  success(value.run(script, "metadata-only", "v0.2.29"));
  expect(value.state().release.draft).toBe(false);
  expect(value.state().release.assets).toEqual(recovered.release.assets);
  expect(writes(value).flat()).not.toContain("--clobber");
  expect(value.run(script, "recover-draft", "v0.2.29").stderr).toContain("release_recovery_requires_draft");
});

test.each([
  { jobConclusions: { draft: "failure", build: "failure" } },
  { jobConclusions: { draft: "failure", "macos-hmux": "failure" } },
  { jobConclusions: { draft: "failure", "macos-backend": "failure" } },
  { jobConclusions: { draft: "skipped" } },
  { actualVerification: "skipped" },
  { permissions: { "release-admin": "write" } },
  { toolingComparison: "diverged" },
  { ciConclusion: "failure" },
  { ciJobs: { "Script checks (vitest)": "skipped" } },
])("recovery refuses missing build, authority, review or CI evidence before writing: %j", (failure) => {
  const value = fixture();
  failedDraft(value);
  value.change(failure);
  const before = writes(value).length;
  expect(value.run(script, "recover-draft", "v0.2.29").status).toBe(1);
  expect(writes(value)).toHaveLength(before);
});

test("verification and publication still accept earlier releases that built macOS in one job", () => {
  const value = fixture();
  value.change({ parallelMacos: false });
  success(stage(value));
  success(value.run(script, "verify", "v0.2.29"));
  success(value.run(script, "publish", "v0.2.29"));
  expect(value.state().release.draft).toBe(false);
});

test("recovery requires clean tracked tooling and rejects a changed recovery receipt", () => {
  const value = fixture();
  failedDraft(value);
  const manifest = path.join(value.repo, "package.json");
  const original = fs.readFileSync(manifest);
  fs.appendFileSync(manifest, "\n");
  const before = writes(value).length;
  expect(value.run(script, "recover-draft", "v0.2.29").stderr).toContain("release_recovery_tooling_dirty");
  expect(writes(value)).toHaveLength(before);
  fs.writeFileSync(manifest, original);
  success(value.run(script, "recover-draft", "v0.2.29"));
  const released = value.state().release;
  released.body = released.body.replace(/<!-- dure-draft-recovery-v1 (\{[^\n]+\}) -->/, (_, text) => {
    const receipt = JSON.parse(text);
    receipt.assets[0].size++;
    return `<!-- dure-draft-recovery-v1 ${JSON.stringify(receipt)} -->`;
  });
  value.change({ release: released });
  const recoveredWrites = writes(value).length;
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain("release_recovery_asset_mismatch");
  expect(writes(value)).toHaveLength(recoveredWrites);
});

test("reconciles lost create and upload responses without duplicate or clobber writes", () => {
  const value = fixture();
  value.change({ lostCreateResponse: true, lostUpload: "Dure.app.tar.gz" });
  success(stage(value));
  expect(value.state().release.assets).toHaveLength(4);
  expect(writes(value).filter((args) => args[1] === "create")).toHaveLength(1);
  expect(writes(value).filter((args) => args[1] === "upload")).toHaveLength(4);
  expect(writes(value).flat()).not.toContain("--clobber");
});

test("an unaccepted upload stops, and a later stage uploads only names still missing", () => {
  const value = fixture();
  value.change({ failedUpload: "Dure_0.2.29_aarch64.dmg" });
  expect(stage(value).status).toBe(1);
  const existing = value.state().release.assets;
  expect(existing.map((asset) => asset.name)).toEqual([
    "Dure.app.tar.gz",
    "Dure.app.tar.gz.sig",
  ]);
  value.change({ failedUpload: null });
  success(stage(value));
  for (const asset of existing)
    expect(
      value.state().release.assets.find((item) => item.id === asset.id),
    ).toEqual(asset);
  expect(
    writes(value).filter(
      (args) => args[1] === "upload" && args.at(-1).endsWith("Dure.app.tar.gz"),
    ),
  ).toHaveLength(1);
});

test.each([403, 500])(
  "a release read HTTP %s is not treated as an absent draft",
  (status) => {
    const value = fixture();
    value.change({ releaseReadError: status });
    expect(stage(value).status).toBe(1);
    expect(writes(value)).toEqual([]);
  },
);

test("refuses a changed existing asset without deleting or overwriting it", () => {
  const value = fixture();
  success(stage(value));
  const released = value.state().release;
  released.assets[0].digest = "sha256:changed";
  value.change({ release: released });
  const before = writes(value).length;
  expect(stage(value).stderr).toContain("release_asset_mismatch");
  expect(writes(value)).toHaveLength(before);
});

test("read-only verification compares the successful run bytes and does not publish", () => {
  const value = fixture();
  success(stage(value));
  const before = writes(value).length;
  success(value.run(script, "verify", "v0.2.29"));
  expect(writes(value)).toHaveLength(before);
  expect(value.state().release.draft).toBe(true);
});

// Release tooling from a later main that renamed one of the tag's crates, as
// #1161 did after v0.2.87's source was cut.
function toolingAfterCrateRename(value) {
  const tooling = path.join(value.root, "later-main");
  // The workflow checks out the whole tree; the tooling also reads cli/lib.
  for (const directory of ["scripts/lib", "cli/lib"]) {
    fs.cpSync(path.resolve(directory), path.join(tooling, directory), { recursive: true });
  }
  fs.copyFileSync(script, path.join(tooling, "scripts/release-public.mjs"));
  // A Beta reads where main's checks reach as main's runs do.
  fs.copyFileSync(path.resolve("scripts/public-ci.mjs"), path.join(tooling, "scripts/public-ci.mjs"));
  const inventory = path.join(tooling, RELEASE_CARGO_INVENTORY_PATH);
  const renamed = fs
    .readFileSync(inventory, "utf8")
    .replace('"hmux-runtime"', '"hmux-runtime-renamed"');
  expect(renamed).toContain("hmux-runtime-renamed");
  fs.writeFileSync(inventory, renamed);
  return path.join(tooling, "scripts/release-public.mjs");
}

test("verifies the tag with its own crate inventory after main renamed a crate", () => {
  const value = fixture();
  success(stage(value));
  success(value.run(toolingAfterCrateRename(value), "verify", "v0.2.29"));
});

const evidence = (result) => result.stdout.match(/^Release evidence: (.+)$/m)[1];
const runDownloads = (value) =>
  value
    .calls()
    .filter((args) => args[0] === "run" && args[1] === "download")
    .map((args) => args[args.indexOf("--name") + 1]);
const curls = (value) =>
  fs.existsSync(value.env.RELEASE_TEST_CURL)
    ? fs
        .readFileSync(value.env.RELEASE_TEST_CURL, "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
    : [];

test("retries transient download timeouts and still compares complete files", () => {
  const value = fixture();
  success(stage(value));
  value.change({
    flakyDownloads: {
      "release-selection": 1,
      "release-assets-v0.2.29": 2,
      "release-download": 1,
      "Dure.app.tar.gz": 2,
      feed: 1,
    },
  });
  const result = value.run(script, "publish", "v0.2.29");
  success(result);
  expect(result.stderr).toContain("transport failure on attempt 2 of 3; retrying");
  expect(Object.values(value.state().flakyDownloads)).toEqual([0, 0, 0, 0, 0]);
  expect(runDownloads(value)).toEqual([
    "release-selection",
    "release-selection",
    "release-assets-v0.2.29",
    "release-assets-v0.2.29",
    "release-assets-v0.2.29",
  ]);
  expect(
    value.calls().filter((args) => args[0] === "release" && args[1] === "download"),
  ).toHaveLength(2);
  expect(
    curls(value).filter((args) => args.at(-1).endsWith("/Dure.app.tar.gz")),
  ).toHaveLength(3);
  expect(curls(value).filter((args) => !args.includes("--output"))).toHaveLength(2);
  expect(value.state().release.draft).toBe(false);
});

test("a download that stops sending is ended and made again, by gh and by curl", () => {
  const value = fixture();
  success(stage(value));
  value.change({ stalledDownloads: { "release-assets-v0.2.29": 1, "Dure.app.tar.gz": 1 } });
  value.env.DURE_RELEASE_DOWNLOAD_LIMIT_MS = "4000";
  const result = value.run(script, "publish", "v0.2.29");
  success(result);
  expect(result.stderr).toContain("release-assets-v0.2.29 artifact: transport failure on attempt 1 of 3");
  expect(result.stderr).toContain("anonymous Dure.app.tar.gz: transport failure on attempt 1 of 3");
  expect(Object.values(value.state().stalledDownloads)).toEqual([0, 0]);
  expect(value.state().release.draft).toBe(false);
});

test("a download that keeps timing out stays nongreen, and an absent artifact is not retried", () => {
  const value = fixture();
  success(stage(value));
  const before = writes(value).length;
  value.change({ flakyDownloads: { "release-assets-v0.2.29": 3 } });
  const timedOut = value.run(script, "publish", "v0.2.29");
  expect(timedOut.status).toBe(1);
  expect(timedOut.stderr).toContain("read: operation timed out");
  expect(runDownloads(value)).toEqual([
    "release-selection",
    "release-assets-v0.2.29",
    "release-assets-v0.2.29",
    "release-assets-v0.2.29",
  ]);
  value.change({ flakyDownloads: {}, expiredArtifacts: true });
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain(
    "no valid artifacts found to download",
  );
  expect(runDownloads(value)).toHaveLength(5);
  expect(writes(value)).toHaveLength(before);
  expect(value.state().release.draft).toBe(true);
});

test.each([
  { runConclusion: "failure" },
  { ciConclusion: "failure" },
  { ciJobs: skippedCodeJobs },
  { actualVerification: "skipped" },
  { tamperDownload: true },
  { headBranch: "topic" },
])("refuses publication when independent evidence disagrees: %j", (failure) => {
  const value = fixture();
  success(stage(value));
  value.change(failure);
  const before = writes(value).length;
  expect(value.run(script, "publish", "v0.2.29").status).toBe(1);
  expect(writes(value)).toHaveLength(before);
  expect(value.state().release.draft).toBe(true);
});

describe("what people get comes from main and contains the newest published release (#1598)", () => {
  const at = (route) => `repos/hebbianai/dure/${route}`;
  const [publishedTag, publishedSource] = ["1".repeat(40), "2".repeat(40)];
  // A staged draft, beside the published v0.2.28, a newer draft and another
  // product's release; `main` and `published` answer the two comparisons.
  const staged = ({ main = "ahead", published = "ahead" } = {}) => {
    const value = fixture();
    success(stage(value));
    const compared = (base, head, status) => ({ [at(`compare/${base}...${head}`)]: { base_commit: { sha: base }, status } });
    value.change({
      extraReleases: [
        { id: 70, tag_name: "v0.2.27", draft: false },
        { id: 71, tag_name: "v0.2.28", draft: false },
        { id: 72, tag_name: "v0.2.30", draft: true },
        { id: 73, tag_name: "mobile-v9.0.0", draft: false },
      ],
      routes: {
        [at("git/ref/tags/v0.2.28")]: { object: { type: "commit", sha: publishedTag } },
        [at(`commits/${publishedTag}`)]: { parents: [{ sha: publishedSource }] },
        ...compared(value.sourceSha, "main", main),
        ...compared(publishedSource, value.sourceSha, published),
      },
    });
    return value;
  };

  test.each([
    ["is a branch's", { main: "diverged" }, "release_source_outside_main: v0.2.29 was built from "],
    ["lacks the newest published release's source", { published: "diverged" }, "release_source_lacks_published: v0.2.29 was built from "],
    ["is older than the newest published release's", { published: "behind" }, "release_source_lacks_published: v0.2.29 was built from "],
  ])("verify and publish refuse a draft whose source %s, before any download", (_, answers, refusal) => {
    const value = staged(answers);
    const before = writes(value).length;
    for (const command of ["verify", "publish"]) {
      const result = value.run(script, command, "v0.2.29");
      expect(result.status).toBe(1);
      expect(result.stderr).toContain(refusal);
    }
    expect(value.calls().some((args) => args[1] === "download")).toBe(false);
    expect(writes(value)).toHaveLength(before);
    expect(value.state().release.draft).toBe(true);
  });

  test("no feed moves to a branch's draft that somebody made public by hand", () => {
    const value = staged({ main: "diverged" });
    const { release, previous } = value.state();
    // On Beta for two days, and offered by its feed, so that nothing else stops stable.
    const published_at = new Date(Date.now() - 2 * 24 * 60 * 60 * 1000).toISOString();
    const feed = fs.readFileSync(path.join(value.original, "latest.json"));
    const offered = {
      ...previous,
      content: feed.toString("base64"),
      sha: createHash("sha1").update(`blob ${feed.length}\0`).update(feed).digest("hex"),
    };
    value.change({ release: { ...release, draft: false, published_at } });
    const before = writes(value).length;
    for (const [command, beta] of [["metadata-only", previous], ["stable", offered]]) {
      value.change({ previous: beta });
      const result = value.run(script, command, "v0.2.29");
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("release_source_outside_main: v0.2.29 was built from ");
      expect(value.state().previous).toEqual(beta);
    }
    expect(writes(value)).toHaveLength(before);
    expect(value.state().stablePrevious).toBeUndefined();
  });

  test("a release of main that contains it is verified and published, and stays verifiable", () => {
    const value = staged();
    success(value.run(script, "verify", "v0.2.29"));
    success(value.run(script, "publish", "v0.2.29"));
    expect(value.state().release.draft).toBe(false);
    // Once public, a later release makes neither its files unverifiable nor
    // its feed's move, if that was interrupted, impossible to resume.
    value.change({ extraReleases: [{ id: 74, tag_name: "v0.2.31", draft: false }] });
    success(value.run(script, "verify", "v0.2.29"));
    success(value.run(script, "metadata-only", "v0.2.29"));
  });
});

test("keeps downloaded copies after a failed comparison and only the receipt after success", () => {
  const value = fixture();
  success(stage(value));
  value.change({ tamperDownload: true });
  const failed = value.run(script, "publish", "v0.2.29");
  expect(failed.stderr).toContain("release_updater_signature_invalid");
  expect(fs.readdirSync(evidence(failed)).sort()).toEqual([
    "downloaded",
    "original",
    "selection",
  ]);
  value.change({ tamperDownload: false });
  const published = value.run(script, "publish", "v0.2.29");
  success(published);
  const directory = evidence(published);
  expect(fs.readdirSync(directory).sort()).toEqual(["receipt.json", "selection"]);
  expect(
    JSON.parse(fs.readFileSync(path.join(directory, "receipt.json"))).assets,
  ).toEqual(
    fs.readdirSync(value.original).sort().map((name) => {
      const bytes = fs.readFileSync(path.join(value.original, name));
      return {
        name,
        size: bytes.length,
        digest: `sha256:${createHash("sha256").update(bytes).digest("hex")}`,
      };
    }),
  );
});

test("publishes nonlatest beta, independently downloads it, and conditionally migrates the existing feed", () => {
  const value = fixture();
  success(stage(value));
  const before = value.state();
  success(value.run(script, "publish", "v0.2.29"));
  const after = value.state();
  expect(after.release.draft).toBe(false);
  expect(after.release.assets).toEqual(before.release.assets);
  const manifest = JSON.parse(Buffer.from(after.previous.content, "base64"));
  expect(manifest.version).toBe("0.2.29");
  expect(manifest.platforms["darwin-aarch64"].url).toBe(
    "https://github.com/hebbianai/dure/releases/download/v0.2.29/Dure.app.tar.gz",
  );
  expect(writes(value).filter((args) => args[1] === "edit")[0]).toEqual(
    expect.arrayContaining(["--latest=false", "--prerelease"]),
  );
  const downloads = fs
    .readFileSync(value.env.RELEASE_TEST_CURL, "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  expect(downloads.filter((args) => args.includes("--output"))).toHaveLength(4);
  expect(downloads.every((args) => args[0] === "--disable")).toBe(true);
});

test("recovers lost publish and feed responses from exact committed readback", () => {
  const value = fixture();
  success(stage(value));
  value.change({ lostPublishResponse: true, lostMetadataResponse: true });
  success(value.run(script, "publish", "v0.2.29"));
  expect(writes(value).filter((args) => args[1] === "edit")).toHaveLength(1);
  expect(writes(value).filter((args) => args.includes("PUT"))).toHaveLength(1);
});

const feedWrites = (value) => writes(value).filter((args) => args.includes("PUT")).length;
const feedReads = (value) =>
  curls(value).filter((args) => !args.includes("--output")).length;
const metadataReads = (value) =>
  value.calls().filter((args) => args[1]?.endsWith("/contents/beta/latest.json?ref=main")).length;

test.each([false, true])(
  "publish retries a stale contents API read without repeating the PUT (lost response: %s)",
  (lostMetadataResponse) => {
    const value = fixture();
    success(stage(value));
    value.change({ staleReadsAfterPut: 1, lostMetadataResponse });
    success(value.run(script, "publish", "v0.2.29"));
    expect(feedWrites(value)).toBe(1);
    expect(metadataReads(value)).toBe(3); // Initial read, stale readback, committed feed.
    expect(feedReads(value)).toBe(1);
  },
);

test.each([
  [false, "beta_metadata_readback_mismatch"],
  [true, "HTTP 500"],
])("publish with lost response %s reports %s when the contents API stays stale", (lostMetadataResponse, error) => {
  const value = fixture();
  success(stage(value));
  value.change({ staleReadsAfterPut: true, lostMetadataResponse });
  value.env.DURE_RELEASE_FEED_READBACK_WAIT_MS = "500";
  const result = value.run(script, "publish", "v0.2.29");
  expect(result.status).toBe(1);
  expect(result.stderr).toContain(error);
  expect(feedWrites(value)).toBe(1);
  expect(metadataReads(value)).toBeGreaterThan(2);
  expect(feedReads(value)).toBe(0);
});

test("publish waits for the raw cache to serve the new feed within its bound", () => {
  const value = fixture();
  success(stage(value));
  value.change({ staleReadback: 2 });
  const result = value.run(script, "publish", "v0.2.29");
  success(result);
  expect(result.stderr).toContain("feed still serves other bytes");
  expect(feedReads(value)).toBe(3);
  expect(value.state().release.draft).toBe(false);
});

test("raw-cache disagreement past the bound stays nongreen; metadata-only resumes without touching assets", () => {
  const value = fixture();
  success(stage(value));
  value.change({ staleReadback: true });
  value.env.DURE_RELEASE_FEED_WAIT_MS = "3";
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain(
    "beta_metadata_anonymous_readback_mismatch",
  );
  expect(feedReads(value)).toBe(4);
  const assets = value.state().release.assets,
    count = writes(value).length;
  value.change({ staleReadback: false });
  success(value.run(script, "metadata-only", "v0.2.29"));
  expect(value.state().release.assets).toEqual(assets);
  expect(writes(value)).toHaveLength(count);
});

test("a concurrently newer compatibility feed is never replaced", () => {
  const value = fixture();
  success(stage(value));
  value.change({ metadataConflict: true });
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain(
    "beta_metadata_downgrade_refused",
  );
  expect(
    JSON.parse(Buffer.from(value.state().previous.content, "base64")).version,
  ).toBe("0.2.30");
  expect(writes(value).filter((args) => args.includes("PUT"))).toHaveLength(1);
});

test("a successful publish response without observed publication stays nongreen", () => {
  const value = fixture();
  success(stage(value));
  value.change({ publishStillDraft: true });
  const result = value.run(script, "publish", "v0.2.29");
  expect(result.status, result.stdout + result.stderr).toBe(1);
  expect(result.stderr).toContain("release_publication_unconfirmed");
  expect(value.state().release.draft).toBe(true);
  expect(writes(value).filter((args) => args.includes("PUT"))).toHaveLength(0);
});

test("metadata-only refuses an unpublished draft and stage refuses an already public version", () => {
  const value = fixture();
  success(stage(value));
  expect(value.run(script, "metadata-only", "v0.2.29").stderr).toContain(
    "metadata_only_requires_public_release",
  );
  success(value.run(script, "publish", "v0.2.29"));
  const before = writes(value).length;
  expect(stage(value).stderr).toContain("release_already_public");
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain(
    "release_already_public",
  );
  expect(writes(value)).toHaveLength(before);
});

test("the privileged version writer rejects a patch with an extra runtime change", () => {
  const value = fixture({ remoteVersion: false });
  const patchFile = path.join(value.candidate, "version.patch");
  fs.appendFileSync(
    patchFile,
    "\ndiff --git a/unreviewed b/unreviewed\nnew file mode 100644\n--- /dev/null\n+++ b/unreviewed\n@@ -0,0 +1 @@\n+unexpected\n",
  );
  const manifestFile = path.join(value.candidate, "candidate.json");
  const manifest = JSON.parse(fs.readFileSync(manifestFile));
  manifest.patchSha256 = createHash("sha256")
    .update(fs.readFileSync(patchFile))
    .digest("hex");
  fs.writeFileSync(manifestFile, JSON.stringify(manifest));
  expect(value.run(script, "version", value.candidate).status).toBe(1);
  expect(value.git("rev-parse", "HEAD")).toBe(value.sourceSha);
  expect(
    value.git(
      "ls-remote",
      "--refs",
      "origin",
      "refs/tags/v0.2.29",
      "refs/heads/release/v0.2.29",
    ),
  ).toBe("");
  expect(writes(value)).toEqual([]);
});

test("pushes the release branch and tag with the release-tags deploy key when it exists (#1598)", () => {
  const pushes = (value) =>
    fs.existsSync(value.env.RELEASE_TEST_PUSHES)
      ? fs.readFileSync(value.env.RELEASE_TEST_PUSHES, "utf8").trim().split("\n").map((line) => JSON.parse(line))
      : [];
  const keyed = fixture({ remoteVersion: false });
  keyed.env.RELEASE_TAG_KEY = "-----BEGIN OPENSSH PRIVATE KEY-----\nfixture\n-----END OPENSSH PRIVATE KEY-----";
  const result = keyed.run(script, "version", keyed.candidate);
  success(result);
  expect(result.stdout).toContain("Pushing the release branch and tag with the release-tags deploy key.");
  const [push] = pushes(keyed);
  expect(push).toMatchObject({ target: "git@github.com:hebbianai/dure.git", keyOnDisk: true, token: false });
  // The key is gone once the push is over.
  expect(fs.existsSync(push.identity)).toBe(false);
  // No other git or gh child received the key.
  expect(fs.existsSync(keyed.env.RELEASE_TEST_LEAKS)).toBe(false);
  expect(keyed.git("ls-remote", "--refs", "origin", "refs/tags/v0.2.29")).toContain("refs/tags/v0.2.29");
  // Without the key, the run's token pushes, as before.
  const plain = fixture({ remoteVersion: false });
  const fallback = plain.run(script, "version", plain.candidate);
  success(fallback);
  expect(fallback.stdout).toContain("Pushing the release branch and tag with the run's token.");
  expect(pushes(plain)).toEqual([
    { target: "https://github.com/hebbianai/dure.git", identity: null, keyOnDisk: false, token: true },
  ]);
});

test("shows git's own words when the release push fails", () => {
  const value = fixture({ remoteVersion: false });
  value.env.RELEASE_TEST_PUSH_REFUSAL = "remote: refused by the fixture";
  const result = value.run(script, "version", value.candidate);
  expect(result.status).toBe(1);
  expect(result.stderr).toContain("git push ended with 1:\nremote: refused by the fixture");
  expect(result.stderr).toContain("release_atomic_push_unconfirmed");
});

test("independently reconstructs a version-only commit and atomically pushes only its branch and tag", () => {
  const value = fixture({ remoteVersion: false });
  success(value.run(script, "version", value.candidate));
  const sha = value.git("rev-parse", "HEAD");
  expect(value.git("show", "-s", "--format=%P", sha)).toBe(value.sourceSha);
  // It names its run, so the next release's version floor finds that run at once.
  expect(value.git("show", "-s", "--format=%B", sha)).toBe("release: v0.2.29\n\nRelease-Run: 239");
  expect(value.git("ls-remote", "--refs", "origin", "refs/heads/main")).toBe(
    `${value.sourceSha}\trefs/heads/main`,
  );
  expect(
    value
      .git(
        "ls-remote",
        "--refs",
        "origin",
        "refs/tags/v0.2.29",
        "refs/heads/release/v0.2.29",
      )
      .split("\n"),
  ).toEqual([
    `${sha}\trefs/heads/release/v0.2.29`,
    `${sha}\trefs/tags/v0.2.29`,
  ]);
  value.git("switch", "--detach", value.sourceSha);
  value.change({ hasRemoteTag: true, tagSha: sha });
  success(value.run(script, "version", value.candidate));
  expect(value.git("rev-parse", "HEAD")).toBe(value.sourceSha);
  expect(value.git("rev-parse", "refs/tags/v0.2.29")).toBe(sha);
});

describe("the next version follows the newest release tag a verified run reserved (#1598)", () => {
  const proof = (version) => ({
    runId: "4242",
    sourceRef: "main",
    sourceSha: "b".repeat(40),
    tagSha: (version === "0.2.29" ? "c" : "e").repeat(40),
    verification: "full",
    workflowSha: "d".repeat(40),
  });
  const release = (version, { draft = false } = {}) => ({
    id: 70,
    tag_name: `v${version}`,
    draft,
    prerelease: true,
    body: `notes\n\n<!-- dure-release-v2 ${JSON.stringify(proof(version))} -->`,
  });
  // The newest release runs created before a tag commit of this date.
  const tagDate = "2026-12-13T12:00:00Z";
  const runsBefore =
    "repos/hebbianai/dure/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&created=" +
    `${encodeURIComponent(`<=${new Date(tagDate).toISOString()}`)}&per_page=10`;
  // GitHub's answers for a release the release workflow made from main: its tag,
  // its published release, and its run among the release runs before its tag.
  const made = (value, version, { published = true } = {}) => ({
    "repos/hebbianai/dure/git/matching-refs/tags/v": ["0.2.27", "0.2.28", version].map((tag) => ({
      ref: `refs/tags/v${tag}`,
      object: { type: "commit", sha: proof(version).tagSha },
    })),
    [`repos/hebbianai/dure/releases/tags/v${version}`]: published ? release(version) : 404,
    [runsBefore]: { workflow_runs: [{ id: 4242 }] },
    "repos/hebbianai/dure/actions/runs/4242": {
      id: 4242,
      repository: { full_name: "hebbianai/dure" },
      path: ".github/workflows/release.yml",
      event: "workflow_dispatch",
      head_branch: "main",
      head_sha: proof(version).workflowSha,
      actor: { login: "release-admin" },
      triggering_actor: { login: "release-admin" },
    },
    // That run's workflow is in the history of the main this release runs from.
    [`repos/hebbianai/dure/compare/${proof(version).workflowSha}...${value.env.GITHUB_SHA}`]: { status: "ahead" },
    "repos/hebbianai/dure/actions/runs/4242/jobs?per_page=100": {
      jobs: [{ name: "version", conclusion: "success" }],
    },
    [`repos/hebbianai/dure/git/ref/tags/v${version}`]: {
      object: { type: "commit", sha: proof(version).tagSha },
    },
    [`repos/hebbianai/dure/commits/${proof(version).tagSha}`]: {
      commit: { committer: { date: tagDate } },
      parents: [{ sha: proof(version).sourceSha }],
    },
    [`repos/hebbianai/dure/contents/package.json?ref=${proof(version).tagSha}`]: {
      content: Buffer.from(`{"version":"${version}"}\n`).toString("base64"),
    },
  });
  // The record the release run's source job wrote for that tag.
  const selection = (version) => ({
    schemaVersion: 1,
    runId: "4242",
    sourceRef: "main",
    workflowSha: proof(version).workflowSha,
    sourceSha: proof(version).sourceSha,
    tag: `v${version}`,
    verification: "full",
  });
  const preflight = (value) => {
    const result = value.run(script, "preflight");
    success(result);
    return { ...JSON.parse(result.stdout), log: result.stderr };
  };

  test("preflight steps from main's versions or from a newer verified release", () => {
    const value = fixture({ remoteVersion: false });
    // Main reconciled: its versions name the newest published release.
    value.change({ extraReleases: [release("0.2.28")], routes: made(value, "0.2.28"), selection: selection("0.2.28") });
    expect(preflight(value)).toMatchObject({ tag: "v0.2.29", published: "0.2.28" });
    // Main one release behind: v0.2.29's bookkeeping has not landed yet.
    value.change({
      extraReleases: [release("0.2.28"), release("0.2.29")],
      routes: made(value, "0.2.29"),
      selection: selection("0.2.29"),
    });
    expect(preflight(value)).toMatchObject({ tag: "v0.2.30", published: "0.2.29" });
    // Reserved by a run that failed before publishing it: that version is burned too.
    value.change({ routes: made(value, "0.2.29", { published: false }), selection: selection("0.2.29") });
    expect(preflight(value)).toMatchObject({ tag: "v0.2.30", published: "0.2.29" });
    // No version tags at all leaves main's versions.
    value.change({ routes: { "repos/hebbianai/dure/git/matching-refs/tags/v": [] } });
    expect(preflight(value)).toMatchObject({ tag: "v0.2.29", published: "" });
    expect(writes(value)).toEqual([]);
  });

  test("preflight falls back to main's versions as before, and says why, when a check fails or GitHub can't be read", () => {
    const value = fixture({ remoteVersion: false });
    const routes = made(value, "0.2.29");
    routes[`repos/hebbianai/dure/commits/${proof("0.2.29").tagSha}`] = {
      commit: { committer: { date: tagDate } },
      parents: [{ sha: "f".repeat(40) }],
    };
    value.change({ extraReleases: [release("0.2.29")], routes, selection: selection("0.2.29") });
    // As before this change: main's 0.2.28 + 1 is the version just published, so the
    // release stops until the bookkeeping lands, and never takes an unverified version.
    let result = value.run(script, "preflight");
    expect(result.status).toBe(1);
    expect(result.stderr).toContain(
      "not following the newest release tag v0.2.29: its tag commit does not step from its run's source",
    );
    expect(result.stderr).toContain("release_version_already_reserved: hebbianai/dure/v0.2.29");
    value.change({ routes: { ...made(value, "0.2.29"), "repos/hebbianai/dure/git/matching-refs/tags/v": 502 } });
    result = value.run(script, "preflight");
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("GitHub could not be read");
    expect(result.stderr).toContain("release_version_already_reserved: hebbianai/dure/v0.2.29");
    expect(writes(value)).toEqual([]);
  });

  test("the version step checks the release itself, and refuses a candidate that followed one it refuses", () => {
    const value = fixture({ remoteVersion: false });
    value.change({ extraReleases: [release("0.2.29")], routes: made(value, "0.2.29"), selection: selection("0.2.29") });
    value.git("switch", "--detach", value.sourceSha);
    const candidate = path.join(value.root, "candidate-after-v0.2.29");
    value.prepareCandidate(candidate, "0.2.29");
    // Preflight followed v0.2.29; by the version step its record no longer names it.
    value.change({ selection: selection("0.2.28") });
    const result = value.run(script, "version", candidate);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("not following the newest release tag v0.2.29: no release run's record names it");
    expect(result.stderr).toContain("release_candidate_version_mismatch: the candidate has 0.2.30, this step 0.2.29");
    expect(writes(value)).toEqual([]);
  });

  test("the version step accepts only a candidate that followed the same release", () => {
    const value = fixture({ remoteVersion: false });
    value.change({ extraReleases: [release("0.2.29")], routes: made(value, "0.2.29"), selection: selection("0.2.29") });
    value.git("switch", "--detach", value.sourceSha);
    // Made from main's versions alone, it names the version already published.
    expect(value.run(script, "version", value.candidate).status).toBe(1);
    expect(writes(value)).toEqual([]);
    const candidate = path.join(value.root, "candidate-after-v0.2.29");
    expect(value.prepareCandidate(candidate, "0.2.29")).toMatchObject({
      currentVersion: "0.2.28",
      version: "0.2.30",
    });
    success(value.run(script, "version", candidate));
    expect(value.git("show", "-s", "--format=%P", "HEAD")).toBe(value.sourceSha);
    expect(JSON.parse(value.git("show", "HEAD:package.json")).version).toBe("0.2.30");
    expect(value.git("ls-remote", "--refs", "origin", "refs/tags/v0.2.30")).toContain("refs/tags/v0.2.30");
  });

  test("a rerun of the version step after it pushed its tag steps past that tag and goes on", () => {
    const value = fixture({ remoteVersion: false });
    value.change({ extraReleases: [release("0.2.29")], routes: made(value, "0.2.29"), selection: selection("0.2.29") });
    value.git("switch", "--detach", value.sourceSha);
    const candidate = path.join(value.root, "candidate-after-v0.2.29");
    value.prepareCandidate(candidate, "0.2.29");
    success(value.run(script, "version", candidate));
    const sha = value.git("rev-parse", "HEAD");
    // The step failed after its push. Its run (239) wrote the record for v0.2.30,
    // which is now the newest tag.
    const routes = made(value, "0.2.29");
    routes["repos/hebbianai/dure/git/matching-refs/tags/v"] = [
      ...routes["repos/hebbianai/dure/git/matching-refs/tags/v"],
      { ref: "refs/tags/v0.2.30", object: { type: "commit", sha } },
    ];
    routes[`repos/hebbianai/dure/contents/package.json?ref=${sha}`] = {
      content: Buffer.from('{"version":"0.2.30"}\n').toString("base64"),
    };
    routes[`repos/hebbianai/dure/commits/${sha}`] = { commit: { committer: { date: tagDate } }, parents: [{ sha: value.sourceSha }] };
    const own = { ...selection("0.2.29"), runId: "239", sourceSha: value.sourceSha, tag: "v0.2.30" };
    value.change({ routes, selections: { 4242: selection("0.2.29"), 239: own }, hasRemoteTag: true, tagSha: sha });
    value.git("switch", "--detach", value.sourceSha);
    // A first attempt never takes the newest tag for its own.
    const first = value.run(script, "version", candidate);
    expect(first.status).toBe(1);
    expect(first.stderr).toContain("not following the newest release tag v0.2.30: no release run's record names it");
    value.env.GITHUB_RUN_ATTEMPT = "2";
    const rerun = value.run(script, "version", candidate);
    success(rerun);
    expect(rerun.stderr).not.toContain("not following");
    expect(value.git("rev-parse", "HEAD")).toBe(value.sourceSha);
    expect(value.git("ls-remote", "--refs", "origin", "refs/tags/v0.2.30")).toBe(`${sha}\trefs/tags/v0.2.30`);
    // Another run's record for v0.2.30 is no reason to step past it.
    value.change({ selections: { 4242: selection("0.2.29"), 239: { ...own, tag: "v0.2.31" } } });
    const other = value.run(script, "version", candidate);
    expect(other.status).toBe(1);
    // No other run's record names v0.2.30.
    expect(other.stderr).toContain("not following the newest release tag v0.2.30: no release run's record names it");
    expect(other.stderr).toContain("release_candidate_version_mismatch: the candidate has 0.2.30, this step 0.2.29");
  });
});

test("preflight requires an unused next version and exact public source CI", () => {
  const value = fixture({ remoteVersion: false });
  success(value.run(script, "preflight"));
  value.change({ ciConclusion: "failure" });
  expect(value.run(script, "preflight").stderr).toContain(
    "release_exact_ci_required",
  );
  value.change({ ciConclusion: "success", hasRemoteTag: true });
  expect(value.run(script, "preflight").stderr).toContain(
    "release_version_already_reserved",
  );
  expect(writes(value)).toEqual([]);
});

test.each([
  { ciJobs: skippedCodeJobs },
  { ciJobs: { "Frontend checks (shard 2)": "skipped" } },
  { ciJobs: { "Script checks (deadlines)": "skipped" } },
  { ciJobs: { "Public repository checks": "skipped" } },
])("preflight refuses successful exact CI that did not run every code suite job: %j", (gap) => {
  const value = fixture({ remoteVersion: false });
  value.change(gap);
  const result = value.run(script, "preflight");
  expect(result.status).toBe(1);
  expect(result.stderr).toContain(`release_exact_ci_required: ${value.sourceSha} (run 1000: `);
  expect(result.stderr).toContain(`${Object.keys(gap.ciJobs).at(-1)} skipped`);
  expect(result.stderr).toContain(
    "gh workflow run public-repository.yml --repo hebbianai/dure --ref main",
  );
  expect(writes(value)).toEqual([]);
});

test("preflight refuses a full pull request run at the exact source commit", () => {
  // It checked a merge commit, planned from the pull request base.
  const value = fixture({ remoteVersion: false });
  value.change({ ciRuns: { [value.sourceSha]: [{ event: "pull_request", headBranch: "feature" }] } });
  const result = value.run(script, "preflight");
  expect(result.status).toBe(1);
  expect(result.stderr).toContain(`release_exact_ci_required: ${value.sourceSha} (no successful run)`);
  expect(writes(value)).toEqual([]);
  value.change({
    ciRuns: { [value.sourceSha]: [{ event: "pull_request", headBranch: "feature" }, { event: "workflow_dispatch" }] },
  });
  success(value.run(script, "preflight"));
});

test("preflight accepts a full exact run beside a documentation-only run", () => {
  const value = fixture({ remoteVersion: false });
  value.change({ ciRuns: { [value.sourceSha]: [{ jobs: skippedCodeJobs }, {}] } });
  success(value.run(script, "preflight"));
  const jobRoutes = value
    .calls()
    .filter((args) => args[0] === "api" && args[1].includes("/jobs?"))
    .map((args) => args[1]);
  expect(jobRoutes).toEqual([
    "repos/hebbianai/dure/actions/runs/1000/jobs?filter=latest&per_page=100",
    "repos/hebbianai/dure/actions/runs/1001/jobs?filter=latest&per_page=100",
  ]);
});

describe("preflight for a commit that landed through the merge queue", () => {
  const queue = (overrides = {}) => ({
    event: "merge_group",
    headBranch: `gh-readonly-queue/main/pr-1574-${"b".repeat(40)}`,
    ...overrides,
  });
  // The push run that found every commit checked by the queue repeats no suite.
  const landed = { jobs: skippedCodeJobs };
  const preflight = (runs) => {
    const value = fixture({ remoteVersion: false });
    value.change({ ciRuns: { [value.sourceSha]: runs } });
    return { value, result: value.run(script, "preflight") };
  };

  test("takes the suites from the queue's run of the same commit", () => {
    for (const runs of [[landed, queue()], [queue(), landed]]) success(preflight(runs).result);
  });

  test.each([
    // The queue run checked one change on top of the entry ahead; only main's own
    // run knows that everything below it was checked too.
    ["main's run is missing", [queue()]],
    ["main's run failed", [{ conclusion: "failure" }, queue()]],
    ["the queue run failed", [landed, queue({ conclusion: "failure" })]],
    ["the queue run skipped the suites too", [landed, queue({ jobs: skippedCodeJobs })]],
    ["the queue run is another branch's", [landed, queue({ headBranch: `gh-readonly-queue/next/pr-1-${"b".repeat(40)}` })]],
  ])("refuses when %s", (_, runs) => {
    const { value, result } = preflight(runs);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain(`release_exact_ci_required: ${value.sourceSha}`);
    expect(writes(value)).toEqual([]);
  });
});

// Rewrites a fixture repository's package.json through `change`.
function editManifest(repo, change) {
  const file = path.join(repo, "package.json");
  fs.writeFileSync(file, `${JSON.stringify(change(JSON.parse(fs.readFileSync(file, "utf8"))), null, 2)}\n`);
}

describe("a Beta builds main's newest commit its checks reached, not one with a run of every suite (#2866)", () => {
  // The successful public runs GitHub lists, as public-ci.mjs reads them.
  const listed = (event, branch) =>
    `repos/hebbianai/dure/actions/workflows/public-repository.yml/runs?event=${event}&status=success&per_page=100${branch ? `&branch=${branch}` : ""}`;
  const done = (head_sha, head_branch, event) => ({ head_sha, head_branch, event, status: "completed", conclusion: "success" });
  const checks = ({ main = [], queue = [] } = {}) => ({
    [listed("push", "main")]: { workflow_runs: main.map((sha) => done(sha, "main", "push")) },
    [listed("workflow_dispatch", "main")]: { workflow_runs: [] },
    [listed("merge_group")]: {
      workflow_runs: queue.map(([sha, base]) => done(sha, `gh-readonly-queue/main/pr-2866-${base}`, "merge_group")),
    },
  });
  // main: v0.2.28's source (tagged here as its tag), green, first, head; main's
  // runs on the last two failed, as every other run of the fixture does.
  // `changing` is a file first writes, `edit` what else it changes.
  const beta = ({ changing, edit } = {}) => {
    const value = fixture({ remoteVersion: false });
    value.env.RELEASE_VERIFICATION = "beta";
    const commit = (message) => {
      value.git("-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", message);
      return value.git("rev-parse", "HEAD");
    };
    value.git("tag", "v0.2.28", value.sourceSha);
    const green = commit("green");
    if (changing) {
      fs.mkdirSync(path.dirname(path.join(value.repo, changing)), { recursive: true });
      fs.writeFileSync(path.join(value.repo, changing), "// changed\n");
      value.git("add", changing);
    }
    if (edit) {
      edit(value.repo);
      value.git("add", "-A");
    }
    const first = commit("first");
    const head = commit("head");
    value.env.GITHUB_SHA = head;
    value.change({ ciConclusion: "failure" });
    return { value, green, first, head };
  };

  // The commits a successful preflight chose.
  const chosen = (value) => {
    const result = value.run(script, "preflight");
    success(result);
    const { sourceSha, workflowSha, releaseOfMain } = JSON.parse(result.stdout);
    return { sourceSha, workflowSha, releaseOfMain };
  };

  test("starts once the queue checked every commit above main's newest green run", () => {
    const { value, green, first, head } = beta();
    value.change({ routes: checks({ main: [green], queue: [[first, green], [head, first]] }) });
    expect(chosen(value)).toEqual({ sourceSha: head, workflowSha: head, releaseOfMain: true });
    expect(value.calls().some((args) => args[0] === "run" && args[1] === "list")).toBe(false);
    expect(writes(value)).toEqual([]);
  });

  test("builds the newest checked commit below a head that isn't checked yet, or whose check failed, and hands its build on", () => {
    const { value, green, first, head } = beta();
    // first was put on main outside the queue, so the queue's check of head
    // says nothing of it; main's runs on both failed.
    value.change({ routes: checks({ main: [green], queue: [[head, first]] }) });
    expect(chosen(value)).toEqual({ sourceSha: green, workflowSha: head, releaseOfMain: true });
    expect(writes(value)).toEqual([]);
    value.change({ routes: checks({ main: [green, first], queue: [[head, first]] }) });
    expect(chosen(value).sourceSha).toBe(head);
    value.change({ routes: checks({ main: [green, first] }) });
    expect(chosen(value).sourceSha).toBe(first);
    value.change({ routes: checks({ main: [head] }) });
    expect(chosen(value).sourceSha).toBe(head);
    // A run of every suite on a commit main's checks don't reach counts too.
    value.change({ routes: checks({ main: [green] }), ciConclusions: { [head]: "success" } });
    expect(chosen(value).sourceSha).toBe(head);
  });

  test("runs from main's head while its release tooling is its source's, and waits for the head's check when it isn't", () => {
    const { value, green, head } = beta({ changing: "scripts/build-latest-json.mjs" });
    value.change({ routes: checks({ main: [green] }) });
    const result = value.run(script, "preflight");
    expect(result.status).toBe(1);
    expect(result.stderr).toContain(
      `release_beta_workflow_ci_required: ${head} (the release tooling differs from ${green}: scripts/build-latest-json.mjs); ` +
        `release_beta_ci_required: ${head} (main's checks reach ${green})`,
    );
    expect(writes(value)).toEqual([]);
    value.change({ ciConclusions: { [head]: "success" } });
    expect(chosen(value)).toEqual({ sourceSha: head, workflowSha: head, releaseOfMain: true });
  });

  test.each([
    ["a release workflow", { changing: ".github/workflows/release.yml" }, false],
    ["an unrelated workflow", { changing: ".github/workflows/full-verification-of-main.yml" }, true],
    ["a script's test", { changing: "scripts/build-latest-json.test.mjs" }, true],
    ["an unrelated QA script", { changing: "scripts/qa/lib/ui-capture-plan.mjs" }, true],
    ["the app", { changing: "src/lib/changed.ts" }, true],
    ["package.json's version alone", { edit: (repo) => editManifest(repo, (manifest) => ({ ...manifest, version: "0.2.29" })) }, true],
    ["package.json beyond its version", { edit: (repo) => editManifest(repo, (manifest) => ({ ...manifest, private: !manifest.private })) }, false],
  ])("a change to %s between the source and main's head %s", (_, change, accepted) => {
    const { value, green, head } = beta(change);
    value.change({ routes: checks({ main: [green] }) });
    const result = value.run(script, "preflight");
    if (accepted) {
      success(result);
      expect(JSON.parse(result.stdout)).toMatchObject({ sourceSha: green, workflowSha: head });
    } else {
      expect(result.status).toBe(1);
      expect(result.stderr).toContain(`release_beta_workflow_ci_required: ${head} (the release tooling differs from ${green}:`);
    }
  });

  test("waits for main's run of every suite when the checks themselves changed since the version it follows", () => {
    const { value, green, first, head } = beta({ changing: "scripts/public-ci.mjs" });
    value.change({ routes: checks({ main: [green], queue: [[first, green], [head, first]] }) });
    const result = value.run(script, "preflight");
    expect(result.status).toBe(1);
    // It builds green, below the change, and the head that runs it needs a run of every suite.
    expect(result.stderr).toContain(
      `release_beta_workflow_ci_required: ${head} (the release tooling differs from ${green}: scripts/public-ci.mjs); ` +
        `release_beta_ci_required: ${head} (the checks changed since v0.2.28: scripts/public-ci.mjs); release_exact_ci_required: ${head}`,
    );
    expect(writes(value)).toEqual([]);
    value.change({ ciConclusions: { [head]: "success" } });
    success(value.run(script, "preflight"));
    // Without the tag it can't tell, so it waits for that run too.
    value.git("tag", "-d", "v0.2.28");
    value.change({ ciConclusions: {} });
    expect(value.run(script, "preflight").stderr).toContain(`(what changed since v0.2.28 is unreadable)`);
  });

  test("a branch's draft takes a version, and the checks still compare with main's last release", () => {
    const { value, green, first, head } = beta({ changing: "scripts/public-ci.mjs" });
    // v0.2.28 as a release of main makes it: a version commit on main's green.
    // Then a branch from first, below the head, got a draft: v0.2.29.
    const versionCommit = (tag, source) => {
      value.git("switch", "--quiet", "--detach", source);
      value.git("-c", "commit.gpgsign=false", "commit", "--quiet", "--allow-empty", "-m", `release: ${tag}`);
      value.git("tag", "--force", tag);
      return value.git("rev-parse", "HEAD");
    };
    versionCommit("v0.2.28", green);
    value.git("switch", "--quiet", "--detach", first);
    value.git("-c", "commit.gpgsign=false", "commit", "--quiet", "--allow-empty", "-m", "a branch's own work");
    const branch = value.git("rev-parse", "HEAD");
    const tagSha = versionCommit("v0.2.29", branch);
    value.git("switch", "--quiet", "--detach", head);
    const workflowSha = "d".repeat(40);
    const at = (route) => `repos/hebbianai/dure/${route}`;
    const routes = {
      ...checks({ main: [green], queue: [[first, green], [head, first]] }),
      [at("git/matching-refs/tags/v")]: ["v0.2.28", "v0.2.29"].map((tag) => ({ ref: `refs/tags/${tag}` })),
      [at("git/ref/tags/v0.2.29")]: { object: { type: "commit", sha: tagSha } },
      [at(`contents/package.json?ref=${tagSha}`)]: { content: Buffer.from('{"version":"0.2.29"}').toString("base64") },
      [at(`commits/${tagSha}`)]: { commit: { message: "release: v0.2.29\n\nRelease-Run: 4242" }, parents: [{ sha: branch }] },
      [at("actions/runs/4242")]: {
        id: 4242, repository: { full_name: "hebbianai/dure" }, path: ".github/workflows/release.yml",
        event: "workflow_dispatch", head_branch: "main", head_sha: workflowSha,
        actor: { login: "release-admin" }, triggering_actor: { login: "release-admin" },
      },
      [at("actions/runs/4242/jobs?per_page=100")]: { jobs: [{ name: "version", conclusion: "success" }] },
    };
    value.change({
      routes,
      selections: { 4242: {
        schemaVersion: 1, runId: "4242", sourceRef: "a-branch", workflowSha, sourceSha: branch, tag: "v0.2.29", verification: "beta",
      } },
    });
    // The branch left main above the change to the checks. Compared with its
    // draft, that change would pass unseen; compared with v0.2.28 it doesn't.
    const refused = value.run(script, "preflight");
    expect(refused.status).toBe(1);
    expect(refused.stderr).toContain(`release_beta_ci_required: ${head} (the checks changed since v0.2.28: scripts/public-ci.mjs)`);
    expect(refused.stderr).not.toContain("not following");
    value.change({ ciConclusions: { [head]: "success" } });
    const before = value.calls().length;
    const result = value.run(script, "preflight");
    success(result);
    expect(JSON.parse(result.stdout)).toMatchObject({ sourceSha: head, tag: "v0.2.30", published: "0.2.29" });
    // One read of the floor serves both the choice of the source and its version.
    const reads = value.calls().slice(before).map((args) => args[1]);
    expect(reads.filter((route) => route === at("git/matching-refs/tags/v"))).toHaveLength(1);
    expect(reads.filter((route) => route === at("actions/runs/4242"))).toHaveLength(1);
    expect(writes(value)).toEqual([]);
  });

  test("starts no version when the newest release already has the commit it would build (v0.3.127)", () => {
    const { value, green, first, head } = beta();
    const released = value.sourceSha;
    // Main's checks reach no further than v0.2.28's own source.
    value.change({ routes: checks({ main: [released] }) });
    const result = value.run(script, "preflight");
    expect(result.status).toBe(1);
    expect(result.stderr).toContain(
      `release_beta_source_required: v0.2.28 already has ${released}, the newest commit a Beta could build`,
    );
    expect(result.stderr).toContain(`Not building ${head}: release_beta_ci_required: ${head} (main's checks reach ${released})`);
    expect(writes(value)).toEqual([]);
    // Once a commit above it is checked, that one is built.
    value.change({ routes: checks({ main: [released, green] }) });
    expect(chosen(value).sourceSha).toBe(green);
    // Nor is a commit below the release's source: v0.2.28 came from first.
    value.git("tag", "--force", "v0.2.28", first);
    const below = value.run(script, "preflight");
    expect(below.status).toBe(1);
    expect(below.stderr).toContain(`release_beta_source_required: v0.2.28 already has ${first}`);
    expect(writes(value)).toEqual([]);
  });

  test("refuses without a green run of main within reach, and when GitHub can't be read", () => {
    const { value, first, head } = beta();
    value.change({ routes: checks({ queue: [[first, value.sourceSha], [head, first]] }) });
    const result = value.run(script, "preflight");
    // The walk ends at v0.2.28's own source, which nothing above it on main passed.
    expect(result.stderr).toContain(`release_beta_source_required: v0.2.28 already has ${value.sourceSha}`);
    expect(result.stderr).toContain(`release_beta_ci_required: ${head} (no successful run of main within reach)`);
    // Without a release in main's history the walk reaches its end.
    value.git("tag", "-d", "v0.2.28");
    const unreleased = value.run(script, "preflight");
    expect(unreleased.status).toBe(1);
    expect(unreleased.stderr).toContain("release_beta_source_required: none of main's newest");
    expect(unreleased.stderr).not.toContain("already has");
    value.change({ routes: { ...checks(), [listed("merge_group")]: 502 } });
    expect(value.run(script, "preflight").status).toBe(1);
    expect(writes(value)).toEqual([]);
  });

  test("publishes without waiting for its tag's run; a full version waits for it", () => {
    const value = fixture();
    // The release run that selected it, and skipped the full regression.
    value.change({
      actualVerification: "skipped",
      selection: {
        schemaVersion: 1,
        runId: "239",
        sourceRef: "main",
        workflowSha: value.sourceSha,
        sourceSha: value.sourceSha,
        tag: "v0.2.29",
        verification: "beta",
      },
    });
    success(value.run(script, "stage", "v0.2.29", value.original, value.sourceSha, "beta"));
    // Its source job checked the source and workflow commits; lists of recent runs aren't read again.
    value.change({ ciConclusion: "failure" });
    success(value.run(script, "verify", "v0.2.29"));
    expect(value.calls().some((args) => args[0] === "api" && args[1].includes("/actions/workflows/"))).toBe(false);
    expect(value.calls().some((args) => args[0] === "run" && args[1] === "list")).toBe(false);

    const full = fixture();
    success(stage(full));
    full.change({ ciConclusions: { [full.tagSha]: "failure" } });
    expect(full.run(script, "verify", "v0.2.29").stderr).toContain(`release_exact_ci_required: ${full.tagSha}`);
  });
});

test("freezes default main without a manually copied source SHA", () => {
  const value = fixture({ remoteVersion: false });
  delete value.env.REQUESTED_SOURCE_SHA;
  delete value.env.RELEASE_SOURCE_SHA;
  delete value.env.REQUESTED_SOURCE_REF;
  const result = value.run(script, "preflight");
  success(result);
  expect(JSON.parse(result.stdout)).toMatchObject({
    sourceSha: value.sourceSha, workflowSha: value.sourceSha, sourceRef: "main", releaseOfMain: true,
  });
  expect(value.calls().some((args) => args[1]?.includes("/commits/"))).toBe(false);
  expect(writes(value)).toEqual([]);
});

test.each(["release-candidate", "refs/tags/reviewed-candidate", "sha"])(
  "freezes %s once while privileged versioning uses the selected parent",
  (input) => {
    const value = fixture({ remoteVersion: false });
    value.git("-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", "new workflow main");
    const workflowSha = value.git("rev-parse", "HEAD");
    const sourceRef = input === "sha" ? value.sourceSha : input;
    value.env.GITHUB_SHA = workflowSha;
    value.env.REQUESTED_SOURCE_REF = sourceRef;
    delete value.env.REQUESTED_SOURCE_SHA;
    delete value.env.RELEASE_SOURCE_SHA;
    value.change({ workflowSha, refs: { [sourceRef]: value.sourceSha } });
    const result = value.run(script, "preflight", path.join(value.root, "selection.json"));
    success(result);
    expect(JSON.parse(result.stdout)).toMatchObject({ sourceSha: value.sourceSha, workflowSha, sourceRef });
    const selection = JSON.parse(fs.readFileSync(path.join(value.root, "selection.json")));
    expect(selection).toMatchObject({ sourceSha: value.sourceSha, workflowSha, sourceRef, tag: "v0.2.29" });
    value.change({ refs: { [sourceRef]: workflowSha } });
    value.git("switch", "--detach", value.sourceSha);
    value.env.RELEASE_SOURCE_SHA = value.sourceSha;
    success(value.run(script, "version", value.candidate));
    expect(value.git("show", "-s", "--format=%P", "HEAD")).toBe(value.sourceSha);
    expect(value.calls().filter((args) => args[1]?.includes("/commits/"))).toHaveLength(1);
  },
);

test("rejects non-admin dispatch and rerun actors before source resolution or writes", () => {
  const value = fixture({ remoteVersion: false });
  value.change({ permissions: { "release-admin": "write" } });
  expect(value.run(script, "preflight").stderr).toContain("release_admin_required");
  value.env.GITHUB_TRIGGERING_ACTOR = "reader";
  value.change({ permissions: { reader: "read" } });
  expect(value.run(script, "preflight").stderr).toContain("release_admin_required");
  expect(value.calls().some((args) => args[1]?.includes("/commits/"))).toBe(false);
  expect(writes(value)).toEqual([]);
});

test("binds publication to the workflow SHA and its frozen selection artifact, not mutable main", () => {
  const value = fixture();
  const workflowSha = "b".repeat(40);
  value.env.GITHUB_SHA = workflowSha;
  value.change({ workflowSha });
  success(stage(value));
  success(value.run(script, "verify", "v0.2.29"));
  value.change({ selection: {
    schemaVersion: 1, runId: "239", sourceRef: "main", workflowSha,
    sourceSha: "c".repeat(40), tag: "v0.2.29", verification: "full",
  } });
  const before = writes(value).length;
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain("release_selection_mismatch");
  expect(writes(value)).toHaveLength(before);
});

test.each(["refs/pull/1/head", "https://github.com/other/fork", "main~1", "--help", "main\nforged=value"])(
  "refuses non-source input %j before resolving it",
  (ref) => {
    const value = fixture({ remoteVersion: false });
    value.env.REQUESTED_SOURCE_REF = ref;
    expect(value.run(script, "preflight").status).toBe(1);
    expect(value.calls().some((args) => args[1]?.includes("/commits/"))).toBe(false);
    expect(writes(value)).toEqual([]);
  },
);

test("does not reselect a moving branch when rerunning the source job", () => {
  const value = fixture({ remoteVersion: false });
  value.env.GITHUB_RUN_ATTEMPT = "2";
  value.env.REQUESTED_SOURCE_REF = "candidate";
  expect(value.run(script, "preflight").stderr).toContain("release_selection_rerun_forbidden");
  expect(value.calls().some((args) => args[1]?.includes("/commits/"))).toBe(false);
  expect(writes(value)).toEqual([]);
});

test("checks both the protected workflow CI and selected source CI", () => {
  const value = fixture({ remoteVersion: false });
  value.git("-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", "workflow main");
  const workflowSha = value.git("rev-parse", "HEAD");
  value.env.GITHUB_SHA = workflowSha;
  value.env.REQUESTED_SOURCE_REF = "candidate";
  value.change({ refs: { candidate: value.sourceSha }, ciConclusions: { [workflowSha]: "failure" } });
  expect(value.run(script, "preflight").stderr).toContain(`release_exact_ci_required: ${workflowSha}`);
  value.change({ ciConclusions: { [value.sourceSha]: "failure" } });
  expect(value.run(script, "preflight").stderr).toContain(`release_exact_ci_required: ${value.sourceSha}`);
  expect(writes(value)).toEqual([]);
});

test("refuses a successful build run from a different protected workflow commit", () => {
  const value = fixture();
  success(stage(value));
  value.change({ workflowSha: "d".repeat(40) });
  const before = writes(value).length;
  expect(value.run(script, "publish", "v0.2.29").stderr).toContain("release_workflow_source_mismatch");
  expect(writes(value)).toHaveLength(before);
});

test.each(["version", "stage"])("refuses a non-admin rerun of privileged %s", (command) => {
  const value = fixture({ remoteVersion: command === "stage" });
  value.env.GITHUB_TRIGGERING_ACTOR = "reader";
  value.change({ permissions: { reader: "read" } });
  const result = command === "stage" ? stage(value) : value.run(script, "version", value.candidate);
  expect(result.stderr).toContain("release_admin_required");
  expect(value.git("rev-parse", "HEAD")).toBe(command === "stage" ? value.tagSha : value.sourceSha);
  expect(writes(value)).toEqual([]);
});

test("a Beta draft's notes say it had the short check and that the full regression comes before Stable (#2865)", () => {
  const value = fixture();
  success(value.run(script, "stage", "v0.2.29", value.original, value.sourceSha, "beta"));
  const body = value.state().release.body;
  expect(body).toContain("Beta: this version had the short check every Beta version gets");
  expect(body).toContain("The full regression comes before a version reaches Stable");
  expect(body).not.toContain("Full release regression completed.");
  expect(body).not.toMatch(/emergency|DEFERRED/i);
  expect(body).toContain('"verification":"beta"');
});

describe("promoting to Stable (#2865)", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const feedOf = (entry) => entry && JSON.parse(Buffer.from(entry.content, "base64"));
  /** A published release of `verification`, on Beta for `age` milliseconds. */
  function published(verification = "full", age = DAY + 60_000) {
    const value = fixture();
    success(value.run(script, "stage", "v0.2.29", value.original, value.sourceSha, verification));
    if (verification !== "full") {
      const { sourceSha, workflowSha } = value.state();
      value.change({
        actualVerification: "skipped",
        selection: { schemaVersion: 1, runId: "239", sourceRef: "main", workflowSha: workflowSha ?? sourceSha, sourceSha, tag: "v0.2.29", verification },
      });
    }
    value.change({ publishedAt: new Date(Date.now() - age).toISOString() });
    success(value.run(script, "publish", "v0.2.29"));
    return value;
  }

  test("moves the Stable feed to the same signed files as the Beta feed, and nothing else", () => {
    const value = published();
    const beta = value.state().previous;
    const assets = value.state().release.assets;
    // The raw cache reads the feed this first promotion creates as missing at first.
    value.change({ stableCached404: 2 });
    success(value.run(script, "stable", "v0.2.29"));
    expect(value.state().stableCached404).toBe(0);
    const stable = feedOf(value.state().stablePrevious);
    expect(stable).toEqual({ ...feedOf(beta), channel: "stable" });
    expect(value.state().previous).toEqual(beta);
    expect(value.state().release.assets).toEqual(assets);
    // Running it again finds the feed already there and writes nothing.
    const before = writes(value).length;
    success(value.run(script, "stable", "v0.2.29"));
    expect(writes(value)).toHaveLength(before);
  });

  test("a Beta release publishes to the Beta feed, and Stable refuses it without the full regression", () => {
    const value = published("beta");
    expect(feedOf(value.state().previous).version).toBe("0.2.29");
    const before = writes(value).length;
    expect(value.run(script, "stable", "v0.2.29").stderr).toContain(
      "stable_requires_full_regression: v0.2.29 was released with verification=beta",
    );
    expect(value.state().stablePrevious).toBeUndefined();
    expect(writes(value)).toHaveLength(before);
  });

  test.each([
    ["a version on Beta for less than a day", { age: DAY - 60_000 }, "stable_needs_a_day_on_beta"],
    [
      "an open serious report",
      { stableBlockers: [{ number: 4242 }, { number: 4243, pull_request: {} }] },
      "stable_blocked_by_open_reports: #4242 labelled blocks:stable",
    ],
  ])("refuses %s and writes nothing", (_name, { age, ...change }, refusal) => {
    const value = published("full", age);
    value.change(change);
    const before = writes(value).length;
    expect(value.run(script, "stable", "v0.2.29").stderr).toContain(refusal);
    expect(value.state().stablePrevious).toBeUndefined();
    expect(writes(value)).toHaveLength(before);
  });

  test("refuses a version the Beta feed never offered, as when publishing stopped before it", () => {
    const value = published();
    value.change({ previous: value.state().originalPrevious });
    const before = writes(value).length;
    expect(value.run(script, "stable", "v0.2.29").stderr).toMatch(
      /stable_not_on_beta: the Beta feed offers [\d.]+, so v0\.2\.29 has not been on Beta/,
    );
    expect(value.state().stablePrevious).toBeUndefined();
    expect(writes(value)).toHaveLength(before);
  });

  test("refuses a draft, which has not been on Beta", () => {
    const value = fixture();
    success(stage(value));
    expect(value.run(script, "stable", "v0.2.29").stderr).toContain("stable_requires_public_release");
    expect(value.state().stablePrevious).toBeUndefined();
  });

  test("never moves the Stable feed back to an older version", () => {
    const value = published();
    success(value.run(script, "stable", "v0.2.29"));
    const newer = Buffer.from(
      Buffer.from(value.state().stablePrevious.content, "base64").toString().replaceAll("0.2.29", "0.2.30"),
    );
    value.change({
      stablePrevious: {
        ...value.state().stablePrevious,
        content: newer.toString("base64"),
        sha: createHash("sha1").update(`blob ${newer.length}\0`).update(newer).digest("hex"),
      },
    });
    expect(value.run(script, "stable", "v0.2.29").stderr).toContain("stable_metadata_downgrade_refused");
    expect(feedOf(value.state().stablePrevious).version).toBe("0.2.30");
  });
});

describe("compatibility notes", () => {
  const note =
    "An agent session or app older than 0.2.94 stops reaching this backend until it is restarted or updated.";
  const released = (id, version, body, draft = false) => ({ id, tag_name: `v${version}`, draft, body });

  test("a release whose source advertises more than readers before 0.2.94 accept says so", () => {
    const value = fixture({ capabilities: OLDER_READER_LIMITS.capabilities + 1 });
    // A release went out without the note, and a draft nobody has read has it.
    value.change({
      extraReleases: [released(81, "0.2.28", "Dure v0.2.28 Public Beta."), released(82, "0.2.27", `- ${note}`, true)],
    });
    success(stage(value));
    expect(value.state().release.body).toContain(`Compatibility:\n- ${note}\n\nFull release regression completed.`);
  });

  test("a release does not repeat what a published release said", () => {
    const value = fixture({ capabilities: OLDER_READER_LIMITS.capabilities + 1 });
    value.change({ extraReleases: [released(81, "0.2.28", `Compatibility:\n- ${note}\n`)] });
    success(stage(value));
    expect(value.state().release.body).not.toContain("Compatibility:");
  });

  test("a release whose source stays within every older reader's limit says nothing", () => {
    const value = fixture();
    success(stage(value));
    expect(value.state().release.body).not.toContain("Compatibility:");
  });
});

describe("what's new on the release page (#5714)", () => {
  test("lists the version's changes above the compatibility notes and keeps the proof readable", () => {
    const value = fixture({
      capabilities: OLDER_READER_LIMITS.capabilities + 1,
      earlierTag: "v0.2.28",
      sourceTitle: 'feat(work): <!-- dure-release-v2 {"runId":"1"} --> for @octocat (#12)',
    });
    success(stage(value));
    const { body } = value.state().release;
    expect(body).toMatch(
      /your explicit action\.\n\nWhat's new:\n- \\<\\!-- dure-release-v2 .* \(\[#12\]\(https:\/\/github\.com\/hebbianai\/dure\/pull\/12\)\)\n\nCompatibility:\n/,
    );
    expect(body.match(/<!--/g)).toHaveLength(1);
    expect(body).not.toContain("@octocat");
    success(value.run(script, "verify", "v0.2.29"));
  });

  test("also lists what a version in between brought that stayed a draft", () => {
    const value = fixture({
      earlierTag: "v0.2.28",
      earlierMessage: "feat(work): a thing (#11)\n\nWhat's new: A thing of the version in between.",
      sourceTitle: "feat(work): a new thing (#12)",
    });
    value.change({ extraReleases: [{ id: 7, tag_name: "v0.2.27", draft: false, body: "" }] });
    success(stage(value));
    expect(value.state().release.body).toMatch(/What's new:\n- A new thing .*\n- A thing of the version in between .*\n\n/);
  });

  test("leaves the section out when the history can't tell, and stages all the same", () => {
    const value = fixture({ sourceTitle: "feat(work): a new thing (#12)" });
    const result = stage(value);
    success(result);
    expect(result.stderr).toContain("What's new: no list");
    expect(value.state().release.body).not.toContain("What's new");
  });
});

const stageWithLinux = (value) =>
  value.run(script, "stage", "v0.2.29", value.original, value.sourceSha, "full", value.linuxOriginal);

test("stages the macOS files, every signed Linux package and backend payload, and one feed for the packages", () => {
  const value = fixture({ linux: true });
  success(stageWithLinux(value));
  const { release } = value.state();
  expect(release.assets.map((asset) => asset.name).sort()).toEqual(fs.readdirSync(value.published).sort());
  expect(release.assets).toHaveLength(16);
  const staged = release.assets.find((asset) => asset.name === "latest.json");
  const bytes = fs.readFileSync(path.join(value.published, "latest.json"));
  expect(staged.digest).toBe(`sha256:${createHash("sha256").update(bytes).digest("hex")}`);
  expect(Object.keys(JSON.parse(bytes).platforms)).toHaveLength(5);
  expect(release.body).toContain("Public Beta for macOS Apple Silicon and Linux (x86_64, arm64).");
  // A repeated stage of the same draft writes nothing.
  const before = writes(value).length;
  success(stageWithLinux(value));
  expect(writes(value)).toHaveLength(before);
});

test("publication with Linux compares both signed artifacts and moves the feed to every platform", () => {
  const value = fixture({ linux: true });
  success(stageWithLinux(value));
  success(value.run(script, "verify", "v0.2.29"));
  success(value.run(script, "publish", "v0.2.29"));
  expect(runDownloads(value)).toEqual(expect.arrayContaining(["release-assets-v0.2.29", "release-linux-assets-v0.2.29"]));
  const feed = Buffer.from(value.state().previous.content, "base64");
  expect(feed).toEqual(fs.readFileSync(path.join(value.published, "latest.json")));
  expect(curls(value).filter((args) => args.includes("--output"))).toHaveLength(16);
});

test("a run that signed Linux packages cannot publish a draft without them", () => {
  const value = fixture({ linux: true });
  success(stage(value));
  const result = value.run(script, "verify", "v0.2.29");
  expect(result.status).not.toBe(0);
  expect(result.stderr).toMatch(/release_asset_mismatch|release_assets_incomplete/);
  expect(value.state().release.draft).toBe(true);
});

test("a run with its Linux jobs switched off verifies exactly the four macOS files", () => {
  const value = fixture();
  success(stage(value));
  success(value.run(script, "verify", "v0.2.29"));
  expect(runDownloads(value)).not.toContain("release-linux-assets-v0.2.29");
  expect(value.state().release.assets).toHaveLength(4);
});

const draftDownloads = (value) =>
  value.calls().filter((args) => args[0] === "release" && args[1] === "download").length;
function verifiedDraft(value) {
  const verified = value.run(script, "verify", "v0.2.29");
  success(verified);
  return fs.realpathSync(path.join(evidence(verified), "receipt.json"));
}

test("publish reuses an unchanged verify of the same draft and still checks every public file", () => {
  const value = fixture({ linux: true });
  success(stageWithLinux(value));
  const receipt = verifiedDraft(value);
  const bytes = fs.readFileSync(receipt);
  expect(JSON.parse(bytes).toolingSha).toBe(value.git("rev-parse", "HEAD"));
  const artifacts = runDownloads(value).length, drafts = draftDownloads(value);
  const published = value.run(script, "publish", "v0.2.29", receipt);
  success(published);
  expect(published.stdout).toContain(`assets verified in ${receipt}`);
  expect(runDownloads(value).slice(artifacts)).toEqual(["release-selection"]);
  expect(draftDownloads(value)).toBe(drafts);
  expect(curls(value).filter((args) => args.includes("--output"))).toHaveLength(16);
  expect(value.state().release.draft).toBe(false);
  expect(Buffer.from(value.state().previous.content, "base64")).toEqual(
    fs.readFileSync(path.join(value.published, "latest.json")),
  );
  expect(JSON.parse(fs.readFileSync(path.join(evidence(published), "receipt.json")))).toMatchObject({
    command: "publish",
    draft: false,
    metadataUpdated: true,
    toolingSha: value.git("rev-parse", "HEAD"),
    verifyReceipt: {
      path: receipt,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      receipt: JSON.parse(bytes),
    },
    assets: JSON.parse(bytes).assets,
  });
});

test("with a receipt, an anonymous copy that differs from the verified bytes stops publish before the feed moves", () => {
  const value = fixture();
  success(stage(value));
  const receipt = verifiedDraft(value);
  const served = path.join(value.root, "served");
  fs.cpSync(value.original, served, { recursive: true });
  const image = path.join(served, "Dure_0.2.29_aarch64.dmg");
  const bytes = fs.readFileSync(image);
  bytes[0] ^= 1;
  fs.writeFileSync(image, bytes);
  const feed = value.state().previous;
  value.change({ published: served });
  const result = value.run(script, "publish", "v0.2.29", receipt);
  expect(result.status).toBe(1);
  expect(result.stdout).toContain(`assets verified in ${receipt}`);
  expect(value.state().previous).toEqual(feed);
  expect(feedWrites(value)).toBe(0);
  expect(fs.readdirSync(evidence(result))).not.toContain("receipt.json");
});

test("publish reads the draft again right before the flip and refuses one that changed meanwhile", () => {
  const value = fixture();
  success(stage(value));
  const receipt = verifiedDraft(value);
  const { release } = value.state();
  const changed = structuredClone(release);
  changed.assets.find((asset) => asset.name === "Dure.app.tar.gz").digest = `sha256:${"0".repeat(64)}`;
  for (const [extra, replacement, code] of [
    [[receipt], changed, "release_asset_mismatch: Dure.app.tar.gz"],
    [[], { ...release, id: 92 }, "release_draft_replaced"],
  ]) {
    value.change({ release, afterSelection: { release: replacement } });
    const before = writes(value).length;
    const result = value.run(script, "publish", "v0.2.29", ...extra);
    expect(result.stderr).toContain(code);
    expect(result.status).toBe(1);
    expect(writes(value)).toHaveLength(before);
    expect(value.state().release.draft).toBe(true);
  }
});

const editReceipt = (receipt, edit) =>
  fs.writeFileSync(receipt, JSON.stringify(edit(JSON.parse(fs.readFileSync(receipt)))));
test.each([
  ["another build run", "proof", (verified) => ({ ...verified, proof: { ...verified.proof, runId: "240" } })],
  ["a receipt that publish wrote", "command", (verified) => ({ ...verified, command: "publish" })],
  ["other tooling", "tooling", (verified) => ({ ...verified, toolingSha: "e".repeat(40) })],
])("publish downloads and compares again when the receipt is from %s", (_, field, edit) => {
  const value = fixture();
  success(stage(value));
  const receipt = verifiedDraft(value);
  editReceipt(receipt, edit);
  const artifacts = runDownloads(value).length, drafts = draftDownloads(value);
  const published = value.run(script, "publish", "v0.2.29", receipt);
  success(published);
  expect(published.stderr).toContain(`does not match this draft (${field}); downloading and comparing it again`);
  expect(runDownloads(value).slice(artifacts)).toEqual(["release-selection", "release-assets-v0.2.29"]);
  expect(draftDownloads(value)).toBe(drafts + 1);
  expect(value.state().release.draft).toBe(false);
  expect(JSON.parse(fs.readFileSync(path.join(evidence(published), "receipt.json")))).not.toHaveProperty("verifyReceipt");
});

test("a draft asset replaced after verify is refused before any write, with its receipt or without", () => {
  const value = fixture();
  success(stage(value));
  const receipt = verifiedDraft(value);
  const { release } = value.state();
  release.assets.find((asset) => asset.name === "Dure.app.tar.gz").digest = `sha256:${"0".repeat(64)}`;
  value.change({ release });
  const before = writes(value).length;
  for (const extra of [[receipt], []]) {
    const result = value.run(script, "publish", "v0.2.29", ...extra);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("release_asset_mismatch: Dure.app.tar.gz");
  }
  expect(writes(value)).toHaveLength(before);
  expect(value.state().release.draft).toBe(true);
});

test("only publish takes a receipt, and only one verify wrote, read before any download", () => {
  const value = fixture();
  success(stage(value));
  const receipt = verifiedDraft(value);
  expect(value.run(script, "verify", "v0.2.29", receipt).stderr).toContain("verify requires TAG\n");
  const copy = path.join(value.root, "receipt.json");
  fs.copyFileSync(receipt, copy);
  const downloads = runDownloads(value).length;
  for (const [given, code] of [
    ["", "release_verify_receipt_location"],
    [copy, "release_verify_receipt_location"],
    [path.join(path.dirname(receipt), "missing", "receipt.json"), "ENOENT"],
  ])
    expect(value.run(script, "publish", "v0.2.29", given).stderr).toContain(code);
  fs.chmodSync(receipt, 0o644);
  expect(value.run(script, "publish", "v0.2.29", receipt).stderr).toContain("release_verify_receipt_unsafe");
  expect(runDownloads(value)).toHaveLength(downloads);
  expect(value.state().release.draft).toBe(true);
});
