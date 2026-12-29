import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test, vi } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
	parseStageMacosRemoteToolsArgs,
	stageMacosRemoteTools,
} from "./stage-macos-remote-tools.mjs";

const target = "aarch64-apple-darwin";
const helperName = "dure-git-checkout-helper";
const identity = "Developer ID Application: Fixture (TEAM123456)";
const roots = [];

afterEach(() => {
	for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function fixture() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "macos-remote-tools-"));
	roots.push(root);
	return root;
}

const helperOutput = (root) =>
	path.join(root, "src-tauri/resources/remote-git-checkout-helper", target, helperName);

const hmuxOutput = (root) =>
	path.join(root, "src-tauri/resources/hmux-remote", target);

// Stands in for the compiler and the Hmux stage: what they would leave on disk
// is the input the code under test works from.
function builder(root, bytes = "built-helper") {
	return vi.fn((_command, args, options) => {
		if (args[0] === "scripts/stage-hmux-remote-resources.sh") {
			const bin = path.join(hmuxOutput(root), "bin");
			fs.mkdirSync(bin, { recursive: true });
			for (const name of ["hmux", "hmux-runtime"]) fs.writeFileSync(path.join(bin, name), name);
			return;
		}
		const targetRoot = options?.env?.CARGO_TARGET_DIR ?? path.join(root, "crates/dure-app/target");
		const release = path.join(targetRoot, "release");
		fs.mkdirSync(release, { recursive: true });
		fs.writeFileSync(path.join(release, helperName), bytes, { mode: 0o755 });
	});
}

function writePrebuiltHmuxTree(directory, {
	buildId = `0.3.96+fixture.dure.${target}.release`,
	targetTriple = target,
	binaryBuildId = buildId,
	extraFiles = {},
} = {}) {
	fs.mkdirSync(path.join(directory, "bin"), { recursive: true });
	for (const name of ["hmux", "hmux-runtime"]) {
		fs.writeFileSync(path.join(directory, "bin", name), `${name} ${binaryBuildId}`, { mode: 0o644 });
	}
	fs.writeFileSync(
		path.join(directory, "install.json"),
		`${JSON.stringify({ schemaVersion: 1, buildId, targetTriple, profile: "release" }, null, 2)}\n`,
		{ mode: 0o644 },
	);
	for (const [relative, contents] of Object.entries(extraFiles)) {
		const file = path.join(directory, relative);
		fs.mkdirSync(path.dirname(file), { recursive: true });
		fs.writeFileSync(file, contents, { mode: 0o644 });
	}
	return directory;
}

const stage = (root, overrides = {}) =>
	stageMacosRemoteTools({
		root,
		platform: "darwin",
		architecture: "arm64",
		environment: {},
		log: () => {},
		execute: builder(root),
		isSigned: () => false,
		sign: vi.fn(),
		...overrides,
	});

test.each([
	["linux", "x64"], ["linux", "arm64"], ["win32", "x64"], ["darwin", "x64"],
])("leaves the bundle untouched on %s %s", (platform, architecture) => {
	const root = fixture();
	const execute = vi.fn();
	expect(stage(root, { platform, architecture, execute })).toBe(false);
	expect(execute).not.toHaveBeenCalled();
	expect(fs.readdirSync(root)).toEqual([]);
});

test("stages only the macOS tree and builds the helper natively in the shared dure-app target", () => {
	const root = fixture();
	const execute = builder(root);
	expect(stage(root, {
		execute,
		profile: "release",
		environment: { PATH: "/bin", CARGO_BUILD_TARGET: "x86_64-unknown-linux-musl" },
	})).toBe(true);
	const [treeCall, helperCall] = execute.mock.calls;
	expect(treeCall[1]).toEqual(["scripts/stage-hmux-remote-resources.sh", "release"]);
	expect(treeCall[2].env.HMUX_REMOTE_TRIPLES).toBe(target);
	expect(helperCall[1]).toEqual(expect.arrayContaining([
		"cargo", "build", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
		"--release", "--package", "dure-session-runtime", "--bin", helperName,
	]));
	expect(helperCall[1]).not.toContain("--target");
	expect(helperCall[2].env.RUSTUP_TOOLCHAIN).toBe("1.97.1");
	expect(helperCall[2].env.CARGO_TARGET_DIR).toBe(path.join(root, "crates/dure-app/target"));
	expect(helperCall[2].env.CARGO_BUILD_TARGET).toBeUndefined();
	expect(fs.readFileSync(helperOutput(root), "utf8")).toBe("built-helper");
	expect(fs.statSync(helperOutput(root)).mode & 0o777).toBe(0o755);
	expect(fs.readdirSync(path.dirname(path.dirname(helperOutput(root))))).toEqual([target]);
});

test("stages and signs a prebuilt DURE_CHECKOUT_HELPER_BIN without invoking Cargo", () => {
	const root = fixture();
	const prebuilt = path.join(root, "prebuilt", helperName);
	fs.mkdirSync(path.dirname(prebuilt), { recursive: true });
	fs.writeFileSync(prebuilt, "prebuilt-helper-bytes", { mode: 0o755 });
	const execute = builder(root);
	const sign = vi.fn((files) => {
		for (const file of files) fs.appendFileSync(file, "\n# signed");
	});
	expect(stage(root, {
		execute,
		sign,
		profile: "release",
		environment: { DURE_CHECKOUT_HELPER_BIN: prebuilt, APPLE_SIGNING_IDENTITY: identity },
	})).toBe(true);
	expect(execute).toHaveBeenCalledTimes(1);
	expect(execute.mock.calls[0][1]).toEqual(["scripts/stage-hmux-remote-resources.sh", "release"]);
	expect(fs.readFileSync(helperOutput(root), "utf8")).toBe("prebuilt-helper-bytes\n# signed");
	expect(fs.readFileSync(prebuilt, "utf8")).toBe("prebuilt-helper-bytes");
	expect(sign.mock.calls.flatMap(([batch]) => batch).map((file) => path.basename(file)).sort()).toEqual([
		helperName, "hmux", "hmux-runtime",
	]);
});

test("reuses the checkout helper compiled by stage-dure-cli when --reuse-built-helper is set", () => {
	const root = fixture();
	const customTarget = path.join(root, "custom-target");
	const built = path.join(customTarget, "release", helperName);
	fs.mkdirSync(path.dirname(built), { recursive: true });
	fs.writeFileSync(built, "shared-target-helper", { mode: 0o755 });
	const execute = builder(root);
	expect(stage(root, {
		execute,
		profile: "release",
		reuseBuiltHelper: true,
		environment: { CARGO_TARGET_DIR: customTarget },
	})).toBe(true);
	expect(execute).toHaveBeenCalledTimes(1);
	expect(execute.mock.calls[0][1]).toEqual(["scripts/stage-hmux-remote-resources.sh", "release"]);
	expect(fs.readFileSync(helperOutput(root), "utf8")).toBe("shared-target-helper");

	// Explicit DURE_CHECKOUT_HELPER_BIN takes precedence over --reuse-built-helper.
	const explicit = path.join(root, "explicit-helper");
	fs.writeFileSync(explicit, "explicit-helper", { mode: 0o755 });
	expect(stage(root, {
		execute: builder(root),
		reuseBuiltHelper: true,
		environment: { CARGO_TARGET_DIR: customTarget, DURE_CHECKOUT_HELPER_BIN: explicit },
	})).toBe(true);
	expect(fs.readFileSync(helperOutput(root), "utf8")).toBe("explicit-helper");
});

test("fails closed before running Hmux when a prebuilt or reused checkout helper is missing or not executable", () => {
	const root = fixture();
	const execute = vi.fn();
	expect(() => stage(root, {
		execute,
		reuseBuiltHelper: true,
		environment: {},
	})).toThrow(`built ${helperName} must be an executable regular file`);
	expect(() => stage(root, {
		execute,
		environment: { DURE_CHECKOUT_HELPER_BIN: path.join(root, "missing") },
	})).toThrow("DURE_CHECKOUT_HELPER_BIN must be an executable regular file");
	if (process.platform !== "win32") {
		const nonExecutable = path.join(root, "not-exec");
		fs.writeFileSync(nonExecutable, "plain-text", { mode: 0o644 });
		expect(() => stage(root, {
			execute,
			environment: { DURE_CHECKOUT_HELPER_BIN: nonExecutable },
		})).toThrow("DURE_CHECKOUT_HELPER_BIN must be an executable regular file");
	}
	expect(execute).not.toHaveBeenCalled();
});

test("stages and signs a prebuilt DURE_MACOS_REMOTE_HMUX_DIR without calling stage-hmux-remote-resources.sh", () => {
	const root = fixture();
	const prebuiltTree = writePrebuiltHmuxTree(path.join(root, "prebuilt-hmux"));
	const prebuiltHelper = path.join(root, "prebuilt-helper");
	fs.writeFileSync(prebuiltHelper, "prebuilt-helper", { mode: 0o755 });
	const execute = vi.fn();
	const sign = vi.fn((files) => {
		for (const file of files) fs.appendFileSync(file, "\n# signed");
	});
	expect(stage(root, {
		execute,
		sign,
		environment: {
			DURE_MACOS_REMOTE_HMUX_DIR: prebuiltTree,
			DURE_CHECKOUT_HELPER_BIN: prebuiltHelper,
			APPLE_SIGNING_IDENTITY: identity,
		},
	})).toBe(true);
	expect(execute).not.toHaveBeenCalled();
	expect(fs.readFileSync(path.join(hmuxOutput(root), "bin/hmux"), "utf8")).toContain("# signed");
	expect(fs.readFileSync(path.join(hmuxOutput(root), "bin/hmux-runtime"), "utf8")).toContain("# signed");
	expect(fs.statSync(path.join(hmuxOutput(root), "bin/hmux")).mode & 0o777).toBe(0o755);
	expect(fs.statSync(path.join(hmuxOutput(root), "install.json")).mode & 0o777).toBe(0o644);
	// Source prebuilt files are never mutated by signing.
	expect(fs.readFileSync(path.join(prebuiltTree, "bin/hmux"), "utf8")).not.toContain("# signed");
	// A signing refusal keeps the previous tree and leaves no stage behind.
	expect(() => stage(root, {
		execute,
		environment: {
			DURE_MACOS_REMOTE_HMUX_DIR: prebuiltTree,
			DURE_CHECKOUT_HELPER_BIN: prebuiltHelper,
			APPLE_SIGNING_IDENTITY: identity,
		},
		sign: () => { throw new Error("tree signing refused"); },
	})).toThrow("tree signing refused");
	expect(fs.readdirSync(path.dirname(hmuxOutput(root)))).toEqual([target]);
});

test("rejects an invalid prebuilt DURE_MACOS_REMOTE_HMUX_DIR before staging", () => {
	const root = fixture();
	const helper = path.join(root, "helper");
	fs.writeFileSync(helper, "helper", { mode: 0o755 });
	const runWith = (dir) => stage(root, {
		execute: vi.fn(),
		environment: { DURE_MACOS_REMOTE_HMUX_DIR: dir, DURE_CHECKOUT_HELPER_BIN: helper },
	});
	expect(() => runWith(path.join(root, "missing"))).toThrow("DURE_MACOS_REMOTE_HMUX_DIR must be an existing directory");
	expect(() => runWith(writePrebuiltHmuxTree(path.join(root, "wrong-target"), { targetTriple: "x86_64-unknown-linux-musl" })))
		.toThrow("targets x86_64-unknown-linux-musl, expected aarch64-apple-darwin");
	expect(() => runWith(writePrebuiltHmuxTree(path.join(root, "wrong-id"), { binaryBuildId: "sidecar-id" })))
		.toThrow("was not built with its build id");
	expect(() => runWith(writePrebuiltHmuxTree(path.join(root, "carries-helper"), { extraFiles: { [`bin/${helperName}`]: "x" } })))
		.toThrow(`must not carry bin/${helperName}`);
	const linked = writePrebuiltHmuxTree(path.join(root, "linked"));
	fs.symlinkSync(helper, path.join(linked, "bin/link"));
	expect(() => runWith(linked)).toThrow("non-regular file");
	expect(fs.existsSync(hmuxOutput(root))).toBe(false);
});

test("parses CLI arguments and rejects unexpected or duplicate options", () => {
	expect(parseStageMacosRemoteToolsArgs([])).toEqual({ profile: "debug", reuseBuiltHelper: false });
	expect(parseStageMacosRemoteToolsArgs(["release"])).toEqual({ profile: "release", reuseBuiltHelper: false });
	expect(parseStageMacosRemoteToolsArgs(["release", "--reuse-built-helper"])).toEqual({
		profile: "release", reuseBuiltHelper: true,
	});
	expect(parseStageMacosRemoteToolsArgs(["--reuse-built-helper", "debug"])).toEqual({
		profile: "debug", reuseBuiltHelper: true,
	});
	for (const bad of [
		["unknown"], ["debug", "release"], ["--reuse-built-helper", "--reuse-built-helper"],
	]) {
		expect(() => parseStageMacosRemoteToolsArgs(bad)).toThrow("usage: stage-macos-remote-tools.mjs");
	}
});

test("does not sign without an identity, so local builds keep the linker signature", () => {
	const root = fixture();
	const sign = vi.fn();
	stage(root, { sign });
	expect(sign).not.toHaveBeenCalled();
});

test("seals all three executables for a signed build", () => {
	const root = fixture();
	const sign = vi.fn();
	stage(root, { sign, environment: { APPLE_SIGNING_IDENTITY: identity } });
	const files = sign.mock.calls.flatMap(([batch]) => batch).map((file) => path.basename(file));
	expect(files.sort()).toEqual(["dure-git-checkout-helper", "hmux", "hmux-runtime"]);
	for (const [, used] of sign.mock.calls) expect(used).toBe(identity);
});

test("a tree reused from an earlier signed stage keeps its bytes", () => {
	const root = fixture();
	const sign = vi.fn();
	stage(root, { sign, isSigned: () => true, environment: { APPLE_SIGNING_IDENTITY: identity } });
	const files = sign.mock.calls.flatMap(([batch]) => batch).map((file) => path.basename(file));
	expect(files).toEqual([helperName]);
});

test("a refused signature keeps the previous helper and leaves no stage behind", () => {
	const root = fixture();
	stage(root);
	const refused = stage.bind(null, root, {
		execute: builder(root, "new-helper"),
		isSigned: () => true,
		environment: { APPLE_SIGNING_IDENTITY: identity },
		sign: () => { throw new Error("fixture signing refused"); },
	});
	expect(refused).toThrow("fixture signing refused");
	expect(fs.readFileSync(helperOutput(root), "utf8")).toBe("built-helper");
	expect(fs.readdirSync(path.dirname(path.dirname(helperOutput(root))))).toEqual([target]);
});

// The real stage script, with only the build and packaging steps replaced.
function runRealStage(extra) {
	const root = fixture();
	const scripts = path.join(root, "scripts");
	const log = path.join(root, "build-calls.jsonl");
	fs.mkdirSync(scripts, { recursive: true });
	fs.copyFileSync("scripts/stage-hmux-remote-resources.sh", path.join(scripts, "stage-hmux-remote-resources.sh"));
	fs.writeFileSync(
		path.join(scripts, "build-hmux-product-runtime.sh"),
		`#!/bin/sh
node -e '
const fs = require("node:fs");
fs.appendFileSync(process.env.DURE_TEST_CALL_LOG, JSON.stringify({
  args: process.argv.slice(1),
  buildDir: process.env.CARGO_BUILD_BUILD_DIR ?? null,
  targetDir: process.env.CARGO_TARGET_DIR ?? null,
  buildTarget: process.env.CARGO_BUILD_TARGET ?? null,
  buildId: process.env.HMUX_BUILD_ID ?? null,
}) + "\\n");
' "$@"
`,
		{ mode: 0o755 },
	);
	fs.writeFileSync(path.join(scripts, "package-hmux-prebuilt.sh"), '#!/bin/sh\nmkdir -p "$2"\n', { mode: 0o755 });
	const environment = withoutLocalGitOverrides({
		...process.env,
		HMUX_BUILD_ID: "fixture",
		DURE_TEST_CALL_LOG: log,
		...extra,
	});
	if (!("HMUX_REMOTE_TRIPLES" in extra)) delete environment.HMUX_REMOTE_TRIPLES;
	if (!("CARGO_TARGET_DIR" in extra)) delete environment.CARGO_TARGET_DIR;
	if (!("CARGO_BUILD_BUILD_DIR" in extra)) delete environment.CARGO_BUILD_BUILD_DIR;
	if (!("CARGO_BUILD_TARGET" in extra)) delete environment.CARGO_BUILD_TARGET;
	const git = (...args) => execFileSync("git", args, { cwd: root, env: environment, stdio: "pipe" });
	git("init", "-q");
	git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "fixture");
	const result = spawnSync("sh", ["scripts/stage-hmux-remote-resources.sh", "release"], {
		cwd: root, env: environment, encoding: "utf8", timeout: 20_000,
	});
	expect(result.status, result.stderr).toBe(0);
	const calls = fs.existsSync(log)
		? fs.readFileSync(log, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
		: [];
	return {
		staged: fs.readdirSync(path.join(root, "src-tauri/resources/hmux-remote")).sort(),
		calls,
	};
}

test.skipIf(process.platform === "win32")("the Linux stage is unchanged unless a caller names its targets, and the native host target shares hmux/target intermediates", () => {
	const linux = runRealStage({});
	expect(linux.staged).toEqual(["aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"]);
	for (const call of linux.calls) {
		expect(call.args).toContain("--target");
		expect(call.buildDir).toBe("hmux/target/remote-agent-tools-build");
		expect(call.targetDir).toBe("hmux/target/remote-agent-tools/fixture");
	}
	const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)?.[1];
	expect(host).toBeTruthy();
	const native = runRealStage({ HMUX_REMOTE_TRIPLES: host, CARGO_BUILD_TARGET: "x86_64-unknown-linux-musl" });
	expect(native.staged).toEqual([host]);
	expect(native.calls).toEqual([
		expect.objectContaining({
			buildDir: "hmux/target",
			targetDir: `hmux/target/remote-agent-tools/fixture/${host}`,
			buildTarget: null,
			buildId: `fixture.${host}.release`,
		}),
	]);
	expect(native.calls[0].args).not.toContain("--target");
	expect(native.calls[0].args).toContain("--release");
});

test.skipIf(process.platform === "win32")("native stage-hmux-remote-resources refuses a binary missing its remote build id", () => {
	const root = fixture();
	const scripts = path.join(root, "scripts");
	fs.mkdirSync(scripts, { recursive: true });
	fs.copyFileSync("scripts/stage-hmux-remote-resources.sh", path.join(scripts, "stage-hmux-remote-resources.sh"));
	fs.writeFileSync(path.join(scripts, "build-hmux-product-runtime.sh"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
	fs.writeFileSync(
		path.join(scripts, "package-hmux-prebuilt.sh"),
		`#!/bin/sh
mkdir -p "$2/bin"
printf '{\\n  "buildId": "%s"\\n}\\n' "$HMUX_BUILD_ID" >"$2/install.json"
printf 'sidecar-build-id' >"$2/bin/hmux"
printf 'sidecar-build-id' >"$2/bin/hmux-runtime"
`,
		{ mode: 0o755 },
	);
	const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)?.[1];
	const environment = withoutLocalGitOverrides({
		...process.env,
		HMUX_BUILD_ID: "fixture",
		HMUX_REMOTE_TRIPLES: host,
	});
	const git = (...args) => execFileSync("git", args, { cwd: root, env: environment, stdio: "pipe" });
	git("init", "-q");
	git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "fixture");
	const result = spawnSync("sh", ["scripts/stage-hmux-remote-resources.sh", "release"], {
		cwd: root, env: environment, encoding: "utf8", timeout: 20_000,
	});
	expect(result.status).not.toBe(0);
	expect(result.stderr).toContain(`remote Hmux hmux was not built with its build id fixture.${host}.release`);
	expect(fs.readdirSync(path.join(root, "src-tauri/resources/hmux-remote"))).toEqual([]);
});
