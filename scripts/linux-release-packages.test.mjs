import { execFileSync, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test, vi } from "vitest";
import { artifactDigest } from "../cli/lib/dure-cli-channel-launcher.mjs";
import { stageSignature, takeBackend, takeSignature } from "./lib/linux-manifest-artifacts.mjs";
import { writeGzipTar } from "./lib/gzip-tar.mjs";
import { verifyUpdaterSignature } from "./lib/public-release-contract.mjs";
import {
  checkLinuxManifests,
  collectLinuxPackages,
  finishAppImage,
  finishBackendPayload,
  finishDeb,
  signLinuxManifest,
  signLinuxPackages,
  stagedDureCli,
} from "./linux-release-packages.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function updaterKey() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const id = Buffer.from("0102030405060708", "hex");
  const pubkey = Buffer.from(
    `untrusted comment: fixture\n${Buffer.concat([Buffer.from("Ed"), id, publicKey.export({ format: "der", type: "spki" }).subarray(-32)]).toString("base64")}\n`,
  ).toString("base64");
  // The Tauri CLI's output shape: base64 of a prehashed minisign signature.
  const signFile = (_root, file) => {
    const prehashed = sign(null, createHash("blake2b512").update(fs.readFileSync(file)).digest(), privateKey);
    const trusted = `timestamp:1\tfile:${path.basename(file)}`;
    const comment = sign(null, Buffer.concat([prehashed, Buffer.from(trusted)]), privateKey);
    fs.writeFileSync(`${file}.sig`, Buffer.from(
      `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), id, prehashed]).toString("base64")}\ntrusted comment: ${trusted}\n${comment.toString("base64")}\n`,
    ).toString("base64"));
  };
  return { pubkey, signFile };
}

function checkout(pubkey = "unused") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-linux-packages-"));
  roots.push(root);
  fs.mkdirSync(path.join(root, "src-tauri"));
  fs.mkdirSync(path.join(root, "cli/lib"), { recursive: true });
  fs.writeFileSync(path.join(root, "cli/lib/dure-cli-channel-launcher.mjs"), 'const manifest = "install.json";');
  fs.writeFileSync(
    path.join(root, "src-tauri/tauri.conf.json"),
    JSON.stringify({ productName: "Dure", version: "0.2.63", plugins: { updater: { pubkey } } }),
  );
  return root;
}

function bundle(root, files) {
  for (const [directory, name] of files) {
    fs.mkdirSync(path.join(root, "bundle", directory), { recursive: true });
    fs.writeFileSync(path.join(root, "bundle", directory, name), `package ${name}`);
  }
  return path.join(root, "bundle");
}

test.each([
  ["x86_64", "Dure_0.2.63_amd64.AppImage", "Dure_0.2.63_amd64.deb", "Dure_backend_0.2.63_linux_x86_64.tar.gz"],
  ["aarch64", "Dure_0.2.63_aarch64.AppImage", "Dure_0.2.63_arm64.deb", "Dure_backend_0.2.63_linux_aarch64.tar.gz"],
])("collects exactly this version's %s AppImage, Debian package and backend payload", (arch, appimage, deb, backend) => {
  const root = checkout();
  const bundleRoot = bundle(root, [["appimage", appimage], ["deb", deb], ["backend", backend]]);
  const output = collectLinuxPackages({ root, bundleRoot, arch, output: path.join(root, "out") });
  expect(fs.readdirSync(output).sort()).toEqual([appimage, deb, backend].sort());
  expect(fs.readFileSync(path.join(output, deb), "utf8")).toBe(`package ${deb}`);
  expect(fs.readFileSync(path.join(output, backend), "utf8")).toBe(`package ${backend}`);
});

test.each([
  ["a stale version beside the new one", [["appimage", "Dure_0.2.62_amd64.AppImage"]]],
  ["the other architecture's name", [["deb", "Dure_0.2.63_arm64.deb"]]],
  ["another architecture's backend payload", [["backend", "Dure_backend_0.2.63_linux_aarch64.tar.gz"]]],
])("refuses %s", (_name, extra) => {
  const root = checkout();
  const bundleRoot = bundle(root, [
    ["appimage", "Dure_0.2.63_amd64.AppImage"],
    ["deb", "Dure_0.2.63_amd64.deb"],
    ["backend", "Dure_backend_0.2.63_linux_x86_64.tar.gz"],
    ...extra,
  ]);
  expect(() => collectLinuxPackages({ root, bundleRoot, arch: "x86_64", output: path.join(root, "out") }))
    .toThrow("expected exactly");
  expect(() => collectLinuxPackages({ root, bundleRoot, arch: "riscv64", output: path.join(root, "out") }))
    .toThrow("unknown Linux release architecture");
});

const PACKAGES = [
  "Dure_0.2.63_aarch64.AppImage",
  "Dure_0.2.63_amd64.AppImage",
  "Dure_0.2.63_amd64.deb",
  "Dure_0.2.63_arm64.deb",
  "Dure_backend_0.2.63_linux_aarch64.tar.gz",
  "Dure_backend_0.2.63_linux_x86_64.tar.gz",
];

function packages(root, names = PACKAGES) {
  const input = path.join(root, "packages");
  fs.mkdirSync(input);
  for (const name of names) fs.writeFileSync(path.join(input, name), `package ${name}`);
  return input;
}

test("signs every Linux package and backend payload and checks each signature against this commit's updater key", () => {
  const key = updaterKey();
  const root = checkout(key.pubkey);
  const signed = [];
  const output = signLinuxPackages({
    root,
    input: packages(root),
    output: path.join(root, "signed"),
    sign: (repository, file) => {
      signed.push(path.basename(file));
      key.signFile(repository, file);
    },
  });
  expect(signed.sort()).toEqual(PACKAGES);
  expect(fs.readdirSync(output).sort()).toEqual(PACKAGES.flatMap((name) => [name, `${name}.sig`]).sort());
  expect(fs.readFileSync(path.join(output, PACKAGES[0]), "utf8")).toBe(`package ${PACKAGES[0]}`);
});

test("the signer takes only this attempt’s staged programs while the builders are still running", () => {
  const root = checkout();
  const gh = path.join(root, "gh");
  fs.writeFileSync(gh, `#!/bin/sh
case "$2" in
  */jobs*) echo '{"jobs":[{"name":"linux-packages / Linux package (aarch64)","status":"in_progress"}]}' ;;
  */artifacts*)
    name=\${2##*name=}
    echo '{"artifacts":[{"name":"'"$name"'"}]}' ;;
  download) echo "$7" > "$9/request" ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
  const tool = path.resolve("scripts/linux-release-packages.mjs");
  for (const [arch] of targets) execFileSync(process.execPath, [tool, "take", root, arch], {
    cwd: root, timeout: 10000,
    env: { ...process.env, PATH: root + path.delimiter + process.env.PATH,
      GITHUB_RUN_ATTEMPT: "2", GITHUB_REPOSITORY: "org/project", GITHUB_RUN_ID: "1" },
  });
  for (const [arch] of targets) {
    expect(fs.readFileSync(path.join(root, arch, "request"), "utf8").trim()).toBe(`linux-packages-v0.2.63-backend-${arch}-2`);
  }
});

const buildId = "0.2.63+0123456789abcdef";
const targets = [["aarch64", 183], ["x86_64", 62]];

function stagedBackends(root) {
  for (const [arch, machine] of targets) {
    const folder = path.join(root, arch);
    const payload = path.join(folder, "dure-cli");
    const version = path.join(payload, "versions", buildId);
    fs.mkdirSync(path.join(version, "bin"), { recursive: true });
    fs.symlinkSync(`versions/${buildId}`, path.join(payload, "current"));
    const program = executable(machine, `Dure_backend_0.2.63_linux_${arch}.tar.gz`);
    fs.writeFileSync(path.join(version, "bin/dure-control-plane"), program, { mode: 0o755 });
    fs.writeFileSync(path.join(version, "install.json"), JSON.stringify({
      schemaVersion: 3, buildId, packageVersion: "0.2.63", controlPlaneCommand: "dure-control-plane",
      bundle: { artifactDigest: artifactDigest(version), controlPlane: {
        digest: createHash("sha256").update(program).digest("hex"),
      } },
    }));
    fs.utimesSync(path.join(version, "install.json"), 1700000000, 1700000000);
    fs.copyFileSync(path.join(version, "install.json"), path.join(folder, "install.json"));
    fs.copyFileSync(path.join(version, "bin/dure-control-plane"), path.join(folder, "dure-control-plane"));
  }
  return root;
}

test("x86_64 finishes with its own signature when the ARM builder arrives 30 minutes late", async () => {
  const key = updaterKey();
  const root = stagedBackends(checkout(key.pubkey));
  const input = path.join(root, "requests");
  fs.mkdirSync(input);
  vi.stubEnv("ARTIFACT_PREFIX", "linux-packages-v0.2.63");
  vi.stubEnv("GITHUB_RUN_ATTEMPT", "2");
  const late = 30 * 60_000;
  try {
    for (const arch of ["x86_64", "aarch64"]) {
      let clock = 0;
      const prefix = "linux-packages-v0.2.63";
      const request = `${prefix}-backend-${arch}-2`;
      const answer = `${prefix}-signature-${arch}`;
      const output = path.join(root, arch, "signed");
      const options = {
        environment: { GITHUB_REPOSITORY: "owner/project", GITHUB_RUN_ID: "1" },
        now: () => clock,
        wait: async (ms) => { clock += ms; },
        api(route) {
          if (route.includes("/jobs?")) return { jobs: targets.map(([target]) => ({
            name: `linux-manifests (${target})`,
            status: fs.existsSync(path.join(root, target, "signed")) ? "completed" : "in_progress",
            conclusion: "success",
          })) };
          const artifacts = [];
          if (arch === "x86_64" || clock >= late) artifacts.push({ name: request });
          if (fs.existsSync(output)) artifacts.push({ name: answer });
          return { artifacts };
        },
        download({ name, directory }) {
          const files = name === request ? ["install.json", "dure-control-plane"] : [`${arch}.sig`];
          const from = name === request ? path.join(root, arch) : output;
          for (const file of files) fs.copyFileSync(path.join(from, file), path.join(directory, file));
        },
      };
      await takeBackend(input, "0.2.63", arch, options);
      signLinuxManifest({ root, input, arch, output, sign: key.signFile });
      vi.stubEnv("RUNNER_TEMP", path.join(root, arch));
      const version = path.join(root, arch, "dure-cli/current");
      await takeSignature(arch, version, options);
      const file = path.join(version, "install.json");
      verifyUpdaterSignature(file, key.pubkey, fs.readFileSync(`${file}.sig`, "utf8"));
      expect(clock).toBe(arch === "x86_64" ? 0 : late);
    }
  } finally {
    vi.unstubAllEnvs();
  }
});

async function backendArchives(root, sign) {
  const input = packages(root);
  stagedBackends(root);
  for (const [arch] of targets) {
    const output = path.join(root, arch, "signatures");
    signLinuxManifest({ root, input: root, output, arch, sign });
    expect(fs.readdirSync(output)).toEqual([`${arch}.sig`]);
    const name = `Dure_backend_0.2.63_linux_${arch}.tar.gz`;
    const directory = path.join(root, arch);
    stageSignature(path.join(output, `${arch}.sig`), path.join(directory, "dure-cli/current"));
    fs.unlinkSync(path.join(input, name));
    await writeGzipTar({
      directory, name: "dure-cli", output: path.join(input, name),
      mode: (stat) => stat.mode & 0o777,
    });
  }
  return input;
}

test("both Linux backend archives carry signed install manifests without changing the immutable CLI digest", async () => {
  const key = updaterKey();
  const root = checkout(key.pubkey);
  const signer = vi.fn(key.signFile);
  const input = await backendArchives(root, signer);
  expect(signer).toHaveBeenCalledTimes(2);
  const output = signLinuxPackages({ root, input, output: path.join(root, "signed"), sign: key.signFile });
  const repeated = signLinuxPackages({ root, input, output: path.join(root, "again"), sign: key.signFile });
  for (const name of PACKAGES.filter((file) => file.endsWith(".tar.gz"))) {
    const archive = path.join(output, name);
    expect(fs.readFileSync(archive)).toEqual(fs.readFileSync(path.join(repeated, name)));
    verifyUpdaterSignature(archive, key.pubkey, fs.readFileSync(`${archive}.sig`, "utf8"));
    const unpacked = fs.mkdtempSync(path.join(root, "check-"));
    execFileSync("tar", ["-xzf", archive, "-C", unpacked, "dure-cli"]);
    const version = fs.realpathSync(path.join(unpacked, "dure-cli/current"));
    const file = path.join(version, "install.json");
    verifyUpdaterSignature(file, key.pubkey, fs.readFileSync(`${file}.sig`, "utf8"));
    expect(fs.statSync(`${file}.sig`).mtimeMs).toBe(fs.statSync(file).mtimeMs);
    const owners = execFileSync("tar", ["-tvzf", archive, "--numeric-owner"], { encoding: "utf8" })
      .trim().split("\n").filter((line) => /\/install\.json(?:\.sig)?$/.test(line));
    expect(owners).toHaveLength(2);
    for (const line of owners) expect(line).toMatch(/^\S+\s+(?:\d+\s+)?0[/ ]\s*0\s/);
    const { bundle } = JSON.parse(fs.readFileSync(file));
    const machine = name.includes("x86_64") ? 62 : 183;
    expect(bundle.controlPlane.digest).toBe(createHash("sha256").update(executable(machine, name)).digest("hex"));
    expect(artifactDigest(version)).toBe(bundle.artifactDigest);
    fs.chmodSync(`${file}.sig`, 0o755);
    expect(artifactDigest(version)).not.toBe(bundle.artifactDigest);
  }
});

test("refuses a backend manifest signed by a different key before signing the archive", () => {
  const key = updaterKey();
  const root = checkout(key.pubkey);
  const input = stagedBackends(root);
  const other = updaterKey();
  const signed = [];
  expect(() => signLinuxManifest({
    root, input, arch: "aarch64", output: path.join(root, "signed"),
    sign(repository, file) {
      signed.push(path.basename(file));
      (file.endsWith("/install.json") ? other : key).signFile(repository, file);
    },
  })).toThrow("release_updater_signature_invalid");
  expect(signed.at(-1)).toBe("install.json");
  expect(fs.existsSync(path.join(root, "signed/aarch64.sig"))).toBe(false);
  expect(signed.some((name) => name.endsWith(".tar.gz"))).toBe(false);
});

test.each(["program", "architecture", "version"])("refuses a mismatched %s before signing the manifest", (what) => {
  const root = stagedBackends(checkout());
  const program = path.join(root, "aarch64/dure-control-plane");
  if (what === "program") fs.appendFileSync(program, "changed");
  if (what === "architecture") {
    for (const file of ["install.json", "dure-control-plane"]) {
      fs.copyFileSync(path.join(root, "x86_64", file), path.join(root, "aarch64", file));
    }
  }
  if (what === "version") {
    const file = path.join(root, "aarch64/install.json");
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").replaceAll("0.2.63", "0.2.64"));
  }
  const sign = vi.fn();
  expect(() => signLinuxManifest({ root, input: root, arch: "aarch64", output: path.join(root, "out"), sign })).toThrow("does not match");
  expect(sign).not.toHaveBeenCalled();
});

const squashfs = spawnSync("mksquashfs", ["-version"]).error === undefined;

test.skipIf(!squashfs || process.platform !== "linux")("checks the same signed program in all six downloads before release", async () => {
  const key = updaterKey();
  const root = checkout(key.pubkey);
  const input = await backendArchives(root, key.signFile);
  const pack = (arch, label) => {
    const tree = path.join(root, arch, "desktop");
    const cli = path.join(tree, "usr/lib/Dure/resources/dure-cli");
    fs.cpSync(path.join(root, arch, "dure-cli"), cli, { recursive: true, verbatimSymlinks: true });
    const image = path.join(root, `${arch}.sqfs`);
    execFileSync("mksquashfs", [tree, image, "-noappend", "-processors", "1"]);
    const header = Buffer.alloc(64);
    elf("").copy(header);
    header.writeBigUInt64LE(64n, 0x28);
    fs.writeFileSync(path.join(input, `Dure_0.2.63_${label}.AppImage`), Buffer.concat([header, fs.readFileSync(image)]));
    const deb = path.join(input, `Dure_0.2.63_${arch === "aarch64" ? "arm64" : "amd64"}.deb`);
    const write = (...extra) => {
      execFileSync("tar", ["-czf", "../data.tar.gz", "--hard-dereference", ".", ...extra], { cwd: tree });
      fs.unlinkSync(deb);
      execFileSync("ar", ["rc", deb, "data.tar.gz"], { cwd: path.dirname(tree) });
    };
    write();
    return { cli, write };
  };
  pack("aarch64", "aarch64");
  const { cli, write } = pack("x86_64", "amd64");
  const check = () => checkLinuxManifests({ root, input });
  expect(check).not.toThrow();
  const file = path.join(cli, "current/install.json");
  const program = path.join(cli, "current/bin/dure-control-plane");
  for (const entry of ["install.json", "bin/dure-control-plane", "install.json.sig"]) {
    write(`./usr/lib/Dure/resources/dure-cli/versions/${buildId}/${entry}`);
    expect(check).toThrow("File exists");
  }
  fs.appendFileSync(program, "changed");
  write();
  expect(check).toThrow("does not match");
  fs.copyFileSync(path.join(root, "x86_64/dure-control-plane"), program);
  fs.copyFileSync(path.join(root, "aarch64/signatures/aarch64.sig"), `${file}.sig`);
  write();
  expect(check).toThrow("release_updater_signature_invalid");
  fs.unlinkSync(`${file}.sig`);
  write();
  expect(check).toThrow();
  fs.unlinkSync(file);
  write();
  expect(check).toThrow();
});

test("refuses a signature from another key and an incomplete package set", () => {
  const root = checkout(updaterKey().pubkey);
  const other = updaterKey();
  expect(() => signLinuxPackages({
    root, input: packages(root), output: path.join(root, "signed"), sign: other.signFile,
  })).toThrow("release_updater_signature_invalid");
  const partial = checkout(other.pubkey);
  expect(() => signLinuxPackages({
    root: partial, input: packages(partial, PACKAGES.slice(1)), output: path.join(partial, "signed"), sign: other.signFile,
  })).toThrow("must be exactly");
});

test("signs a source's packages alone when it built no backend payloads, but never half of them", () => {
  const key = updaterKey();
  const root = checkout(key.pubkey);
  const packagesOnly = PACKAGES.filter((name) => !name.startsWith("Dure_backend_"));
  const output = signLinuxPackages({ root, input: packages(root, packagesOnly), output: path.join(root, "signed"), sign: key.signFile });
  expect(fs.readdirSync(output).sort()).toEqual(packagesOnly.flatMap((name) => [name, `${name}.sig`]).sort());

  const half = checkout(key.pubkey);
  const signer = vi.fn();
  expect(() => signLinuxPackages({
    root: half, input: packages(half, PACKAGES.slice(0, -1)), output: path.join(half, "signed"), sign: signer,
  })).toThrow("must be exactly");
  expect(signer).not.toHaveBeenCalled();
});

test.each([
  ["an empty download", (file) => fs.writeFileSync(file, "")],
  ["a link in place of a package", (file) => {
    fs.renameSync(file, `${file}.elsewhere`);
    fs.symlinkSync(`${file}.elsewhere`, file);
  }],
])("refuses %s before the updater key signs anything", (_name, damage) => {
  const root = checkout(updaterKey().pubkey);
  const input = packages(root);
  damage(path.join(input, PACKAGES[2]));
  fs.rmSync(path.join(input, `${PACKAGES[2]}.elsewhere`), { force: true, recursive: true });
  const signer = vi.fn();
  expect(() => signLinuxPackages({ root, input, output: path.join(root, "signed"), sign: signer }))
    .toThrow(`Linux package is not a regular nonempty file: ${path.join(input, PACKAGES[2])}`);
  expect(signer).not.toHaveBeenCalled();
  expect(fs.existsSync(path.join(root, "signed"))).toBe(false);
});

const elf = (label) => Buffer.concat([Buffer.from([0x7f, 0x45, 0x4c, 0x46]), Buffer.from(` ${label}`)]);
/** An ELF header with this e_machine (62 x86_64, 183 aarch64). */
const executable = (machine, label) => {
  const header = Buffer.alloc(20);
  Buffer.from([0x7f, 0x45, 0x4c, 0x46]).copy(header);
  header.writeUInt16LE(machine, 18);
  return Buffer.concat([header, Buffer.from(label)]);
};

/** The layout stage-dure-cli.mjs writes: one version behind a relative `current`. */
function stageCli(root, machine = 62) {
  const payload = path.join(root, "src-tauri/resources/dure-cli");
  const bin = path.join(payload, "versions/0.2.63+fixture/bin");
  fs.mkdirSync(path.join(bin, "lib"), { recursive: true });
  for (const name of ["node", "dure-control-plane", "dure-claude-process-relay", "hmux", "hmux-runtime"]) {
    fs.writeFileSync(path.join(bin, name), executable(machine, name));
    fs.chmodSync(path.join(bin, name), 0o755);
  }
  fs.writeFileSync(path.join(bin, "dure.mjs"), "#!/bin/sh\n");
  fs.chmodSync(path.join(bin, "dure.mjs"), 0o700);
  fs.symlinkSync("dure.mjs", path.join(bin, "dure"));
  // Staged under a restrictive umask: owner-only data and directories.
  fs.writeFileSync(path.join(bin, "lib/dure-cli-bootstrap.mjs"), "export {};\n");
  fs.chmodSync(path.join(bin, "lib/dure-cli-bootstrap.mjs"), 0o600);
  fs.chmodSync(path.join(bin, "lib"), 0o700);
  fs.writeFileSync(path.join(payload, "versions/0.2.63+fixture/install.json"), "{}\n");
  fs.symlinkSync("versions/0.2.63+fixture", path.join(payload, "current"));
  return payload;
}

/** Entries below a directory without following links, with their modes. */
function listing(directory, prefix = "") {
  return fs.readdirSync(path.join(directory, prefix)).sort().flatMap((name) => {
    const relative = path.join(prefix, name);
    const stat = fs.lstatSync(path.join(directory, relative));
    if (stat.isSymbolicLink()) return [`${relative} -> ${fs.readlinkSync(path.join(directory, relative))}`];
    const mode = (stat.mode & 0o777).toString(8);
    if (stat.isDirectory()) return [`${relative}/ ${mode}`, ...listing(directory, relative)];
    return [`${relative} ${mode} ${fs.statSync(path.join(directory, relative)).size}`];
  });
}

const PACKAGED_CLI = [
  "current -> versions/0.2.63+fixture",
  "versions/ 755",
  "versions/0.2.63+fixture/ 755",
  "versions/0.2.63+fixture/bin/ 755",
  "versions/0.2.63+fixture/bin/dure -> dure.mjs",
  "versions/0.2.63+fixture/bin/dure-claude-process-relay 755 45",
  "versions/0.2.63+fixture/bin/dure-control-plane 755 38",
  "versions/0.2.63+fixture/bin/dure.mjs 755 10",
  "versions/0.2.63+fixture/bin/hmux 755 24",
  "versions/0.2.63+fixture/bin/hmux-runtime 755 32",
  "versions/0.2.63+fixture/bin/lib/ 755",
  "versions/0.2.63+fixture/bin/lib/dure-cli-bootstrap.mjs 644 11",
  "versions/0.2.63+fixture/bin/node 755 24",
  "versions/0.2.63+fixture/install.json 644 3",
];

const REMOTE = "hmux-remote/x86_64-unknown-linux-musl";
const putIn = (root) => (relative, bytes) => {
  fs.mkdirSync(path.dirname(path.join(root, relative)), { recursive: true });
  fs.writeFileSync(path.join(root, relative), bytes);
};

/** What `tauri build` leaves in bundle/appimage: the AppDir and its image. */
function tauriAppImage(root) {
  const put = putIn(root);
  const appDir = "bundle/appimage/Dure.AppDir";
  // linuxdeploy rewrote two executables and left the CLI and data alone.
  put(`${appDir}/usr/bin/hmux-runtime`, Buffer.concat([elf("runtime"), Buffer.from(" rpath")]));
  put(`${appDir}/usr/bin/hmux`, elf("cli"));
  put(`${appDir}/usr/bin/dure`, elf("app, linked against bundled libraries"));
  put(`${appDir}/usr/lib/Dure/resources/${REMOTE}/bin/hmux-runtime`, Buffer.concat([elf("remote runtime"), Buffer.from(" rpath")]));
  put(`${appDir}/usr/lib/Dure/resources/${REMOTE}/install.json`, "{}\n");
  put("bundle/appimage/Dure_0.2.63_amd64.AppImage", "patched image");
  return path.join(root, appDir);
}

function patchedBundle() {
  const root = checkout();
  const put = putIn(root);
  const remote = REMOTE;
  put("src-tauri/binaries/hmux-runtime-x86_64-unknown-linux-gnu", elf("runtime"));
  put("src-tauri/binaries/hmux-x86_64-unknown-linux-gnu", elf("cli"));
  put("src-tauri/binaries/README.md", "not bundled");
  put(`src-tauri/resources/${remote}/bin/hmux-runtime`, elf("remote runtime"));
  put(`src-tauri/resources/${remote}/install.json`, "{}\n");
  put("src-tauri/resources/mobile-runtime/serve-sim-native.dylib", elf("not bundled on Linux"));
  const appDir = tauriAppImage(root);
  stageCli(root);
  return { root, bundleRoot: path.join(root, "bundle"), appDir };
}

function chmodDirectories(directory, mode) {
  fs.chmodSync(directory, mode);
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (entry.isDirectory()) chmodDirectories(path.join(directory, entry.name), mode);
  }
}

/**
 * A stand-in AppImage: the repacked image is a copy of the AppDir tree, links
 * and file modes included. Like the AppImage runtime's --appimage-extract, the
 * extraction creates every directory 0700.
 */
const imageOf = (appDir) => ({
  repack(directory, output) {
    expect(directory).toBe(appDir);
    execFileSync("cp", ["-pR", directory, `${output}.tree`]);
    fs.writeFileSync(output, "repacked image");
  },
  extract(image, scratch) {
    execFileSync("cp", ["-pR", `${image}.tree`, path.join(scratch, "squashfs-root")]);
    fs.rmSync(`${image}.tree`, { recursive: true });
    chmodDirectories(path.join(scratch, "squashfs-root"), 0o700);
    return path.join(scratch, "squashfs-root");
  },
});

test("restores the exact bundled executables linuxdeploy rewrote, adds the Dure CLI and repacks the AppImage", () => {
  const value = patchedBundle();
  const { restored, addedDureCli } = finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", ...imageOf(value.appDir) });
  expect(restored).toEqual([
    "usr/bin/hmux-runtime",
    "usr/lib/Dure/resources/hmux-remote/x86_64-unknown-linux-musl/bin/hmux-runtime",
  ]);
  expect(addedDureCli).toBe(true);
  // The payload keeps its links and gets package modes for every user.
  const cli = path.join(value.appDir, "usr/lib/Dure/resources/dure-cli");
  expect(listing(cli)).toEqual(PACKAGED_CLI);
  expect(fs.readFileSync(path.join(value.appDir, "usr/bin/hmux-runtime"))).toEqual(elf("runtime"));
  expect(fs.statSync(path.join(value.appDir, "usr/bin/hmux-runtime")).mode & 0o777).toBe(0o755);
  expect(fs.readFileSync(path.join(value.appDir, "usr/bin/dure"))).toEqual(elf("app, linked against bundled libraries"));
  expect(fs.readFileSync(path.join(value.bundleRoot, "appimage/Dure_0.2.63_amd64.AppImage"), "utf8")).toBe("repacked image");
  expect(fs.readdirSync(path.join(value.bundleRoot, "appimage")).sort()).toEqual(["Dure.AppDir", "Dure_0.2.63_amd64.AppImage"]);
  // A second run finds nothing to restore or add and leaves the image alone.
  expect(finishAppImage({
    root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64",
    repack: () => { throw new Error("must not repack"); },
  })).toEqual({ restored: [], addedDureCli: false, settledModes: 0 });
  expect(fs.readdirSync(path.join(value.bundleRoot, "appimage")).sort()).toEqual(["Dure.AppDir", "Dure_0.2.63_amd64.AppImage"]);
  // An AppDir holding another payload is refused, and that refusal changes
  // nothing, so the finished bundle finishes again once the payload is back.
  const installed = path.join(cli, "current/install.json");
  const payload = fs.readFileSync(installed);
  fs.appendFileSync(installed, " ");
  expect(() => finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64" }))
    .toThrow("holds a different Dure CLI payload");
  fs.writeFileSync(installed, payload);
  expect(finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64" }))
    .toEqual({ restored: [], addedDureCli: false, settledModes: 0 });
});

/** Entries below a tree, links aside, with group or other write access. */
const writableBelow = (directory, prefix = "") => fs.readdirSync(path.join(directory, prefix)).sort().flatMap((name) => {
  const relative = path.join(prefix, name);
  const stat = fs.lstatSync(path.join(directory, relative));
  if (stat.isSymbolicLink()) return [];
  return [...(stat.mode & 0o022 ? [relative] : []), ...(stat.isDirectory() ? writableBelow(directory, relative) : [])];
});
const modeOf = (file) => (fs.lstatSync(file).mode & 0o777).toString(8);

test("packs every AppImage entry with standard modes, and repacks when only modes change", () => {
  const value = patchedBundle();
  // linuxdeploy copies some library docs and GTK schemas with modes no package should carry.
  const doc = path.join(value.appDir, "usr/share/doc/libfixture/copyright");
  const schemas = path.join(value.appDir, "usr/share/glib-2.0/schemas");
  fs.mkdirSync(path.dirname(doc), { recursive: true });
  fs.writeFileSync(doc, "copyright\n");
  fs.chmodSync(doc, 0o777);
  fs.symlinkSync("copyright", path.join(path.dirname(doc), "LICENSE"));
  fs.mkdirSync(schemas, { recursive: true });
  fs.writeFileSync(path.join(schemas, "gschemas.compiled"), "schemas\n");
  fs.chmodSync(path.join(schemas, "gschemas.compiled"), 0o666);
  fs.chmodSync(schemas, 0o777);
  fs.chmodSync(value.appDir, 0o775);
  const image = imageOf(value.appDir);

  const first = finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", ...image });
  expect(first.settledModes).toBeGreaterThanOrEqual(4);
  expect([value.appDir, doc, schemas, path.join(schemas, "gschemas.compiled")].map(modeOf)).toEqual(["755", "755", "755", "644"]);
  expect(fs.readlinkSync(path.join(path.dirname(doc), "LICENSE"))).toBe("copyright");
  expect(writableBelow(value.appDir)).toEqual([]);

  // A mode alone is reason to repack.
  fs.chmodSync(doc, 0o666);
  const repack = vi.fn(image.repack);
  expect(finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", repack, extract: image.extract }))
    .toEqual({ restored: [], addedDureCli: false, settledModes: 1 });
  expect(repack).toHaveBeenCalledOnce();
  expect(modeOf(doc)).toBe("644");
});

test("keeps the original AppImage when the repacked one has an entry with group or other write access", () => {
  const value = patchedBundle();
  const image = imageOf(value.appDir);
  expect(() => finishAppImage({
    root: value.root,
    bundleRoot: value.bundleRoot,
    arch: "x86_64",
    repack: image.repack,
    extract(repacked, scratch) {
      const tree = image.extract(repacked, scratch);
      fs.chmodSync(path.join(tree, "usr/bin/dure"), 0o666);
      return tree;
    },
  })).toThrow("the repacked AppImage has entries with group or other write access: usr/bin/dure");
  expect(fs.readFileSync(path.join(value.bundleRoot, "appimage/Dure_0.2.63_amd64.AppImage"), "utf8")).toBe("patched image");
});

test("refuses an unstaged Dure CLI or one built for the other architecture", () => {
  const root = checkout();
  expect(() => stagedDureCli(root, "x86_64")).toThrow("the Dure CLI payload is not staged");
  stageCli(root, 183);
  expect(stagedDureCli(root, "aarch64").buildId).toBe("0.2.63+fixture");
  expect(() => stagedDureCli(root, "x86_64")).toThrow("the staged Dure CLI node is not an x86_64 executable");
});

test("checks the Dure CLI payload in the repacked AppImage", () => {
  const value = patchedBundle();
  const image = imageOf(value.appDir);
  expect(() => finishAppImage({
    root: value.root,
    bundleRoot: value.bundleRoot,
    arch: "x86_64",
    repack: image.repack,
    extract(repacked, scratch) {
      const tree = image.extract(repacked, scratch);
      const link = path.join(tree, "usr/lib/Dure/resources/dure-cli/current/bin/dure");
      fs.rmSync(link);
      fs.copyFileSync(path.join(path.dirname(link), "dure.mjs"), link);
      return tree;
    },
  })).toThrow("the repacked AppImage does not hold the staged Dure CLI payload");
});

const dpkgDeb = spawnSync("dpkg-deb", ["--version"]).status === 0;

/** A Debian package shaped like Tauri's, resources below usr/lib/<product>,
 * with a document copied with a mode no package should carry. */
function tauriDeb(root) {
  const tree = path.join(root, "tree");
  fs.mkdirSync(path.join(tree, "DEBIAN"), { recursive: true });
  fs.mkdirSync(path.join(tree, "usr/lib/Dure/resources/hmux-remote"), { recursive: true });
  fs.mkdirSync(path.join(tree, "usr/bin"), { recursive: true });
  fs.writeFileSync(path.join(tree, "usr/bin/dure"), "app\n", { mode: 0o755 });
  for (const name of ["hmux", "hmux-runtime"]) {
    fs.writeFileSync(path.join(tree, "usr/bin", name), executable(62, name), { mode: 0o755 });
  }
  fs.writeFileSync(path.join(tree, "usr/lib/Dure/resources/hmux-remote/install.json"), "{}\n");
  fs.writeFileSync(path.join(tree, "DEBIAN/control"), [
    "Package: dure", "Version: 0.2.63", "Architecture: amd64", "Installed-Size: 10",
    "Maintainer: fixture", "Description: fixture", "",
  ].join("\n"));
  const md5 = (bytes) => createHash("md5").update(bytes).digest("hex");
  fs.writeFileSync(path.join(tree, "DEBIAN/md5sums"), [
    `${md5("app\n")}  usr/bin/dure`,
    ...["hmux", "hmux-runtime"].map((name) => `${md5(executable(62, name))}  usr/bin/${name}`),
    "",
  ].join("\n"));
  fs.mkdirSync(path.join(tree, "usr/share/doc/dure"), { recursive: true });
  fs.writeFileSync(path.join(tree, "usr/share/doc/dure/copyright"), "copyright\n");
  // Standard modes whatever the umask, then the one document that has none.
  const standard = (directory) => {
    fs.chmodSync(directory, 0o755);
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name);
      if (entry.isDirectory()) standard(file);
      else fs.chmodSync(file, fs.statSync(file).mode & 0o111 ? 0o755 : 0o644);
    }
  };
  standard(tree);
  fs.chmodSync(path.join(tree, "usr/share/doc/dure/copyright"), 0o666);
  const bundleRoot = path.join(root, "bundle");
  fs.mkdirSync(path.join(bundleRoot, "deb"), { recursive: true });
  const deb = path.join(bundleRoot, "deb/Dure_0.2.63_amd64.deb");
  execFileSync("dpkg-deb", ["--root-owner-group", "--build", tree, deb], { stdio: "ignore" });
  return { bundleRoot, deb };
}

/** Entries of `dpkg-deb --contents`, links aside, with group or other write access. */
const writableInDeb = (deb) => execFileSync("dpkg-deb", ["--contents", deb], { encoding: "utf8" })
  .split("\n").filter((line) => line && line[0] !== "l" && (line[5] === "w" || line[8] === "w"));

test.skipIf(!dpkgDeb)("adds the Dure CLI to the Debian package with its links, modes and checksums", () => {
  const root = checkout();
  stageCli(root);
  const { bundleRoot, deb } = tauriDeb(root);
  expect(writableInDeb(deb)).toHaveLength(1);

  expect(finishDeb({ root, bundleRoot, arch: "x86_64" })).toBe(true);
  expect(writableInDeb(deb)).toEqual([]);
  const unpacked = path.join(root, "unpacked");
  execFileSync("dpkg-deb", ["--raw-extract", deb, unpacked]);
  const cli = path.join(unpacked, "usr/lib/Dure/resources/dure-cli");
  expect(listing(cli)).toEqual(PACKAGED_CLI);
  expect(fs.readFileSync(path.join(unpacked, "usr/bin/dure"), "utf8")).toBe("app\n");
  const control = fs.readFileSync(path.join(unpacked, "DEBIAN/control"), "utf8");
  expect(control).toMatch(/^Installed-Size: 11$/m);
  const sums = fs.readFileSync(path.join(unpacked, "DEBIAN/md5sums"), "utf8").trim().split("\n");
  expect(sums).toContain(`${createHash("md5").update("app\n").digest("hex")}  usr/bin/dure`);
  expect(sums).toContain(`${createHash("md5").update(executable(62, "node")).digest("hex")}  usr/lib/Dure/resources/dure-cli/versions/0.2.63+fixture/bin/node`);
  // md5sums lists regular files only; links travel as links.
  expect(sums.some((line) => line.endsWith("dure-cli/current") || line.endsWith("fixture/bin/dure"))).toBe(false);
  // The Hmux programs are in the package once, in the payload (#4117).
  for (const name of ["hmux", "hmux-runtime"]) {
    const program = path.join(unpacked, "usr/bin", name);
    expect(fs.readlinkSync(program)).toBe(`../lib/Dure/resources/dure-cli/current/bin/${name}`);
    expect(fs.readFileSync(program).equals(executable(62, name))).toBe(true);
    expect(sums.some((line) => line.endsWith(`  usr/bin/${name}`))).toBe(false);
  }
  const contents = execFileSync("dpkg-deb", ["--contents", deb], { encoding: "utf8" });
  expect(contents).toMatch(/^lrwxrwxrwx root\/root .* \.\/usr\/lib\/Dure\/resources\/dure-cli\/current -> versions\/0\.2\.63\+fixture$/m);
  expect(contents).toMatch(/^-rw-r--r-- root\/root .* \.\/usr\/share\/doc\/dure\/copyright$/m);
  // A finished package is left as it is.
  const before = fs.readFileSync(deb);
  expect(finishDeb({ root, bundleRoot, arch: "x86_64" })).toBe(false);
  expect(fs.readFileSync(deb).equals(before)).toBe(true);
});

test.skipIf(!dpkgDeb)("keeps the Debian package when its Hmux programs are not the payload's", () => {
  const root = checkout();
  const payload = stageCli(root);
  const { bundleRoot, deb } = tauriDeb(root);
  fs.writeFileSync(path.join(payload, "current/bin/hmux"), executable(62, "other"));
  const before = fs.readFileSync(deb);
  expect(() => finishDeb({ root, bundleRoot, arch: "x86_64" })).toThrow("usr/bin/hmux differs from the Dure CLI payload's hmux");
  expect(fs.readFileSync(deb).equals(before)).toBe(true);
});

test.skipIf(!dpkgDeb)("rebuilds a package that holds the Dure CLI when an entry has group or other write access", () => {
  const root = checkout();
  stageCli(root);
  const { bundleRoot, deb } = tauriDeb(root);
  expect(finishDeb({ root, bundleRoot, arch: "x86_64" })).toBe(true);
  // A package finished before modes were packed: the same payload, a writable document.
  const tree = path.join(root, "finished");
  execFileSync("dpkg-deb", ["--raw-extract", deb, tree]);
  fs.chmodSync(path.join(tree, "usr/share/doc/dure/copyright"), 0o666);
  execFileSync("dpkg-deb", ["--root-owner-group", "-Zgzip", "--build", tree, deb], { stdio: "ignore" });
  const sums = fs.readFileSync(path.join(tree, "DEBIAN/md5sums"), "utf8");

  expect(finishDeb({ root, bundleRoot, arch: "x86_64" })).toBe(false);
  expect(writableInDeb(deb)).toEqual([]);
  const unpacked = path.join(root, "unpacked");
  execFileSync("dpkg-deb", ["--raw-extract", deb, unpacked]);
  expect(fs.readFileSync(path.join(unpacked, "DEBIAN/md5sums"), "utf8")).toBe(sums);
  expect(listing(path.join(unpacked, "usr/lib/Dure/resources/dure-cli"))).toEqual(PACKAGED_CLI);

  // A rebuilt package that still has such an entry is refused, and the package is kept.
  fs.chmodSync(path.join(tree, "usr/share/doc/dure/copyright"), 0o666);
  execFileSync("dpkg-deb", ["--root-owner-group", "-Zgzip", "--build", tree, deb], { stdio: "ignore" });
  const kept = fs.readFileSync(deb);
  expect(() => finishDeb({
    root, bundleRoot, arch: "x86_64",
    contents: () => "-rw-rw-rw- root/root 10 2026-12-21 00:00 ./usr/share/doc/dure/copyright\n",
  })).toThrow("the rebuilt Debian package has entries with group or other write access: ./usr/share/doc/dure/copyright");
  expect(fs.readFileSync(deb).equals(kept)).toBe(true);
});

test("writes the Dure CLI alone as the backend payload, with its links and package modes", async () => {
  const root = checkout();
  stageCli(root);
  const bundleRoot = path.join(root, "bundle");
  const archive = path.join(bundleRoot, "backend/Dure_backend_0.2.63_linux_x86_64.tar.gz");
  // An earlier build of the same version left another payload.
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  fs.writeFileSync(archive, "an earlier build's payload");

  expect(await finishBackendPayload({ root, bundleRoot, arch: "x86_64" })).toBe(archive);

  const unpacked = path.join(root, "unpacked");
  fs.mkdirSync(unpacked);
  execFileSync("tar", ["-xpzf", archive, "-C", unpacked]);
  expect(fs.readdirSync(unpacked)).toEqual(["dure-cli"]);
  expect(listing(path.join(unpacked, "dure-cli"))).toEqual(PACKAGED_CLI);
  expect(fs.readdirSync(path.dirname(archive))).toEqual(["Dure_backend_0.2.63_linux_x86_64.tar.gz"]);
});

test.each([
  ["holds another entry beside the Dure CLI", (archive, directory) => {
    execFileSync("tar", ["-xpzf", archive, "-C", directory]);
    fs.writeFileSync(path.join(directory, "usr"), "the desktop app");
  }],
  ["does not unpack", () => {
    throw new Error("tar: unexpected end of file");
  }],
])("keeps the previous backend payload when the new one %s, and leaves no partial file", async (_name, extract) => {
  const root = checkout();
  stageCli(root, 183);
  const bundleRoot = path.join(root, "bundle");
  const archive = path.join(bundleRoot, "backend/Dure_backend_0.2.63_linux_aarch64.tar.gz");
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  fs.writeFileSync(archive, "the previous payload");

  await expect(finishBackendPayload({ root, bundleRoot, arch: "aarch64", extract })).rejects.toThrow();

  expect(fs.readdirSync(path.dirname(archive))).toEqual(["Dure_backend_0.2.63_linux_aarch64.tar.gz"]);
  expect(fs.readFileSync(archive, "utf8")).toBe("the previous payload");
});

test("keeps the original AppImage when the repacked one does not hold the source bytes", () => {
  const value = patchedBundle();
  const image = imageOf(value.appDir);
  expect(() => finishAppImage({
    root: value.root,
    bundleRoot: value.bundleRoot,
    arch: "x86_64",
    repack: image.repack,
    extract(repacked, scratch) {
      const tree = image.extract(repacked, scratch);
      fs.appendFileSync(path.join(tree, "usr/bin/hmux-runtime"), " rpath again");
      return tree;
    },
  })).toThrow("the repacked AppImage changed usr/bin/hmux-runtime");
  expect(fs.readFileSync(path.join(value.bundleRoot, "appimage/Dure_0.2.63_amd64.AppImage"), "utf8")).toBe("patched image");
});

test("refuses to finish again after a finish that stopped, until tauri build writes the bundle again", () => {
  const value = patchedBundle();
  const appimage = path.join(value.bundleRoot, "appimage");
  const tauriImage = path.join(appimage, "Dure_0.2.63_amd64.AppImage");
  const image = imageOf(value.appDir);
  expect(() => finishAppImage({
    root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64",
    repack: image.repack,
    extract(repacked) {
      fs.rmSync(`${repacked}.tree`, { recursive: true });
      throw new Error("the runner stopped");
    },
  })).toThrow("the runner stopped");
  // The AppDir now looks finished beside Tauri's image.
  const rerun = () => finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", ...imageOf(value.appDir) });
  const stopped = `a finish of ${appimage} stopped before it wrote the AppImage; run tauri build again, then finish`;
  expect(rerun).toThrow(stopped);
  expect(fs.readFileSync(tauriImage, "utf8")).toBe("patched image");
  // Nor is Tauri's image collected.
  expect(() => collectLinuxPackages({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", output: path.join(value.root, "out") }))
    .toThrow(stopped);
  expect(fs.existsSync(path.join(value.root, "out"))).toBe(false);

  // tauri build writes the AppDir and a new image.
  fs.rmSync(value.appDir, { recursive: true });
  tauriAppImage(value.root);
  const later = new Date(fs.statSync(tauriImage).mtimeMs + 60_000);
  fs.utimesSync(tauriImage, later, later);
  expect(rerun()).toMatchObject({ addedDureCli: true });
  expect(fs.readFileSync(tauriImage, "utf8")).toBe("repacked image");
  expect(fs.readdirSync(appimage).sort()).toEqual(["Dure.AppDir", "Dure_0.2.63_amd64.AppImage"]);
});

test("refuses an AppDir without the bundled Hmux runtime", () => {
  const value = patchedBundle();
  fs.rmSync(path.join(value.appDir, "usr/bin/hmux-runtime"));
  expect(() => finishAppImage({ root: value.root, bundleRoot: value.bundleRoot, arch: "x86_64", ...imageOf(value.appDir) }))
    .toThrow("no bundled hmux-runtime");
});
