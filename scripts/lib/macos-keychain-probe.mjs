// Proves on a Mac what the system does with the release's keychain
// entitlement (#1441), with throwaway bundles of
// scripts/native/keychain-access-probe.c, which only looks up an item that
// never exists.
// - Before an entitled release is built, a bundle with the release's
//   identifier, profile, entitlements and signing identity must start and get
//   its access group. The shipped app has the same four inputs, which the
//   bundle check compares afterwards.
// - On any Mac whose launch check is to mean anything, a bundle that claims
//   the entitlements without a profile must be stopped at launch. A Mac that
//   starts it doesn't enforce restricted entitlements, and an app starting
//   there proves nothing about its profile.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const PROBE_SOURCE = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../native/keychain-access-probe.c",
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

function run(command, args) {
	const result = spawnSync(command, args, { encoding: "utf8" });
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
export function runProbeCases(cases, { workDir, bundleIdentifier, identity, profilePath, entitlementsPath }) {
	fs.mkdirSync(workDir, { recursive: true });
	const binary = path.join(workDir, EXECUTABLE);
	run("xcrun", [
		"clang", "-O2", "-Wall", "-Werror", "-o", binary, PROBE_SOURCE,
		"-framework", "Security", "-framework", "CoreFoundation",
	]);
	const executables = {};
	for (const name of new Set(cases.map((probeCase) => probeCase.build))) {
		const build = BUILDS[name];
		const bundle = path.join(workDir, name, "Probe.app");
		fs.mkdirSync(path.join(bundle, "Contents", "MacOS"), { recursive: true });
		fs.writeFileSync(path.join(bundle, "Contents", "Info.plist"), infoPlist(bundleIdentifier));
		if (build.profile) fs.copyFileSync(profilePath, path.join(bundle, "Contents", "embedded.provisionprofile"));
		fs.copyFileSync(binary, path.join(bundle, "Contents", "MacOS", EXECUTABLE));
		run("codesign", [
			"--force", "--sign", build.identity === "adhoc" ? "-" : identity, "--options", "runtime",
			...(build.entitlements ? ["--entitlements", entitlementsPath] : []),
			bundle,
		]);
		executables[name] = path.join(bundle, "Contents", "MacOS", EXECUTABLE);
	}
	return cases.flatMap((probeCase) => {
		const result = spawnSync(executables[probeCase.build], [probeCase.group], {
			encoding: "utf8",
			timeout: 30_000,
		});
		const problem = probeProblem(probeCase, result);
		return problem === null ? [] : [problem];
	});
}
