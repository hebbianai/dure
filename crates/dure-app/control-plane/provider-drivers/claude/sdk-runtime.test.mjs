import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import test from "node:test";

import { loadPinnedClaudeSdk, loadPinnedClaudeSdkRuntime } from "./sdk-runtime.mjs";

const SDK_PACKAGE = "@anthropic-ai/claude-agent-sdk";
const require = createRequire(import.meta.url);
const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const pinnedSdkVersion = readJson(new URL("./package.json", import.meta.url))
	.dependencies[SDK_PACKAGE];
const { claudeCodeVersion: pinnedClaudeCodeVersion } = readJson(
	path.join(path.dirname(require.resolve(SDK_PACKAGE)), "package.json"),
);

test("the pinned Agent SDK module is loaded once and exposes immutable host metadata", async () => {
	const first = await loadPinnedClaudeSdkRuntime();
	const second = await loadPinnedClaudeSdkRuntime();
	const metadata = await loadPinnedClaudeSdk();
	assert.equal(first, second);
	assert.equal(first.metadata, metadata);
	assert.equal(Object.isFrozen(first), true);
	assert.equal(Object.isFrozen(metadata), true);
	assert.equal(typeof first.getSessionMessages, "function");
	assert.equal(Object.isFrozen(first.runtimeSource), true);
	assert.equal(typeof first.query, "function");
	assert.equal(typeof first.startup, "function");
	assert.match(first.runtimeSource.binary, /^claude(?:\.exe)?$/u);
	assert.match(first.runtimeSource.executableSha256, /^sha256:[0-9a-f]{64}$/u);
	assert.equal(first.runtimeSource.executableSize > 0, true);
	assert.equal(first.runtimeSource.packageName, metadata.nativePackage);
	assert.match(
		first.runtimeSource.target,
		/^(?:darwin|win32)-(?:arm64|x64)$|^linux-(?:arm64|x64)-(?:gnu|musl)$/u,
	);
	assert.deepEqual(
		{
			claudeCodeVersion: metadata.claudeCodeVersion,
			nativePackagePresent: metadata.nativePackagePresent,
			queryExportPresent: metadata.queryExportPresent,
			sdkImported: metadata.sdkImported,
			sdkVersion: metadata.sdkVersion,
			startupExportPresent: metadata.startupExportPresent,
		},
		{
			claudeCodeVersion: pinnedClaudeCodeVersion,
			nativePackagePresent: false,
			queryExportPresent: true,
			sdkImported: true,
			sdkVersion: pinnedSdkVersion,
			startupExportPresent: true,
		},
	);
});

// The driver is staged into the app and the CLI with its node_modules.
test("the driver installs only packages that it loads", () => {
	const lockfile = fs.readFileSync(new URL("./pnpm-lock.yaml", import.meta.url), "utf8");
	const installed = [...new Set([...lockfile.split(/^packages:$/mu)[1].split(/^snapshots:$/mu)[0]
		.matchAll(/^ {2}'?((?:@[^/\s]+\/)?[^@\s]+)@[^\s]+:$/gmu)].map(([, name]) => name))];
	const loaded = JSON.parse(execFileSync(process.execPath, ["--input-type=module", "--eval", `
		import { registerHooks } from "node:module";
		const loaded = new Set();
		registerHooks({
			load(url, context, nextLoad) {
				const name = /.*\\/node_modules\\/((?:@[^/]+\\/)?[^/]+)\\//u.exec(url)?.[1];
				if (name) loaded.add(name);
				return nextLoad(url, context);
			},
		});
		const { loadPinnedClaudeSdkRuntime } = await import("./sdk-runtime.mjs");
		await loadPinnedClaudeSdkRuntime();
		console.log(JSON.stringify([...loaded]));
	`], { cwd: import.meta.dirname, encoding: "utf8" }));
	assert.deepEqual(installed.sort(), loaded.sort());
	assert.ok(loaded.includes(SDK_PACKAGE));
});
