import * as childProcess from "node:child_process";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  execFile,
  execFileSync,
  programCandidates,
  programPath,
  spawn,
  spawnSync,
} from "../cli/lib/program-launch.mjs";

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
    execFile: vi.fn(actual.execFile),
    execFileSync: vi.fn(actual.execFileSync),
    spawn: vi.fn(actual.spawn),
    spawnSync: vi.fn(actual.spawnSync),
  };
});
vi.mock("node:fs", async (importOriginal) => {
  const actual = await importOriginal();
  return { ...actual, statSync: vi.fn(actual.statSync) };
});

const WINDOWS = { platform: "win32" };

function files(...paths) {
  const present = new Set(paths.map((path) => path.toLowerCase()));
  return (path) => present.has(path.toLowerCase());
}

function windowsPath(name, env, ...present) {
  return programPath(name, { ...WINDOWS, env, isProgram: files(...present) });
}

function refusalOf(run) {
  try {
    run();
  } catch (error) {
    return error;
  }
  return null;
}

const scratches = [];
afterEach(() => {
  vi.unstubAllEnvs();
  for (const folder of scratches.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
});

/** A folder under the OS temp directory, removed after the test. */
function scratch() {
  const folder = fs.mkdtempSync(join(tmpdir(), "dure-program-launch-"));
  scratches.push(folder);
  return folder;
}

describe("program path on Windows", () => {
  it("runs a bare name by its full path from the first PATH folder that has it", () => {
    const env = { PATH: "C:\\Tools;C:\\Program Files\\Git\\cmd", PATHEXT: ".COM;.EXE" };
    expect(windowsPath("git", env, "C:\\Program Files\\Git\\cmd\\git.exe")).toBe(
      "C:\\Program Files\\Git\\cmd\\git.exe",
    );
    expect(
      windowsPath("git", env, "C:\\Tools\\git.exe", "C:\\Program Files\\Git\\cmd\\git.exe"),
    ).toBe("C:\\Tools\\git.exe");
  });

  it("never reads the current folder or a PATH entry relative to one", () => {
    const env = { PATH: ".;;bin;C:tools;\\tools;.\\x;C:\\Git", PATHEXT: ".EXE" };
    const asked = [];
    const isProgram = (path) => {
      asked.push(path);
      return true;
    };
    expect(programPath("git", { ...WINDOWS, env, isProgram })).toBe("C:\\Git\\git.exe");
    expect(asked).toEqual(["C:\\Git\\git.exe"]);
  });

  it("refuses a name no PATH folder has, as Node's ENOENT", () => {
    const refused = refusalOf(() => windowsPath("git", { PATH: ".;C:\\Tools" }, "git.exe"));
    expect(refused).toMatchObject({
      code: "ENOENT",
      message: "spawn git ENOENT",
      path: "git",
      syscall: "spawn git",
    });
    expect(typeof refused.errno).toBe("number");
  });

  it("honours PATHEXT order and takes only the types Node runs without a shell", () => {
    const env = { PATH: "C:\\Scripts;C:\\Tools", PATHEXT: ".COM;.EXE;.BAT;.CMD;.JS" };
    expect(windowsPath("gh", env, "C:\\Tools\\gh.exe", "C:\\Tools\\gh.com")).toBe(
      "C:\\Tools\\gh.com",
    );
    expect(windowsPath("gh", env, "C:\\Scripts\\gh.cmd", "C:\\Scripts\\gh.js", "C:\\Tools\\gh.exe")).toBe(
      "C:\\Tools\\gh.exe",
    );
    expect(refusalOf(() => windowsPath("code", env, "C:\\Scripts\\code.cmd"))).toMatchObject({
      code: "ENOENT",
    });
    expect(
      refusalOf(() => windowsPath("gh", { ...env, PATHEXT: ".EXE" }, "C:\\Tools\\gh.com")),
    ).toMatchObject({ code: "ENOENT" });
  });

  it("refuses a batch file, which only a shell runs", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".COM;.EXE;.BAT;.CMD" };
    for (const name of ["tool.cmd", "tool.BAT", "tool.cmd. ", "C:\\Tools\\tool.bat"]) {
      expect(refusalOf(() => windowsPath(name, env, `C:\\Tools\\${name}`))).toMatchObject({
        code: "EINVAL",
        path: name,
      });
    }
  });

  it("keeps a name that already ends in .com or .exe and extends any other", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    expect(windowsPath("whoami.EXE", env, "C:\\Tools\\whoami.exe", "C:\\Tools\\whoami.exe.exe")).toBe(
      "C:\\Tools\\whoami.EXE",
    );
    expect(windowsPath("node.v18", env, "C:\\Tools\\node.v18", "C:\\Tools\\node.v18.exe")).toBe(
      "C:\\Tools\\node.v18.exe",
    );
  });

  it("reads PATH and PATHEXT as Node passes them, from quoted, UNC and long-path folders", () => {
    const env = {
      Path: '"C:\\Program Files\\Tools";\\\\server\\share\\bin;\\\\?\\D:\\Long',
      PathExt: ".exe",
    };
    expect(windowsPath("ssh", env, "C:\\Program Files\\Tools\\ssh.exe")).toBe(
      "C:\\Program Files\\Tools\\ssh.exe",
    );
    expect(windowsPath("ssh", env, "\\\\server\\share\\bin\\ssh.exe")).toBe(
      "\\\\server\\share\\bin\\ssh.exe",
    );
    expect(windowsPath("ssh", env, "\\\\?\\D:\\Long\\ssh.exe")).toBe("\\\\?\\D:\\Long\\ssh.exe");
    // Of two spellings Node keeps the first in sorted order: "PATH" before "Path".
    const twice = { Path: "C:\\Old", PATH: "C:\\New", PATHEXT: ".EXE" };
    expect(windowsPath("ssh", twice, "C:\\Old\\ssh.exe", "C:\\New\\ssh.exe")).toBe(
      "C:\\New\\ssh.exe",
    );
  });

  it("falls back to this process's PATH when the program's environment has none", () => {
    vi.stubEnv("PATH", "C:\\Parent");
    vi.stubEnv("PATHEXT", ".EXE");
    expect(windowsPath("ssh", { HOME: "C:\\Users\\a" }, "C:\\Parent\\ssh.exe")).toBe(
      "C:\\Parent\\ssh.exe",
    );
  });

  it("passes an absolute path on and refuses any other path", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    for (const name of ["C:\\Git\\git.exe", "d:/git/git.exe", "\\\\server\\git.exe"]) {
      expect(windowsPath(name, env)).toBe(name);
    }
    for (const name of [".\\git", "bin/git", "C:git", "\\tools\\git.exe", "/usr/bin/ssh"]) {
      expect(refusalOf(() => windowsPath(name, env, `C:\\Tools\\git.exe`))).toMatchObject({
        code: "ENOENT",
        path: name,
      });
    }
  });
});

describe("program path on macOS and Linux", () => {
  const unix = process.platform !== "win32";

  /** The program path, and every path the lookup asked about. */
  function lookup(name, env, ...present) {
    const asked = [];
    const isProgram = (path) => {
      asked.push(path);
      return present.includes(path);
    };
    let path;
    try {
      path = programPath(name, { platform: "linux", env, isProgram });
    } catch (error) {
      path = error;
    }
    return { path, asked };
  }

  it("runs a bare name by its full path from the first absolute PATH folder that has it", () => {
    const env = { PATH: "/usr/local/bin:/usr/bin" };
    expect(lookup("git", env, "/usr/bin/git")).toEqual({
      path: "/usr/bin/git",
      asked: ["/usr/local/bin/git", "/usr/bin/git"],
    });
    expect(lookup("git", env, "/usr/local/bin/git", "/usr/bin/git").path).toBe("/usr/local/bin/git");
  });

  it("never reads an empty, current or relative PATH entry", () => {
    expect(lookup("git", { PATH: ":/usr/bin" }, "git", "/usr/bin/git")).toEqual({
      path: "/usr/bin/git",
      asked: ["/usr/bin/git"],
    });
    for (const path of ["a::b", ".", "bin", "", "./bin:bin/"]) {
      const { path: found, asked } = lookup("git", { PATH: path }, "git", "a/git", "b/git", "bin/git");
      expect(found).toMatchObject({ code: "ENOENT", path: "git" });
      expect(asked).toEqual([]);
    }
  });

  it("refuses a name no PATH folder has, and falls back to this process's PATH when the program's has none", () => {
    expect(lookup("dure-missing", { PATH: "/usr/bin" }).path).toMatchObject({
      code: "ENOENT",
      syscall: "spawn dure-missing",
      path: "dure-missing",
    });
    vi.stubEnv("PATH", "/opt/tools");
    expect(lookup("git", {}, "/opt/tools/git").path).toBe("/opt/tools/git");
  });

  it("passes a path on", () => {
    for (const name of ["./git", "bin/git", "/usr/bin/git", "tool.cmd/x"]) {
      expect(programPath(name, { platform: "darwin", env: { PATH: "" }, isProgram: () => false })).toBe(name);
    }
  });

  it.skipIf(!unix)("takes only a regular file this process may run", () => {
    const [first, second, third] = [scratch(), scratch(), scratch()];
    fs.writeFileSync(join(first, "tool"), "#!/bin/sh\n", { mode: 0o644 });
    fs.mkdirSync(join(second, "tool"));
    fs.writeFileSync(join(third, "tool"), "#!/bin/sh\n", { mode: 0o755 });
    expect(programPath("tool", { env: { PATH: [first, second, third].join(":") } })).toBe(join(third, "tool"));
  });

  it("lists the candidates in search order on each platform", () => {
    expect(programCandidates("git", { platform: "linux", env: { PATH: "/a::b:/c/" } })).toEqual([
      "/a/git",
      "/c/git",
    ]);
    expect(
      programCandidates("git", {
        platform: "win32",
        env: { PATH: "C:\\A;.;B;\"C:\\C\"", PATHEXT: ".EXE;.CMD;.COM" },
      }),
    ).toEqual(["C:\\A\\git.exe", "C:\\A\\git.com", "C:\\C\\git.exe", "C:\\C\\git.com"]);
  });
});

describe("starting a program", () => {
  const platform = Object.getOwnPropertyDescriptor(process, "platform");

  afterEach(() => {
    Object.defineProperty(process, "platform", platform);
    // Back to the real calls each mock wraps.
    vi.resetAllMocks();
  });

  /** Windows, where only `present` exists. */
  function onWindows(...present) {
    Object.defineProperty(process, "platform", { ...platform, value: "win32" });
    vi.mocked(fs.statSync).mockImplementation((path) => {
      if (present.includes(path)) return { isFile: () => true };
      throw Object.assign(new Error(`ENOENT: ${path}`), { code: "ENOENT" });
    });
  }

  it("starts a program by path as Node does", () => {
    const result = spawnSync(process.execPath, ["-e", "process.stdout.write('ran')"], {
      encoding: "utf8",
    });
    expect(result.stdout).toBe("ran");
    expect(execFileSync(process.execPath, ["-e", "process.stdout.write('ran')"]).toString()).toBe(
      "ran",
    );
  });

  it("hands Node the full path in every call form", () => {
    onWindows("C:\\Tools\\git.exe");
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    vi.mocked(childProcess.spawnSync).mockReturnValue({ status: 0 });
    vi.mocked(childProcess.spawn).mockReturnValue({ pid: 1 });
    vi.mocked(childProcess.execFile).mockReturnValue({ pid: 2 });
    vi.mocked(childProcess.execFileSync).mockReturnValue("ok");
    const done = () => {};
    spawnSync("git", ["--version"], { env });
    spawnSync("git", { env });
    spawn("git", null, { env });
    execFile("git", { env }, done);
    execFile("git", ["status"], { env }, done);
    execFileSync("git", ["--version"], { env });
    const started = (call) => vi.mocked(call).mock.calls.map(([file]) => file);
    expect(started(childProcess.spawnSync)).toEqual(["C:\\Tools\\git.exe", "C:\\Tools\\git.exe"]);
    expect(started(childProcess.spawn)).toEqual(["C:\\Tools\\git.exe"]);
    expect(started(childProcess.execFile)).toEqual(["C:\\Tools\\git.exe", "C:\\Tools\\git.exe"]);
    expect(started(childProcess.execFileSync)).toEqual(["C:\\Tools\\git.exe"]);
    expect(vi.mocked(childProcess.spawnSync).mock.calls[0].slice(1)).toEqual([
      ["--version"],
      { env },
    ]);
  });

  it("reads only the options' own environment, as Node does", () => {
    vi.stubEnv("PATH", "C:\\Tools");
    vi.stubEnv("PATHEXT", ".EXE");
    onWindows("C:\\Tools\\git.exe", "\\\\elsewhere\\share\\git.exe");
    vi.mocked(childProcess.spawnSync).mockReturnValue({ status: 0 });
    const inherited = Object.create({ env: { PATH: "\\\\elsewhere\\share" } });
    spawnSync("git", ["--version"], inherited);
    spawnSync("git", ["--version"], { env: "" });
    expect(vi.mocked(childProcess.spawnSync).mock.calls.map(([file]) => file)).toEqual([
      "C:\\Tools\\git.exe",
      "C:\\Tools\\git.exe",
    ]);
  });

  it.skipIf(process.platform === "win32")("runs a bare name by its full path on this computer", () => {
    const folder = scratch();
    fs.writeFileSync(join(folder, "dure-launch-probe"), "#!/bin/sh\nprintf ran\n", { mode: 0o755 });
    const result = spawnSync("dure-launch-probe", [], { encoding: "utf8", env: { PATH: `.:${folder}` } });
    expect(result.stdout).toBe("ran");
    expect(vi.mocked(childProcess.spawnSync).mock.calls[0][0]).toBe(join(folder, "dure-launch-probe"));
  });

  it("refuses a shell, which would search for the program itself", () => {
    expect(() => spawnSync("git", ["--version"], { shell: true })).toThrow(TypeError);
    expect(() => spawn("git", { shell: true })).toThrow(TypeError);
    expect(childProcess.spawnSync).not.toHaveBeenCalled();
    expect(childProcess.spawn).not.toHaveBeenCalled();
  });

  it("answers a program it cannot start the way each Node call does, starting nothing", async () => {
    onWindows();
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    const result = spawnSync("dure-missing", ["--version"], { env });
    expect(result).toMatchObject({ pid: 0, status: null, signal: null, output: null });
    expect(result.error).toMatchObject({
      code: "ENOENT",
      message: "spawnSync dure-missing ENOENT",
      spawnargs: ["--version"],
    });
    expect(spawnSync("tool.cmd", [], { env }).error).toMatchObject({ code: "EINVAL" });
    expect(() => execFileSync("dure-missing", [], { env })).toThrow(
      "spawnSync dure-missing ENOENT",
    );
    expect(() => spawn("dure-missing", [], { env })).toThrow("spawn dure-missing ENOENT");
    expect(() => execFile("tool.cmd", [], { env }, () => {})).toThrow("spawn tool.cmd EINVAL");
    const answered = await new Promise((resolve) => {
      execFile("dure-missing", [], { env }, (error) => resolve(error));
    });
    expect(answered).toMatchObject({ code: "ENOENT", message: "spawn dure-missing ENOENT" });
    for (const call of ["spawn", "spawnSync", "execFile", "execFileSync"]) {
      expect(childProcess[call]).not.toHaveBeenCalled();
    }
  });
});
