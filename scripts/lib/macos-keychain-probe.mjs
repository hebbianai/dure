// Proves on the release runner that a provisioning profile really lets the
// release use its keychain access group, before anything is signed for
// release (#1441). A throwaway bundle with the release's identifier, profile,
// entitlements and signing identity runs scripts/native/keychain-access-probe.c,
// which only looks up an item that never exists. The shipped app has the same
// four inputs, which the bundle check compares afterwards.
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

/** What each run must answer: the release's own group in the entitled
 * bundle, and refusals for a group it doesn't hold and for an unentitled
 * build of the same identifier. */
export function probeCases(group) {
	return [
		{ build: "entitled", group, expected: ALLOWED, means: "the release's group is its own" },
		{
			build: "entitled",
			group: `${group}.not-held`,
			expected: REFUSED,
			means: "a group it doesn't hold is refused",
		},
		{
			build: "adhoc",
			group,
			expected: REFUSED,
			means: "an ad-hoc build of the same identifier is refused the group",
		},
	];
}

/** Why one run fails its case, or null when it answers as expected. */
export function probeProblem(probeCase, run) {
	if (run.signal === "SIGKILL") {
		return probeCase.build === "entitled"
			? "the system stopped the entitled probe at launch: the profile does not authorize its entitlements for this signing identity"
			: "the system stopped the ad-hoc probe at launch";
	}
	const status = /^status=(-?\d+)$/m.exec(run.stdout ?? "")?.[1];
	if (status === undefined) {
		return `the probe gave no status (exit ${run.status ?? run.signal}): ${(run.stderr ?? "").trim()}`;
	}
	if (Number(status) === probeCase.expected) return null;
	return `expected ${probeCase.expected} where ${probeCase.means}, got ${status}`;
}

function run(command, args, options = {}) {
	const result = spawnSync(command, args, { encoding: "utf8", ...options });
	if (result.error || result.status !== 0) {
		throw new Error(
			`macos_keychain_probe_${path.basename(command)}_failed: ${result.error?.message ?? result.stderr}`,
		);
	}
	return result;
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

/** Builds both probes in `workDir` and runs every case. Returns the problems;
 * empty means the profile works on this runner. */
export function proveKeychainGroup({
	workDir,
	bundleIdentifier,
	identity,
	profilePath,
	entitlementsPath,
	group,
}) {
	fs.mkdirSync(workDir, { recursive: true });
	const binary = path.join(workDir, EXECUTABLE);
	run("xcrun", [
		"clang", "-O2", "-Wall", "-Werror", "-o", binary, PROBE_SOURCE,
		"-framework", "Security", "-framework", "CoreFoundation",
	]);

	const bundle = path.join(workDir, "Probe.app");
	fs.mkdirSync(path.join(bundle, "Contents", "MacOS"), { recursive: true });
	fs.writeFileSync(path.join(bundle, "Contents", "Info.plist"), infoPlist(bundleIdentifier));
	fs.copyFileSync(profilePath, path.join(bundle, "Contents", "embedded.provisionprofile"));
	fs.copyFileSync(binary, path.join(bundle, "Contents", "MacOS", EXECUTABLE));
	run("codesign", [
		"--force", "--sign", identity, "--options", "runtime",
		"--entitlements", entitlementsPath, bundle,
	]);

	const adhoc = path.join(workDir, "adhoc", EXECUTABLE);
	fs.mkdirSync(path.dirname(adhoc), { recursive: true });
	fs.copyFileSync(binary, adhoc);
	run("codesign", [
		"--force", "--sign", "-", "--identifier", bundleIdentifier, "--options", "runtime", adhoc,
	]);

	const executables = {
		entitled: path.join(bundle, "Contents", "MacOS", EXECUTABLE),
		adhoc,
	};
	return probeCases(group).flatMap((probeCase) => {
		const result = spawnSync(executables[probeCase.build], [probeCase.group], {
			encoding: "utf8",
			timeout: 30_000,
		});
		const problem = probeProblem(probeCase, result);
		return problem === null ? [] : [problem];
	});
}
