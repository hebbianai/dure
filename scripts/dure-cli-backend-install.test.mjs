import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import {
  chmodSync,
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  HOST_INSTALL_SCRIPT,
  hostInstallOutcome,
  installSshBackend,
} from "../cli/lib/backend-install.mjs";
import { BACKEND_PROFILES_KIND, loadBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { exchangeSshStdio } from "../cli/lib/backend-ssh-stdio.mjs";
import { debDataArchive } from "../cli/lib/deb-archive.mjs";
import {
  LINUX_DEB_DURE_CLI_PAYLOAD,
  RELEASE_REPOSITORY,
  linuxDebPackage,
} from "../cli/lib/release-assets.mjs";
import { downloadVerifiedReleaseAsset } from "../cli/lib/release-download.mjs";
import {
  DURE_UPDATER_PUBLIC_KEY,
  verifyUpdaterSignature,
} from "../cli/lib/updater-signature.mjs";
import { LINUX_UPDATER_PACKAGES } from "./lib/beta-release-metadata.mjs";
import {
  RELEASE_REPOSITORY as PUBLISHED_REPOSITORY,
  verifyUpdaterSignature as verifyPublishedSignature,
} from "./lib/public-release-contract.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const VERSION = "0.2.88";
const DEB = `Dure_${VERSION}_amd64.deb`;
const GENERATION = "local-v1-0123456789abcdef0123456789abcdef";
const SOCKET_PATH = "/home/dure/.dure/backend/control-plane.sock";
const CAPABILITIES = ["backend.transport.ssh_gateway", "projects.list", "sessions.list"];
const KNOWN_HOST = "vm.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIfixture";
const HOST = { id: "host-vm1", name: "VM", host: "vm.example.test", port: 22, user: "dure", auth: "auto" };
const BUILD_ID = "0.2.88+8c934ba45c70709e";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function scratch(prefix) {
  const root = mkdtempSync(join(tmpdir(), prefix));
  roots.push(root);
  return root;
}

/** One `ar` member: a 60-byte header and the data, padded to an even length. */
function arMember(name, data) {
  const field = (value, width) => String(value).padEnd(width, " ");
  const header = `${field(name, 16)}${field(0, 12)}${field(0, 6)}${field(0, 6)}${field(100644, 8)}${field(data.length, 10)}\`\n`;
  return Buffer.concat([Buffer.from(header, "latin1"), data, data.length % 2 ? Buffer.from("\n") : Buffer.alloc(0)]);
}

function debPackage(data, dataName = "data.tar.gz") {
  return Buffer.concat([
    Buffer.from("!<arch>\n"),
    arMember("debian-binary", Buffer.from("2.0\n")),
    arMember("control.tar.gz", Buffer.from("odd")),
    arMember(dataName, data),
  ]);
}

/** A release signing key and a signer that writes Tauri's updater signature. */
function releaseKey() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from("0102030405060708", "hex");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const key = Buffer.from(
    `untrusted comment: test key\n${Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")}\n`,
  ).toString("base64");
  const signFor = (bytes, file) => {
    const signature = sign(null, createHash("blake2b512").update(bytes).digest(), privateKey);
    const comment = `timestamp:1\tfile:${file}`;
    const global = sign(null, Buffer.concat([signature, Buffer.from(comment)]), privateKey);
    return Buffer.from(
      `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), keyId, signature]).toString("base64")}\ntrusted comment: ${comment}\n${global.toString("base64")}\n`,
    ).toString("base64");
  };
  return { key, signFor };
}

/** A GitHub that publishes one release with the package and its signature. */
function releaseServer({ bytes, signature, digest, status = 200, draft = false }) {
  const requests = [];
  const fetchImpl = async (url) => {
    requests.push(url);
    if (url === `https://api.github.com/repos/hebbianai/dure/releases/tags/v${VERSION}`) {
      if (status !== 200) return new Response("{}", { status });
      return Response.json({
        draft,
        assets: [
          { name: DEB, size: bytes.length, digest: `sha256:${digest ?? createHash("sha256").update(bytes).digest("hex")}` },
          { name: `${DEB}.sig`, size: signature.length, digest: "sha256:0" },
        ],
      });
    }
    const base = `https://github.com/hebbianai/dure/releases/download/v${VERSION}/`;
    if (url === `${base}${DEB}`) return new Response(bytes);
    if (url === `${base}${DEB}.sig`) return new Response(signature);
    return new Response("missing", { status: 404 });
  };
  return { fetchImpl, requests };
}

async function refusal(promise) {
  try {
    await promise;
  } catch (error) {
    return error;
  }
  throw new Error("expected a refusal");
}

describe("the installer's fixed parts", () => {
  it("passes through any login shell as one single-quoted argument", () => {
    expect(HOST_INSTALL_SCRIPT).not.toMatch(/['\\\n]/);
  });

  it("names the same updater key as the app", () => {
    const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    expect(DURE_UPDATER_PUBLIC_KEY).toBe(config.plugins.updater.pubkey);
  });

  it("downloads the packages the release scripts publish, from the same repository", () => {
    for (const arch of ["x86_64", "aarch64"]) {
      const published = LINUX_UPDATER_PACKAGES.find((entry) => entry.platform === `linux-${arch}-deb`);
      expect(linuxDebPackage(arch, VERSION)).toBe(published.file(VERSION));
    }
    expect(linuxDebPackage("riscv64", VERSION)).toBeNull();
    expect(RELEASE_REPOSITORY).toBe(PUBLISHED_REPOSITORY);
  });

  it("accepts and refuses exactly the signatures the release scripts do", () => {
    const root = scratch("dure-signature-");
    const file = join(root, DEB);
    writeFileSync(file, "package bytes");
    const { key, signFor } = releaseKey();
    const signature = signFor(readFileSync(file), DEB);
    const otherKey = releaseKey().key;
    for (const verifyWith of [verifyUpdaterSignature, verifyPublishedSignature]) {
      expect(() => verifyWith(file, key, signature)).not.toThrow();
      expect(() => verifyWith(file, otherKey, signature)).toThrow("release_updater_signature_invalid");
    }
    expect(verifyUpdaterSignature(file, key, signature)).toEqual({ timestamp: "1", file: DEB });
  });

  it("looks for the CLI payload where Linux packaging puts it", () => {
    const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    const packaging = readFileSync(new URL("./linux-release-packages.mjs", import.meta.url), "utf8");
    expect(packaging).toContain('const DURE_CLI = "resources/dure-cli";');
    expect(LINUX_DEB_DURE_CLI_PAYLOAD).toBe(`usr/lib/${config.productName}/resources/dure-cli`);
  });
});

describe("Debian package data", () => {
  it("finds the data archive's exact byte range", () => {
    const root = scratch("dure-deb-");
    const data = Buffer.from("gzip bytes of the installed files");
    const file = join(root, DEB);
    const bytes = debPackage(data);
    writeFileSync(file, bytes);

    const { offset, size } = debDataArchive(file);

    expect(bytes.subarray(offset, offset + size)).toEqual(data);
  });

  it("refuses another compression and anything that is not a package", () => {
    const root = scratch("dure-deb-");
    writeFileSync(join(root, "xz.deb"), debPackage(Buffer.from("x"), "data.tar.xz"));
    writeFileSync(join(root, "text.deb"), "not an archive");

    expect(() => debDataArchive(join(root, "xz.deb"))).toThrow("deb_archive_compression_unsupported");
    expect(() => debDataArchive(join(root, "text.deb"))).toThrow("deb_archive_invalid");
  });
});

describe("streaming to the host", () => {
  it("sends exactly the file range on the command's stdin", async () => {
    const root = scratch("dure-ssh-stream-");
    const file = join(root, DEB);
    const bytes = debPackage(Buffer.alloc(300_000, 7));
    writeFileSync(file, bytes);
    const { offset, size } = debDataArchive(file);

    const exchange = await exchangeSshStdio(
      ["cat"],
      createReadStream(file, { start: offset, end: offset + size - 1 }),
      { deadlineMs: 10_000, maxResponseBytes: 1024 * 1024 },
    );

    expect(exchange.kind).toBe("success");
    expect(exchange.stdout).toEqual(bytes.subarray(offset, offset + size));
  });
});

describe("verified release download", () => {
  const bytes = debPackage(Buffer.from("payload"));

  function download(server, key) {
    return downloadVerifiedReleaseAsset({
      version: VERSION,
      name: DEB,
      directory: scratch("dure-release-"),
      fetchImpl: server.fetchImpl,
      publicKey: key,
    });
  }

  it("keeps a package whose digest and signature both match", async () => {
    const { key, signFor } = releaseKey();
    const asset = await download(releaseServer({ bytes, signature: signFor(bytes, DEB) }), key);

    expect(readFileSync(asset.file)).toEqual(bytes);
    expect(asset.sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
  });

  it("refuses bytes the release did not record", async () => {
    const { key, signFor } = releaseKey();
    const error = await refusal(
      download(releaseServer({ bytes, signature: signFor(bytes, DEB), digest: "0".repeat(64) }), key),
    );
    expect(error.code).toBe("release_asset_mismatch");
  });

  it("refuses a signature by another key or for another file", async () => {
    const { key, signFor } = releaseKey();
    const other = releaseKey();
    const otherKey = await refusal(download(releaseServer({ bytes, signature: other.signFor(bytes, DEB) }), key));
    const otherFile = await refusal(
      download(releaseServer({ bytes, signature: signFor(bytes, `Dure_${VERSION}_arm64.deb`) }), key),
    );

    expect(otherKey.code).toBe("release_signature_invalid");
    expect(otherFile.code).toBe("release_signature_invalid");
    expect(otherFile.message).toContain("signed for another file");
  });

  it("stops reading a signature that is far larger than any signature", async () => {
    const { key, signFor } = releaseKey();
    const server = releaseServer({ bytes, signature: signFor(bytes, DEB) });
    const oversized = async (url) =>
      url.endsWith(".sig") ? new Response(Buffer.alloc(1024 * 1024, 65)) : server.fetchImpl(url);

    const error = await refusal(download({ fetchImpl: oversized }, key));

    expect(error.code).toBe("release_signature_invalid");
    expect(error.message).toContain("response too large");
  });

  it("says when this version has no published release", async () => {
    const { key, signFor } = releaseKey();
    const missing = await refusal(download(releaseServer({ bytes, signature: signFor(bytes, DEB), status: 404 }), key));
    const draft = await refusal(download(releaseServer({ bytes, signature: signFor(bytes, DEB), draft: true }), key));

    expect(missing.code).toBe("release_unavailable");
    expect(draft.code).toBe("release_unavailable");
  });
});

/** A disposable Linux host behind the SSH exchange: it answers `uname`, takes
 * the streamed archive, reports each install step, then serves its backend. */
function linuxHost({ uname = "Linux\nx86_64\n", install }) {
  const calls = [];
  const streamed = [];
  const sshExchange = async (argv, input) => {
    const command = argv.at(-1);
    calls.push(command);
    if (command === "/bin/sh -s") {
      const script = input.toString("utf8");
      if (script.startsWith("uname")) return { kind: "success", stdout: Buffer.from(uname) };
      return {
        kind: "success",
        stdout: Buffer.from(JSON.stringify({ backendId: "dure-local", generation: GENERATION, socketPath: SOCKET_PATH })),
      };
    }
    if (command.startsWith("/bin/sh -c ")) {
      const chunks = [];
      for await (const chunk of input) chunks.push(chunk);
      streamed.push(Buffer.concat(chunks));
      return install();
    }
    const request = JSON.parse(input.toString("utf8"));
    return {
      kind: "success",
      stdout: Buffer.from(
        JSON.stringify({
          schemaVersion: 1,
          apiVersion: "dure.backend-transport/v1",
          kind: "dure.backend.response",
          requestId: request.requestId,
          backend: {
            id: "dure-local",
            generation: GENERATION,
            protocol: { major: 1, minor: 0 },
            capabilities: CAPABILITIES,
            observedAtMs: Date.now(),
          },
          result: { schemaVersion: 1, status: "ready" },
        }),
      ),
    };
  };
  return { calls, streamed, sshExchange };
}

const STEP = "dure-backend-install step";
const installed = () => ({
  kind: "success",
  stdout: Buffer.from(
    [
      `${STEP} extract`,
      `${STEP} install`,
      JSON.stringify({ schemaVersion: 1, buildId: BUILD_ID }),
      `${STEP} activate`,
      "(node:42) ExperimentalWarning: a warning on stderr",
      JSON.stringify({ status: "ready", authority: { backendId: "dure-local", generation: GENERATION } }),
      `${STEP} prepare`,
      JSON.stringify({
        kind: "dure.backend.prepare",
        dependencies: [
          {
            id: "claude-chat-runtime",
            label: "Claude chat runtime",
            ok: false,
            state: "not_provisioned",
            fixCommand: "dure backend prepare",
            guidance: "… downloading it here failed (download_failed) …",
          },
        ],
      }),
      `${STEP} check`,
      // `dure doctor --json` prints indented JSON over many lines.
      JSON.stringify(
        {
          schemaVersion: 1,
          dependencies: [
            { id: "terminal-launch-integration", label: "terminal-session launch integration", ok: false, state: "unavailable", guidance: "Open the Dure app on this host once to publish it." },
            { id: "claude-chat-runtime", label: "Claude chat runtime", ok: false, state: "not_provisioned", fixCommand: "dure backend prepare", guidance: "stale" },
            { id: "dure-skills", label: "Dure skills", ok: true, fixCommand: "dure skills install --global" },
          ],
        },
        null,
        2,
      ),
      "",
    ].join("\n"),
  ),
});

describe("dure backend install", () => {
  const data = Buffer.from("the package's data.tar.gz");
  const bytes = debPackage(data);

  function machine(host, { fetchImpl } = {}) {
    const root = scratch("dure-backend-install-");
    writeFileSync(
      join(root, "backend-profiles.json"),
      `${JSON.stringify({
        schemaVersion: 1,
        kind: BACKEND_PROFILES_KIND,
        profiles: [sshBackendProfile({ id: "other", defaultProfile: true })],
      })}\n`,
      { mode: 0o600 },
    );
    const { key, signFor } = releaseKey();
    const server = releaseServer({ bytes, signature: signFor(bytes, DEB) });
    const environment = { DURE_HOME: root };
    const temporaryRoot = scratch("dure-backend-install-download-");
    return {
      root,
      server,
      temporaryRoot,
      run: () =>
        installSshBackend(
          { profileId: "vm-1", hostId: HOST.id },
          {
            environment,
            loadCatalog: async () => loadBackendProfiles({ environment }),
            lookupHost: async () => HOST,
            readKnownHostKeys: () => [KNOWN_HOST],
            sshExchange: host.sshExchange,
            packageVersion: VERSION,
            fetchImpl: fetchImpl ?? server.fetchImpl,
            publicKey: key,
            temporaryRoot,
          },
        ),
    };
  }

  it("installs this release on the host, then pins the backend it started", async () => {
    const host = linuxHost({ install: installed });
    const { root, run, temporaryRoot } = machine(host);

    const report = await run();

    expect(report).toMatchObject({
      kind: "dure.backend.install",
      hostId: HOST.id,
      release: { version: VERSION, package: DEB },
      cli: { buildId: BUILD_ID },
      profile: { id: "vm-1", expected: { generation: GENERATION } },
    });
    expect(report.readiness).toEqual({
      checked: true,
      missing: [
        {
          id: "terminal-launch-integration",
          label: "terminal-session launch integration",
          state: "unavailable",
          fixCommand: null,
          guidance: "Open the Dure app on this host once to publish it.",
        },
        {
          id: "claude-chat-runtime",
          label: "Claude chat runtime",
          state: "not_provisioned",
          fixCommand: "dure backend prepare",
          guidance: "… downloading it here failed (download_failed) …",
        },
      ],
    });
    expect(host.streamed).toEqual([data]);
    expect(host.calls[1]).toBe(`/bin/sh -c '${HOST_INSTALL_SCRIPT}'`);
    expect(loadBackendProfiles({ environment: { DURE_HOME: root } }).profiles.map((p) => p.id)).toEqual([
      "other",
      "vm-1",
    ]);
    expect(readdirSync(temporaryRoot)).toEqual([]);
  });

  it("names the step that failed with what the host printed, and pins nothing", async () => {
    const host = linuxHost({
      install: () => ({
        kind: "nonzero",
        code: 1,
        stdout: Buffer.from(`${STEP} extract\n${STEP} install\n/lib/x86_64-linux-gnu/libc.so.6: version GLIBC_2.28 not found\n`),
      }),
    });
    const { root, run } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_failed");
    expect(error.message).toContain("install step: /lib/x86_64-linux-gnu/libc.so.6: version GLIBC_2.28 not found");
    expect(readdirSync(root)).not.toContain("backend-ssh-references.json");
  });

  it("sends a Mac to the app and downloads nothing", async () => {
    const host = linuxHost({ uname: "Darwin\narm64\n", install: installed });
    const requests = [];
    const { run } = machine(host, { fetchImpl: async (url) => requests.push(url) });

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_unsupported");
    expect(error.message).toContain("install the Dure app there");
    expect(requests).toEqual([]);
  });

  it("reports a connection that ended during the install", () => {
    expect(() => hostInstallOutcome({ kind: "timeout", stdout: Buffer.from(`${STEP} extract\n`) })).toThrow(
      "the connection to that SSH host failed while installing",
    );
  });
});

describe("the host script under a real shell", () => {
  /** A gzip tarball laid out like the package, with stand-ins for the payload's
   * Node and for the `dure` command its install puts on the home's PATH. */
  function packageData(root) {
    const tree = join(root, "tree");
    const payload = join(tree, LINUX_DEB_DURE_CLI_PAYLOAD, "versions", BUILD_ID, "bin");
    mkdirSync(payload, { recursive: true });
    writeFileSync(
      join(payload, "node"),
      `#!/bin/sh
# Stands in for "node dure.mjs install --global": put dure on the home's PATH.
mkdir -p "$HOME/.local/bin"
cat > "$HOME/.local/bin/dure" <<'EOF'
#!/bin/sh
case "$1 $2" in
  "backend activate") echo '{"status":"ready","authority":{"generation":"${GENERATION}"}}' ;;
  "backend prepare") echo '{"dependencies":[{"id":"claude-chat-runtime","label":"Claude chat runtime","ok":true}]}' ;;
  "doctor --json") echo '{"dependencies":[{"id":"dure-skills","label":"Dure skills","ok":false,"fixCommand":"dure skills install --global"}]}'; exit 3 ;;
esac
EOF
chmod +x "$HOME/.local/bin/dure"
echo '{"schemaVersion":1,"buildId":"${BUILD_ID}"}'
`,
    );
    chmodSync(join(payload, "node"), 0o755);
    spawnSync("ln", ["-s", `versions/${BUILD_ID}`, join(tree, LINUX_DEB_DURE_CLI_PAYLOAD, "current")]);
    writeFileSync(join(tree, "usr", "unrelated"), "the desktop app");
    const archive = join(root, "data.tar.gz");
    expect(spawnSync("tar", ["-czf", archive, "-C", tree, "."]).status).toBe(0);
    return readFileSync(archive);
  }

  it("extracts the payload, installs, activates and checks it, then removes its staging", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = join(root, "home");
    mkdirSync(home);

    const result = spawnSync("/bin/sh", ["-c", HOST_INSTALL_SCRIPT], {
      input: packageData(root),
      env: { PATH: process.env.PATH, HOME: home },
    });

    expect(result.status, result.stderr.toString()).toBe(0);
    expect(hostInstallOutcome({ kind: "success", stdout: result.stdout })).toEqual({
      buildId: BUILD_ID,
      generation: GENERATION,
      readiness: {
        checked: true,
        missing: [
          {
            id: "dure-skills",
            label: "Dure skills",
            state: null,
            fixCommand: "dure skills install --global",
            guidance: null,
          },
        ],
      },
    });
    expect(readdirSync(join(home, ".cache"))).toEqual([]);
    expect(existsSync(join(home, ".local", "bin", "dure"))).toBe(true);
  });

  it("stops at the first failing step and still removes its staging", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = join(root, "home");
    mkdirSync(home);

    const result = spawnSync("/bin/sh", ["-c", HOST_INSTALL_SCRIPT], {
      input: Buffer.from("not a gzip archive"),
      env: { PATH: process.env.PATH, HOME: home },
    });

    expect(result.status).not.toBe(0);
    const error = (() => {
      try {
        hostInstallOutcome({ kind: "nonzero", code: result.status, stdout: result.stdout });
      } catch (caught) {
        return caught;
      }
    })();
    expect(error.code).toBe("backend_install_host_failed");
    expect(error.message).toContain("extract step");
    expect(readdirSync(join(home, ".cache"))).toEqual([]);
  });
});
