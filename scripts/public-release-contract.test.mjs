import { execFileSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import {
  assembleReleaseFiles,
  expectedVersionFiles,
  inspectReleaseFiles,
  missingReleaseAssets,
  readVerifyReceipt,
  releaseAdmission,
  releaseAssetNames,
  releaseProvenance,
  releaseReceipt,
  releaseVersion,
  verifiedReleaseAssets,
  verifyUpdaterSignature,
} from "./lib/public-release-contract.mjs";
import { RELEASE_CARGO_WORKSPACES } from "./lib/release-candidate.mjs";
import { debWithHostTools } from "./fixtures/host-tools-deb.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0))
    fs.rmSync(root, { recursive: true, force: true });
});
const admitted = {
  repository: "hebbianai/dure",
  event: "workflow_dispatch",
  ref: "refs/heads/main",
  source: "a".repeat(40),
  head: "a".repeat(40),
  current: "0.2.28",
  bumpKind: "patch",
  verification: "full",
};

test("selects an exact public source and separates the Beta short check from full verification", () => {
  expect(releaseAdmission(admitted)).toMatchObject({
    sourceSha: admitted.source,
    version: "0.2.29",
    channel: "beta",
    verification: "full",
  });
  expect(
    releaseAdmission({ ...admitted, verification: "beta" })
      .verification,
  ).toBe("beta");
  expect(releaseAdmission({ ...admitted, bumpKind: "minor" })).toMatchObject({
    version: "0.3.0",
    verification: "full",
  });
  // For Beta the short check is the rule whatever the number (#2865).
  expect(releaseAdmission({ ...admitted, bumpKind: "minor", verification: "beta" })).toMatchObject({
    version: "0.3.0",
    verification: "beta",
  });
  expect(releaseAdmission({ ...admitted, source: "b".repeat(40) })).toMatchObject({
    sourceSha: "b".repeat(40),
    workflowSha: admitted.head,
  });
});

test("follows the newest published release when main's versions are behind it (#1598)", () => {
  // Main reconciled: its versions already name the newest published release.
  expect(releaseAdmission({ ...admitted, published: "0.2.28" })).toMatchObject({
    current: "0.2.28",
    published: "0.2.28",
    version: "0.2.29",
    tag: "v0.2.29",
  });
  // Main one release behind: that release's bookkeeping has not landed yet.
  expect(releaseAdmission({ ...admitted, published: "0.2.29" })).toMatchObject({
    current: "0.2.28",
    published: "0.2.29",
    version: "0.2.30",
    tag: "v0.2.30",
  });
  expect(
    releaseAdmission({ ...admitted, published: "0.2.29", bumpKind: "minor" })
      .version,
  ).toBe("0.3.0");
  // Main ahead of every published release, or nothing published yet.
  expect(releaseAdmission({ ...admitted, published: "0.2.27" }).version).toBe("0.2.29");
  expect(releaseAdmission(admitted)).toMatchObject({ published: null, version: "0.2.29" });
  expect(() => releaseAdmission({ ...admitted, published: "v0.2.29" })).toThrow(
    "release_tag_invalid",
  );
});

test.each([
  { repository: "example/fork" },
  { event: "pull_request" },
  { ref: "refs/heads/topic" },
  { head: "main" },
  { source: "HEAD" },
  { bumpKind: "major" },
  { verification: "skip" },
  { current: "0.2.26" },
  { current: "0.2.27" },
  // The short check's former name; new dispatches select `beta`.
  { verification: "emergency-0.2" },
  { bumpKind: "minor", verification: "emergency-0.2" },
])("refuses unauthorized or reserved release input %j", (change) => {
  expect(() => releaseAdmission({ ...admitted, ...change })).toThrow();
});

describe("a release's recorded verification (#2865)", () => {
  const notes = (tag, verification) => ({
    tag_name: tag,
    body: `Notes.\n\n<!-- dure-release-v2 ${JSON.stringify({
      runId: "239",
      sourceRef: "main",
      sourceSha: "a".repeat(40),
      tagSha: "b".repeat(40),
      verification,
      workflowSha: "c".repeat(40),
    })} -->`,
  });

  test.each([
    ["v0.2.29", "full"],
    ["v0.2.29", "beta"],
    ["v0.3.0", "full"],
    ["v0.3.0", "beta"],
    // Releases of 0.2.x made before the rename recorded the short check so.
    ["v0.2.29", "emergency-0.2"],
  ])("reads %s with %s", (tag, verification) => {
    expect(releaseProvenance(notes(tag, verification)).verification).toBe(verification);
  });

  test.each([
    ["v0.3.0", "emergency-0.2"],
    ["v0.2.29", "skip"],
  ])("refuses %s with %s", (tag, verification) => {
    expect(() => releaseProvenance(notes(tag, verification))).toThrow();
  });
});

test.each([
  "v0.2.28",
  "v0.1.99",
  "v0.2.029",
  "v0.2.29-beta",
  "v0.2.29\n",
  "v0.2.9007199254740992",
])("rejects invalid or historically reserved tag %s", (tag) => {
  expect(() => releaseVersion(tag)).toThrow();
});

test("reconstructs only the five manifest fields and existing local lock versions", () => {
  const originals = new Map([
    ["package.json", '{"version":"0.2.28","preserve":true}\n'],
    ["cli/package.json", '{"version":"0.2.28","preserve":true}\n'],
    ["src-tauri/tauri.conf.json", '{"version":"0.2.28","preserve":true}\n'],
    ["src-tauri/Cargo.toml", '[package]\nname = "dure"\nversion = "0.2.28"\n'],
    ["hmux/Cargo.toml", '[workspace.package]\nversion = "0.2.28"\n'],
    ...RELEASE_CARGO_WORKSPACES.map((workspace) => [
      workspace.lockPath,
      workspace.versionedPackages
        .map((name) => `[[package]]\nname = "${name}"\nversion = "0.2.28"\n\n`)
        .join("") +
        '[[package]]\nname = "hmux-host"\nversion = "0.1.0"\n\n' +
        '[[package]]\nname = "third-party"\nversion = "0.2.28"\nsource = "registry+fixture"\n',
    ]),
  ]);
  const expected = expectedVersionFiles(
    (file) => originals.get(file),
    "0.2.28",
    "0.2.29",
  );
  expect(expected.size).toBe(7);
  expect(expected.get("package.json")).toBe(
    '{"version":"0.2.29","preserve":true}\n',
  );
  for (const workspace of RELEASE_CARGO_WORKSPACES) {
    expect(expected.get(workspace.lockPath)).toContain(
      'name = "third-party"\nversion = "0.2.28"',
    );
    // A library keeps its fixed version (#2866).
    expect(expected.get(workspace.lockPath)).toContain('name = "hmux-host"\nversion = "0.1.0"');
  }
  expect(() =>
    expectedVersionFiles((file) => originals.get(file), "0.2.27", "0.2.29"),
  ).toThrow();
});

function signedFiles(archive = Buffer.from("test archive, not a native bundle")) {
  const root = fs.mkdtempSync(
    path.join(os.tmpdir(), "dure-release-signature-"),
  );
  roots.push(root);
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from("0102030405060708", "hex");
  const rawKey = publicKey
    .export({ format: "der", type: "spki" })
    .subarray(-32);
  const key = Buffer.from(
    `untrusted comment: test key\n${Buffer.concat([Buffer.from("Ed"), keyId, rawKey]).toString("base64")}\n`,
  ).toString("base64");
  const signature = sign(
    null,
    createHash("blake2b512").update(archive).digest(),
    privateKey,
  );
  const comment = "timestamp:1\tfile:Dure.app.tar.gz";
  const global = sign(
    null,
    Buffer.concat([signature, Buffer.from(comment)]),
    privateKey,
  );
  const text = `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), keyId, signature]).toString("base64")}\ntrusted comment: ${comment}\n${global.toString("base64")}\n`;
  const encoded = Buffer.from(text).toString("base64");
  fs.writeFileSync(path.join(root, "Dure.app.tar.gz"), archive);
  fs.writeFileSync(path.join(root, "Dure.app.tar.gz.sig"), encoded);
  fs.writeFileSync(path.join(root, "Dure_0.2.29_aarch64.dmg"), "test image");
  const manifest = {
    channel: "beta",
    version: "0.2.29",
    pub_date: "2026-09-18T00:00:00Z",
    platforms: {
      "darwin-aarch64": {
        signature: encoded,
        url: "https://github.com/hebbianai/dure/releases/download/v0.2.29/Dure.app.tar.gz",
      },
    },
  };
  fs.writeFileSync(path.join(root, "latest.json"), JSON.stringify(manifest));
  const signFile = (bytes, name) => {
    const prehashed = sign(null, createHash("blake2b512").update(bytes).digest(), privateKey);
    const trusted = `timestamp:1\tfile:${name}`;
    const comment = sign(null, Buffer.concat([prehashed, Buffer.from(trusted)]), privateKey);
    return Buffer.from(
      `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), keyId, prehashed]).toString("base64")}\ntrusted comment: ${trusted}\n${comment.toString("base64")}\n`,
    ).toString("base64");
  };
  return { root, key, encoded, text, manifest, signFile };
}

const LINUX_PACKAGES = [
  "Dure_0.2.29_aarch64.AppImage",
  "Dure_0.2.29_amd64.AppImage",
  "Dure_0.2.29_amd64.deb",
  "Dure_0.2.29_arm64.deb",
];
const BACKEND_PAYLOADS = [
  "Dure_backend_0.2.29_linux_aarch64.tar.gz",
  "Dure_backend_0.2.29_linux_x86_64.tar.gz",
];
const LINUX_FILES = [...LINUX_PACKAGES, ...BACKEND_PAYLOADS];

const ENV = { ...process.env, COPYFILE_DISABLE: "1" };

function debWith(lists) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-deb-"));
  roots.push(work);
  return debWithHostTools(work, lists);
}

function signedLinuxPackages(fixture, names = LINUX_FILES, lists = fixture.linuxLists ?? {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-linux-"));
  roots.push(root);
  for (const name of names) {
    const bytes = name.endsWith(".deb") ? debWith(lists) : Buffer.from(`test ${name}, not a native package`);
    fs.writeFileSync(path.join(root, name), bytes);
    fs.writeFileSync(path.join(root, `${name}.sig`), fixture.signFile(bytes, name));
  }
  return root;
}

function assembled(fixture, linux = signedLinuxPackages(fixture)) {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-assembled-"));
  roots.push(parent);
  return assembleReleaseFiles({
    tag: "v0.2.29",
    macos: fixture.root,
    linux,
    output: path.join(parent, "assets"),
  });
}

test("binds all four files to the exact-tag updater key and immutable public URL", () => {
  const fixture = signedFiles();
  expect(
    inspectReleaseFiles(fixture.root, "v0.2.29", fixture.key).assets,
  ).toHaveLength(4);
  fs.writeFileSync(
    path.join(fixture.root, "Dure.app.tar.gz"),
    "changed archive",
  );
  expect(() =>
    inspectReleaseFiles(fixture.root, "v0.2.29", fixture.key),
  ).toThrow("release_updater_signature_invalid");
});

test("rejects changed trusted comments and a different key", () => {
  const fixture = signedFiles();
  const file = path.join(fixture.root, "Dure.app.tar.gz");
  expect(() =>
    verifyUpdaterSignature(
      file,
      fixture.key,
      Buffer.from(fixture.text.replace("timestamp:1", "timestamp:2")).toString(
        "base64",
      ),
    ),
  ).toThrow("release_updater_signature_invalid");
  expect(() =>
    verifyUpdaterSignature(file, signedFiles().key, fixture.encoded),
  ).toThrow("release_updater_signature_invalid");
});

test("accepts the independent minisign prehash conformance vector", () => {
  const fixture = signedFiles();
  const file = path.join(fixture.root, "vector");
  fs.writeFileSync(file, "test");
  const key =
    "untrusted comment: fixture\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
  const signature =
    "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";
  expect(() =>
    verifyUpdaterSignature(
      file,
      Buffer.from(key).toString("base64"),
      Buffer.from(signature).toString("base64"),
    ),
  ).not.toThrow();
});

test.each([
  "extra",
  "symlink",
  "wrong repository",
  "wrong version",
  "wrong signature",
])("refuses %s in the release payload", (kind) => {
  const fixture = signedFiles();
  if (kind === "extra")
    fs.writeFileSync(path.join(fixture.root, "unreviewed"), "extra");
  if (kind === "symlink") {
    const image = path.join(fixture.root, "Dure_0.2.29_aarch64.dmg");
    fs.unlinkSync(image);
    fs.symlinkSync("Dure.app.tar.gz", image);
  }
  if (kind === "wrong repository")
    fixture.manifest.platforms["darwin-aarch64"].url =
      fixture.manifest.platforms["darwin-aarch64"].url.replace(
        "/dure/",
        "/hebbian-releases/",
      );
  if (kind === "wrong version") fixture.manifest.version = "0.2.30";
  if (kind === "wrong signature")
    fixture.manifest.platforms["darwin-aarch64"].signature = "other";
  fs.writeFileSync(
    path.join(fixture.root, "latest.json"),
    JSON.stringify(fixture.manifest),
  );
  expect(() =>
    inspectReleaseFiles(fixture.root, "v0.2.29", fixture.key),
  ).toThrow();
});

test("returns only missing files, refusing duplicate, changed, incomplete or unknown assets", () => {
  const expected = [
    { name: "a", size: 5, digest: "sha256:a" },
    { name: "b", size: 6, digest: "sha256:b" },
  ];
  const uploaded = { ...expected[0], state: "uploaded" };
  expect(missingReleaseAssets(expected, [uploaded])).toEqual([expected[1]]);
  expect(() =>
    missingReleaseAssets(expected, [uploaded], { complete: true }),
  ).toThrow("release_assets_incomplete");
  for (const remote of [
    [uploaded, uploaded],
    [{ ...uploaded, digest: "sha256:other" }],
    [{ ...uploaded, state: "starter" }],
    [{ ...uploaded, name: "unknown" }],
  ]) {
    expect(() => missingReleaseAssets(expected, remote)).toThrow();
  }
});

describe("a publish reuses a verify receipt only for the same, unchanged draft", () => {
  const tag = "v0.2.29";
  const proof = {
    runId: "239", sourceRef: "main", workflowSha: "a".repeat(40),
    sourceSha: "a".repeat(40), tagSha: "b".repeat(40), verification: "full",
  };
  const assets = releaseAssetNames(tag).map((name, index) => ({
    name, size: index + 1, digest: `sha256:${String(index).repeat(64)}`,
  }));
  const draft = {
    id: 91, draft: true,
    assets: assets.map((asset, index) => ({ id: index + 1, ...asset, state: "uploaded" })),
  };
  const recovery = { schemaVersion: 1, releaseId: 91, runId: "239", assets };
  const toolingSha = "c".repeat(40);
  const verified = (values = {}) => releaseReceipt({
    command: "verify", tag, proof, release: draft, assets, runConclusion: "success", toolingSha, ...values,
  });
  const reuse = (receipt, values = {}) =>
    verifiedReleaseAssets(receipt, { tag, proof, release: draft, linux: false, toolingSha, ...values });
  const withAsset = (asset) => verified({ assets: [asset, ...assets.slice(1)] });

  test("returns the verified assets while the draft still holds exactly them", () => {
    expect(reuse(verified())).toEqual({ assets });
    expect(reuse(verified({ recovery }), { recovery })).toEqual({ assets });
    const verifyReceipt = { path: "/evidence/receipt.json", sha256: "d".repeat(64), receipt: verified() };
    expect(releaseReceipt({
      command: "publish", tag, proof, release: { ...draft, draft: false }, assets, toolingSha, verifyReceipt,
    })).toMatchObject({ metadataUpdated: true, toolingSha, verifyReceipt });
  });

  test.each([
    ["command", verified({ command: "publish" }), {}],
    ["tag", { ...verified(), tag: "v0.2.30" }, {}],
    ["proof", verified({ proof: { ...proof, runId: "240" } }), {}],
    ["draft", verified({ release: { ...draft, id: 92 } }), {}],
    ["draft", verified({ release: { ...draft, draft: false } }), {}],
    ["draft recovery", verified(), { recovery }],
    ["draft recovery", verified({ recovery }), {}],
    ["assets", verified({ assets: assets.slice(1) }), {}],
    ["assets", verified(), { linux: true }],
    ["assets", withAsset({ ...assets[0], state: "uploaded" }), {}],
    ["assets", withAsset({ ...assets[0], size: 0 }), {}],
    ["assets", withAsset({ ...assets[0], size: "1" }), {}],
    ["assets", withAsset({ ...assets[0], digest: "sha256:A".padEnd(71, "A") }), {}],
    ["command", null, {}],
    ["tooling", verified({ toolingSha: "e".repeat(40) }), {}],
    ["tooling", verified({ toolingSha: null }), {}],
    ["tooling (uncommitted changes)", verified({ toolingSha: null }), { toolingSha: null }],
  ])("names another %s as the difference", (field, receipt, values) => {
    expect(reuse(receipt, values)).toEqual({ mismatch: field });
  });

  test("reuses a Linux draft's receipt with both backend payloads or neither, never one", () => {
    const linuxDraft = (backend) => {
      const named = releaseAssetNames(tag, { linux: true, backend }).map((name, index) => ({
        name, size: index + 1, digest: `sha256:${String(index % 10).repeat(64)}`,
      }));
      const release = { ...draft, assets: named.map((asset, index) => ({ id: index + 1, ...asset, state: "uploaded" })) };
      return { named, release };
    };
    for (const backend of [true, false]) {
      const { named, release } = linuxDraft(backend);
      const receipt = verified({ assets: named, release });
      expect(reuse(receipt, { linux: true, release })).toEqual({ assets: named });
    }
    const { named, release } = linuxDraft(true);
    const half = named.filter((asset) => !asset.name.startsWith("Dure_backend_0.2.29_linux_x86_64"));
    expect(reuse(verified({ assets: half, release }), { linux: true, release })).toEqual({ mismatch: "assets" });
  });

  test("names the asset of a draft that changed since the verify", () => {
    const changed = (remote) => ({ release: { ...draft, assets: remote } });
    const [first] = draft.assets;
    for (const [remote, mismatch] of [
      [[{ ...first, digest: "sha256:other" }, ...draft.assets.slice(1)], `release_asset_mismatch: ${first.name}`],
      [draft.assets.slice(1), "release_assets_incomplete"],
      [[...draft.assets, { ...first, id: 9, name: "extra" }], "release_asset_mismatch: extra"],
    ]) {
      expect(reuse(verified(), changed(remote))).toEqual({ mismatch });
    }
  });
});

describe("only a receipt.json that verify could have written is read", () => {
  function written({ name = "receipt.json", folder = "dure-public-release-a1", mode = 0o600, folderMode = 0o700 } = {}) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "receipt-root-"));
    roots.push(root);
    const directory = path.join(root, folder);
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    fs.chmodSync(directory, folderMode);
    const file = path.join(directory, name);
    fs.writeFileSync(file, '{"command":"verify"}', { mode });
    fs.chmodSync(file, mode);
    return { root, file };
  }

  test("reads the receipt with its real path and SHA-256", () => {
    const { root, file } = written();
    expect(readVerifyReceipt(file, root)).toEqual({
      path: fs.realpathSync(file),
      sha256: createHash("sha256").update('{"command":"verify"}').digest("hex"),
      receipt: { command: "verify" },
    });
  });

  test.each([
    ["another file name", { name: "copy.json" }, "release_verify_receipt_location"],
    ["a folder verify did not make", { folder: "elsewhere" }, "release_verify_receipt_location"],
    ["a nested folder", { folder: "dure-public-release-a1/inner" }, "release_verify_receipt_location"],
    ["a readable receipt", { mode: 0o644 }, "release_verify_receipt_unsafe"],
    ["an open folder", { folderMode: 0o755 }, "release_verify_receipt_unsafe"],
  ])("refuses %s", (_, options, code) => {
    const { root, file } = written(options);
    expect(() => readVerifyReceipt(file, root)).toThrow(code);
  });

  test("refuses a link in place of the receipt and a folder outside the temporary folder", () => {
    const { root, file } = written({ name: "real.json" });
    const link = path.join(path.dirname(file), "receipt.json");
    fs.symlinkSync(file, link);
    expect(() => readVerifyReceipt(link, root)).toThrow(/ELOOP|EMLINK/);
    expect(() => readVerifyReceipt(written().file, written().root)).toThrow("release_verify_receipt_location");
  });
});

test("assembles every signed Linux package and backend payload and one deterministic manifest into the release", () => {
  const fixture = signedFiles();
  const linux = signedLinuxPackages(fixture);
  const first = assembled(fixture, linux);
  const inspected = inspectReleaseFiles(first, "v0.2.29", fixture.key);
  expect(inspected.linux).toBe(true);
  expect(inspected.assets.map((asset) => asset.name)).toEqual([
    "Dure.app.tar.gz",
    "Dure.app.tar.gz.sig",
    ...LINUX_FILES.flatMap((name) => [name, `${name}.sig`]),
    "Dure_0.2.29_aarch64.dmg",
    "latest.json",
  ].sort());
  const manifest = JSON.parse(fs.readFileSync(path.join(first, "latest.json"), "utf8"));
  expect(Object.keys(manifest.platforms)).toEqual([
    "darwin-aarch64",
    "linux-aarch64-appimage",
    "linux-aarch64-deb",
    "linux-x86_64-appimage",
    "linux-x86_64-deb",
  ]);
  // The macOS entry, version and date are the macOS build's own bytes.
  expect(manifest.platforms["darwin-aarch64"]).toEqual(fixture.manifest.platforms["darwin-aarch64"]);
  expect(manifest.pub_date).toBe(fixture.manifest.pub_date);
  expect(manifest.platforms["linux-x86_64-deb"]).toEqual({
    signature: fs.readFileSync(path.join(linux, "Dure_0.2.29_amd64.deb.sig"), "utf8"),
    url: "https://github.com/hebbianai/dure/releases/download/v0.2.29/Dure_0.2.29_amd64.deb",
  });
  // Verification later derives the same bytes from the same two artifacts.
  expect(fs.readFileSync(path.join(assembled(fixture, linux), "latest.json")))
    .toEqual(fs.readFileSync(path.join(first, "latest.json")));
  // The macOS-only set is still accepted and reports no Linux packages.
  expect(inspectReleaseFiles(fixture.root, "v0.2.29", fixture.key).linux).toBe(false);
});

/** A signed release whose app lists its SSH Host programs, with their archives (#4117). */
function signedFilesWithHostTools() {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-host-tools-"));
  roots.push(work);
  const lists = path.join(work, "Dure.app/Contents/Resources/resources/hmux-remote");
  const names = releaseAssetNames("v0.2.29", { hostTools: true }).filter((name) => name.includes("host-tools"));
  const linuxLists = {};
  fs.mkdirSync(path.join(work, "host-tools"));
  for (const name of names) {
    const triple = /_0\.2\.29_(.+)\.tar\.gz$/.exec(name)[1];
    const files = {};
    for (const program of ["hmux", "hmux-runtime", "dure-git-checkout-helper"]) {
      const bytes = `${triple} ${program}`;
      fs.writeFileSync(path.join(work, "host-tools", program), bytes);
      files[program] = { size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
    }
    if (triple.includes("-linux-")) linuxLists[triple] = { version: "0.2.29", files };
    execFileSync("tar", ["-czf", path.join(work, name), "-C", work, "host-tools"], { env: ENV });
    fs.mkdirSync(path.join(lists, triple), { recursive: true });
    fs.writeFileSync(path.join(lists, triple, "download.json"), JSON.stringify({ schemaVersion: 1, version: "0.2.29", files }));
  }
  execFileSync("tar", ["-czf", path.join(work, "app.tar.gz"), "-C", work, "Dure.app"], { env: ENV });
  const fixture = signedFiles(fs.readFileSync(path.join(work, "app.tar.gz")));
  for (const name of names) fs.copyFileSync(path.join(work, name), path.join(fixture.root, name));
  return { ...fixture, names, linuxLists };
}

test("a release holds the SSH Host programs its app lists, and stops without them", () => {
  const fixture = signedFilesWithHostTools();
  expect(fixture.names).toHaveLength(3);
  const inspect = (directory) => inspectReleaseFiles(directory, "v0.2.29", fixture.key);
  expect(inspect(fixture.root).linux).toBe(false);
  const complete = assembled(fixture);
  expect(inspect(complete).assets.map((asset) => asset.name)).toEqual(releaseAssetNames("v0.2.29", { linux: true, hostTools: true }));

  const [first, second] = fixture.names.map((name) => path.join(complete, name));
  fs.copyFileSync(second, first);
  expect(() => inspect(complete)).toThrow("host_tools_digest_mismatch");
  fs.rmSync(first);
  expect(() => inspect(complete)).toThrow("release_asset_set_required");
  // All of them gone: the set is one an earlier release had, the app is not.
  for (const name of fixture.names) fs.rmSync(path.join(complete, name), { force: true });
  expect(() => inspect(complete)).toThrow("host_tools_archives_mismatch");
});

test("a release whose app and packages carry the programs passes with the files it always had", () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-carried-"));
  roots.push(work);
  const carry = (resources, triples) => {
    for (const triple of triples) {
      fs.mkdirSync(path.join(work, resources, "hmux-remote", triple, "bin"), { recursive: true });
      fs.writeFileSync(path.join(work, resources, "hmux-remote", triple, "install.json"), "{}");
      fs.writeFileSync(path.join(work, resources, "hmux-remote", triple, "bin/hmux"), triple);
    }
  };
  const linuxHosts = ["aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"];
  carry("Dure.app/Contents/Resources/resources", ["aarch64-apple-darwin", ...linuxHosts]);
  execFileSync("tar", ["-czf", path.join(work, "app.tar.gz"), "-C", work, "Dure.app"], { env: ENV });
  const fixture = signedFiles(fs.readFileSync(path.join(work, "app.tar.gz")));
  const mac = ["Dure.app.tar.gz", "Dure.app.tar.gz.sig", "Dure_0.2.29_aarch64.dmg", "latest.json"];
  const names = (directory) => inspectReleaseFiles(directory, "v0.2.29", fixture.key).assets.map((asset) => asset.name);
  expect(names(fixture.root)).toEqual(mac);

  carry("usr/lib/Dure/resources", linuxHosts);
  const packages = signedLinuxPackages(fixture);
  const deb = debWithHostTools(work, {});
  for (const name of LINUX_PACKAGES.filter((file) => file.endsWith(".deb"))) {
    fs.writeFileSync(path.join(packages, name), deb);
    fs.writeFileSync(path.join(packages, `${name}.sig`), fixture.signFile(deb, name));
  }
  expect(names(assembled(fixture, packages)))
    .toEqual([...mac, ...LINUX_FILES.flatMap((name) => [name, `${name}.sig`])].sort());
});

test("the Linux packages list the programs of the same archives", () => {
  const fixture = signedFilesWithHostTools();
  const inspect = (lists) =>
    inspectReleaseFiles(assembled(fixture, signedLinuxPackages(fixture, LINUX_FILES, lists)), "v0.2.29", fixture.key);
  expect(inspect(fixture.linuxLists).linux).toBe(true);
  // Built again from another supply, half of the lists, or an earlier app's package.
  const [triple, list] = Object.entries(fixture.linuxLists)[0];
  const hmux = { ...list.files.hmux, sha256: "0".repeat(64) };
  const other = { ...fixture.linuxLists, [triple]: { ...list, files: { ...list.files, hmux } } };
  const earlier = { ...fixture.linuxLists, [triple]: { ...list, version: "0.2.28" } };
  for (const lists of [other, earlier, { [triple]: list }, {}]) {
    expect(() => inspect(lists)).toThrow("host_tools_linux_package_mismatch: Dure_0.2.29_arm64.deb");
  }
  // The Mac app carries its programs, so the release has no archives.
  const carried = signedFiles();
  const linux = signedLinuxPackages(carried, LINUX_FILES, fixture.linuxLists);
  expect(() => inspectReleaseFiles(assembled(carried, linux), "v0.2.29", carried.key))
    .toThrow("host_tools_linux_package_mismatch");
});

test("still verifies a release from before the backend payloads, and refuses half of them", () => {
  const fixture = signedFiles();
  const before = assembled(fixture, signedLinuxPackages(fixture, LINUX_PACKAGES));
  const inspected = inspectReleaseFiles(before, "v0.2.29", fixture.key);
  expect(inspected.linux).toBe(true);
  expect(inspected.assets.map((asset) => asset.name).filter((name) => name.includes("backend"))).toEqual([]);
  expect(releaseAssetNames("v0.2.29", { linux: true, backend: false }))
    .toEqual(inspected.assets.map((asset) => asset.name));

  const half = signedLinuxPackages(fixture, [...LINUX_PACKAGES, BACKEND_PAYLOADS[0]]);
  expect(() => assembled(fixture, half)).toThrow("release_linux_assets_required");
  const complete = assembled(fixture);
  fs.rmSync(path.join(complete, BACKEND_PAYLOADS[1]));
  fs.rmSync(path.join(complete, `${BACKEND_PAYLOADS[1]}.sig`));
  expect(() => inspectReleaseFiles(complete, "v0.2.29", fixture.key)).toThrow();
});

test.each([
  ["a changed Linux package", (root) => fs.appendFileSync(path.join(root, "Dure_0.2.29_arm64.deb"), "changed")],
  ["a missing Linux signature", (root) => fs.rmSync(path.join(root, "Dure_0.2.29_amd64.AppImage.sig"))],
  ["a changed backend payload", (root) => fs.appendFileSync(path.join(root, "Dure_backend_0.2.29_linux_x86_64.tar.gz"), "changed")],
  ["a backend payload signed for another file", (root) => fs.copyFileSync(
    path.join(root, "Dure_backend_0.2.29_linux_aarch64.tar.gz.sig"),
    path.join(root, "Dure_backend_0.2.29_linux_x86_64.tar.gz.sig"),
  )],
  ["an extra Linux file", (root) => fs.writeFileSync(path.join(root, "Dure_0.2.29_x86_64.rpm"), "rpm")],
  ["a Linux signature bound to another package", (root) => {
    const file = path.join(root, "latest.json");
    const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
    const appimage = manifest.platforms["linux-x86_64-appimage"].signature;
    manifest.platforms["linux-x86_64-appimage"].signature = manifest.platforms["linux-x86_64-deb"].signature;
    manifest.platforms["linux-x86_64-deb"].signature = appimage;
    fs.writeFileSync(file, JSON.stringify(manifest));
  }],
  ["a partial Linux manifest", (root) => {
    const file = path.join(root, "latest.json");
    const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
    delete manifest.platforms["linux-aarch64-deb"];
    fs.writeFileSync(file, JSON.stringify(manifest));
  }],
])("refuses %s in a release with Linux packages", (_name, change) => {
  const fixture = signedFiles();
  const root = assembled(fixture);
  change(root);
  expect(() => inspectReleaseFiles(root, "v0.2.29", fixture.key)).toThrow();
});

test("refuses Linux manifest entries without their packages, and incomplete Linux inputs", () => {
  const fixture = signedFiles();
  const linuxManifest = fs.readFileSync(path.join(assembled(fixture), "latest.json"));
  fs.writeFileSync(path.join(fixture.root, "latest.json"), linuxManifest);
  expect(() => inspectReleaseFiles(fixture.root, "v0.2.29", fixture.key))
    .toThrow("release_manifest_platform_set_mismatch");
  const other = signedFiles();
  const linux = signedLinuxPackages(other);
  fs.rmSync(path.join(linux, "Dure_0.2.29_aarch64.AppImage"));
  expect(() => assembled(other, linux)).toThrow("release_linux_assets_required");
});
