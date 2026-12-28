import { execFileSync } from "node:child_process";
import { readPinnedDevNodeRuntime } from "./dev-node-tool.mjs";

// The C and C++ runtime every Linux desktop with WebKitGTK has.
const LINUX_SYSTEM_LIBRARY =
  /^(?:lib(?:c|m|dl|pthread|rt)\.so\.\d+|ld-linux-(?:x86-64|aarch64)\.so\.\d+|libstdc\+\+\.so\.6|libgcc_s\.so\.1)$/;
const MACOS_SYSTEM_LIBRARY = /^\/(?:usr\/lib|System\/Library)\//;

function linkageProblem(execPath, platform, run) {
  // Node for Windows comes in one build, which links only what Windows has.
  if (platform === "win32") return null;
  if (platform === "darwin") {
    const foreign = run("/usr/bin/otool", ["-L", execPath], { encoding: "utf8" })
      .split("\n")
      .slice(1)
      .map((line) => line.trim())
      .find((line) => line && !MACOS_SYSTEM_LIBRARY.test(line));
    return foreign
      ? `it links ${foreign.split(" ")[0]}, not only macOS system libraries`
      : null;
  }
  const dynamic = run("readelf", ["--dynamic", "--wide", execPath], {
    encoding: "utf8",
    env: { ...process.env, LC_ALL: "C" },
  });
  if (/\((?:RPATH|RUNPATH)\)/.test(dynamic)) {
    return "it carries a library search path of its own";
  }
  for (const [, library] of dynamic.matchAll(/\(NEEDED\)\s+Shared library: \[([^\]]+)\]/g)) {
    if (!LINUX_SYSTEM_LIBRARY.test(library)) {
      return `it links ${library}, not only the C and C++ runtime`;
    }
  }
  return null;
}

/**
 * Why the Node running this script can't be the one a Dure package carries, or
 * null. The package runs its CLI on the person's computer with this very
 * executable, so it must be the version .node-version pins and link only what
 * every such computer has. The official binaries from nodejs.org do; a
 * package manager's build of the same version usually links its own libraries.
 */
export function packagedNodeProblem(
  root,
  {
    execPath = process.execPath,
    version = process.versions.node,
    platform = process.platform,
    run = execFileSync,
  } = {},
) {
  const pinned = readPinnedDevNodeRuntime(root)?.version;
  if (!pinned) throw new Error("Dure packaging needs the Node version in .node-version");
  const problem =
    version !== pinned
      ? `it is Node ${version}`
      : linkageProblem(execPath, platform, run);
  return problem
    ? `Dure packages the Node that runs this build, and ${execPath} can't be packaged: ${problem}. ` +
        `Run the build with the official Node ${pinned} from https://nodejs.org/dist/v${pinned}/`
    : null;
}
