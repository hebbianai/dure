#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { nativeBuildCommand } from "./lib/native-build-slot.mjs";

const RECEIPT_NAME = "hmux-ghostty-vt-proof.receipt";
const RELEASE_REPOSITORY = "hebbianai/dure";
const RELEASE_TAG = "hmux-ghostty-vt-provenance-v2";
const RELEASE_ASSET = "hmux-ghostty-vt-provenance-v2.tar.gz";
const RELEASE_ASSET_SHA256 =
  "fa80acde4d3013f10756768761fc51e51b54a32d194d63807a8ea0ea7be39316";
const THIRD_PARTY_NOTICES = "THIRD_PARTY_NOTICES.txt";
const THIRD_PARTY_NOTICES_SHA256 =
  "70fcdd56db55e209850350300d9632c472d2086c458899d5cb69e35909cf8f76";
const GHOSTTY_SOURCE = "ghostty-source.tar.gz";
const GHOSTTY_SOURCE_SHA256 =
  "60ed33a2bd972394cc55db5b90e948442c3fb3a8f6b46b52e89f176e9ff20ed7";
const ZIG_ARCHIVE = "zig.tar.xz";
// The pinned Zig release for each computer that builds a proof, by platform and
// arch. exact_pin_build.rs pins the same hashes. The provenance asset carries
// the one for a Mac with Apple silicon, which builds every proof. A Linux
// x86_64 computer downloads its own and builds the proofs in its `targets`.
const ZIG_HOSTS = {
  "darwin arm64": {
    name: "a Mac with Apple silicon",
    archiveSha256:
      "b23d70deaa879b5c2d486ed3316f7eaa53e84acf6fc9cc747de152450d401489",
    executableSha256:
      "e6cd688d25664983833aae272f501d4bceeae304875b8f1741209d15fd13a4ec",
  },
  // Linux x86_64 builds both Linux musl proofs with the same bytes as a Mac
  // (#3004, #2866), and no other proof.
  "linux x64": {
    name: "a Linux x86_64 computer",
    targets: ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"],
    url: "https://ziglang.org/download/0.16.0/zig-x86_64-linux-0.16.0.tar.xz",
    archiveSha256: "70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00",
    executableSha256: "2317bbb91798556d9d0f38aabdac23db83f0979b25f767259ae474546724087c",
  },
};
const RUST_SUPPLY_TOOLCHAIN = "1.85.0";
const RUST_OBJCOPY_SHA256 =
  "17e49737796f7f4c90a2884d6fb1f35c680f5025ce1f589a546a326713f1eebb";
const UNIX_RECEIPT_SCHEMA = "hmux-ghostty-vt-artifact-v3";
const WINDOWS_RECEIPT_SCHEMA = "hmux-ghostty-vt-artifact-v5";
const WINDOWS_ZIG_TARGET = "x86_64-windows-gnu";
const WINDOWS_ARCHIVE_NORMALIZER =
  "rust-1.85-llvm-19-objcopy-strip-debug-remove-addrsig-zig-ar-crsD-ranlib-D-lld-v3";
const UUCODE_ARCHIVE =
  "uucode-0.2.0-ZZjBPlK5VADj7fdoq7G8LIHzD5o6FSkcBXXrRWr4jnrA.tar.gz";
const UUCODE_ARCHIVE_SHA256 =
  "3c571e2e2c1dd6d67d59e7a29322c718a90465ccb0df362e14feafcdde555ed0";
const HIGHWAY_ARCHIVE =
  "N-V-__8AAGmZhABbsPJLfbqrh6JTHsXhY6qCaLAQyx25e0XE.tar.gz";
const HIGHWAY_ARCHIVE_SHA256 =
  "cf0f68a4275e59282383f46289da017166ea4cbbced04ad2af1b79f3eede3cc2";
const SUPPORTED_TARGETS = new Set([
  "aarch64-apple-darwin",
  "x86_64-apple-darwin",
  "aarch64-unknown-linux-musl",
  "x86_64-unknown-linux-musl",
  "x86_64-pc-windows-msvc",
]);
const REPOSITORY_ROOT = fs.realpathSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), ".."),
);
// What a host that cannot build a proof uses instead: what a workflow prepared on
// a hosted runner, where one does (#1916), keyed by platform and arch.
const LINUX_SUPPLY =
  "On Linux, a package takes its Hmux programs from the supply that the Linux desktop packages workflow prepares: download a run's linux-packages-<run>-supply artifact, check out the commit its receipt.json names and run DURE_LINUX_SUPPLY_DIR=<unpacked folder> pnpm app:linux:build.";
const PREPARED_ELSEWHERE = {
  "win32 x64":
    "On Windows, use the proof and checkout helpers that the Windows desktop installer workflow prepares: download a run's windows-desktop-supply-<run> artifact, unpack ghostty-proof.tar.gz and checkout-helper.tar.gz into two folders, and set HMUX_GHOSTTY_VT_PROOF_PREFIX and DURE_CHECKOUT_HELPER_ARTIFACT_ROOT to them.",
  "linux x64": LINUX_SUPPLY,
  "linux arm64": LINUX_SUPPLY,
};
const NOTHING_PREPARED =
  "Nothing prepared elsewhere stands in for it on this host yet: build on a Mac with Apple silicon, or say in your pull request which native checks you could not run.";
const SETUP_GUIDE = 'See "Without a Mac with Apple silicon" in CONTRIBUTING.md.';
const PLATFORM_NAMES = { darwin: "macOS", linux: "Linux", win32: "Windows" };
const ARCH_NAMES = { arm64: "arm64", x64: "x86_64" };

function zigHostBuilds(zigHost, target) {
  return !zigHost.targets || zigHost.targets.includes(target);
}

// What a Linux musl proof holds wherever it is built. A hosted Mac and Linux
// x86_64 build these same bytes from the same pinned inputs (#2866), so a proof
// with any other library, or headers other than the ones Cargo checks against
// `headers_sha256` before it links, never ships: it is built once more
// (rebuildOnce), and other bytes again fail. A new Ghostty pin brings new
// values: build both proofs and take them from their receipts.
export const LINUX_PROOF_BYTES = {
  "x86_64-unknown-linux-musl": {
    library: "28548c02161440eac1d01cc115c6b65dae53cc83691dcf42bd9dd88f63b5e3be",
    headers: "e0c1f75eae1672ed1f39fb6b0557c7fe0ec0aa665f102347d261720ef039f151",
  },
  "aarch64-unknown-linux-musl": {
    library: "50877a90cddfc561e505e01897d6b62106b1c0658cb5179add54f460d9786abc",
    headers: "e0c1f75eae1672ed1f39fb6b0557c7fe0ec0aa665f102347d261720ef039f151",
  },
};

/** What a proof holds when that is not what its pins name; a target without
 * pins has nothing to differ from. */
function oddBytes(directory, expected) {
  if (!expected) return undefined;
  const bytes = unlessAbsent(() => {
    const fields = readReceipt(directory);
    return fields && {
      library: sha256File(path.join(directory, fields.get("library"))),
      headers: fields.get("headers_sha256"),
    };
  }) ?? {};
  return bytes.library === expected.library && bytes.headers === expected.headers ? undefined : bytes;
}

function otherBytesError({ directory, target, bytes, expected, again = "" }) {
  return new Error(
    `The Ghostty VT proof for ${target} in ${directory} holds library ${bytes.library} and headers ${bytes.headers}, ` +
      `not the library ${expected.library} and headers ${expected.headers} that every host builds from these pins. ` +
      again +
      "This host's toolchain builds other bytes, so nothing is built from them. " +
      "If the Ghostty pin changed, update LINUX_PROOF_BYTES in scripts/ensure-ghostty-vt-proof.mjs.",
  );
}

/** Whether this host builds the proof for `target`. */
export function buildsGhosttyProof({ platform, arch, target }) {
  const zigHost = ZIG_HOSTS[`${platform} ${arch}`];
  return Boolean(zigHost) && zigHostBuilds(zigHost, target);
}

function withPreparedElsewhere(reason, { platform, arch, targets }) {
  if (targets.every((target) => buildsGhosttyProof({ platform, arch, target }))) return reason;
  return [reason, PREPARED_ELSEWHERE[`${platform} ${arch}`] ?? NOTHING_PREPARED, SETUP_GUIDE].join("\n");
}

/**
 * Why this host cannot build `subject`, which needs the proofs for `targets`
 * (or `target`; without either, for every target), who can, and what this host
 * uses instead.
 */
export function notBuiltHere({ subject, platform, arch, target, targets = [target] }) {
  const host = `${PLATFORM_NAMES[platform] ?? platform} ${ARCH_NAMES[arch] ?? arch}`;
  const builders = Object.values(ZIG_HOSTS)
    .filter((zigHost) => targets.every((one) => zigHostBuilds(zigHost, one)))
    .map((zigHost) => zigHost.name);
  return withPreparedElsewhere(
    `Only ${builders.join(" or ")} builds ${subject}, and this host is ${host}.`,
    { platform, arch, targets },
  );
}

function sha256File(file) {
  return createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}

// Another build may take a damaged artifact away while this one reads it, so a
// file that is gone by the time it is read counts as absent.
function unlessAbsent(operation) {
  try {
    return operation();
  } catch (error) {
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return undefined;
    throw error;
  }
}

function isHashedFile(file, expected) {
  return unlessAbsent(() => sha256File(file) === expected) ?? false;
}

function defaultCacheRoot(environment, platform) {
  if (environment.DURE_GHOSTTY_VT_CACHE_ROOT) {
    if (!path.isAbsolute(environment.DURE_GHOSTTY_VT_CACHE_ROOT)) {
      throw new Error("DURE_GHOSTTY_VT_CACHE_ROOT must be absolute");
    }
    return path.normalize(environment.DURE_GHOSTTY_VT_CACHE_ROOT);
  }
  if (!environment.HOME) {
    throw new Error("automatic Ghostty VT preparation requires HOME");
  }
  if (platform === "darwin") {
    return path.join(environment.HOME, "Library/Caches/Dure/ghostty-vt");
  }
  return path.join(
    environment.XDG_CACHE_HOME ?? path.join(environment.HOME, ".cache"),
    "Dure/ghostty-vt",
  );
}

function readReceipt(directory) {
  const receipt = unlessAbsent(() => fs.readFileSync(path.join(directory, RECEIPT_NAME), "utf8"));
  if (receipt === undefined) return undefined;
  return new Map(
    receipt
      .split("\n")
      .filter(Boolean)
      .map((line) => {
        const separator = line.indexOf("=");
        return separator === -1
          ? [line, ""]
          : [line.slice(0, separator), line.slice(separator + 1)];
      }),
  );
}

function receiptMatches(fields, target) {
  if (fields?.get("target") !== target) return false;
  if (target !== "x86_64-pc-windows-msvc") {
    return fields.get("schema") === UNIX_RECEIPT_SCHEMA;
  }
  return (
    fields.get("schema") === WINDOWS_RECEIPT_SCHEMA &&
    fields.get("zig_target") === WINDOWS_ZIG_TARGET &&
    fields.get("archive_normalizer") === WINDOWS_ARCHIVE_NORMALIZER &&
    fields.get("rust_objcopy_sha256") === RUST_OBJCOPY_SHA256
  );
}

// The files of an artifact, as its receipt names them, each with its hash: a
// field with a relative path, and its name with _sha256. The source archive's
// hash is the one field with a name of its own.
function receiptFiles(directory, fields) {
  return [...fields].flatMap(([name, file]) => {
    const sha256 = fields.get(name === "ghostty_source_archive" ? "ghostty_source_sha256" : `${name}_sha256`);
    // The headers are a directory, which Cargo checks.
    return sha256 && name !== "headers" ? [{ file: path.join(directory, file), sha256 }] : [];
  });
}

// A finished artifact is reused only when every file is the one its receipt
// names. Cargo checks the same before it links one (ghostty_proof_receipt.rs), but
// could only fail. The builder never replaces an artifact, so a damaged one has to
// go before it is built again.
function reusable(directory, target) {
  const fields = readReceipt(directory);
  if (!receiptMatches(fields, target)) return false;
  if (receiptFiles(directory, fields).every(({ file, sha256 }) => isHashedFile(file, sha256))) return true;
  console.error(`The Ghostty VT proof in ${directory} is damaged and is built again.`);
  const aside = `${directory}.damaged-${process.pid}`;
  unlessAbsent(() => fs.renameSync(directory, aside));
  fs.rmSync(aside, { force: true, recursive: true });
  return false;
}

function cachedArtifact(cacheRoot, target) {
  const pointer = path.join(cacheRoot, "targets", `${target}.txt`);
  if (fs.existsSync(pointer)) {
    const candidate = fs.readFileSync(pointer, "utf8").trim();
    if (path.isAbsolute(candidate) && reusable(candidate, target)) {
      return candidate;
    }
  }

  if (fs.existsSync(cacheRoot)) {
    for (const entry of fs.readdirSync(cacheRoot, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        const candidate = path.join(cacheRoot, entry.name);
        if (reusable(candidate, target)) return candidate;
      }
    }
  }

  const artifacts = path.join(cacheRoot, "artifacts");
  if (!fs.existsSync(artifacts)) return undefined;
  for (const recipe of fs.readdirSync(artifacts, { withFileTypes: true })) {
    if (!recipe.isDirectory()) continue;
    const targetRoot = path.join(artifacts, recipe.name, target);
    if (!fs.existsSync(targetRoot)) continue;
    for (const artifact of fs.readdirSync(targetRoot, {
      withFileTypes: true,
    })) {
      if (!artifact.isDirectory()) continue;
      const candidate = path.join(targetRoot, artifact.name);
      if (reusable(candidate, target)) return candidate;
    }
  }
  return undefined;
}

function inputPaths(inputsRoot) {
  return {
    ghosttySource: path.join(inputsRoot, GHOSTTY_SOURCE),
    highwayArchive: path.join(inputsRoot, HIGHWAY_ARCHIVE),
    thirdPartyNotices: path.join(inputsRoot, THIRD_PARTY_NOTICES),
    uucodeArchive: path.join(inputsRoot, UUCODE_ARCHIVE),
    zig: path.join(inputsRoot, "zig-toolchain/zig"),
    zigArchive: path.join(inputsRoot, ZIG_ARCHIVE),
  };
}

function inputsAreValid(inputs, zigHost) {
  return (
    isHashedFile(inputs.ghosttySource, GHOSTTY_SOURCE_SHA256) &&
    isHashedFile(inputs.zigArchive, zigHost.archiveSha256) &&
    isHashedFile(inputs.zig, zigHost.executableSha256) &&
    isHashedFile(inputs.uucodeArchive, UUCODE_ARCHIVE_SHA256) &&
    isHashedFile(inputs.highwayArchive, HIGHWAY_ARCHIVE_SHA256) &&
    isHashedFile(inputs.thirdPartyNotices, THIRD_PARTY_NOTICES_SHA256)
  );
}

function runDefault(program, arguments_, options) {
  return execFileSync(program, arguments_, options);
}

function reviewedRustObjcopy(environment, runCommand) {
  const rustEnvironment = {
    ...environment,
    RUSTUP_TOOLCHAIN: RUST_SUPPLY_TOOLCHAIN,
  };
  const version = runCommand("rustc", ["-vV"], {
    encoding: "utf8",
    env: rustEnvironment,
    stdio: ["ignore", "pipe", "inherit"],
  });
  const host = version.match(/^host: (.+)$/mu)?.[1];
  if (host !== "aarch64-apple-darwin") {
    throw new Error(
      `reviewed rust-objcopy requires Rust ${RUST_SUPPLY_TOOLCHAIN} on macOS ARM64`,
    );
  }
  const sysroot = runCommand("rustc", ["--print", "sysroot"], {
    encoding: "utf8",
    env: rustEnvironment,
    stdio: ["ignore", "pipe", "inherit"],
  }).trim();
  const objcopy = path.join(
    sysroot,
    "lib/rustlib",
    host,
    "bin/rust-objcopy",
  );
  if (!isHashedFile(objcopy, RUST_OBJCOPY_SHA256)) {
    throw new Error(
      `Rust ${RUST_SUPPLY_TOOLCHAIN} rust-objcopy is missing or changed`,
    );
  }
  return objcopy;
}

function downloadFile(url, destination, environment, runCommand) {
  runCommand(
    "/usr/bin/curl",
    [
      "--disable",
      "--fail",
      "--location",
      "--proto",
      "=https",
      "--proto-redir",
      "=https",
      "--silent",
      "--show-error",
      // The release CDN returns an occasional 504; retry it (and dropped
      // connections) a few times instead of failing the whole check. The
      // file's hash is still verified after the download.
      "--retry",
      "4",
      "--retry-delay",
      "10",
      "--retry-all-errors",
      "--output",
      destination,
      url,
    ],
    {
      env: environment,
      stdio: ["ignore", "ignore", "inherit"],
    },
  );
}

function prepareInputs(cacheRoot, zigHost, environment, runCommand) {
  const inputsRoot = path.join(cacheRoot, "inputs/v2");
  let inputs = inputPaths(inputsRoot);
  if (inputsAreValid(inputs, zigHost)) return inputs;

  fs.mkdirSync(cacheRoot, { recursive: true, mode: 0o700 });
  const scratch = fs.mkdtempSync(path.join(cacheRoot, ".inputs-v2-"));
  try {
    const asset = path.join(scratch, RELEASE_ASSET);
    console.error("Preparing pinned Ghostty VT build inputs (first run only)…");
    downloadFile(
      `https://github.com/${RELEASE_REPOSITORY}/releases/download/${RELEASE_TAG}/${RELEASE_ASSET}`,
      asset,
      environment,
      runCommand,
    );
    if (!isHashedFile(asset, RELEASE_ASSET_SHA256)) {
      throw new Error("downloaded Ghostty VT provenance asset hash changed");
    }
    const extracted = path.join(scratch, "extracted");
    fs.mkdirSync(extracted, { mode: 0o700 });
    runCommand("/usr/bin/tar", ["-xzf", asset, "-C", extracted], {
      stdio: ["ignore", "ignore", "inherit"],
    });
    const extractedInputs = inputPaths(extracted);
    if (zigHost.url) {
      downloadFile(zigHost.url, extractedInputs.zigArchive, environment, runCommand);
    }
    if (
      !isHashedFile(extractedInputs.ghosttySource, GHOSTTY_SOURCE_SHA256) ||
      !isHashedFile(extractedInputs.zigArchive, zigHost.archiveSha256) ||
      !isHashedFile(extractedInputs.uucodeArchive, UUCODE_ARCHIVE_SHA256) ||
      !isHashedFile(extractedInputs.highwayArchive, HIGHWAY_ARCHIVE_SHA256) ||
      !isHashedFile(extractedInputs.thirdPartyNotices, THIRD_PARTY_NOTICES_SHA256)
    ) {
      throw new Error("Ghostty VT provenance contents do not match their pins");
    }
    fs.mkdirSync(path.dirname(extractedInputs.zig), { mode: 0o700 });
    runCommand(
      "/usr/bin/tar",
      [
        "-xJf",
        extractedInputs.zigArchive,
        "-C",
        path.dirname(extractedInputs.zig),
        "--strip-components=1",
      ],
      { stdio: ["ignore", "ignore", "inherit"] },
    );
    if (!isHashedFile(extractedInputs.zig, zigHost.executableSha256)) {
      throw new Error("extracted Ghostty VT Zig executable hash changed");
    }
    fs.chmodSync(extractedInputs.zig, 0o755);
    fs.mkdirSync(path.dirname(inputsRoot), { recursive: true, mode: 0o700 });
    try {
      fs.renameSync(extracted, inputsRoot);
    } catch (error) {
      inputs = inputPaths(inputsRoot);
      if (!inputsAreValid(inputs, zigHost)) throw error;
      return inputs;
    }
    inputs = inputPaths(inputsRoot);
    return inputs;
  } finally {
    fs.rmSync(scratch, { force: true, recursive: true });
  }
}

function stageArtifact(output, target, inputs, environment, runCommand) {
  const objcopyArguments = inputs.objcopy
    ? ["--objcopy", inputs.objcopy]
    : [];
  const build = nativeBuildCommand(
    "cargo",
    [
      "run",
      "--locked",
      "--manifest-path",
      "hmux/Cargo.toml",
      "--package",
      "terminal-core-ghostty",
      "--features",
      "supply-stage",
      "--bin",
      "stage-ghostty-vt",
      "--",
      "--ghostty-source",
      inputs.ghosttySource,
      "--zig-archive",
      inputs.zigArchive,
      "--zig",
      inputs.zig,
      ...objcopyArguments,
      "--uucode-cache",
      inputs.uucodeArchive,
      "--highway-cache",
      inputs.highwayArchive,
      "--target",
      target,
      "--output",
      output,
    ],
    { environment },
  );
  const report = runCommand(build.command, build.args, {
    cwd: REPOSITORY_ROOT,
    encoding: "utf8",
    env: {
      ...environment,
      // The stager runs here, whatever target the caller builds for.
      CARGO_BUILD_TARGET: undefined,
      RUSTUP_TOOLCHAIN:
        environment.RUSTUP_TOOLCHAIN ?? RUST_SUPPLY_TOOLCHAIN,
    },
    maxBuffer: 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
  const artifactRoot = report
    .split("\n")
    .find((line) => line.startsWith("artifact_root="))
    ?.slice("artifact_root=".length);
  if (!artifactRoot || !path.isAbsolute(artifactRoot)) {
    throw new Error("Ghostty VT supply builder did not return an artifact root");
  }
  if (!receiptMatches(readReceipt(artifactRoot), target)) {
    throw new Error("Ghostty VT supply builder returned the wrong target");
  }
  return artifactRoot;
}

function publishTargetPointer(cacheRoot, target, artifactRoot) {
  const directory = path.join(cacheRoot, "targets");
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const temporary = path.join(directory, `.${target}.${process.pid}.tmp`);
  fs.writeFileSync(temporary, `${artifactRoot}\n`, { mode: 0o600 });
  fs.renameSync(temporary, path.join(directory, `${target}.txt`));
}

// Keeps the library and the receipt of a proof with other bytes than the pins,
// for somebody to find out why (#1598). A workflow names a folder that it
// uploads; elsewhere they stay beside the cache's artifacts.
function keepOddLibrary(directory, target, cacheRoot, environment) {
  const receipt = path.join(directory, RECEIPT_NAME);
  const root = environment.DURE_GHOSTTY_VT_ODD_DIR || path.join(cacheRoot, "odd");
  try {
    const kept = path.join(root, target, sha256File(receipt));
    fs.mkdirSync(kept, { recursive: true });
    for (const file of [path.join(directory, readReceipt(directory).get("library")), receipt]) {
      fs.copyFileSync(file, path.join(kept, path.basename(file)));
    }
    console.error(`Kept the library with other bytes in ${kept}`);
  } catch (error) {
    // Only evidence: without it the second build still decides.
    console.error(`Could not keep the library with other bytes: ${error.message}`);
  }
}

// The same pinned inputs sometimes give a library with other bytes (#1598).
// Takes the odd proof out of the cache, builds the target once more in an empty
// folder and moves that proof into the cache only if it has the pinned bytes.
function rebuildOnce({ odd, bytes, target, expected, cacheRoot, environment, build }) {
  console.error(`The Ghostty VT proof for ${target} has other bytes than its pins; building it once more…`);
  const scratch = fs.realpathSync(fs.mkdtempSync(path.join(cacheRoot, ".rebuild-")));
  try {
    const aside = path.join(scratch, "odd");
    // Another build may have taken it out already.
    unlessAbsent(() => fs.renameSync(odd, aside));
    keepOddLibrary(aside, target, cacheRoot, environment);
    const output = path.join(scratch, "artifacts");
    const rebuilt = build(output);
    const again = oddBytes(rebuilt, expected);
    if (again) {
      keepOddLibrary(rebuilt, target, cacheRoot, environment);
      throw otherBytesError({
        directory: odd,
        target,
        bytes,
        expected,
        again: `A second build in an empty folder gave library ${again.library} and headers ${again.headers}. `,
      });
    }
    const artifact = path.join(cacheRoot, "artifacts", path.relative(output, rebuilt));
    fs.mkdirSync(path.dirname(artifact), { recursive: true, mode: 0o700 });
    try {
      fs.renameSync(rebuilt, artifact);
    } catch (error) {
      // Another build put the same proof there first.
      if (!reusable(artifact, target)) throw error;
    }
    return artifact;
  } finally {
    fs.rmSync(scratch, { force: true, recursive: true });
  }
}

export function ensureGhosttyVtProof({
  arch = process.arch,
  environment = process.env,
  platform = process.platform,
  runCommand = runDefault,
  target,
  expectedBytes = LINUX_PROOF_BYTES,
  buildInputs = prepareInputs,
}) {
  if (!SUPPORTED_TARGETS.has(target)) {
    throw new Error(
      withPreparedElsewhere(
        `unsupported Hmux Host target ${target}: Ghostty VT proofs exist for ${[...SUPPORTED_TARGETS].join(", ")}.`,
        { platform, arch, targets: [target] },
      ),
    );
  }
  const cacheRoot = defaultCacheRoot(environment, platform);
  const cached = cachedArtifact(cacheRoot, target);
  const expected = expectedBytes[target];
  let bytes = cached && oddBytes(cached, expected);
  if (cached && !bytes) return cached;
  if (!buildsGhosttyProof({ platform, arch, target })) {
    if (cached) throw otherBytesError({ directory: cached, target, bytes, expected });
    throw new Error(
      notBuiltHere({
        subject: `the Ghostty VT proof for ${target}`,
        platform,
        arch,
        target,
      }),
    );
  }
  const inputs = buildInputs(
    cacheRoot,
    ZIG_HOSTS[`${platform} ${arch}`],
    environment,
    runCommand,
  );
  if (target === "x86_64-pc-windows-msvc") {
    inputs.objcopy = reviewedRustObjcopy(environment, runCommand);
  }
  const build = (output) => {
    console.error(`Building the cached Ghostty VT proof for ${target}…`);
    return stageArtifact(output, target, inputs, environment, runCommand);
  };
  let artifactRoot = cached;
  if (!artifactRoot) {
    artifactRoot = build(path.join(cacheRoot, "artifacts"));
    bytes = oddBytes(artifactRoot, expected);
  }
  if (bytes) {
    artifactRoot = rebuildOnce({ odd: artifactRoot, bytes, target, expected, cacheRoot, environment, build });
  }
  publishTargetPointer(cacheRoot, target, artifactRoot);
  return artifactRoot;
}

function parseTarget(arguments_) {
  if (arguments_.length === 2 && arguments_[0] === "--target") {
    return arguments_[1];
  }
  if (arguments_.length !== 0) {
    throw new Error("usage: ensure-ghostty-vt-proof.mjs [--target <triple>]");
  }
  const version = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const host = version.match(/^host: (.+)$/mu)?.[1];
  if (!host) throw new Error("rustc did not report a Host target");
  return host;
}

function main() {
  const target = parseTarget(process.argv.slice(2));
  process.stdout.write(`${ensureGhosttyVtProof({ target })}\n`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
