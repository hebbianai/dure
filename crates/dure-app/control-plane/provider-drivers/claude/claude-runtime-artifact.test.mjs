import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { installFixture, runNodeVersion, windows } from "../../tests/fixtures/claude-host-test.mjs";
import {
	privateDirectory,
	privateFile,
	safeExecutable,
	setPrivateMode,
	spawnSync,
} from "./program-launch.mjs";
import {
	attestClaudeRuntimeArtifact,
	claudeRuntimeArtifactDescriptor,
	claudeRuntimeTarget,
	hasClaudeRuntimeArtifact,
	installClaudeRuntimeArtifact,
	resolveClaudeRuntimeArtifact,
} from "./claude-runtime-artifact.mjs";

const TARGET = claudeRuntimeTarget();

function fixture() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-runtime-test-"));
	setPrivateMode(root, 0o700);
	const runtimeRoot = path.join(root, "managed");
	return { root, runtimeRoot };
}

function fakeClaude(root, version, name = `claude-${version}`) {
	const executable = path.join(root, name);
	fs.writeFileSync(
		executable,
		`#!/usr/bin/env node\nif (process.argv[2] === "--version") process.stdout.write("${version} (Claude Code)\\n");\n`,
		{ flag: "wx", mode: 0o700 },
	);
	return executable;
}

function configuration(runtimeRoot, sourceExecutable, overrides = {}) {
	return {
		claudeCodeVersion: "2.1.234",
		runtimeRoot,
		sdkVersion: "0.3.234",
		sourceExecutable,
		target: TARGET,
		...overrides,
	};
}

test("the version probe can run a Node fixture from its isolated working folder", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const program = path.join(root, "fixture with spaces.mjs");
		fs.writeFileSync(program, 'console.log("2.1.234 (Claude Code)");', { mode: 0o700 });
		const artifact = await installClaudeRuntimeArtifact(configuration(runtimeRoot, program), {
			runVersion: runNodeVersion,
		});
		assert.equal(artifact.claudeCodeVersion, "2.1.234");
	} finally {
		fs.rmSync(root, { recursive: true });
	}
});

test("the installer runs the source executable itself for the version check", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const source = path.join(root, "Claude probe.exe");
		fs.copyFileSync(process.execPath, source);
		setPrivateMode(source, 0o700);
		const script = fakeClaude(root, "2.1.234", "version.mjs");
		const artifact = await installClaudeRuntimeArtifact(
			configuration(runtimeRoot, source, { moveSource: true }),
			// A copy of Node is a native executable. Give it the script that
			// understands the installer's --version argument.
			{ runVersion: (program, args, options) => spawnSync(program, [script, ...args], options) },
		);
		assert.equal(artifact.claudeCodeVersion, "2.1.234");
		assert.equal(fs.existsSync(source), false);
		const version = spawnSync(artifact.executablePath, ["--version"], { encoding: "utf8" });
		assert.equal(version.status, 0, version.stderr);
		assert.equal(version.stdout.trim(), process.version);
	} finally {
		fs.rmSync(root, { recursive: true, maxRetries: 5, retryDelay: 100 });
	}
});

test("a changed ctime between hashing and looking up the executable invalidates the digest", async (t) => {
	const { root, runtimeRoot } = fixture();
	try {
		const source = fs.realpathSync(fakeClaude(root, "2.1.234"));
		const lstat = fs.lstatSync;
		t.mock.method(fs, "lstatSync", (target, options) => {
			const stat = lstat(target, options);
			// A same-size rewrite can restore mtime but not ctime.
			if (target === source && options?.bigint) stat.ctimeNs += 1n;
			return stat;
		});
		await assert.rejects(installFixture(configuration(runtimeRoot, source)), /source_unsafe/u);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("Windows checks file kind, links and bounds independently of Unix permissions", () => {
	const file = {
		isFile: () => true, isDirectory: () => false, isSymbolicLink: () => false,
		mode: 0o666n, uid: 0n, size: 16n, nlink: 1n,
	};
	const folder = { ...file, isFile: () => false, isDirectory: () => true };
	const link = { isSymbolicLink: () => true };
	assert.ok(privateDirectory(folder, "win32"));
	assert.equal(privateDirectory({ ...folder, ...link }, "win32"), false);
	assert.equal(privateDirectory(file, "win32"), false);
	for (const check of [
		(stat) => privateFile(stat, { min: 1, max: 16 }, "win32"),
		(stat) => safeExecutable(stat, { managed: true, max: 16 }, "win32"),
	]) {
		assert.ok(check(file));
		for (const change of [folder, link, { nlink: 2n }, { size: 0n }, { size: 17n }]) {
			assert.equal(check({ ...file, ...change }), false);
		}
	}
});

test("both Windows targets install and resolve the exact claude.exe manifest entry", async () => {
	for (const architecture of ["x64", "arm64"]) {
		const target = claudeRuntimeTarget({ platform: "win32", architecture });
		assert.equal(target, `win32-${architecture}`);
		const { root, runtimeRoot } = fixture();
		try {
			const artifact = await installFixture(
				configuration(runtimeRoot, fakeClaude(root, "2.1.234"), { target }),
			);
			const { executablePath, manifestPath, executableIdentity } = claudeRuntimeArtifactDescriptor(artifact);
			assert.equal(path.basename(executablePath), "claude.exe");
			assert.equal(JSON.parse(fs.readFileSync(manifestPath)).executable, "claude.exe");
			const stat = fs.lstatSync(executablePath, { bigint: true });
			assert.equal(executableIdentity.device, stat.dev.toString());
			assert.equal(executableIdentity.inode, stat.ino.toString());
		} finally {
			fs.rmSync(root, { recursive: true });
		}
	}
	assert.throws(() => claudeRuntimeTarget({ platform: "win32", architecture: "ia32" }), /target_unsupported/u);
});

function installWindowsFixture(root, runtimeRoot) {
	return installClaudeRuntimeArtifact(
		configuration(runtimeRoot, fakeClaude(root, "2.1.234"), { target: "win32-x64" }),
		{ platform: "win32", runVersion: runNodeVersion },
	);
}

test("Windows retries a locked staging directory while the destination is absent", async (t) => {
	const { root, runtimeRoot } = fixture();
	try {
		const rename = fs.renameSync;
		const codes = ["EPERM", "EACCES", "EBUSY"];
		const attempts = t.mock.method(fs, "renameSync", (from, to) => {
			const code = codes.shift();
			if (code) throw Object.assign(new Error("scanner busy"), { code });
			rename(from, to);
		});
		const artifact = await installWindowsFixture(root, runtimeRoot);
		assert.equal(attempts.mock.callCount(), 4);
		assert.ok(fs.existsSync(artifact.executablePath));
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("Windows reuses a verified install that appears while waiting on a lock", async (t) => {
	const { root, runtimeRoot } = fixture();
	try {
		const attempts = t.mock.method(fs, "renameSync", (from, to) => {
			// Another installer publishes a complete tuple during the retry delay.
			// A copied folder doesn't keep its private mode on every system.
			if (!fs.existsSync(to)) {
				setImmediate(() => {
					fs.cpSync(from, to, { recursive: true });
					fs.chmodSync(to, 0o700);
				});
			}
			throw Object.assign(new Error("scanner busy"), { code: "EBUSY" });
		});
		const artifact = await installWindowsFixture(root, runtimeRoot);
		assert.equal(attempts.mock.callCount(), 1);
		assert.ok(fs.existsSync(artifact.executablePath));
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("Windows validates a competing install instead of retrying over it", async (t) => {
	const { root, runtimeRoot } = fixture();
	try {
		const attempts = t.mock.method(fs, "renameSync", (_from, to) => {
			fs.mkdirSync(to, { mode: 0o700 });
			fs.writeFileSync(path.join(to, "manifest.json"), "invalid", { mode: 0o600 });
			throw Object.assign(new Error("destination exists"), { code: "EPERM" });
		});
		await assert.rejects(installWindowsFixture(root, runtimeRoot), /manifest_invalid/u);
		assert.equal(attempts.mock.callCount(), 1);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("an exact user-installed CLI becomes an immutable managed tuple without selecting PATH", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const globalMismatch = fakeClaude(root, "2.1.221", "global-claude");
		const exactSource = fakeClaude(root, "2.1.234", "exact-claude");
		const artifact = await installFixture(
			configuration(runtimeRoot, exactSource),
		);
		const descriptor = claudeRuntimeArtifactDescriptor(artifact);

		assert.notEqual(descriptor.executablePath, globalMismatch);
		assert.notEqual(descriptor.executablePath, exactSource);
		assert.equal(descriptor.claudeCodeVersion, "2.1.234");
		assert.equal(descriptor.sdkVersion, "0.3.234");
		assert.equal(descriptor.target, TARGET);
		assert.match(descriptor.executableIdentity.sha256, /^sha256:[0-9a-f]{64}$/u);
		if (windows) {
			fs.accessSync(descriptor.executablePath, fs.constants.W_OK);
			fs.accessSync(descriptor.manifestPath, fs.constants.W_OK);
		} else {
			assert.equal(fs.lstatSync(descriptor.executablePath).mode & 0o777, 0o500);
			assert.equal(fs.lstatSync(descriptor.manifestPath).mode & 0o777, 0o600);
		}
		assert.equal(
			claudeRuntimeArtifactDescriptor(
				await resolveClaudeRuntimeArtifact({
					claudeCodeVersion: "2.1.234",
					runtimeRoot,
					sdkVersion: "0.3.234",
					target: TARGET,
				}),
			).executableIdentity.sha256,
			descriptor.executableIdentity.sha256,
		);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("install rejects a source whose observed Claude Code version does not match the SDK tuple", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		await assert.rejects(
			installFixture(
				configuration(runtimeRoot, fakeClaude(root, "2.1.221")),
			),
			/dure_claude_runtime_source_version_mismatch/u,
		);
		assert.equal(fs.existsSync(path.join(runtimeRoot, "sdk-0.3.234")), false);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("automatic installation rejects a source outside the SDK-pinned digest", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const source = fakeClaude(root, "2.1.234");
		const observed = `sha256:${createHash("sha256")
			.update(fs.readFileSync(source))
			.digest("hex")}`;
		await assert.rejects(
			installFixture(
				configuration(runtimeRoot, source, {
					sourceSha256: `sha256:${"0".repeat(64)}`,
				}),
			),
			/dure_claude_runtime_source_digest_mismatch/u,
		);
		assert.equal(fs.existsSync(path.join(runtimeRoot, "sdk-0.3.234")), false);

		const artifact = await installFixture(
			configuration(runtimeRoot, source, { sourceSha256: observed }),
		);
		assert.equal(
			claudeRuntimeArtifactDescriptor(artifact).executableIdentity.sha256,
			observed,
		);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("a missing exact tuple is a typed Chat-ineligible runtime result", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		fs.mkdirSync(runtimeRoot, { mode: 0o700 });
		await assert.rejects(
			resolveClaudeRuntimeArtifact({
				claudeCodeVersion: "2.1.234",
				runtimeRoot,
				sdkVersion: "0.3.234",
				target: TARGET,
			}),
			(error) =>
				error?.code === "DURE_CLAUDE_RUNTIME_CONTRACT" &&
				error.eligibility === "chat_ineligible" &&
				error.reason === "artifact_unavailable" &&
				error.message === "dure_claude_runtime_artifact_unavailable",
		);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("a symlink or replacement cannot inherit an admitted runtime capability", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const source = fakeClaude(root, "2.1.234");
		const artifact = await installFixture(configuration(runtimeRoot, source));
		const descriptor = claudeRuntimeArtifactDescriptor(artifact);
		const retained = `${descriptor.executablePath}.retained`;
		fs.renameSync(descriptor.executablePath, retained);
		if (windows) {
			const outside = path.join(root, "outside");
			fs.mkdirSync(outside);
			fs.symlinkSync(outside, descriptor.executablePath, "junction");
		} else {
			fs.symlinkSync(retained, descriptor.executablePath);
		}
		assert.throws(
			() => attestClaudeRuntimeArtifact(artifact),
			/dure_claude_runtime_executable_replaced/u,
		);
		await assert.rejects(
			resolveClaudeRuntimeArtifact({
				claudeCodeVersion: "2.1.234",
				runtimeRoot,
				sdkVersion: "0.3.234",
				target: TARGET,
			}),
			/dure_claude_runtime_executable_unsafe/u,
		);

		fs.unlinkSync(descriptor.executablePath);
		const replacement = fakeClaude(root, "2.1.234", "replacement");
		fs.copyFileSync(replacement, descriptor.executablePath);
		setPrivateMode(descriptor.executablePath, 0o500);
		assert.throws(
			() => attestClaudeRuntimeArtifact(artifact),
			/dure_claude_runtime_executable_replaced/u,
		);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("current and previous SDK/CLI tuples coexist without a mutable current symlink", async () => {
	const { root, runtimeRoot } = fixture();
	try {
		const previous = await installFixture(
			configuration(runtimeRoot, fakeClaude(root, "2.1.233"), {
				claudeCodeVersion: "2.1.233",
				sdkVersion: "0.3.233",
			}),
		);
		const current = await installFixture(
			configuration(runtimeRoot, fakeClaude(root, "2.1.234")),
		);
		const previousDescriptor = claudeRuntimeArtifactDescriptor(previous);
		const currentDescriptor = claudeRuntimeArtifactDescriptor(current);

		assert.notEqual(previousDescriptor.executablePath, currentDescriptor.executablePath);
		assert.equal(fs.existsSync(previousDescriptor.executablePath), true);
		assert.equal(fs.existsSync(currentDescriptor.executablePath), true);
		assert.equal(fs.existsSync(path.join(runtimeRoot, "current")), false);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("a runtime is there once one is installed, not while only its folders are", () => {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-has-runtime-"));
	try {
		assert.equal(hasClaudeRuntimeArtifact(path.join(root, "gone")), false);
		const installed = path.join(root, "sdk-0.3.100", "cli-2.1.100", TARGET);
		fs.mkdirSync(installed, { recursive: true });
		assert.equal(hasClaudeRuntimeArtifact(root), false);
		fs.writeFileSync(path.join(installed, "manifest.json"), "{}");
		assert.equal(hasClaudeRuntimeArtifact(root), true);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});
