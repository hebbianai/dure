import { afterEach, describe, expect, it } from "vitest";
import {
  execFile,
  execFileSync,
  programPath,
  spawn,
  spawnSync,
} from "../cli/lib/program-launch.mjs";

const WINDOWS = { platform: "win32" };

function files(...paths) {
  const present = new Set(paths.map((path) => path.toLowerCase()));
  return (path) => present.has(path.toLowerCase());
}

function windowsPath(name, env, ...present) {
  return programPath(name, { ...WINDOWS, env, isFile: files(...present) });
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
    const present = ["git.exe", ".\\git.exe", "bin\\git.exe", "C:tools\\git.exe", "\\tools\\git.exe"];
    const asked = [];
    const isFile = (path) => {
      asked.push(path);
      return present.includes(path) || path === "C:\\Git\\git.exe";
    };
    expect(programPath("git", { ...WINDOWS, env, isFile })).toBe("C:\\Git\\git.exe");
    expect(asked).toEqual(["C:\\Git\\git.exe"]);
  });

  it("refuses a name no PATH folder has, with Node's ENOENT shape", () => {
    const env = { PATH: ".;C:\\Tools", PATHEXT: ".EXE" };
    let refusal;
    try {
      windowsPath("git", env, "git.exe");
    } catch (error) {
      refusal = error;
    }
    expect(refusal).toMatchObject({
      code: "ENOENT",
      message: "spawn git ENOENT",
      path: "git",
      syscall: "spawn git",
    });
    expect(() => windowsPath("git", {}, "git.exe")).toThrow("spawn git ENOENT");
  });

  it("honours PATHEXT order inside a folder and its own extensions", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".COM;.EXE;.BAT;.CMD" };
    expect(windowsPath("gh", env, "C:\\Tools\\gh.exe", "C:\\Tools\\gh.com")).toBe(
      "C:\\Tools\\gh.com",
    );
    expect(() => windowsPath("gh", { ...env, PATHEXT: ".EXE" }, "C:\\Tools\\gh.com")).toThrow(
      "ENOENT",
    );
    expect(windowsPath("code", env, "C:\\Tools\\code.cmd")).toBe("C:\\Tools\\code.cmd");
    expect(windowsPath("gh", { PATH: "C:\\Tools" }, "C:\\Tools\\gh.exe")).toBe("C:\\Tools\\gh.exe");
  });

  it("keeps a name that already has a PATHEXT extension and extends any other", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    expect(windowsPath("whoami.EXE", env, "C:\\Tools\\whoami.exe", "C:\\Tools\\whoami.exe.exe")).toBe(
      "C:\\Tools\\whoami.EXE",
    );
    expect(windowsPath("node.v18", env, "C:\\Tools\\node.v18", "C:\\Tools\\node.v18.exe")).toBe(
      "C:\\Tools\\node.v18.exe",
    );
  });

  it("reads PATH and PATHEXT whatever their case, from quoted and UNC folders", () => {
    const env = { Path: '"C:\\Program Files\\Tools";\\\\server\\share\\bin', PathExt: ".exe" };
    expect(windowsPath("ssh", env, "C:\\Program Files\\Tools\\ssh.exe")).toBe(
      "C:\\Program Files\\Tools\\ssh.exe",
    );
    expect(windowsPath("ssh", env, "\\\\server\\share\\bin\\ssh.exe")).toBe(
      "\\\\server\\share\\bin\\ssh.exe",
    );
  });

  it("passes a path with a folder or drive unchanged", () => {
    const env = { PATH: "C:\\Tools", PATHEXT: ".EXE" };
    for (const name of ["C:\\Git\\git.exe", ".\\git", "bin/git", "C:git", "\\\\server\\git.exe"]) {
      expect(windowsPath(name, env)).toBe(name);
    }
  });
});

describe("program path elsewhere", () => {
  it("passes every name on, because the system's PATH search skips the current folder", () => {
    for (const platform of ["darwin", "linux"]) {
      expect(programPath("git", { platform, env: { PATH: "." }, isFile: () => true })).toBe("git");
    }
  });
});

describe("starting a program", () => {
  const platform = Object.getOwnPropertyDescriptor(process, "platform");
  afterEach(() => {
    Object.defineProperty(process, "platform", platform);
  });

  function onWindows() {
    Object.defineProperty(process, "platform", { ...platform, value: "win32" });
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

  it("refuses a shell, which would search for the program itself", () => {
    expect(() => spawnSync("git", ["--version"], { shell: true })).toThrow(TypeError);
    expect(() => spawn("git", { shell: true })).toThrow(TypeError);
  });

  it("answers a program Windows cannot find in PATH the way each Node call does", async () => {
    onWindows();
    const env = { PATH: ".", PATHEXT: ".EXE" };
    const result = spawnSync("dure-missing", ["--version"], { env });
    expect(result).toMatchObject({ pid: 0, status: null, signal: null, stdout: null });
    expect(result.error).toMatchObject({ code: "ENOENT", spawnargs: ["--version"] });
    expect(() => execFileSync("dure-missing", [], { env })).toThrow("spawn dure-missing ENOENT");
    expect(() => spawn("dure-missing", [], { env })).toThrow("spawn dure-missing ENOENT");
    const answered = await new Promise((resolve) => {
      expect(execFile("dure-missing", [], { env }, (error) => resolve(error))).toBeNull();
    });
    expect(answered).toMatchObject({ code: "ENOENT" });
  });
});
