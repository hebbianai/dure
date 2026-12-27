import { EventEmitter } from "node:events";
import { existsSync, linkSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appHome, loadBackendProfiles, parseBackendProfiles, requireBackendProfileNoFollowFlag } from "../cli/lib/backend-profiles.mjs";
import { exchangeLocalBackendRequest } from "../cli/lib/backend-transport.mjs";
import { descriptorSocketPath, resolveLocalBackendExecutable, syncDirectory } from "../cli/lib/local-backend.mjs";
import { localBackendServiceEnvironment } from "../cli/lib/local-backend-environment.mjs";
import { profileForDescriptor } from "../cli/lib/local-backend-profile.mjs";
import { openStartReport, serviceStartLimitMs, startedProcess, untilServiceReady } from "../cli/lib/local-backend-service-wait.mjs";
import { hmuxCommand } from "../cli/lib/hmux-command.mjs";
import { ownerDirectory, regularProgram, retryOwnerWrite } from "../cli/lib/owner-file.mjs";
import { readOwnerFile } from "../cli/lib/owner-file-read.mjs";

const generation = "local-v1-0123456789abcdef0123456789abcdef";
const name = "\\\\.\\pipe\\dure-fb3b22a188559572d372d11b29717274";
const pipe = { kind: "windows_named_pipe", name };
const windows = "win32";
const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "dure-pipe-"));
  roots.push(root);
  const backend = join(root, "backend");
  mkdirSync(backend);
  return { root, key: join(backend, "local-names") };
}

describe("Windows local backend", () => {
  it("binds the pipe to all 32 raw bytes, the generation socket name and a zero", () => {
    const { root, key } = fixture();
    const address = (version = 5) => descriptorSocketPath(root, generation, version, windows);
    const invalid = expect.objectContaining({ code: "local_backend_descriptor_invalid" });
    expect(address).toThrow(invalid);
    for (const size of [0, 31, 33]) {
      writeFileSync(key, Buffer.alloc(size));
      expect(address).toThrow(invalid);
    }
    writeFileSync(key, Buffer.from(Array.from({ length: 32 }, (_, i) => i)));
    expect(address()).toBe(name);
    for (const version of [1, 2, 3, 4, 6]) expect(() => address(version)).toThrow(invalid);
    expect(profileForDescriptor({ socketPath: name, generation }, [], windows).transport.endpoint).toEqual(pipe);
    linkSync(key, join(root, "another"));
    expect(address).toThrow(invalid);
  });

  it("verifies the catalog pipe against this home and generation before connecting", () => {
    const { root, key } = fixture();
    const configPath = join(root, "backend-profiles.json");
    const profile = profileForDescriptor({ socketPath: name, generation }, [], windows);
    const source = JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles: [profile] });
    writeFileSync(configPath, source, { mode: 0o600 });
    const load = () => loadBackendProfiles({ configPath, platform: windows });
    writeFileSync(key, Buffer.from(Array.from({ length: 32 }, (_, i) => i)));
    expect(load().profiles[0].transport.endpoint).toEqual(pipe);
    writeFileSync(key, Buffer.alloc(32));
    expect(load).toThrow(expect.objectContaining({ code: "backend_profiles_endpoint_invalid" }));
    expect(() => parseBackendProfiles(source, { platform: "linux" }))
      .toThrow(expect.objectContaining({ code: "backend_profiles_endpoint_invalid" }));
  });

  it("reads again when a publisher drops its temporary name", () => {
    const { root, key } = fixture();
    const staged = join(root, "staged");
    writeFileSync(staged, "whole");
    linkSync(staged, key);
    vi.spyOn(Atomics, "wait").mockImplementationOnce(() => rmSync(staged));
    expect(readOwnerFile(key, 32, { platform: windows })).toBe("whole");
    expect(existsSync(staged)).toBe(false);
  });

  it("closes and removes a named report when the service answers before its launcher exits", async () => {
    const report = openStartReport(fixture().root, windows);
    expect(existsSync(report.path)).toBe(true);
    const child = new EventEmitter();
    const started = startedProcess(child, report);
    await untilServiceReady(started, async () => "ready", { platform: windows });
    expect(existsSync(report.path)).toBe(false);
    child.emit("exit", 0);
    expect(started.exitStatus()).toBe(0);
  });

  it("rejects junctions and permanent hard links even without O_NOFOLLOW", () => {
    const { root, key } = fixture();
    writeFileSync(key, "private", { mode: 0o600 });
    const alias = join(root, "alias");
    symlinkSync(join(root, "backend"), alias, "junction");
    expect(() => readOwnerFile(alias, 32, { platform: windows })).toThrow();
    linkSync(key, join(root, "another"));
    expect(() => readOwnerFile(key, 32, { platform: windows })).toThrow();
    expect(requireBackendProfileNoFollowFlag(undefined, windows)).toBe(0);
  });

  it("uses the profile, case-insensitive overrides and sibling programs", () => {
    expect(appHome({ HOME: "/shell" }, windows)).toBe(join(homedir(), ".dure"));
    const cli = "C:\\Program Files\\Dure\\dure.mjs";
    expect(hmuxCommand({}, windows, cli)).toBe("C:\\Program Files\\Dure\\hmux.exe");
    expect(hmuxCommand({ Dure_Hmux_Bin: "D:\\Tool.exe" }, windows, cli)).toBe("D:\\Tool.exe");
    expect(resolveLocalBackendExecutable(cli, {}, windows)).toBe("C:\\Program Files\\Dure\\dure-control-plane.exe");
    expect(resolveLocalBackendExecutable(cli, { Dure_Control_Plane_Bin: "D:\\Other.exe" }, windows)).toBe("D:\\Other.exe");
    for (const value of ["relative", "C:relative", "\\relative", "/relative"]) {
      expect(() => hmuxCommand({ DURE_HMUX_BIN: value }, windows, cli))
        .toThrow(expect.objectContaining({ code: "local_backend_hmux_executable_invalid" }));
      expect(() => resolveLocalBackendExecutable(cli, { DURE_CONTROL_PLANE_BIN: value }, windows))
        .toThrow(expect.objectContaining({ code: "local_backend_executable_invalid" }));
    }
    expect(localBackendServiceEnvironment({
      Path: "C:\\bin", dure_hmux_bin: "bad", Hmux_Discovery_Root: "bad", Dure_App_Is_Open: "1",
    }, windows)).toEqual({ Path: "C:\\bin" });
    expect(() => syncDirectory("missing", windows)).not.toThrow();
  });

  it("accepts Windows synthetic modes only for the right file type and link count", () => {
    const file = { mode: 0o666n, uid: 0n, nlink: 1n, isFile: () => true, isSymbolicLink: () => false };
    expect(regularProgram(file, windows)).toBe(true);
    expect(regularProgram(file, "linux")).toBe(false);
    expect(regularProgram({ ...file, nlink: 2n }, windows)).toBe(false);
    const folder = { ...file, isFile: () => false, isDirectory: () => true };
    expect(ownerDirectory(folder, windows)).toBe(true);
    expect(ownerDirectory({ ...folder, isSymbolicLink: () => true }, windows)).toBe(false);
  });

  it.each(["EPERM", "EACCES", "EBUSY"])("retries only Windows sharing failures (%s)", (code) => {
    const error = Object.assign(new Error("busy"), { code });
    const attempt = vi.fn().mockImplementationOnce(() => { throw error; }).mockReturnValue("done");
    expect(retryOwnerWrite(attempt, windows)).toBe("done");
    expect(attempt).toHaveBeenCalledTimes(2);
    expect(() => retryOwnerWrite(() => { throw error; }, "linux")).toThrow(error);
  });

  it("reserves the target generation for the full launcher window", () => {
    expect(serviceStartLimitMs(windows)).toBe(20_000);
    expect(serviceStartLimitMs("linux")).toBe(15_000);
  });

  it.each([[0, true], [1, false]])("waits for a relaunched service after exit %i", async (code, joins) => {
    let now = 0;
    const result = await untilServiceReady(
      { running: () => false, exitStatus: () => code },
      async () => now > 5_000 ? "ready" : null,
      { platform: windows, now: () => now, sleep: async (ms) => { now += ms; } },
    );
    expect(result).toBe(joins ? "ready" : null);
    if (!joins) expect(now).toBeLessThan(1_000);
  });

  it.each(["timeout", "failure"])("checks for %s during a Windows readiness probe", async (reason) => {
    let now = 0;
    const child = new EventEmitter();
    const service = await untilServiceReady(startedProcess(child), async () => {
      if (reason === "failure") child.emit("exit", 1);
      else now = 20_001;
      return "ready";
    }, { platform: windows, now: () => now, sleep: async (ms) => { now += ms; } });
    expect(service).toBeNull();
  });

  it.each(["EBUSY", "ENOENT", "after write", "timeout"])("bounds pipe retries without replay (%s)", async (failure) => {
    const write = vi.fn();
    const connect = vi.fn(() => {
      const socket = Object.assign(new EventEmitter(), { destroy() {}, write });
      queueMicrotask(() => {
        if (failure === "after write" || connect.mock.calls.length === 2 && failure === "EBUSY") socket.emit("connect");
        if (write.mock.calls.length && failure === "EBUSY") socket.emit("end");
        else socket.emit("error", { code: failure === "ENOENT" ? failure : "EBUSY" });
      });
      return socket;
    });
    const result = await exchangeLocalBackendRequest(pipe, Buffer.from("request"), {
      platform: windows, deadlineMs: failure === "timeout" ? 45 : 500, connect,
    });
    expect(result.kind).toBe(failure === "timeout" ? "timeout" : failure === "EBUSY" ? "success" : "unavailable");
    if (failure !== "timeout") expect(connect).toHaveBeenCalledTimes(failure === "EBUSY" ? 2 : 1);
    expect(write).toHaveBeenCalledTimes(["EBUSY", "after write"].includes(failure) ? 1 : 0);
  });

  it("does not connect to another address or to a pipe from Unix", async () => {
    const connect = vi.fn();
    for (const [platform, endpoint] of [["linux", pipe], [windows, { ...pipe, name: name + "0" }],
      [windows, { kind: "unix_socket", path: name }]]) {
      await exchangeLocalBackendRequest(endpoint, Buffer.alloc(0), { platform, connect, deadlineMs: 50 });
    }
    expect(connect).not.toHaveBeenCalled();
  });
});
