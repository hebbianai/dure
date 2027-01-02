import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
	ALLOWED,
	checkTemporaryItem,
	hostedRunner,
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

describe("the hosted temporary item", () => {
	test("both hosting signals are required", () => {
		const hosted = { GITHUB_ACTIONS: "true", RUNNER_ENVIRONMENT: "github-hosted" };
		expect(hostedRunner(hosted)).toBe(true);
		expect(hostedRunner({ ...hosted, RUNNER_ENVIRONMENT: "self-hosted" })).toBe(false);
		expect(hostedRunner({ ...hosted, GITHUB_ACTIONS: undefined })).toBe(false);
		expect(hostedRunner({})).toBe(false);
	});

	test.each(["github-hosted", "self-hosted"])("the item check gates hosted releases (%s)", (runner) => {
		const workDir = fs.mkdtempSync(path.join(os.tmpdir(), "dure-probe-test-"));
		const reportItem = vi.fn();
		vi.stubEnv("GITHUB_ACTIONS", "true");
		vi.stubEnv("RUNNER_ENVIRONMENT", runner);
		const compiles = [];
		try {
			const problems = runProbeCases(releaseCases(group), {
				workDir, bundleIdentifier: "test", profilePath: import.meta.filename, reportItem,
				spawn(command, args, options) {
					if (command === "xcrun") {
						const output = args.indexOf("-o") + 1;
						const source = args[output + 1];
						compiles.push([path.extname(source), options.timeout]);
						if (source.endsWith(".m")) return { status: 1, stderr: "did not compile" };
						fs.writeFileSync(args[output], "");
					} else if (command !== "codesign") {
						const build = path.relative(workDir, command).split(path.sep)[0];
						if (build === "unprofiled") return killed;
						if (build === "entitled" && args[0] === group) return answer("status=-25300");
						return answer("status=-34018");
					}
					return answer("");
				},
			});
			if (runner === "github-hosted") {
				expect(problems).toEqual(["the temporary team keychain item check failed"]);
				expect(compiles).toEqual([[".c", undefined], [".m", 30_000]]);
				expect(reportItem).toHaveBeenCalledWith(expect.objectContaining({ passed: false }));
			} else {
				expect(problems).toEqual([]);
				expect(compiles).toEqual([[".c", undefined]]);
				expect(reportItem).not.toHaveBeenCalled();
			}
		} finally {
			vi.unstubAllEnvs();
			fs.rmSync(workDir, { recursive: true, force: true });
		}
	});

	const builds = { entitled: "owner", adhoc: "adhoc", unentitled: "signed" };
	function fixture(wrong = {}) {
		const calls = [];
		const names = new Set();
		const values = new Set();
		let present = false;
		const report = checkTemporaryItem(group, builds, (program, args, options) => {
			if (program === "/usr/bin/security") {
				expect(args).toEqual([
					"find-generic-password", "-s", "io.hebbian.ade.keychain-access-probe", "-a", expect.any(String),
					path.join(os.homedir(), "Library/Keychains/login.keychain-db"),
				]);
				names.add(args[4]);
				return { status: wrong.login ?? 44 };
			}
			const [asked, action, account] = args;
			expect(asked).toBe(group);
			expect(options.input.length).toBe(32);
			names.add(account);
			values.add(options.input.toString("hex"));
			calls.push([program, action]);
			if (program !== "owner") return answer(wrong.other ?? "status=-34018");
			if (action === "add") {
				if (wrong.add) return answer(wrong.add);
				present = true;
			}
			if (action === "delete") present = false;
			if (action === "read") return answer(present ? wrong.read ?? "same\nstatus=0\n" : "status=-25300");
			return answer("status=0");
		});
		expect(names.size).toBe(1);
		expect(values.size).toBe(1);
		const [name] = names;
		const [value] = values;
		expect(report.lines.join(" ")).not.toContain(value);
		return { report, calls, name, value };
	}

	test("one fresh item survives both other programs and is gone after cleanup", () => {
		const { report, calls, name, value } = fixture();
		expect(report.passed).toBe(true);
		expect(calls).toEqual([
			["owner", "add"], ["owner", "read"],
			["adhoc", "read"], ["adhoc", "delete"], ["adhoc", "add"],
			["signed", "read"], ["signed", "delete"], ["signed", "add"],
			["owner", "read"], ["owner", "delete"], ["owner", "read"],
		]);
		const second = fixture();
		expect(second.name).not.toBe(name);
		expect(second.value).not.toBe(value);
	});

	test.each([{ login: 0 }, { read: "different\nstatus=0" }, { read: "status=0" }, { other: "status=-25300" }, { other: "untrusted output" }])(
		"reports unexpected results and still cleans up (%j)", (wrong) => {
			const { report, calls } = fixture(wrong);
			expect(report.passed).toBe(false);
			expect(report.lines.join(" ")).not.toContain("untrusted output");
			expect(calls.at(-2)).toEqual(["owner", "delete"]);
		},
	);

	test("an unanswered add may have written the item and still gets cleanup", () => {
		const { report, calls } = fixture({ add: "no answer" });
		expect(report.passed).toBe(false);
		expect(calls).toEqual([["owner", "add"], ["owner", "delete"]]);
	});

	test("a duplicate is never deleted", () => {
		const { report, calls } = fixture({ add: "status=-25299" });
		expect(report.passed).toBe(false);
		expect(calls).toEqual([["owner", "add"]]);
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
