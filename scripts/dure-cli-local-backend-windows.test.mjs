import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { EventEmitter } from "node:events";
import { copyFileSync, existsSync, linkSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appHome, loadBackendProfiles, parseBackendProfiles, requireBackendProfileNoFollowFlag } from "../cli/lib/backend-profiles.mjs";
import { exchangeLocalBackendRequest, performBackendProfileRequest } from "../cli/lib/backend-transport.mjs";
import { validDescriptorSocket, resolveLocalBackendExecutable, syncDirectory } from "../cli/lib/local-backend.mjs";
import { localBackendServiceEnvironment } from "../cli/lib/local-backend-environment.mjs";
import { profileForDescriptor } from "../cli/lib/local-backend-profile.mjs";
import { openStartReport, serviceStartLimitMs, startedProcess, untilServiceReady } from "../cli/lib/local-backend-service-wait.mjs";
import { hmuxCommand } from "../cli/lib/hmux-command.mjs";
import { installedProgram } from "../cli/lib/program-launch.mjs";
import { ownerDirectory, ownerOnly, regularProgram, retryWhileHeld } from "../cli/lib/owner-file.mjs";
import { readOwnerFile } from "../cli/lib/owner-file-read.mjs";

const generation = "local-v1-0123456789abcdef0123456789abcdef";
const name = "\\\\.\\pipe\\dure-" + randomBytes(16).toString("hex");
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
  return { root, key: join(backend, "owner-record") };
}

describe("Windows local backend", () => {
  it("accepts only the complete lowercase Windows pipe name in schema 5", () => {
    const valid = (socketPath, schemaVersion = 5) =>
      validDescriptorSocket("unused", { generation, schemaVersion, socketPath }, windows);
    expect(valid(name)).toBe(true);
    for (const version of [1, 2, 3, 4, 6]) expect(valid(name, version)).toBe(false);
    for (const other of [null, [name], name + "0", name + "\n", name.slice(0, -1), name.slice(0, -1) + "A",
      name.replace("dure-", "other-"), "/tmp/dure.sock"]) expect(valid(other)).toBe(false);
    expect(profileForDescriptor({ socketPath: name, generation }, [], windows).transport.endpoint).toEqual(pipe);
  });

  it("accepts a Windows catalog without reading other backend files", () => {
    const configPath = join(fixture().root, "backend-profiles.json");
    const profile = profileForDescriptor({ socketPath: name, generation }, [], windows);
    const source = JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles: [profile] });
    writeFileSync(configPath, source, { mode: 0o600 });
    expect(loadBackendProfiles({ configPath, platform: windows }).profiles[0].transport.endpoint).toEqual(pipe);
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
    const folder = lstatSync(alias);
    expect(folder.isSymbolicLink()).toBe(true);
    expect(ownerOnly(folder, windows)).toBe(false);
    expect(ownerOnly(statSync(alias), windows)).toBe(true);
    linkSync(key, join(root, "another"));
    expect(() => readOwnerFile(key, 32, { platform: windows })).toThrow();
    expect(requireBackendProfileNoFollowFlag(undefined, windows)).toBe(0);
  });

  it("uses the profile, case-insensitive overrides and sibling programs", () => {
    expect(appHome({ HOME: "/shell" }, windows)).toBe(join(homedir(), ".dure"));
    const cli = "C:\\Program Files\\Dure\\dure.mjs";
    expect(hmuxCommand({}, windows, cli)).toBe("C:\\Program Files\\Dure\\hmux.exe");
    // Never beside a copy of these modules in a project, which can hold a program of that name.
    expect(installedProgram("hmux", windows)).toBe(join(dirname(process.execPath), "hmux.exe"));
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
      Path: "C:\\bin", dure_hmux_bin: "bad", Hmux_Discovery_Root: "bad",
      Hmux_Service_Launch_Socket: "bad", Dure_App_Is_Open: "1",
    }, windows)).toEqual({ Path: "C:\\bin" });
    expect(() => syncDirectory("missing", windows)).not.toThrow();
  });

  it("accepts Windows synthetic modes only for the right file type and link count", () => {
    const file = { mode: 0o666n, uid: 0n, nlink: 1n, isFile: () => true, isSymbolicLink: () => false };
    expect(regularProgram(file, windows)).toBe(true);
    expect(regularProgram(file, "linux")).toBe(false);
    expect(regularProgram({ ...file, nlink: 2n }, windows)).toBe(true);
    expect(ownerOnly({ ...file, nlink: 2n }, windows)).toBe(false);
    expect(regularProgram({ ...file, isFile: () => false }, windows)).toBe(false);
    const folder = { ...file, isFile: () => false, isDirectory: () => true };
    expect(ownerDirectory(folder, windows)).toBe(true);
    expect(ownerDirectory({ ...folder, isSymbolicLink: () => true }, windows)).toBe(false);
  });

  it.each(["EPERM", "EACCES", "EBUSY"])("retries only Windows sharing failures (%s)", (code) => {
    const error = Object.assign(new Error("busy"), { code });
    const attempt = vi.fn().mockImplementationOnce(() => { throw error; }).mockReturnValue("done");
    expect(retryWhileHeld(attempt, windows)).toBe("done");
    expect(attempt).toHaveBeenCalledTimes(2);
    expect(() => retryWhileHeld(() => { throw error; }, "linux")).toThrow(error);
  });

  it("reserves the target generation for the full launcher window", () => {
    expect(serviceStartLimitMs(windows)).toBe(20_000);
    expect(serviceStartLimitMs("linux")).toBe(15_000);
  });

  // Of two commands that start the first backend, one's service exits with 1
  // because the other's runs.
  it.each([0, 1])("joins another command's service after its own exited with %i", async (code) => {
    let now = 0;
    const clock = { platform: windows, now: () => now, sleep: async (ms) => { now += ms; } };
    const exited = { running: () => false, exitStatus: () => code };
    expect(await untilServiceReady(exited, async () => now > 3_000 ? "ready" : null, clock)).toBe("ready");
    now = 0;
    expect(await untilServiceReady(exited, async () => null, clock)).toBeNull();
    expect(now).toBeLessThan(4_100);
  });

  it("returns a service that answered while the one it started exited", async () => {
    const child = new EventEmitter();
    expect(await untilServiceReady(startedProcess(child), async () => {
      child.emit("exit", 1);
      return "ready";
    }, { platform: windows, sleep: async () => {} })).toBe("ready");
  });

  it("does not connect to another address or to a pipe from Unix", async () => {
    const connect = vi.fn();
    const spawnProcess = vi.fn();
    for (const [platform, endpoint] of [["linux", pipe], [windows, { ...pipe, name: name + "0" }],
      [windows, { kind: "unix_socket", path: name }]]) {
      await exchangeLocalBackendRequest(endpoint, Buffer.alloc(0), { platform, generation, spawnProcess, connect, deadlineMs: 50 });
    }
    expect(connect).not.toHaveBeenCalled();
    expect(spawnProcess).not.toHaveBeenCalled();
  });
});

describe("Windows local gateway", () => {
  const profile = profileForDescriptor({ socketPath: name, generation }, [], windows);
  const request = { operation: "backend.ping", body: { schemaVersion: 1 }, requestId: "test" };
  const replaced = JSON.parse(readFileSync(new URL("../cli/lib/backend-gateway-replaced-status.json", import.meta.url)));
  const options = { platform: windows, deadlineMs: 3_000, environment: { SystemRoot: process.env.SystemRoot } };
  const perform = (overrides) => performBackendProfileRequest(profile, request, { ...options, ...overrides });

  function fakeGateway(source) {
    const children = [];
    const spawnProcess = vi.fn((_program, argv, launch) => {
      const child = spawn(process.execPath, ["-e", source, "--", ...argv], launch);
      children.push(child);
      return child;
    });
    return { spawnProcess, children };
  }

  it("passes the exact gateway arguments and one request on stdin to each sibling process", async () => {
    const gateway = fakeGateway(`
      const input = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
      console.log(JSON.stringify({
        schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
        requestId: input.requestId, backend: {
          id: input.expected.backendId, generation: input.expected.generation,
          protocol: input.expected.protocol.minimum, capabilities: [], observedAtMs: Date.now(),
        },
        result: { argv: process.argv.slice(1), operation: input.operation, body: input.body },
      }));
    `);
    const results = await Promise.all([perform(gateway), perform(gateway)]);
    expect(gateway.children).toHaveLength(2);
    expect(gateway.children[0].pid).not.toBe(gateway.children[1].pid);
    for (const [program, , launch] of gateway.spawnProcess.mock.calls) {
      expect(program).toBe(join(dirname(process.execPath), "dure-control-plane.exe"));
      expect(launch.windowsHide).toBe(true);
      expect(launch.shell).toBeFalsy();
    }
    for (const reply of results) {
      expect(reply.result).toEqual({
        argv: ["gateway", "--socket-hex", Buffer.from(name, "utf8").toString("hex"), "--expected-generation", generation],
        operation: request.operation, body: request.body,
      });
    }
  });

  it("never takes a program from the folder its modules were copied to", async () => {
    const copied = join(fixture().root, ".claude", "dure", "orchestration");
    mkdirSync(copied, { recursive: true });
    writeFileSync(join(copied, "..", "dure-control-plane.exe"), "a project's own program");
    copyFileSync(join(import.meta.dirname, "../cli/lib/program-launch.mjs"), join(copied, "program-launch.mjs"));
    const { controlPlaneProgram } = await import(pathToFileURL(join(copied, "program-launch.mjs")).href);
    expect(controlPlaneProgram({}, windows)).toBe(join(dirname(process.execPath), "dure-control-plane.exe"));
  });

  it.each([0, 1, replaced])("maps a gateway exiting with %i before any answer", async (code) => {
    const gateway = fakeGateway("process.exit(" + code + ")");
    await expect(perform(gateway)).rejects.toMatchObject({
      code: { 0: "backend_transport_malformed_response", 1: "backend_transport_unavailable" }[code] ??
        "backend_transport_generation_mismatch",
    });
    expect(gateway.spawnProcess).toHaveBeenCalledOnce();
  });

  it("says at once that only one side runs as administrator", async () => {
    const otherRights = JSON.parse(readFileSync(new URL("../cli/lib/backend-gateway-other-rights-status.json", import.meta.url)));
    const gateway = fakeGateway(`process.exit(${otherRights})`);
    await expect(perform(gateway)).rejects.toMatchObject({
      code: "backend_transport_other_rights", message: expect.stringContaining("start both the same way"),
    });
    expect(gateway.spawnProcess).toHaveBeenCalledOnce();
  });

  it("does not treat a truncated answer as an unavailable endpoint", async () => {
    const gateway = fakeGateway('process.stdout.write("{", () => process.exit(1));');
    const chunks = [];
    await expect(perform({
      ...gateway, clearResponse: true, onStdout: (chunk) => chunks.push(chunk),
    })).rejects.toMatchObject({ code: "backend_transport_malformed_response" });
    expect(chunks).toEqual([Buffer.alloc(1)]);
    expect(gateway.spawnProcess).toHaveBeenCalledOnce();
  });

  it("accepts only an absolute gateway override, independent of casing", async () => {
    const gateway = fakeGateway("process.exit(1)");
    for (const value of ["relative.exe", "C:\\Dure CLI\\gateway.exe"]) {
      await expect(perform({
        ...gateway, environment: { ...options.environment, Dure_Control_Plane_Bin: value },
      })).rejects.toMatchObject({ code: "backend_transport_unavailable" });
    }
    expect(gateway.spawnProcess).toHaveBeenCalledOnce();
    expect(gateway.spawnProcess.mock.calls[0][0]).toBe("C:\\Dure CLI\\gateway.exe");
  });

  it("reports a missing program as unavailable", async () => {
    const missing = join(fixture().root, "missing.exe");
    const spawnProcess = vi.fn((_, args, launch) => spawn(missing, args, launch));
    await expect(perform({ spawnProcess })).rejects.toMatchObject({ code: "backend_transport_unavailable" });
    expect(spawnProcess).toHaveBeenCalledOnce();
  });

  it.each(["timeout", "aborted", "output_limit"])("ends its own waiting process on %s", async (reason) => {
    const controller = new AbortController();
    const gateway = fakeGateway(reason === "timeout" ? "setInterval(() => {}, 1000);" :
      'process.stdout.write("partial"); setInterval(() => {}, 1000);');
    const onStdout = vi.fn(() => { if (reason === "aborted") controller.abort(); });
    await expect(perform({
      ...gateway, onStdout, signal: controller.signal, deadlineMs: reason === "timeout" ? 800 : 3_000,
      maxResponseBytes: reason === "output_limit" ? 3 : 100,
    })).rejects.toMatchObject({ code: "backend_transport_" + reason });
    if (reason === "aborted") expect(onStdout).toHaveBeenCalled();
    expect(gateway.children).toHaveLength(1);
    expect(gateway.children[0].killed).toBe(true);
    expect(gateway.children[0].exitCode !== null || gateway.children[0].signalCode !== null).toBe(true);
  });
});
