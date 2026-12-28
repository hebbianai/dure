import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { afterEach, expect, test } from "vitest";
import { parse } from "yaml";

import { ensureGhosttyVtProof, LINUX_PROOF_BYTES } from "./ensure-ghostty-vt-proof.mjs";

const temporaryDirectories = [];

function temporaryDirectory() {
  const directory = fs.mkdtempSync(
    path.join(os.tmpdir(), "ghostty-vt-materialization-"),
  );
  temporaryDirectories.push(directory);
  return directory;
}

function executable(pathname, contents) {
  fs.mkdirSync(path.dirname(pathname), { recursive: true });
  fs.writeFileSync(pathname, contents, { mode: 0o755 });
}

function copyBuildWrappers(scripts) {
  for (const file of [
    "build-hmux-product-runtime.sh",
    "with-hmux-build-environment.sh",
    "lib/native-build-slot.mjs",
    "lib/build-storage-host.mjs",
    "lib/disk-space.mjs",
    "lib/dure-home.mjs",
    "lib/background-cpu-priority.mjs",
    "native/native-build-slot.py",
  ]) {
    fs.mkdirSync(path.dirname(path.join(scripts, file)), { recursive: true });
    fs.copyFileSync(path.resolve("scripts", file), path.join(scripts, file));
  }
}

function materializationFixtureEnvironment(overrides = {}) {
  const environment = { ...process.env };
  delete environment.HMUX_GHOSTTY_VT_PROOF_PREFIX;
  return { ...environment, ...overrides };
}

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { force: true, recursive: true });
  }
});

test("reuses a finished artifact only as its receipt describes it, and makes room for a new one", () => {
  const cache = path.join(temporaryDirectory(), "cache");
  const target = "aarch64-apple-darwin";
  const artifact = path.join(cache, "artifacts/recipe", target, "artifact");
  const files = {
    ghostty_source_archive: "provenance/ghostty-source.tar.gz",
    zig_archive: "provenance/zig.tar.xz",
    library: "lib/libghostty-vt.a",
    history_iterator_library: "lib/second.a",
  };
  const hash = (text) => createHash("sha256").update(text).digest("hex");
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  };
  const finish = () => {
    const lines = ["schema=hmux-ghostty-vt-artifact-v3", `target=${target}`, "zig_version=0.16.0", "headers=include/ghostty", "headers_sha256=checked by Cargo"];
    for (const [name, file] of Object.entries(files)) {
      write(path.join(artifact, file), name);
      lines.push(`${name}=${file}`, `${name.replace("source_archive", "source")}_sha256=${hash(name)}`);
    }
    write(path.join(artifact, "hmux-ghostty-vt-proof.receipt"), `${lines.join("\n")}\n`);
  };
  const prepare = () =>
    ensureGhosttyVtProof({
      arch: "arm64",
      platform: "darwin",
      target,
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
      runCommand() {
        throw new Error("builds again");
      },
    });
  finish();
  expect(prepare()).toBe(artifact);
  write(path.join(cache, "targets", `${target}.txt`), `${artifact}\n`);
  expect(prepare()).toBe(artifact);

  for (const file of Object.values(files)) {
    for (const damage of [() => write(path.join(artifact, file), "damaged"), () => fs.rmSync(path.join(artifact, file))]) {
      finish();
      damage();
      expect(prepare, file).toThrow("builds again");
      // The builder refuses to replace an artifact that is there.
      expect(fs.readdirSync(path.dirname(artifact)), file).toEqual([]);
    }
  }

  // Cargo refuses a format the builder no longer writes, so it is not reused.
  finish();
  const receipt = path.join(artifact, "hmux-ghostty-vt-proof.receipt");
  write(receipt, fs.readFileSync(receipt, "utf8").replace("artifact-v3", "artifact-v2"));
  expect(prepare).toThrow("builds again");
});

test("builds that find the same damaged artifact at once all go on to build it again", async () => {
  const target = "aarch64-apple-darwin";
  const caches = Array.from({ length: 20 }, () => path.join(temporaryDirectory(), "cache"));
  const recipe = (cache) => path.join(cache, "artifacts/recipe", target);
  for (const cache of caches) {
    const artifact = path.join(recipe(cache), "artifact");
    fs.mkdirSync(path.join(artifact, "lib"), { recursive: true });
    // Large enough that every build is still hashing it when the first one is done.
    fs.writeFileSync(path.join(artifact, "lib/libghostty-vt.a"), Buffer.alloc(4 * 1024 * 1024));
    fs.writeFileSync(path.join(artifact, "hmux-ghostty-vt-proof.receipt"), [
      "schema=hmux-ghostty-vt-artifact-v3",
      `target=${target}`,
      "library=lib/libghostty-vt.a",
      "library_sha256=not the hash of these bytes",
      "",
    ].join("\n"));
  }
  // Separate processes, as two builds are; all of them open each cache at once.
  const build = `
    const { ensureGhosttyVtProof } = await import(process.argv[1]);
    const [startAt, target, ...caches] = process.argv.slice(2);
    const messages = caches.map((cache, index) => {
      while (Date.now() < Number(startAt) + index * 100);
      try {
        return ensureGhosttyVtProof({
          arch: "arm64", platform: "darwin", target,
          environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
          runCommand() { throw new Error("builds again"); },
        });
      } catch (error) {
        return error.message;
      }
    });
    process.stdout.write(JSON.stringify(messages));
  `;
  const script = pathToFileURL(path.resolve("scripts/ensure-ghostty-vt-proof.mjs")).href;
  const startAt = String(Date.now() + 1000);
  const builds = await Promise.all(Array.from({ length: 4 }, () =>
    promisify(execFile)(process.execPath, ["--input-type=module", "-e", build, script, startAt, target, ...caches])));

  for (const { stdout } of builds) expect(JSON.parse(stdout)).toEqual(caches.map(() => "builds again"));
  for (const cache of caches) expect(fs.readdirSync(recipe(cache))).toEqual([]);
});

test("a Linux x86_64 computer builds both Linux musl proofs, and no other", () => {
  const prepare = (target) => {
    const requests = [];
    const cache = path.join(temporaryDirectory(), "cache");
    let message;
    try {
      ensureGhosttyVtProof({
        arch: "x64",
        platform: "linux",
        target,
        environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
        runCommand(program, arguments_) {
          requests.push(arguments_.at(-1));
          throw new Error("public download connection interrupted");
        },
      });
    } catch (error) {
      message = error.message;
    }
    return { requests, message };
  };
  for (const target of ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]) {
    expect(prepare(target), target).toEqual({
      requests: [expect.stringContaining("/hmux-ghostty-vt-provenance-v2.tar.gz")],
      message: "public download connection interrupted",
    });
  }
  for (const target of ["aarch64-apple-darwin", "x86_64-pc-windows-msvc"]) {
    const { requests, message } = prepare(target);
    expect(requests, target).toEqual([]);
    expect(message, target).toMatch(new RegExp(`^Only a Mac with Apple silicon builds the Ghostty VT proof for ${target}, and this host is Linux x86_64\\.\\n`));
  }
});

const MUSL_TARGET = "aarch64-unknown-linux-musl";
const sha256 = (text) => createHash("sha256").update(text).digest("hex");

function writeProof(artifacts, library, { target = MUSL_TARGET, headers = "headers" } = {}) {
  const artifact = path.join(artifacts, "recipe", target, sha256(`${library} ${headers}`));
  fs.mkdirSync(path.join(artifact, "lib"), { recursive: true });
  fs.writeFileSync(path.join(artifact, "lib/libghostty-vt.a"), library);
  fs.writeFileSync(path.join(artifact, "hmux-ghostty-vt-proof.receipt"), [
    "schema=hmux-ghostty-vt-artifact-v3",
    `target=${target}`,
    "headers=include/ghostty",
    `headers_sha256=${headers}`,
    "library=lib/libghostty-vt.a",
    `library_sha256=${sha256(library)}`,
    "",
  ].join("\n"));
  return artifact;
}

/** A cache, and a builder whose builds give `libraries` in turn. */
function proofFixture(libraries = []) {
  const root = temporaryDirectory();
  const cache = path.join(root, "cache");
  const oddRoot = path.join(root, "odd");
  const artifacts = path.join(cache, "artifacts");
  fs.mkdirSync(cache);
  const outputs = [];
  const prepare = ({ expected = { library: sha256("pinned"), headers: "headers" }, target = MUSL_TARGET, ...host } = {}) =>
    ensureGhosttyVtProof({
      arch: "x64",
      platform: "linux",
      target,
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache, DURE_GHOSTTY_VT_ODD_DIR: oddRoot },
      expectedBytes: expected ? { [target]: expected } : {},
      buildInputs: () => ({}),
      runCommand(_program, arguments_) {
        const output = arguments_[arguments_.indexOf("--output") + 1];
        outputs.push({ output, before: fs.existsSync(output) ? fs.readdirSync(output) : [] });
        if (outputs.length > libraries.length) throw new Error("builds again");
        return `artifact_root=${writeProof(output, libraries[outputs.length - 1], { target })}\n`;
      },
      ...host,
    });
  const files = (folder) =>
    fs.existsSync(folder)
      ? fs.readdirSync(folder, { recursive: true }).filter((file) => fs.statSync(path.join(folder, file)).isFile()).sort()
      : [];
  /** The libraries a folder holds, each beside its receipt. */
  const libraryTexts = (folder) =>
    files(folder).filter((file) => file.endsWith("libghostty-vt.a")).map((file) => fs.readFileSync(path.join(folder, file), "utf8")).sort();
  return { artifacts, cache, files, libraryTexts, oddRoot, outputs, prepare };
}

test("a Linux musl proof is used only with the bytes every host builds, and built once more for it", () => {
  const { artifacts, outputs, prepare } = proofFixture(["library", "library"]);
  const artifact = writeProof(artifacts, "library");
  expect(prepare({ expected: { library: sha256("library"), headers: "headers" } })).toBe(artifact);
  expect(outputs).toEqual([]);
  for (const expected of [{ library: sha256("other"), headers: "headers" }, { library: sha256("library"), headers: "other" }]) {
    writeProof(artifacts, "library");
    const builds = outputs.length;
    expect(() => prepare({ expected })).toThrow(
      `The Ghostty VT proof for ${MUSL_TARGET} in ${artifact} holds library ${sha256("library")} and headers headers, ` +
        `not the library ${expected.library} and headers ${expected.headers} that every host builds from these pins.`,
    );
    expect(outputs.length - builds).toBe(1);
  }
  // A proof the pins don't name is used as its receipt describes it.
  writeProof(artifacts, "library");
  expect(prepare({ expected: null })).toBe(artifact);
  // The pins are the bytes a hosted Mac (run 50927106959) and Linux x86_64 built.
  expect(Object.keys(LINUX_PROOF_BYTES).sort()).toEqual(["aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"]);
  expect(LINUX_PROOF_BYTES["aarch64-unknown-linux-musl"].library).toMatch(/^50877a90cddf/);
  expect(LINUX_PROOF_BYTES["x86_64-unknown-linux-musl"].library).toMatch(/^28548c021614/);
});

test.each(["fresh", "cached"])("a %s proof with other bytes gives way to a second build with the pinned ones, and is kept for upload", (origin) => {
  const { artifacts, cache, files, libraryTexts, oddRoot, outputs, prepare } = proofFixture(
    origin === "fresh" ? ["odd", "pinned"] : ["pinned"],
  );
  if (origin === "cached") {
    const odd = writeProof(artifacts, "odd");
    fs.mkdirSync(path.join(cache, "targets"));
    fs.writeFileSync(path.join(cache, "targets", `${MUSL_TARGET}.txt`), `${odd}\n`);
  }
  const artifact = prepare();
  const rebuild = outputs.at(-1);
  expect(rebuild.output.startsWith(`${artifacts}${path.sep}`)).toBe(false);
  expect(rebuild.before).toEqual([]);
  // The cache's folders, which a workflow saves, hold the second proof only.
  expect(artifact.startsWith(`${artifacts}${path.sep}`)).toBe(true);
  expect(libraryTexts(artifacts)).toEqual(["pinned"]);
  expect(fs.readFileSync(path.join(cache, "targets", `${MUSL_TARGET}.txt`), "utf8")).toBe(`${artifact}\n`);
  expect(fs.readdirSync(cache).sort()).toEqual(["artifacts", "targets"]);
  expect(libraryTexts(oddRoot)).toEqual(["odd"]);
  expect(files(oddRoot).map((file) => path.basename(file))).toEqual(["hmux-ghostty-vt-proof.receipt", "libghostty-vt.a"]);
  const builds = outputs.length;
  expect(prepare()).toBe(artifact);
  expect(outputs.length).toBe(builds);
});

test("two builds with other bytes fail with both digests, and leave neither in the cache", () => {
  const { artifacts, libraryTexts, oddRoot, outputs, prepare } = proofFixture(["odd", "odd too", "pinned"]);
  expect(prepare).toThrow(
    new RegExp(`holds library ${sha256("odd")} .*A second build in an empty folder gave library ${sha256("odd too")} and headers headers\\.`),
  );
  expect(outputs.length).toBe(2);
  expect(libraryTexts(artifacts)).toEqual([]);
  expect(libraryTexts(oddRoot)).toEqual(["odd", "odd too"]);
});

test("an odd library that can't be kept stops no second build and hides no digest", () => {
  const good = proofFixture(["odd", "pinned"]);
  fs.writeFileSync(good.oddRoot, "a file where the folder goes");
  good.prepare();
  expect(good.libraryTexts(good.artifacts)).toEqual(["pinned"]);
  const bad = proofFixture(["odd", "odd too"]);
  fs.writeFileSync(bad.oddRoot, "a file where the folder goes");
  expect(bad.prepare).toThrow(sha256("odd too"));
});

test("without a folder for uploads, an odd library is kept beside the cache's artifacts", () => {
  const { cache, libraryTexts, prepare } = proofFixture(["odd", "pinned"]);
  prepare({ environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache } });
  expect(libraryTexts(path.join(cache, "odd"))).toEqual(["odd"]);
});

test("a proof without pins is built once, whatever its bytes", () => {
  const { files, oddRoot, outputs, prepare } = proofFixture(["any", "pinned"]);
  const artifact = prepare({ arch: "arm64", platform: "darwin", target: "aarch64-apple-darwin", expected: null });
  expect(fs.readFileSync(path.join(artifact, "lib/libghostty-vt.a"), "utf8")).toBe("any");
  expect(outputs.length).toBe(1);
  expect(files(oddRoot)).toEqual([]);
});

test("a host that builds no musl proof refuses a cached one with other bytes and leaves it", () => {
  const { artifacts, libraryTexts, outputs, prepare } = proofFixture();
  writeProof(artifacts, "odd");
  expect(() => prepare({ arch: "arm64" })).toThrow(`holds library ${sha256("odd")} and headers headers`);
  expect(outputs).toEqual([]);
  expect(libraryTexts(artifacts)).toEqual(["odd"]);
});

test("each job that builds a Linux musl proof uploads the libraries with other bytes", () => {
  const names = new Set();
  for (const [workflow, job, builder, only] of [
    ["linux-desktop-build", "supply", "linux-desktop-supply.mjs supply"],
    ["windows-desktop", "supply", "ensure-ghostty-vt-proof.mjs --target aarch64-unknown-linux-musl"],
    ["public-repository", "hmux-linux", 'ensure-ghostty-vt-proof.mjs --target "$TARGET"', "matrix.target"],
    ["full-verification-of-main", "linux", 'full-verification.mjs "$PART"', "matrix.part == 'backend-on-demand'"],
    ["claude-code-dialogs", "check", "claude-approval-dialogs.py"],
  ]) {
    const { steps } = parse(fs.readFileSync(path.resolve(`.github/workflows/${workflow}.yml`), "utf8")).jobs[job];
    const build = steps.findIndex((step) => step.run?.includes(builder));
    const uploads = steps.filter((step) => step.with?.path === "${{ runner.temp }}/ghostty-vt-odd");
    expect(steps[build].env.DURE_GHOSTTY_VT_ODD_DIR, workflow).toBe("${{ runner.temp }}/ghostty-vt-odd");
    expect(uploads, workflow).toHaveLength(1);
    expect(steps.indexOf(uploads[0]), workflow).toBeGreaterThan(build);
    expect(uploads[0].uses, workflow).toMatch(/^actions\/upload-artifact@[0-9a-f]{40}$/);
    expect(uploads[0].if, workflow).toBe(only ? `always() && ${only}` : "always()");
    // It must not stop a release whose second build was right.
    expect(uploads[0]["continue-on-error"], workflow).toBe(true);
    expect(uploads[0].with, workflow).toMatchObject({ "if-no-files-found": "ignore", "retention-days": 7 });
    expect(uploads[0].with.name, workflow).toContain("${{ github.run_attempt }}");
    names.add(uploads[0].with.name);
  }
  expect(names.size).toBe(5);
});

test("the proof script, the build wrapper and the core crate pin the same Zig for each host", () => {
  const hashes = (file) =>
    [...fs.readFileSync(path.resolve(file), "utf8").matchAll(/\b[0-9a-f]{64}\b/g)].map(([hash]) => hash);
  const wrapper = hashes("scripts/with-hmux-build-environment.sh");
  expect(new Set(wrapper).size).toBe(4);
  expect(hashes("hmux/crates/terminal-core-ghostty/exact_pin_build.rs")).toEqual(wrapper);
  expect(hashes("scripts/ensure-ghostty-vt-proof.mjs").filter((hash) => wrapper.includes(hash))).toEqual(wrapper);
});

test("downloads without GitHub authentication and rejects changed bytes before extraction", () => {
  const cache = path.join(temporaryDirectory(), "cache");
  const requests = [];
  const environment = { DURE_GHOSTTY_VT_CACHE_ROOT: cache };

  expect(() =>
    ensureGhosttyVtProof({
      arch: "arm64",
      platform: "darwin",
      target: "aarch64-apple-darwin",
      environment,
      runCommand(program, arguments_, options) {
        if (program === "gh") throw new Error("GitHub authentication required");
        if (path.basename(program) !== "curl") {
          throw new Error("unverified input reached extraction or compilation");
        }
        expect(options.env).toEqual(environment);
        requests.push(arguments_.at(-1));
        const destination = arguments_[arguments_.indexOf("--output") + 1];
        fs.writeFileSync(destination, "untrusted download body");
      },
    }),
  ).toThrow("downloaded Ghostty VT provenance asset hash changed");

  expect(requests).toEqual([
    "https://github.com/hebbianai/dure/releases/download/hmux-ghostty-vt-provenance-v2/hmux-ghostty-vt-provenance-v2.tar.gz",
  ]);
  expect(fs.readdirSync(cache)).toEqual([]);
});

test("a failed public download leaves no cache or authenticated fallback", () => {
  const cache = path.join(temporaryDirectory(), "cache");
  let requests = 0;

  expect(() =>
    ensureGhosttyVtProof({
      arch: "arm64",
      platform: "darwin",
      target: "aarch64-apple-darwin",
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
      runCommand(program, arguments_) {
        if (path.basename(program) !== "curl") {
          throw new Error("unexpected authenticated fallback or build");
        }
        requests += 1;
        const destination = arguments_[arguments_.indexOf("--output") + 1];
        fs.writeFileSync(destination, "partial download");
        throw new Error("public download connection interrupted");
      },
    }),
  ).toThrow("public download connection interrupted");

  expect(requests).toBe(1);
  expect(fs.readdirSync(cache)).toEqual([]);
});

test("the public download retries transient server errors such as a 504", () => {
  const cache = path.join(temporaryDirectory(), "cache");
  let curlArguments;

  expect(() =>
    ensureGhosttyVtProof({
      arch: "arm64",
      platform: "darwin",
      target: "aarch64-apple-darwin",
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
      runCommand(program, arguments_) {
        if (path.basename(program) !== "curl") {
          throw new Error("unverified input reached extraction or compilation");
        }
        curlArguments = arguments_;
        throw new Error("The requested URL returned error: 504");
      },
    }),
  ).toThrow("504");

  // curl itself retries: a gateway timeout from the release CDN is retried
  // with a delay instead of failing the whole check on the first attempt.
  const retries = Number(curlArguments[curlArguments.indexOf("--retry") + 1]);
  expect(retries).toBeGreaterThanOrEqual(3);
  expect(curlArguments).toContain("--retry-all-errors");
  expect(curlArguments.at(-1)).toBe(
    "https://github.com/hebbianai/dure/releases/download/hmux-ghostty-vt-provenance-v2/hmux-ghostty-vt-provenance-v2.tar.gz",
  );
});

test.each([
  "build-hmux-product-runtime.sh",
  "with-hmux-build-environment.sh",
])("%s materializes the build environment without changing its consumer's arguments", (wrapper) => {
  const root = temporaryDirectory();
  const scripts = path.join(root, "scripts");
  const tools = path.join(root, "tools");
  const proof = path.join(root, "generated-proof");
  const capture = path.join(root, "cargo-environment");
  fs.mkdirSync(scripts);
  fs.mkdirSync(proof);
  copyBuildWrappers(scripts);
  fs.writeFileSync(
    path.join(proof, "hmux-ghostty-vt-proof.receipt"),
    "fixture receipt validated at the Cargo boundary\n",
  );
  fs.writeFileSync(
    path.join(scripts, "ensure-ghostty-vt-proof.mjs"),
    "process.stdout.write(`${process.env.FIXTURE_GHOSTTY_PROOF}\\n`);\n",
  );
  executable(
    path.join(tools, "cargo"),
    `#!/bin/sh
printf '%s\n' "$HMUX_GHOSTTY_VT_PROOF_PREFIX" >"$FIXTURE_CARGO_CAPTURE"
printf '%s\n' "$@" >>"$FIXTURE_CARGO_CAPTURE"
`,
  );

  execFileSync(
    "sh",
    [
      path.join(scripts, wrapper),
      "aarch64-apple-darwin",
      "cargo",
      "check",
    ],
    {
      env: materializationFixtureEnvironment({
        FIXTURE_CARGO_CAPTURE: capture,
        FIXTURE_GHOSTTY_PROOF: proof,
        HOME: path.join(root, "empty-home"),
        DURE_NATIVE_BUILD_SLOT_ROOT: path.join(root, "build-slot"),
        PATH: `${tools}${path.delimiter}${process.env.PATH}`,
      }),
      stdio: "pipe",
    },
  );

  expect(fs.readFileSync(capture, "utf8").trim().split("\n")).toEqual([
    proof, "check",
  ]);
});

test("a cached Windows proof is reusable without a supply build host", () => {
  const root = temporaryDirectory();
  const cache = path.join(root, "cache");
  const proof = path.join(cache, "windows-proof");
  const target = "x86_64-pc-windows-msvc";
  fs.mkdirSync(path.join(cache, "targets"), { recursive: true });
  fs.mkdirSync(proof);
  fs.writeFileSync(
    path.join(proof, "hmux-ghostty-vt-proof.receipt"),
    [
      "schema=hmux-ghostty-vt-artifact-v5",
      `target=${target}`,
      "zig_target=x86_64-windows-gnu",
      "archive_normalizer=rust-1.85-llvm-19-objcopy-strip-debug-remove-addrsig-zig-ar-crsD-ranlib-D-lld-v3",
      "rust_objcopy_sha256=17e49737796f7f4c90a2884d6fb1f35c680f5025ce1f589a546a326713f1eebb",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(path.join(cache, "targets", `${target}.txt`), `${proof}\n`);

  expect(
    ensureGhosttyVtProof({
      arch: "x64",
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
      platform: "win32",
      target,
    }),
  ).toBe(proof);
});

test("a stale Windows proof cannot satisfy the current product receipt", () => {
  const root = temporaryDirectory();
  const cache = path.join(root, "cache");
  const proof = path.join(cache, "stale-windows-proof");
  const target = "x86_64-pc-windows-msvc";
  fs.mkdirSync(path.join(cache, "targets"), { recursive: true });
  fs.mkdirSync(proof);
  fs.writeFileSync(
    path.join(proof, "hmux-ghostty-vt-proof.receipt"),
    [
      "schema=hmux-ghostty-vt-artifact-v4",
      `target=${target}`,
      "zig_target=x86_64-windows-gnu",
      "archive_normalizer=zig-ar-crsD-ranlib-D-v1",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(path.join(cache, "targets", `${target}.txt`), `${proof}\n`);

  expect(() =>
    ensureGhosttyVtProof({
      arch: "x64",
      environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache },
      platform: "win32",
      target,
    }),
  ).toThrow(
    "Only a Mac with Apple silicon builds the Ghostty VT proof for x86_64-pc-windows-msvc, and this host is Windows x86_64.",
  );
});

// What a host that cannot build a proof is told to use instead (#1916).
test.each([
  {
    host: { platform: "win32", arch: "x64" },
    target: "x86_64-pc-windows-msvc",
    reason: "Only a Mac with Apple silicon builds the Ghostty VT proof for x86_64-pc-windows-msvc, and this host is Windows x86_64.",
    instead: /^On Windows, .*windows-desktop-supply-<run>.*HMUX_GHOSTTY_VT_PROOF_PREFIX and DURE_CHECKOUT_HELPER_ARTIFACT_ROOT/,
  },
  {
    // The Linux checkout helpers a Windows build stages ask for a Linux proof.
    host: { platform: "win32", arch: "x64" },
    target: "x86_64-unknown-linux-musl",
    reason: "Only a Mac with Apple silicon or a Linux x86_64 computer builds the Ghostty VT proof for x86_64-unknown-linux-musl, and this host is Windows x86_64.",
    instead: /^On Windows, .*checkout-helper\.tar\.gz/,
  },
  {
    host: { platform: "linux", arch: "arm64" },
    target: "aarch64-unknown-linux-musl",
    reason: "Only a Mac with Apple silicon or a Linux x86_64 computer builds the Ghostty VT proof for aarch64-unknown-linux-musl, and this host is Linux arm64.",
    instead: /^On Linux, .*linux-packages-<run>-supply.*the commit its receipt\.json names.*DURE_LINUX_SUPPLY_DIR=<unpacked folder> pnpm app:linux:build\.$/,
  },
  {
    // A Linux host's own target, which a development build asks for.
    host: { platform: "linux", arch: "x64" },
    target: "x86_64-unknown-linux-gnu",
    reason: "unsupported Hmux Host target x86_64-unknown-linux-gnu: Ghostty VT proofs exist for aarch64-apple-darwin, x86_64-apple-darwin, aarch64-unknown-linux-musl, x86_64-unknown-linux-musl, x86_64-pc-windows-msvc.",
    instead: /^On Linux, /,
  },
  {
    // The Windows supply holds x86_64 inputs only.
    host: { platform: "win32", arch: "arm64" },
    target: "x86_64-pc-windows-msvc",
    reason: "Only a Mac with Apple silicon builds the Ghostty VT proof for x86_64-pc-windows-msvc, and this host is Windows arm64.",
    instead: /^Nothing prepared elsewhere stands in for it on this host yet/,
  },
  {
    host: { platform: "darwin", arch: "x64" },
    target: "x86_64-apple-darwin",
    reason: "Only a Mac with Apple silicon builds the Ghostty VT proof for x86_64-apple-darwin, and this host is macOS x86_64.",
    instead: /^Nothing prepared elsewhere stands in for it on this host yet: build on a Mac with Apple silicon/,
  },
])("$host.platform $host.arch asked for $target is told what to use instead", ({ host, target, reason, instead }) => {
  const cache = path.join(temporaryDirectory(), "cache");
  let message;
  try {
    ensureGhosttyVtProof({ ...host, environment: { DURE_GHOSTTY_VT_CACHE_ROOT: cache }, target });
  } catch (error) {
    message = error.message;
  }
  const [first, second, guide, ...rest] = message.split("\n");
  expect(first).toBe(reason);
  expect(second).toMatch(instead);
  expect(guide).toBe('See "Without a Mac with Apple silicon" in CONTRIBUTING.md.');
  expect(rest).toEqual([]);
  expect(fs.existsSync(cache)).toBe(false);
});

test("a Mac with Apple silicon asked for a target without a proof is told only that", () => {
  expect(() =>
    ensureGhosttyVtProof({ arch: "arm64", environment: {}, platform: "darwin", target: "x86_64-unknown-linux-gnu" }),
  ).toThrow(/^unsupported Hmux Host target x86_64-unknown-linux-gnu: Ghostty VT proofs exist for [^\n]+\.$/);
});

test("the product Cargo boundary normalizes Windows drive-absolute proofs", () => {
  const root = temporaryDirectory();
  const scripts = path.join(root, "scripts");
  const tools = path.join(root, "tools");
  const normalizedWindowsProof = "D:/ghostty-proof";
  const proof = path.join(root, "D:", "ghostty-proof");
  const capture = path.join(root, "cargo-environment");
  fs.mkdirSync(scripts);
  fs.mkdirSync(proof, { recursive: true });
  copyBuildWrappers(scripts);
  fs.writeFileSync(
    path.join(proof, "hmux-ghostty-vt-proof.receipt"),
    "fixture Windows receipt validated at the Cargo boundary\n",
  );
  executable(
    path.join(tools, "cargo"),
    `#!/bin/sh
printf '%s\n' "$HMUX_GHOSTTY_VT_PROOF_PREFIX" >"$FIXTURE_CARGO_CAPTURE"
`,
  );

  for (const windowsProof of [normalizedWindowsProof, "D:\\ghostty-proof"]) {
    execFileSync(
      "sh",
      [
        path.join(scripts, "build-hmux-product-runtime.sh"),
        "x86_64-pc-windows-msvc",
        "cargo",
        "check",
      ],
      {
        cwd: root,
        env: materializationFixtureEnvironment({
          FIXTURE_CARGO_CAPTURE: capture,
          HMUX_GHOSTTY_VT_PROOF_PREFIX: windowsProof,
          DURE_NATIVE_BUILD_SLOT_ROOT: path.join(root, "build-slot"),
          PATH: `${tools}${path.delimiter}${process.env.PATH}`,
        }),
        stdio: "pipe",
      },
    );

    expect(fs.readFileSync(capture, "utf8").trim()).toBe(
      normalizedWindowsProof,
    );
  }
});
