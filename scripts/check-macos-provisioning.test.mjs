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

test("before the tag only the switch is read, and a typo in it is refused", () => {
	for (const value of [undefined, "", "on", "off"]) {
		const result = check(["--switch-only"], value === undefined ? {} : { DURE_RELEASE_ENTITLEMENTS: value });
		expect(result.status, value).toBe(0);
		expect(result.output, value).toBe("");
	}
	const typo = check(["--switch-only"], { DURE_RELEASE_ENTITLEMENTS: "Off" });
	expect(typo.status).toBe(1);
	expect(typo.stderr).toContain("release_entitlement_switch_invalid");
	// The profile is not even looked at.
	expect(check(["--switch-only"], { APPLE_PROVISIONING_PROFILE: "not base64 at all" }).status).toBe(0);
});

test("without the secret, or switched off, the release is signed as before and says so", () => {
	const before = check([], {});
	expect(before.status).toBe(0);
	expect(before.output).toBe("entitled=false\n");
	expect(before.summary).toContain("APPLE_PROVISIONING_PROFILE is not set");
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

test.runIf(process.platform === "darwin")("a profile that can't be read is refused with what couldn't be read", () => {
	// Before the identity is looked up: nothing here touches a keychain.
	const result = check([], {
		APPLE_PROVISIONING_PROFILE: Buffer.from("not a provisioning profile").toString("base64"),
		APPLE_SIGNING_IDENTITY: "Developer ID Application: Fixture (TEAM123456)",
	});
	expect(result.status).toBe(1);
	expect(result.stderr).toMatch(
		/^macos_provisioning_profile_refused: .*\n- it is not a provisioning profile Apple signed: security cms could not read it: \S/m,
	);
	expect(result.output).not.toContain("entitled=true");
	expect(result.summary).toContain("security cms could not read it");
});
