// Proves on a Mac what the system does with the release's keychain
// entitlement (#1441), with throwaway bundles of
// scripts/native/keychain-access-probe.c. The launch checks are read-only.
// - Before an entitled release is built, a bundle with the release's
//   identifier, profile, entitlements and signing identity must start and get
//   its access group. The shipped app has the same four inputs, which the
//   bundle check compares afterwards.
// - On any Mac whose launch check is to mean anything, a bundle that claims
//   the entitlements without a profile must be stopped at launch. A Mac that
//   starts it doesn't enforce restricted entitlements, and an app starting
//   there proves nothing about its profile.
import { spawnSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import os from "node:os";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const PROBE_SOURCE = fileURLToPath(
	new URL("../native/keychain-access-probe.c", import.meta.url),
);
const ITEM_SOURCE = fileURLToPath(
	new URL("../native/keychain-access-probe.m", import.meta.url),
);
const EXECUTABLE = "keychain-access-probe";
export const ALLOWED = -25300;
export const REFUSED = -34018;
export const KILLED = "SIGKILL";

/** What `csrutil status` says about this Mac's System Integrity Protection,
 * for the log beside the probes' verdicts. */
export function systemIntegrityStatus() {
	const result = spawnSync("csrutil", ["status"], { encoding: "utf8" });
	return (result.stdout || result.stderr || "csrutil gave no answer").trim();
}

/** How each throwaway bundle is signed: by whom, claiming the release's
 * entitlements or not, with the release's profile embedded or not. */
const BUILDS = Object.freeze({
	entitled: { identity: "release", entitlements: true, profile: true },
	unentitled: { identity: "release", entitlements: false, profile: false },
	unprofiled: { identity: "release", entitlements: true, profile: false },
	adhocClaiming: { identity: "adhoc", entitlements: true, profile: false },
	adhoc: { identity: "adhoc", entitlements: false, profile: false },
});

/** What an entitled release needs of its runner. */
export function releaseCases(group) {
	return [
		{ build: "entitled", group, expected: ALLOWED, means: "the release's group is its own" },
		{ build: "entitled", group: `${group}.not-held`, expected: REFUSED, means: "a group it doesn't hold is refused" },
		{ build: "unprofiled", group, expected: KILLED, means: "the release's identity without the profile is stopped at launch" },
		{ build: "adhoc", group, expected: REFUSED, means: "an ad-hoc build of the same identifier is refused the group" },
	];
}

/** What any Mac whose launch check counts must do. */
export function enforcementCases(group) {
	return [
		{
			build: "adhocClaiming",
			group,
			expected: KILLED,
			means: "an ad-hoc build claiming the entitlements without a profile is stopped at launch",
		},
	];
}

/** Why one run fails its case, or null when it answers as expected. */
export function probeProblem(probeCase, run) {
	const killed = run.signal === KILLED;
	if (probeCase.expected === KILLED) {
		if (killed) return null;
		const answer = /^status=(-?\d+)$/m.exec(run.stdout ?? "")?.[1];
		return `expected the system to stop it at launch where ${probeCase.means}, but it started${answer === undefined ? "" : ` and got ${answer}`}`;
	}
	if (killed) {
		return probeCase.build === "entitled"
			? "the system stopped the entitled probe at launch: the profile does not authorize its entitlements for this signing identity"
			: `the system stopped the ${probeCase.build} probe at launch`;
	}
	const status = /^status=(-?\d+)$/m.exec(run.stdout ?? "")?.[1];
	if (status === undefined) {
		return `the probe gave no status (exit ${run.status ?? run.signal}): ${(run.stderr ?? "").trim()}`;
	}
	if (Number(status) === probeCase.expected) return null;
	return `expected ${probeCase.expected} where ${probeCase.means}, got ${status}`;
}

function run(spawn, command, args, timeout) {
	const result = spawn(command, args, { encoding: "utf8", timeout });
	if (result.error || result.status !== 0) {
		throw new Error(
			`macos_keychain_probe_${path.basename(command)}_failed: ${result.error?.message ?? result.stderr}`,
		);
	}
}

function infoPlist(bundleIdentifier) {
	return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>${EXECUTABLE}</string>
<key>CFBundleIdentifier</key><string>${bundleIdentifier}</string>
<key>CFBundleName</key><string>Keychain access probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
`;
}

/** Builds the bundles `cases` need in `workDir`, runs every case and returns
 * the problems: empty means this Mac answered as expected. `identity` signs
 * the release-identity builds; `profilePath` is embedded where a build has one. */
export function runProbeCases(cases, { workDir, bundleIdentifier, identity, profilePath, entitlementsPath, reportItem, spawn = spawnSync }) {
	fs.mkdirSync(workDir, { recursive: true });
	const binary = path.join(workDir, EXECUTABLE);
	run(spawn, "xcrun", [
		"clang", "-O2", "-Wall", "-Werror", "-o", binary, PROBE_SOURCE,
		"-framework", "Security", "-framework", "CoreFoundation",
	]);
	function sign(name, source = binary, timeout) {
		const build = BUILDS[name];
		const bundle = path.join(path.dirname(source), name, "Probe.app");
		fs.mkdirSync(path.join(bundle, "Contents", "MacOS"), { recursive: true });
		fs.writeFileSync(path.join(bundle, "Contents", "Info.plist"), infoPlist(bundleIdentifier));
		if (build.profile) fs.copyFileSync(profilePath, path.join(bundle, "Contents", "embedded.provisionprofile"));
		fs.copyFileSync(source, path.join(bundle, "Contents", "MacOS", EXECUTABLE));
		run(spawn, "codesign", [
			"--force", "--sign", build.identity === "adhoc" ? "-" : identity, "--options", "runtime",
			...(build.entitlements ? ["--entitlements", entitlementsPath] : []),
			bundle,
		], timeout);
		return path.join(bundle, "Contents", "MacOS", EXECUTABLE);
	}
	const executables = {};
	for (const { build } of cases) {
		executables[build] ??= sign(build);
	}
	const problems = cases.flatMap((probeCase) => {
		const result = spawn(executables[probeCase.build], [probeCase.group], {
			encoding: "utf8",
			timeout: 30_000,
		});
		const problem = probeProblem(probeCase, result);
		return problem === null ? [] : [problem];
	});
	const group = cases.find((probe) => probe.expected === ALLOWED)?.group;
	if (reportItem && group && !problems.length && hostedRunner(process.env)) {
		let report;
		try {
			const item = path.join(workDir, "item", EXECUTABLE);
			fs.mkdirSync(path.dirname(item));
			run(spawn, "xcrun", [
				"clang", "-fobjc-arc", "-O2", "-Wall", "-Werror", "-o", item, ITEM_SOURCE,
				"-framework", "Security", "-framework", "Foundation", "-framework", "LocalAuthentication",
			], 30_000);
			report = checkTemporaryItem(group, {
				entitled: sign("entitled", item, 30_000),
				adhoc: sign("adhoc", item, 30_000),
				unentitled: sign("unentitled", item, 30_000),
			}, spawn);
		} catch {
			report = { passed: false, lines: ["could not run the temporary item check"] };
		}
		reportItem(report);
		if (!report.passed) problems.push("the temporary team keychain item check failed");
	}
	return problems;
}

export function hostedRunner(env) {
	return env.GITHUB_ACTIONS === "true" && env.RUNNER_ENVIRONMENT === "github-hosted";
}

/** Only report known statuses and equality, never output from another program.
 * The disposable runner's data-protection store is shared across HOME values. */
export function checkTemporaryItem(group, executables, spawn = spawnSync) {
	const account = randomUUID();
	const input = randomBytes(32);
	const lines = [];
	let passed = true;
	function check(label, status, expected, comparison = "") {
		const ok = status === expected && comparison !== "different";
		if (!ok) passed = false;
		lines.push(`${label}: ${status}${comparison ? " " + comparison : ""}${ok ? "" : " (unexpected)"}`);
	}
	function probe(build, action, expected) {
		const run = spawn(executables[build], [group, action, account], { input, encoding: "utf8", timeout: 30_000 });
		const answer = run.status === 0 && /^(?:(same|different)\n)?status=(-?\d+)\n?$/.exec(run.stdout);
		const status = answer ? Number(answer[2]) : "no status";
		const comparison = action === "read" && status === 0 ? answer[1] ?? "different" : "";
		check(`${build} ${action}`, status, expected, comparison);
		return status;
	}
	const added = probe("entitled", "add", 0);
	if (added === "no status") {
		// A timeout can arrive after the write. A definite duplicate is left alone.
		probe("entitled", "delete", 0);
	} else if (added === 0) {
		try {
			probe("entitled", "read", 0);
			// Attributes only. The command exits with the low byte of errSecItemNotFound.
			const login = spawn("/usr/bin/security", [
				"find-generic-password", "-s", "io.hebbian.ade.keychain-access-probe", "-a", account,
				path.join(os.homedir(), "Library/Keychains/login.keychain-db"),
			], { stdio: "ignore", timeout: 30_000 });
			check("login lookup exit", login.status, ALLOWED & 255);
			for (const build of ["adhoc", "unentitled"]) {
				probe(build, "read", REFUSED);
				probe(build, "delete", REFUSED);
				probe(build, "add", REFUSED);
			}
			probe("entitled", "read", 0);
		} finally {
			probe("entitled", "delete", 0);
		}
		probe("entitled", "read", ALLOWED);
	}
	return { passed, lines };
}
