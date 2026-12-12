import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import {
	ALLOWED,
	enforcementCases,
	KILLED,
	probeProblem,
	REFUSED,
	releaseCases,
	runProbeCases,
	systemIntegrityStatus,
} from "./macos-keychain-probe.mjs";

const group = "TEAM123456.io.hebbian.ade";
const answer = (stdout) => ({ status: 0, signal: null, stdout });
const killed = { status: null, signal: "SIGKILL", stdout: "" };

describe("the probe's verdicts", () => {
	test("an entitled release needs its group, two refusals and a stop at launch without the profile", () => {
		expect(releaseCases(group).map(({ build, group: asked, expected }) => [build, asked, expected])).toEqual([
			["entitled", group, ALLOWED],
			["entitled", `${group}.not-held`, REFUSED],
			["unprofiled", group, KILLED],
			["adhoc", group, REFUSED],
		]);
		expect(enforcementCases(group).map(({ build, expected }) => [build, expected])).toEqual([["adhocClaiming", KILLED]]);
	});

	test("answers as expected are no problem", () => {
		const [own, other, unprofiled, adhoc] = releaseCases(group);
		expect(probeProblem(own, answer("status=-25300\n"))).toBeNull();
		expect(probeProblem(other, answer("status=-34018\n"))).toBeNull();
		expect(probeProblem(unprofiled, killed)).toBeNull();
		expect(probeProblem(adhoc, answer("status=-34018\n"))).toBeNull();
	});

	test("a Mac that starts what it should stop is a problem, whatever the probe then gets", () => {
		const [claiming] = enforcementCases(group);
		expect(probeProblem(claiming, answer("status=-34018\n"))).toBe(
			"expected the system to stop it at launch where an ad-hoc build claiming the entitlements without a profile is stopped at launch, but it started and got -34018",
		);
		expect(probeProblem(claiming, { status: 0, signal: null, stdout: "" })).toMatch(/but it started$/);
	});

	test("a refused group, a killed entitled probe and a silent probe each say so", () => {
		const [own, , , adhoc] = releaseCases(group);
		expect(probeProblem(own, answer("status=-34018\n"))).toBe(
			"expected -25300 where the release's group is its own, got -34018",
		);
		expect(probeProblem(adhoc, answer("status=-25300\n"))).toContain("got -25300");
		expect(probeProblem(own, killed)).toContain("the profile does not authorize its entitlements");
		expect(probeProblem(own, { status: 1, signal: null, stdout: "", stderr: "boom" })).toBe(
			"the probe gave no status (exit 1): boom",
		);
	});
});

describe.runIf(process.platform === "darwin")("the probes on this Mac", () => {
	let root;
	beforeEach(() => {
		root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-keychain-probe-"));
	});
	afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

	function entitlements(body) {
		const file = path.join(root, "entitlements.plist");
		fs.writeFileSync(
			file,
			`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>${body}</dict></plist>`,
		);
		return file;
	}

	function probe(cases, entitlementsPath) {
		const profilePath = path.join(root, "not-a-profile.provisionprofile");
		fs.writeFileSync(profilePath, "not a profile");
		// Signed ad hoc throughout: no lookup can write to a keychain, since
		// every one is refused or stopped.
		return runProbeCases(cases, {
			workDir: path.join(root, "work"),
			bundleIdentifier: "io.hebbian.ade",
			identity: "-",
			profilePath,
			entitlementsPath,
		});
	}

	const claimed = `<key>keychain-access-groups</key><array><string>${group}</string></array>`;

	test("System Integrity Protection's status is read for the log", () => {
		expect(systemIntegrityStatus()).toMatch(/^System Integrity Protection status: (enabled|disabled)/);
	});

	test("this Mac stops a build claiming the entitlement without a profile", () => {
		expect(probe(enforcementCases(group), entitlements(claimed))).toEqual([]);
	});

	test("a release probe whose profile vouches for nothing is stopped, and the stop is reported", () => {
		const problems = probe(releaseCases(group), entitlements(claimed));
		expect(problems).toEqual([
			"the system stopped the entitled probe at launch: the profile does not authorize its entitlements for this signing identity",
			"the system stopped the entitled probe at launch: the profile does not authorize its entitlements for this signing identity",
		]);
	});

	test("entitlements that aren't restricted start, so they prove no enforcement", () => {
		expect(probe(enforcementCases(group), entitlements(""))).toEqual([
			"expected the system to stop it at launch where an ad-hoc build claiming the entitlements without a profile is stopped at launch, but it started and got -34018",
		]);
	});
});
