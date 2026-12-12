import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, expect, test } from "vitest";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "check-macos-provisioning.mjs");
let root;
beforeEach(() => {
	root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-provisioning-cli-"));
});
afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

function check(args, env) {
	const call = fs.mkdtempSync(path.join(root, "call-"));
	const output = path.join(call, "output");
	const summary = path.join(call, "summary");
	const result = spawnSync(process.execPath, [script, ...args], {
		env: { PATH: process.env.PATH, RUNNER_TEMP: call, GITHUB_OUTPUT: output, GITHUB_STEP_SUMMARY: summary, ...env },
		encoding: "utf8",
	});
	const read = (file) => (fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "");
	return { status: result.status, stderr: result.stderr, output: read(output), summary: read(summary) };
}

test("before the tag only the switch and whether the profile exists are read", () => {
	for (const value of [undefined, "", "on", "off"]) {
		const switched = value === undefined ? {} : { DURE_RELEASE_ENTITLEMENTS: value };
		const result = check(["--switch-only"], { ...switched, PROFILE_CONFIGURED: "true" });
		expect(result.status, value).toBe(0);
		expect(result.output, value).toBe("");
	}
	// No profile: refused unless switched off, while the version is unused.
	for (const value of [undefined, "on"]) {
		const switched = value === undefined ? {} : { DURE_RELEASE_ENTITLEMENTS: value };
		for (const configured of [{}, { PROFILE_CONFIGURED: "false" }]) {
			const missing = check(["--switch-only"], { ...switched, ...configured });
			expect(missing.status, value).toBe(1);
			expect(missing.stderr).toContain("release_entitlement_profile_missing");
		}
	}
	expect(check(["--switch-only"], { DURE_RELEASE_ENTITLEMENTS: "off", PROFILE_CONFIGURED: "false" }).status).toBe(0);
	const typo = check(["--switch-only"], { DURE_RELEASE_ENTITLEMENTS: "Off", PROFILE_CONFIGURED: "true" });
	expect(typo.status).toBe(1);
	expect(typo.stderr).toContain("release_entitlement_switch_invalid");
	// The profile itself is not even looked at.
	expect(check(["--switch-only"], { APPLE_PROVISIONING_PROFILE: "not base64 at all" }).status).toBe(1);
	expect(
		check(["--switch-only"], { APPLE_PROVISIONING_PROFILE: "not base64 at all", PROFILE_CONFIGURED: "true" }).status,
	).toBe(0);
});

test("without the secret the release is refused, and switched off it is signed without the entitlement", () => {
	const before = check([], {});
	expect(before.status).toBe(1);
	expect(before.output).toBe("");
	expect(before.summary).toContain("release_entitlement_profile_missing");
	const off = check([], { APPLE_PROVISIONING_PROFILE: "c29tZXRoaW5n", DURE_RELEASE_ENTITLEMENTS: "off" });
	expect(off.status).toBe(0);
	expect(off.output).toBe("entitled=false\n");
	expect(off.summary).toContain("DURE_RELEASE_ENTITLEMENTS is off");
});

test("with the secret but no Developer ID identity nothing is entitled", () => {
	const result = check([], {
		APPLE_PROVISIONING_PROFILE: "c29tZXRoaW5n",
		APPLE_SIGNING_IDENTITY: "Apple Development: Fixture (TEAM123456)",
	});
	expect(result.status).toBe(1);
	expect(result.stderr).toContain("macos_distribution_developer_id_required");
	expect(result.output).not.toContain("entitled=true");
	expect(result.summary).toContain("macos_distribution_developer_id_required");
});

test("an unknown argument is refused", () => {
	expect(check(["build"], {}).status).toBe(1);
});
