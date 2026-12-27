import { randomBytes } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { installClaudeRuntimeArtifact } from "../../provider-drivers/claude/claude-runtime-artifact.mjs";
import { ensureClaudeRuntimeArtifact } from "../../provider-drivers/claude/claude-runtime-provision.mjs";
import { spawnSync } from "../../provider-drivers/claude/program-launch.mjs";

export const windows = process.platform === "win32";
export const unixMode = windows && "Windows has no Unix file modes";
export const binary = windows ? "claude.exe" : "claude";

export function fixtureEndpoint(root, name) {
	return windows
		? "\\\\.\\pipe\\dure-" + randomBytes(16).toString("hex")
		: path.join(root, name);
}

// Windows does not run shebang scripts. Feed the same bytes to Node even
// when tar has unpacked the test script under a .exe name.
export function runNodeVersion(source, args, options) {
	return spawnSync(process.execPath, ["--input-type=module", "-", ...args], {
		...options, input: fs.readFileSync(source),
	});
}

export function installFixture(configuration) {
	return installClaudeRuntimeArtifact(configuration, { runVersion: windows ? runNodeVersion : undefined });
}

export function provisionFixture(configuration, dependencies) {
	return ensureClaudeRuntimeArtifact(configuration, {
		...dependencies, runVersion: windows ? runNodeVersion : undefined,
	});
}
