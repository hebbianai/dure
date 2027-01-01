// How `dure` reaches a server from Windows (#1954): which ssh it starts, how a
// path reaches it, and what it says of a key that ssh passes over. The last
// tests need Windows' own files, access lists and ssh.
import { spawnSync } from "node:child_process";
import { existsSync, linkSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, describe, expect, it, vi } from "vitest";
import { closeToOthers, refusedKeyFile } from "../cli/lib/app-control-location.mjs";
import { keepAnswersComing } from "../cli/lib/backend-install.mjs";
import { profileSshProgram, sshOptionPath } from "../cli/lib/backend-ssh-options.mjs";
import { exchangeOverSshProfile } from "../cli/lib/backend-ssh-dial.mjs";
import { selectKnownHosts } from "../cli/lib/backend-ssh-material.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
import { buildSshCommandArgv } from "../cli/lib/backend-transport.mjs";
import { identityFileAuth, sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

describe("the ssh of a backend profile", () => {
  it("is Windows' own by its full path, and says when it is missing", async () => {
    const own = "D:\\Windows\\System32\\OpenSSH\\ssh.exe";
    const asked = { platform: "win32", systemRoot: "D:\\Windows" };
    expect(profileSshProgram({ ...asked, exists: (path) => path === own })).toBe(own);
    expect(profileSshProgram({ ...asked, exists: () => false })).toBeNull();
    expect(profileSshProgram({ platform: "linux", exists: () => false })).toBe("ssh");

    const pin = vi.fn();
    const sshExchange = vi.fn();
    await expect(
      exchangeOverSshProfile(sshBackendProfile({}), { pin }, () => [], Buffer.alloc(0), { sshCommand: null, sshExchange }),
    ).rejects.toMatchObject({
      code: "backend_transport_ssh_missing",
      message: expect.stringContaining("Settings > System > Optional features"),
    });
    expect(pin).not.toHaveBeenCalled();
    expect(sshExchange).not.toHaveBeenCalled();
  });

  it("gets a Windows path quoted, and never one it would expand", () => {
    expect(sshOptionPath("C:\\Users\\a b\\50% key", "win32")).toBe('"C:/Users/a b/50%% key"');
    expect(sshOptionPath("C:\\Users\\${HOME}\\key", "win32")).toBeNull();
    expect(sshOptionPath("/tmp/dure-ssh-material-x/identityFile", "linux")).toBe("/tmp/dure-ssh-material-x/identityFile");
  });
});

describe("a command that ends without reading its input", () => {
  it("is heard of at once from Windows, by empty lines until the answer is there", async () => {
    const input = new PassThrough();
    const stop = keepAnswersComing(input, { platform: "win32", everyMs: 1 });
    await vi.waitFor(() => expect(input.readableLength).toBeGreaterThan(2));
    stop();
    expect(input.read().toString()).toMatch(/^\n+$/);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(input.readableLength).toBe(0);

    const elsewhere = new PassThrough();
    const stopElsewhere = keepAnswersComing(elsewhere, { platform: "linux", everyMs: 1 });
    await new Promise((resolve) => setTimeout(resolve, 20));
    stopElsewhere();
    expect(elsewhere.readableLength).toBe(0);
  });
});

describe("an account's folder before a sign-in", () => {
  const ME = "S-1-5-21-1-2-3-1001";
  const OTHER = "S-1-5-21-1-2-3-1002";
  const lists = (owner, ...rules) => [`${ME} ${owner} False`, `${ME} Allow 2032127`, ...rules].join("\r\n");
  const said = (owner, ...rules) =>
    closeToOthers("C:\\accounts\\codex-work", { run: () => ({ status: 0, stdout: lists(owner, ...rules) }) });

  it("stays as it is where others may write or own it, and isn't judged where that can't be read", () => {
    expect(said(ME, "S-1-5-18 Allow 2032127", "S-1-5-32-544 Allow 2032127")).toBe("closed");
    expect(said(ME, `${OTHER} Allow 1245631`)).toBe("changeable");
    expect(said(OTHER)).toBe("changeable");
    expect(closeToOthers("C:\\gone", { run: () => ({ status: 1, stdout: "" }) })).toBe("unknown");
  });

  it("is closed where others could only read it", () => {
    const calls = [];
    const path = "C:\\accounts\\codex-work\\auth.json";
    const close = (works, options) => {
      let open = true;
      calls.length = 0;
      return closeToOthers(path, { systemRoot: "C:\\Windows", ...options, run: (program, args) => {
        calls.push(program.split("\\").at(-1), ...(program.endsWith("icacls.exe") ? [args] : []));
        if (program.endsWith("icacls.exe")) open = !works;
        return { status: 0, stdout: lists(ME, ...(open ? [`${OTHER} Allow 1179817`] : [])) };
      } });
    };
    expect(close(true, { file: true })).toBe("closed");
    expect(calls).toEqual(["powershell.exe", "icacls.exe", [path, "/inheritance:r", "/grant:r", `*${ME}:F`,
      "*S-1-5-18:F", "/remove:g", `*${OTHER}`], "powershell.exe"]);
    expect(close(false)).toBe("unknown");
    // Dure's own folder and the provider's stay readable.
    expect(close(true, { readable: true })).toBe("closed");
    expect(calls).toEqual(["powershell.exe"]);
  });
});

describe("a key file that Windows' ssh passes over", () => {
  const ME = "S-1-5-21-1-2-3-1001";
  const OTHER = "S-1-5-21-1-2-3-1002";
  const key = "C:\\Users\\me\\$HOME's keys\\Jay\u2019s id";
  const said = (owner, ...rules) =>
    refusedKeyFile(key, {
      systemRoot: "C:\\Windows",
      run: () => ({ status: 0, stdout: [`${ME} ${owner} False`, ...rules].join("\r\n") }),
    });

  it("is named with the command that closes it, whatever it lets others do", () => {
    const own = [`${ME} Allow 2032127`, "S-1-5-18 Allow 2032127", "S-1-5-32-544 Allow 2032127"];
    expect(said(ME, ...own)).toBeUndefined();
    expect(said("S-1-5-32-544", ...own, `${OTHER} Deny 1`)).toBeUndefined();
    // Reading, writing, and only its attributes.
    for (const rights of [131209, 278, 128]) {
      const { why, command } = said(ME, ...own, `${OTHER} Allow ${rights}`, "S-1-1-0 Allow 131209");
      expect(why).toContain(`can open the key file ${key} (${OTHER}, Everyone)`);
      expect(command).toBe(`icacls 'C:\\Users\\me\\$HOME''s keys\\Jay\u2019\u2019s id' /inheritance:r /grant:r '*${ME}:F' '*S-1-5-18:F' /remove:g '*${OTHER}' '*S-1-1-0'`);
    }
  });

  it("is named as another account's, and nothing is said where the list can't be read", () => {
    const { why, command } = said(OTHER, `${ME} Allow 2032127`);
    expect(why).toContain(`Another account on this computer owns the key file ${key}`);
    expect(command).toBeUndefined();
    expect(said("S-1-1-0", "S-1-1-0 Allow 2032127").why).toContain("a drive formatted with NTFS");
    expect(refusedKeyFile(key, { run: () => ({ status: 1, stdout: "" }) })).toBeUndefined();
  });
});

describe.runIf(process.platform === "win32")("on Windows", () => {
  const folders = [];
  afterEach(() => {
    for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true, maxRetries: 5 });
  });

  function saved({ knownHosts } = {}) {
    // In the profile, as a person's Dure home is; the runner's temporary folder may not be.
    const root = mkdtempSync(join(homedir(), "dure ssh 50% 키&("));
    folders.push(root);
    const home = join(root, ".dure");
    mkdirSync(join(home, "backend-ssh"), { recursive: true });
    const profile = sshBackendProfile({ id: "remote-a", auth: identityFileAuth("remote-a") });
    const paths = {
      known_hosts_file: knownHosts?.(root) ?? join(home, "backend-ssh", "remote-a.known_hosts"),
      identity_file: join(root, "the key"),
    };
    writeFileSync(paths.known_hosts_file, "server ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA\n");
    writeFileSync(paths.identity_file, "made up\n");
    writeFileSync(join(home, "backend-ssh-references.json"), JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [
        { reference: profile.trust.reference, kind: "known_hosts_file", path: paths.known_hosts_file },
        { reference: profile.auth.reference, kind: "identity_file", path: paths.identity_file },
      ],
    }));
    const environment = { DURE_HOME: home };
    return {
      environment, home, paths, profile, root,
      resolve: () => resolveBackendSshReferencesFromEnvironment(
        { auth: profile.auth, profileId: profile.id, trust: profile.trust }, environment),
    };
  }

  it("ssh reads both files under names with a space, a percent sign and Korean letters", () => {
    const { home, paths, profile, resolve } = saved();
    const material = resolve().pin();
    try {
      expect(dirname(dirname(material.knownHostsFile))).toBe(home);
      expect(readFileSync(material.knownHostsFile)).toEqual(readFileSync(paths.known_hosts_file));
      const [program, ...args] = buildSshCommandArgv(profile, material, "true", { sshCommand: profileSshProgram() });
      expect(program).toMatch(/\\System32\\OpenSSH\\ssh\.exe$/i);
      const shown = spawnSync(program, ["-G", ...args], { encoding: "utf8", windowsHide: true });
      expect(shown.status, shown.stderr).toBe(0);
      const value = (name) => shown.stdout.split(/\r?\n/).find((line) => line.startsWith(`${name} `))?.slice(name.length + 1);
      const plain = (path) => path.replaceAll("\\", "/");
      // -G prints the value before `%` is expanded, or after it, by version.
      const either = (path) => [plain(path), plain(path).replaceAll("%", "%%")];
      expect(either(material.knownHostsFile)).toContain(value("userknownhostsfile"));
      expect(either(paths.identity_file)).toContain(value("identityfile"));
    } finally {
      material.dispose();
    }
    expect(readdirSync(home).filter((name) => name.startsWith(".backend-ssh-material-"))).toEqual([]);
    expect(existsSync(paths.identity_file)).toBe(true);
  });

  it("the printed command closes a key file that everyone can read, and the key still works", () => {
    const root = mkdtempSync(join(homedir(), "dure ssh key "));
    folders.push(root);
    const key = join(root, "Jay\u2019s $HOME key's");
    const system = join(process.env.SystemRoot, "System32");
    const run = (program, ...args) => {
      const { status, stdout, stderr, error } = spawnSync(join(system, program), args, { encoding: "utf8", windowsHide: true });
      expect(status, `${program}: ${error ?? ""}${stdout}${stderr}`).toBe(0);
      return stdout;
    };
    run("OpenSSH\\ssh-keygen.exe", "-q", "-t", "ed25519", "-N", "", "-C", "", "-f", key);
    expect(refusedKeyFile(key)).toBeUndefined();
    run("icacls.exe", key, "/grant", "*S-1-1-0:R");
    const { why, command } = refusedKeyFile(key);
    expect(why).toContain(`${key} (Everyone)`);

    run("WindowsPowerShell\\v1.0\\powershell.exe", "-NoProfile", "-NonInteractive", "-Command", `${command}; exit $LASTEXITCODE`);
    expect(refusedKeyFile(key)).toBeUndefined();
    const [type, material] = run("OpenSSH\\ssh-keygen.exe", "-y", "-f", key).split(/\s+/);
    expect(readFileSync(`${key}.pub`, "utf8")).toContain(`${type} ${material}`);
  });

  it("a refused login names the key file and that command, also by themselves", async () => {
    const { paths, profile, resolve } = saved();
    const granted = spawnSync(join(process.env.SystemRoot, "System32", "icacls.exe"), [paths.identity_file, "/grant", "*S-1-1-0:R"]);
    expect(granted.status).toBe(0);
    const exchange = await exchangeOverSshProfile(profile, resolve(), () => [], Buffer.alloc(0), {
      sshExchange: async () => ({ kind: "nonzero", code: 255, loginDenied: true }),
    });
    expect(exchange.login).toEqual({ reason: "keyFileOpen", keyFile: paths.identity_file, command: expect.stringMatching(/^icacls /) });
    expect(exchange.explanation).toContain(`then try again: ${exchange.login.command}`);
  });

  it("host keys count only in the Dure home, and a key only as a plain file of its own", () => {
    const outside = saved({ knownHosts: (root) => join(root, "known_hosts") });
    const refused = { code: "backend_transport_trust_outside_home", message: expect.stringContaining(outside.paths.known_hosts_file) };
    expect(outside.resolve).toThrow(expect.objectContaining(refused));
    expect(() => selectKnownHosts(outside.paths.known_hosts_file, outside.environment)).toThrow(expect.objectContaining(refused));
    // A link out of the home, and one into it, which is followed only once.
    symlinkSync(outside.root, join(outside.home, "out"), "junction");
    expect(() => selectKnownHosts(join(outside.home, "out", "known_hosts"), outside.environment)).toThrow(expect.objectContaining({ code: refused.code }));
    writeFileSync(join(outside.home, "known_hosts"), "server ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA\n");
    symlinkSync(outside.home, join(outside.root, "in"), "junction");
    const selected = selectKnownHosts(join(outside.root, "in", "known_hosts"), outside.environment);
    expect(selected.path).toBe(join(realpathSync.native(outside.home), "known_hosts"));

    const linked = saved();
    linkSync(linked.paths.identity_file, join(linked.root, "second name"));
    expect(linked.resolve).toThrow(expect.objectContaining({ code: "backend_transport_reference_unavailable" }));
  });

  it("a key that changed after it was chosen isn't used", () => {
    const { paths, resolve } = saved();
    const references = resolve();
    writeFileSync(paths.identity_file, "another\n");
    expect(() => references.pin()).toThrow(expect.objectContaining({ code: "backend_transport_reference_unavailable" }));
  });
});
