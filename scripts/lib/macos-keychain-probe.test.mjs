import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import {
	ALLOWED,
	probeCases,
	probeProblem,
	proveKeychainGroup,
	REFUSED,
} from "./macos-keychain-probe.mjs";

const group = "TEAM123456.io.hebbian.ade";

describe("the probe's verdicts", () => {
	test("the release's group must be allowed, and the other two refused", () => {
		expect(probeCases(group).map(({ build, group: asked, expected }) => [build, asked, expected])).toEqual([
			["entitled", group, ALLOWED],
			["entitled", `${group}.not-held`, REFUSED],
			["adhoc", group, REFUSED],
		]);
	});

	test("an answer as expected is no problem", () => {
		const [own, other, adhoc] = probeCases(group);
		expect(probeProblem(own, { status: 0, stdout: "status=-25300\n" })).toBeNull();
		expect(probeProblem(other, { status: 0, stdout: "status=-34018\n" })).toBeNull();
		expect(probeProblem(adhoc, { status: 0, stdout: "status=-34018\n" })).toBeNull();
	});

	test("a refused group, a killed launch and a silent probe each say so", () => {
		const [own, , adhoc] = probeCases(group);
		expect(probeProblem(own, { status: 0, stdout: "status=-34018\n" })).toBe(
			"expected -25300 where the release's group is its own, got -34018",
		);
		expect(probeProblem(adhoc, { status: 0, stdout: "status=-25300\n" })).toContain(
			"got -25300",
		);
		expect(probeProblem(own, { status: null, signal: "SIGKILL", stdout: "" })).toContain(
			"the profile does not authorize its entitlements",
		);
		expect(probeProblem(own, { status: 1, stdout: "", stderr: "boom" })).toBe(
			"the probe gave no status (exit 1): boom",
		);
	});
});

describe.runIf(process.platform === "darwin")("the probe on this Mac", () => {
	let root;
	beforeEach(() => {
		root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-keychain-probe-"));
	});
	afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

	function entitlements(name, body) {
		const file = path.join(root, name);
		fs.writeFileSync(
			file,
			`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>${body}</dict></plist>`,
		);
		return file;
	}

	function prove(entitlementsPath) {
		const profilePath = path.join(root, "not-a-profile.provisionprofile");
		fs.writeFileSync(profilePath, "not a profile");
		return proveKeychainGroup({
			workDir: path.join(root, "work"),
			bundleIdentifier: "io.hebbian.ade",
			identity: "-",
			profilePath,
			entitlementsPath,
			group,
		});
	}

	// Neither run writes to a keychain: every lookup is refused or stopped.
	test("a bundle no profile vouches for is refused the group", () => {
		expect(prove(entitlements("none.plist", ""))).toEqual([
			"expected -25300 where the release's group is its own, got -34018",
		]);
	});

	test("a bundle claiming the restricted entitlement without a valid profile is stopped at launch", () => {
		const claimed = entitlements(
			"claimed.plist",
			`<key>keychain-access-groups</key><array><string>${group}</string></array>`,
		);
		const problems = prove(claimed);
		expect(problems).toHaveLength(2);
		for (const problem of problems) {
			expect(problem).toContain("the system stopped the entitled probe at launch");
		}
	});

});
