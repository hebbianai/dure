import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, test } from "vitest";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const smoke = path.join(repo, "scripts/qa/macos-package-smoke.sh");

// Fixture apps that end before they show a window, so no window takes focus.
describe.runIf(process.platform === "darwin")("a start that ends before its window", () => {
	let root;
	beforeEach(() => {
		root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-package-smoke-"));
	});
	afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

	function fixtureApp(source, entitlements) {
		const app = path.join(root, "Fixture.app");
		const resources = path.join(app, "Contents/Resources/resources/dure-cli/current");
		fs.mkdirSync(path.join(app, "Contents/MacOS"), { recursive: true });
		fs.mkdirSync(resources, { recursive: true });
		fs.writeFileSync(path.join(resources, "install.json"), JSON.stringify({ buildId: "0.0.0+fixture" }));
		fs.writeFileSync(
			path.join(app, "Contents/Info.plist"),
			`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.hebbian.ade</string>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundleShortVersionString</key><string>0.0.0</string>
</dict></plist>`,
		);
		const sourcePath = path.join(root, "fixture.c");
		fs.writeFileSync(sourcePath, source);
		const built = spawnSync("xcrun", ["clang", "-o", path.join(app, "Contents/MacOS/Fixture"), sourcePath]);
		expect(built.status).toBe(0);
		const signed = spawnSync("codesign", [
			"--force",
			"--sign",
			"-",
			"--options",
			"runtime",
			...(entitlements ? ["--entitlements", entitlements] : []),
			app,
		]);
		expect(signed.status).toBe(0);
		return app;
	}

	function start(app) {
		const temp = path.join(root, "tmp");
		fs.mkdirSync(temp);
		return spawnSync("sh", [smoke, app], {
			encoding: "utf8",
			env: { ...process.env, TMPDIR: temp, DURE_MACOS_SMOKE_SECONDS: "10", DURE_MACOS_SMOKE_EVIDENCE: "" },
			timeout: 120_000,
		});
	}

	test("an app the system stops at launch fails with the signal and the system's reason", () => {
		const app = fixtureApp("int main(void) { return 0; }\n", path.join(repo, "src-tauri/macos-release.entitlements"));
		const run = start(app);
		expect(run.status).toBe(1);
		expect(run.stderr).toContain(
			"the app exited before its window: killed by signal 9; the system refused its code signature: The file is adhoc signed but contains restricted entitlements (-424)",
		);
	}, 120_000);

	test("an app that quits fails with its exit status and last output", () => {
		const app = fixtureApp('#include <stdio.h>\nint main(void) { puts("fixture: giving up"); return 3; }\n');
		const run = start(app);
		expect(run.status).toBe(1);
		expect(run.stderr).toContain("the app exited before its window: exit status 3; its last output: fixture: giving up");
	}, 120_000);
});
