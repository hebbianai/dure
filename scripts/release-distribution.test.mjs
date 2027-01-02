import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import {
  RELEASE_FEEDS,
  planFeedUpdate,
  stableManifest,
  withLinuxPlatforms,
} from "./lib/release-feed.mjs";

const planBetaMetadataUpdate = (input) => planFeedUpdate({ channel: "beta", ...input });

test.each(["tauri.conf.json", "tauri.beta.conf.json"])(
  "%s consumes the feed maintained by public release publication",
  (filename) => {
    const config = JSON.parse(readFileSync(new URL(`../src-tauri/${filename}`, import.meta.url), "utf8"));
    expect(config.plugins.updater.endpoints).toEqual([RELEASE_FEEDS.beta.url]);
  },
);

test("the app reads exactly the two feeds the release tooling writes (#2865)", () => {
  const source = readFileSync(new URL("../src-tauri/src/app_update.rs", import.meta.url), "utf8");
  const feeds = [...source.matchAll(/const (\w+)_FEED: &str =\s*"([^"]+)";/g)].map(([, name, url]) => [name, url]);
  expect(feeds).toEqual([["BETA", RELEASE_FEEDS.beta.url], ["STABLE", RELEASE_FEEDS.stable.url]]);
});

const valid = {
  channel: "beta", version: "0.2.2", pub_date: "2026-09-08T00:00:00Z",
  platforms: { "darwin-aarch64": { signature: "signed-fixture", url: "https://github.com/hebbianai/hebbian-releases/releases/download/v0.2.2/Dure.app.tar.gz" } },
};

test("moves the existing beta feed to an immutable public-source release", () => {
  const prior = Buffer.from(JSON.stringify(valid));
  const sha = createHash("sha1").update(`blob ${prior.length}\0`).update(prior).digest("hex");
  const next = JSON.parse(JSON.stringify(valid).replaceAll("0.2.2", "0.2.29"));
  next.platforms["darwin-aarch64"].url = "https://github.com/hebbianai/dure/releases/download/v0.2.29/Dure.app.tar.gz";
  const bytes = Buffer.from(JSON.stringify(next));
  const previous = { type: "file", path: "beta/latest.json", encoding: "base64", content: prior.toString("base64"), sha };
  expect(planBetaMetadataUpdate({ tag: "v0.2.29", bytes, signature: "signed-fixture", previous })).toEqual({
    message: "Update Dure beta metadata to v0.2.29", branch: "main", content: bytes.toString("base64"), sha,
  });
});
test.each([
  ["version", { ...valid, version: "0.2.3" }],
  ["signature", { ...valid, platforms: { "darwin-aarch64": { ...valid.platforms["darwin-aarch64"], signature: "different" } } }],
  ["mutable URL", { ...valid, platforms: { "darwin-aarch64": { ...valid.platforms["darwin-aarch64"], url: "https://github.com/hebbianai/hebbian-releases/releases/latest/download/Dure.app.tar.gz" } } }],
  ["foreign URL", { ...valid, platforms: { "darwin-aarch64": { ...valid.platforms["darwin-aarch64"], url: "https://example.invalid/Dure.app.tar.gz" } } }],
  ["extra platform", { ...valid, platforms: { ...valid.platforms, "windows-x86_64": valid.platforms["darwin-aarch64"] } }],
  ["extra field", { ...valid, privateSource: "must not be copied" }],
  ["channel", { ...valid, channel: "stable" }],
])("rejects mismatched %s before planning a public metadata write", (_name, value) => {
  expect(() => planBetaMetadataUpdate({ tag: "v0.2.2", bytes: Buffer.from(JSON.stringify(value)), signature: "signed-fixture", previous: null })).toThrow();
});

test("conditional update uses the exact prior blob and rejects a substituted SHA", () => {
  const bytes = Buffer.from(JSON.stringify(valid));
  const prior = Buffer.from(JSON.stringify(valid).replaceAll("0.2.2", "0.2.1"));
  const sha = createHash("sha1").update(`blob ${prior.length}\0`).update(prior).digest("hex");
  const previous = { type: "file", path: "beta/latest.json", encoding: "base64", content: prior.toString("base64"), sha };
  expect(planBetaMetadataUpdate({ tag: "v0.2.2", bytes, signature: "signed-fixture", previous })).toEqual({ message: "Update Dure beta metadata to v0.2.2", branch: "main", content: bytes.toString("base64"), sha });
  expect(() => planBetaMetadataUpdate({ tag: "v0.2.2", bytes, signature: "signed-fixture", previous: { ...previous, sha: "f".repeat(40) } })).toThrow("beta_metadata_blob_mismatch");
});

const linuxRelease = (version) => ({
  channel: "beta", version, pub_date: "2026-11-10T00:00:00Z",
  platforms: {
    "darwin-aarch64": { signature: "signed-fixture", url: `https://github.com/hebbianai/dure/releases/download/v${version}/Dure.app.tar.gz` },
  },
});

test("adds every Linux installer target to the feed and leaves the macOS entry unchanged", () => {
  const macos = Buffer.from(JSON.stringify(linuxRelease("0.2.63")));
  const merged = withLinuxPlatforms(macos, (file) => `signature of ${file}\n`);
  const value = JSON.parse(merged);
  expect(value.platforms).toEqual({
    "darwin-aarch64": linuxRelease("0.2.63").platforms["darwin-aarch64"],
    "linux-aarch64-appimage": { signature: "signature of Dure_0.2.63_aarch64.AppImage", url: "https://github.com/hebbianai/dure/releases/download/v0.2.63/Dure_0.2.63_aarch64.AppImage" },
    "linux-aarch64-deb": { signature: "signature of Dure_0.2.63_arm64.deb", url: "https://github.com/hebbianai/dure/releases/download/v0.2.63/Dure_0.2.63_arm64.deb" },
    "linux-x86_64-appimage": { signature: "signature of Dure_0.2.63_amd64.AppImage", url: "https://github.com/hebbianai/dure/releases/download/v0.2.63/Dure_0.2.63_amd64.AppImage" },
    "linux-x86_64-deb": { signature: "signature of Dure_0.2.63_amd64.deb", url: "https://github.com/hebbianai/dure/releases/download/v0.2.63/Dure_0.2.63_amd64.deb" },
  });
  expect(planBetaMetadataUpdate({ tag: "v0.2.63", bytes: merged, signature: "signed-fixture", previous: null })).toMatchObject({ content: merged.toString("base64") });
  // A newer Linux-carrying feed replaces a macOS-only one, never the reverse.
  const prior = Buffer.from(JSON.stringify(valid));
  const sha = createHash("sha1").update(`blob ${prior.length}\0`).update(prior).digest("hex");
  const previous = { type: "file", path: "beta/latest.json", encoding: "base64", content: prior.toString("base64"), sha };
  expect(planBetaMetadataUpdate({ tag: "v0.2.63", bytes: merged, signature: "signed-fixture", previous })).toMatchObject({ sha });
  expect(() => withLinuxPlatforms(merged, () => "again")).toThrow("beta_manifest_linux_already_present");
});

test.each([
  ["a partial Linux set", (value) => { delete value.platforms["linux-x86_64-deb"]; }],
  ["a Linux package outside the public source repository", (value) => {
    value.platforms["linux-aarch64-appimage"].url = value.platforms["linux-aarch64-appimage"].url.replace("/dure/", "/hebbian-releases/");
  }],
  ["a Linux package of another version", (value) => {
    value.platforms["linux-x86_64-appimage"].url = value.platforms["linux-x86_64-appimage"].url.replaceAll("0.2.63", "0.2.62");
  }],
  ["an empty Linux signature", (value) => { value.platforms["linux-aarch64-deb"].signature = " "; }],
  ["a generic Linux target", (value) => {
    value.platforms["linux-x86_64"] = value.platforms["linux-x86_64-appimage"];
  }],
])("rejects %s in the feed", (_name, change) => {
  const value = JSON.parse(withLinuxPlatforms(Buffer.from(JSON.stringify(linuxRelease("0.2.63"))), (file) => `signature of ${file}`));
  change(value);
  expect(() => planBetaMetadataUpdate({ tag: "v0.2.63", bytes: Buffer.from(JSON.stringify(value)), signature: "signed-fixture", previous: null })).toThrow("beta_manifest_invalid");
});

describe("what changed, in the feed (#5714)", () => {
  const entry = { version: "0.2.63", pr: 1, area: "work", text: "A change" };
  const feed = (whats_new) => Buffer.from(JSON.stringify({ ...linuxRelease("0.2.63"), whats_new }));
  const plan = (bytes) => planBetaMetadataUpdate({ tag: "v0.2.63", bytes, signature: "signed-fixture", previous: null });

  test("stays in the Linux and the Stable feed", () => {
    const merged = withLinuxPlatforms(feed([entry]), (file) => `signature of ${file}`);
    expect(JSON.parse(merged).whats_new).toEqual([entry]);
    expect(JSON.parse(stableManifest(merged)).whats_new).toEqual([entry]);
    expect(plan(merged).content).toBe(merged.toString("base64"));
  });

  test.each([
    ["another shape", "A change"],
    ["an entry that is none", [entry, null]],
    ["no pull request", [{ ...entry, pr: "1" }]],
    // JSON.stringify writes it as an escape that the app's parser refuses.
    ["half a character", [{ ...entry, text: "A change \ud83d" }]],
  ])("refuses %s", (_name, value) => {
    expect(() => plan(feed(value))).toThrow("beta_manifest_invalid");
  });

  test("may come from a release that knows other areas and fields", () => {
    const other = feed([{ ...entry, area: "watch", since: "0.2.60", text: "x".repeat(300) }]);
    expect(plan(other).content).toBe(other.toString("base64"));
  });
});

describe("the Stable feed (#2865)", () => {
  const release = linuxRelease("0.2.63");
  const bytes = Buffer.from(`${JSON.stringify(release, null, 2)}\n`);

  test("offers a release's own files and signatures, named for Stable", () => {
    const stable = stableManifest(bytes);
    expect(JSON.parse(stable)).toEqual({ ...release, channel: "stable" });
    expect(planFeedUpdate({ channel: "stable", tag: "v0.2.63", bytes: stable, signature: "signed-fixture", previous: null }))
      .toEqual({ message: "Update Dure stable metadata to v0.2.63", branch: "main", content: stable.toString("base64") });
  });

  test("keeps Beta and Stable manifests apart", () => {
    expect(() => planFeedUpdate({ channel: "stable", tag: "v0.2.63", bytes, signature: "signed-fixture", previous: null }))
      .toThrow("stable_manifest_invalid");
    expect(() => planBetaMetadataUpdate({ tag: "v0.2.63", bytes: stableManifest(bytes), signature: "signed-fixture", previous: null }))
      .toThrow("beta_manifest_invalid");
    const prior = stableManifest(bytes);
    const sha = createHash("sha1").update(`blob ${prior.length}\0`).update(prior).digest("hex");
    const previous = { type: "file", path: "beta/latest.json", encoding: "base64", content: prior.toString("base64"), sha };
    expect(() => planFeedUpdate({ channel: "stable", tag: "v0.2.63", bytes: prior, signature: "signed-fixture", previous }))
      .toThrow("stable_metadata_file_invalid");
  });
});
