import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, test, vi } from "vitest";
import { packagedNodeProblem } from "./packaged-node.mjs";

const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { force: true, recursive: true });
});

function checkout(pin = "24.15.0\n") {
  const root = mkdtempSync(join(tmpdir(), "dure-packaged-node-"));
  roots.push(root);
  if (pin !== null) writeFileSync(join(root, ".node-version"), pin);
  return root;
}

const OTOOL_HEADER = "/usr/local/bin/node:\n";
const SYSTEM_DYLIBS = [
  "\t/usr/lib/libc++.1.dylib (compatibility version 1.0.0, current version 1900.180.0)",
  "\t/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation (compatibility version 150.0.0)",
];
const SYSTEM_SHARED_LIBRARIES = [
  " 0x0000000000000001 (NEEDED)             Shared library: [libstdc++.so.6]",
  " 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]",
];
const OFFICIAL = "Run the build with the official Node 24.15.0 from https://nodejs.org/dist/v24.15.0/";

describe("packaged Node", () => {
  test("accepts the pinned official build on macOS and Linux", () => {
    const root = checkout();
    const otool = vi.fn(() => [OTOOL_HEADER, ...SYSTEM_DYLIBS].join("\n"));
    expect(packagedNodeProblem(root, { version: "24.15.0", platform: "darwin", run: otool })).toBeNull();
    expect(otool).toHaveBeenCalledWith("/usr/bin/otool", ["-L", process.execPath], { encoding: "utf8" });
    const readelf = vi.fn(() => SYSTEM_SHARED_LIBRARIES.join("\n"));
    expect(packagedNodeProblem(root, { version: "24.15.0", platform: "linux", run: readelf })).toBeNull();
  });

  test("names another version and where the official one is", () => {
    const run = vi.fn();
    expect(
      packagedNodeProblem(checkout(), { execPath: "/opt/node/bin/node", version: "24.16.0", run }),
    ).toBe(
      `Dure packages the Node that runs this build, and /opt/node/bin/node can't be packaged: it is Node 24.16.0. ${OFFICIAL}`,
    );
    expect(run).not.toHaveBeenCalled();
  });

  test("names the library a package manager's build links", () => {
    const root = checkout();
    const homebrew = () =>
      [OTOOL_HEADER, ...SYSTEM_DYLIBS, "\t/opt/homebrew/opt/icu4c@77/lib/libicui18n.77.dylib (compatibility version 77.0.0)"].join("\n");
    expect(
      packagedNodeProblem(root, { execPath: "/opt/homebrew/bin/node", version: "24.15.0", platform: "darwin", run: homebrew }),
    ).toBe(
      `Dure packages the Node that runs this build, and /opt/homebrew/bin/node can't be packaged: it links /opt/homebrew/opt/icu4c@77/lib/libicui18n.77.dylib, not only macOS system libraries. ${OFFICIAL}`,
    );
    const distribution = () => [...SYSTEM_SHARED_LIBRARIES, " 0x0000000000000001 (NEEDED)             Shared library: [libnode.so.127]"].join("\n");
    expect(packagedNodeProblem(root, { version: "24.15.0", platform: "linux", run: distribution })).toContain(
      "it links libnode.so.127, not only the C and C++ runtime.",
    );
    const searchPath = () => [...SYSTEM_SHARED_LIBRARIES, " 0x000000000000001d (RUNPATH)            Library runpath: [$ORIGIN/../lib]"].join("\n");
    expect(packagedNodeProblem(root, { version: "24.15.0", platform: "linux", run: searchPath })).toContain(
      "it carries a library search path of its own.",
    );
  });

  test("needs the pin", () => {
    expect(() => packagedNodeProblem(checkout(null), { version: "24.15.0", run: vi.fn() })).toThrow(
      "Dure packaging needs the Node version in .node-version",
    );
  });
});
