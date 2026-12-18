import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, expect, it } from "vitest";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
import {
  exchangeSshBackendRequest,
  performBackendProfileRequest,
} from "../cli/lib/backend-transport.mjs";
import {
  identityFileAuth,
  sshBackendProfile,
} from "./lib/dure-cli-ssh-fixture.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0))
    rmSync(root, { recursive: true, force: true });
});

function fixture({ mode = "success" } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-ssh-pinning-"));
  chmodSync(root, 0o700);
  roots.push(root);
  const profile = sshBackendProfile({
    id: "remote-a",
    auth: identityFileAuth("remote-a"),
    capabilities: ["sessions.list"],
  });
  const paths = {
    knownHostsFile: join(root, "known-hosts"),
    identityFile: join(root, "identity"),
  };
  for (const [name, path] of Object.entries(paths)) {
    writeFileSync(path, `fixture-only-${name}`, { mode: 0o600 });
  }
  writeFileSync(
    join(root, "backend-ssh-references.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [
        {
          reference: profile.trust.reference,
          kind: "known_hosts_file",
          path: paths.knownHostsFile,
        },
        {
          reference: profile.auth.reference,
          kind: "identity_file",
          path: paths.identityFile,
        },
      ],
    }),
    { mode: 0o600 },
  );
  const observed = join(root, "observed.json");
  const ssh = join(root, "ssh.cjs");
  writeFileSync(
    ssh,
    `#!${process.execPath}
const { readFileSync, writeFileSync } = require("node:fs");
const options = { knownHostsFile: "UserKnownHostsFile=", identityFile: "IdentityFile=" };
const material = Object.fromEntries(Object.entries(options).map(([name, prefix]) => {
  const path = process.argv.find(value => value.startsWith(prefix)).slice(prefix.length);
  return [name, { path, matched: readFileSync(path, "utf8") === "fixture-only-" + name }];
}));
writeFileSync(${JSON.stringify(observed)}, JSON.stringify(material));
const mode = ${JSON.stringify(mode)};
if (mode === "nonzero") process.exit(41);
if (mode === "output_limit") process.stdout.write("x".repeat(300 * 1024));
if (mode === "wait") {
  process.stdout.write("ready\\n");
  setInterval(() => {}, 1000);
}
const request = JSON.parse(readFileSync(0, "utf8"));
process.stdout.write(JSON.stringify({
  schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
  requestId: request.requestId,
  backend: { id: "remote-backend", generation: "remote-generation-1", protocol: { major: 1, minor: 0 }, capabilities: ["sessions.list"], observedAtMs: Date.now() },
  result: { matched: Object.values(material).every(value => value.matched) },
}));
`,
    { mode: 0o700 },
  );
  return { root, profile, paths, observed, ssh };
}

function request(setup, resolve, options = {}) {
  return performBackendProfileRequest(
    setup.profile,
    {
      body: {},
      operation: "sessions.list",
      requiredCapabilities: ["sessions.list"],
    },
    { sshCommand: setup.ssh, resolveSshReferences: resolve, ...options },
  );
}

it.each(["knownHostsFile", "identityFile"])(
  "rejects replaced selected %s before starting the SSH child",
  async (target) => {
    const setup = fixture();
    await expect(
      request(setup, (input) => {
        const selected = resolveBackendSshReferencesFromEnvironment(input, {
          DURE_HOME: setup.root,
        });
        const replacement = join(setup.root, "replacement");
        writeFileSync(replacement, "replacement-fixture-only", { mode: 0o600 });
        renameSync(replacement, setup.paths[target]);
        return selected;
      }),
    ).rejects.toMatchObject({
      code: "backend_transport_reference_unavailable",
    });
    expect(existsSync(setup.observed)).toBe(false);
  },
);

it("gives the SSH child its material and removes the folder after exit", async () => {
  const setup = fixture();
  const response = await request(setup, (input) =>
    resolveBackendSshReferencesFromEnvironment(input, {
      DURE_HOME: setup.root,
    }),
  );
  expect(response.result.matched).toBe(true);
  const observed = JSON.parse(readFileSync(setup.observed, "utf8"));
  for (const [name, value] of Object.entries(observed)) {
    expect(value.path).not.toBe(setup.paths[name]);
    expect(value.matched).toBe(true);
    expect(existsSync(value.path)).toBe(false);
    expect(existsSync(setup.paths[name])).toBe(true);
  }
});

it.each([
  ["nonzero", "backend_transport_ssh_failed"],
  ["output_limit", "backend_transport_output_limit"],
  ["wait", "backend_transport_aborted"],
])(
  "removes snapshots after the real SSH child ends with %s",
  async (mode, code) => {
    const setup = fixture({ mode });
    const abort = new AbortController();
    let child;
    let observedWhileRunning = false;
    await expect(
      request(
        setup,
        (input) =>
          resolveBackendSshReferencesFromEnvironment(input, {
            DURE_HOME: setup.root,
          }),
        {
          signal: abort.signal,
          sshExchange: (argv, input, options) =>
            exchangeSshBackendRequest(argv, input, {
              ...options,
              spawnProcess: (...args) => {
                child = spawn(...args);
                child.stdout.once("data", () => {
                  const material = JSON.parse(
                    readFileSync(setup.observed, "utf8"),
                  );
                  observedWhileRunning = Object.values(material).every(
                    (value) => existsSync(value.path),
                  );
                  if (mode === "wait") abort.abort();
                });
                return child;
              },
            }),
        },
      ),
    ).rejects.toMatchObject({ code });
    expect(child.exitCode !== null || child.signalCode !== null).toBe(true);
    if (mode !== "nonzero") expect(observedWhileRunning).toBe(true);
    const material = JSON.parse(readFileSync(setup.observed, "utf8"));
    expect(
      Object.values(material).every((value) => !existsSync(value.path)),
    ).toBe(true);
  },
  20_000,
);

it("disposes material when the SSH executable cannot spawn", async () => {
  const setup = fixture();
  let pinned;
  await expect(
    request(
      setup,
      (input) => {
        const selected = resolveBackendSshReferencesFromEnvironment(input, {
          DURE_HOME: setup.root,
        });
        return {
          pin: () => {
            pinned = selected.pin();
            return pinned;
          },
        };
      },
      { sshCommand: join(setup.root, "missing-command") },
    ),
  ).rejects.toMatchObject({
    code: "backend_transport_ssh_unavailable",
  });
  expect(existsSync(pinned.knownHostsFile)).toBe(false);
  expect(existsSync(pinned.identityFile)).toBe(false);
});

it("keeps each lease independent of the others and of its sources", () => {
  const setup = fixture();
  const selected = resolveBackendSshReferencesFromEnvironment(
    {
      auth: setup.profile.auth,
      trust: setup.profile.trust,
      profileId: setup.profile.id,
    },
    { DURE_HOME: setup.root },
  );
  const first = selected.pin();
  const second = selected.pin();
  try {
    for (const path of Object.values(setup.paths))
      writeFileSync(path, "replaced");
    expect(first.knownHostsFile).not.toBe(second.knownHostsFile);
    const key = realpathSync(setup.paths.identityFile);
    for (const pinned of [first, second]) {
      expect(readFileSync(pinned.knownHostsFile, "utf8")).toBe("fixture-only-knownHostsFile");
      expect(readlinkSync(pinned.identityFile)).toBe(key);
      expect(pinned.identityPath).toBe(key);
    }
    first.dispose();
    first.dispose();
    expect(existsSync(second.identityFile)).toBe(true);
    expect(readFileSync(key, "utf8")).toBe("replaced");
    expect(() => selected.pin()).toThrow(
      expect.objectContaining({
        code: "backend_transport_reference_unavailable",
      }),
    );
  } finally {
    first.dispose();
    second.dispose();
  }
});

it("the real SSH child reads the pinned host keys after their file is replaced", async () => {
  const setup = fixture();
  const result = await request(
    setup,
    (input) =>
      resolveBackendSshReferencesFromEnvironment(input, {
        DURE_HOME: setup.root,
      }),
    {
      sshExchange: (argv, input, options) => {
        writeFileSync(setup.paths.knownHostsFile, "replaced");
        return exchangeSshBackendRequest(argv, input, options);
      },
    },
  );
  expect(result.result.matched).toBe(true);
  const material = JSON.parse(readFileSync(setup.observed, "utf8"));
  expect(
    Object.values(material).every((value) => !existsSync(value.path)),
  ).toBe(true);
});

// A program that holds one connection's folder, says where it is and waits.
// `before` and `after` run before and after the folder is made, such as the
// handler of a command that cancels work of its own.
function holder(setup, { before = "", after = "", ending = "setInterval(() => {}, 1000);" } = {}) {
  const script = join(setup.root, "holder.mjs");
  const resolver = new URL("../cli/lib/backend-ssh-references.mjs", import.meta.url).href;
  writeFileSync(
    script,
    `import { resolveBackendSshReferencesFromEnvironment } from ${JSON.stringify(resolver)};
${before}
const pinned = resolveBackendSshReferencesFromEnvironment(
  ${JSON.stringify({ auth: setup.profile.auth, trust: setup.profile.trust, profileId: setup.profile.id })},
  { DURE_HOME: ${JSON.stringify(setup.root)} },
).pin();
${after}
process.stdout.write(pinned.identityFile + "\\n", () => { ${ending} });
`,
  );
  const child = spawn(process.execPath, [script], { stdio: ["ignore", "pipe", "inherit"] });
  const ended = new Promise((resolve) => {
    child.once("close", (code, signal) => resolve({ code, signal }));
  });
  const said = new Promise((resolve) => {
    let text = "";
    child.stdout.on("data", (chunk) => {
      text += chunk;
      if (text.includes("\n")) resolve(text.trim());
    });
  });
  return { child, ended, said };
}

it.each(["SIGHUP", "SIGINT", "SIGTERM"])("removes the folder when %s ends the command", async (signal) => {
  const { child, ended, said } = holder(fixture());
  const link = await said;
  expect(lstatSync(link).isSymbolicLink()).toBe(true);
  child.kill(signal);
  // Still ended by the signal, as a command without a folder is.
  expect(await ended).toEqual({ code: null, signal });
  expect(existsSync(dirname(link))).toBe(false);
});

it("removes the folder when the command exits at once", async () => {
  const { ended, said } = holder(fixture(), { ending: "process.exit(3);" });
  const link = await said;
  expect(await ended).toEqual({ code: 3, signal: null });
  expect(existsSync(dirname(link))).toBe(false);
});

// It has work of its own to end first, which takes a moment.
const ownEnd = (listen) => `process.${listen}("SIGINT", () => setTimeout(() => process.exit(7), 100));`;

it.each([
  ["before the folder is made", { before: ownEnd("once") }],
  ["after it", { after: ownEnd("once") }],
  ["for every signal", { before: ownEnd("on") }],
])("leaves a signal to a command that handles it, listening %s", async (_, options) => {
  const { child, ended, said } = holder(fixture(), options);
  const link = await said;
  child.kill("SIGINT");
  expect(await ended).toEqual({ code: 7, signal: null });
  expect(existsSync(dirname(link))).toBe(false);
});

it("ends by a second signal that the command no longer handles", async () => {
  const { child, ended, said } = holder(fixture(), {
    before: `process.once("SIGINT", () => process.stdout.write("cancelling\\n"));`,
  });
  const link = await said;
  const cancelling = new Promise((resolve) => child.stdout.once("data", resolve));
  child.kill("SIGINT");
  await cancelling;
  expect(existsSync(dirname(link))).toBe(true);
  child.kill("SIGINT");
  expect(await ended).toEqual({ code: null, signal: "SIGINT" });
  expect(existsSync(dirname(link))).toBe(false);
});

it("stops listening once no folder is held", () => {
  const setup = fixture();
  const selected = resolveBackendSshReferencesFromEnvironment(
    { auth: setup.profile.auth, trust: setup.profile.trust, profileId: setup.profile.id },
    { DURE_HOME: setup.root },
  );
  const listeners = () => ["exit", "SIGHUP", "SIGINT", "SIGTERM"].map((name) => process.listenerCount(name));
  const before = listeners();
  const first = selected.pin();
  const second = selected.pin();
  expect(listeners()).toEqual(before.map((count) => count + 1));
  first.dispose();
  expect(listeners()).toEqual(before.map((count) => count + 1));
  second.dispose();
  expect(listeners()).toEqual(before);
});
