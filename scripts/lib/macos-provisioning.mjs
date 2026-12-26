// The keychain entitlement of the official macOS release and the Developer ID
// provisioning profile that authorizes it (#1441). The decisions here are
// pure; reading a profile is the one place that runs a command.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";

/** The release's identifier, and its entitlements file relative to a
 * checkout of the release's source. */
export const RELEASE_BUNDLE_IDENTIFIER = "io.hebbian.ade";
export const RELEASE_ENTITLEMENTS = "src-tauri/macos-release.entitlements";

/** Days a profile must still be valid when a release is built. Apple means
 * Developer ID profiles to be ignored once they expire, but an app whose
 * profile the system refuses can't start, and so can't update itself. */
export const PROFILE_MINIMUM_DAYS = 365;

/** What the hardened runtime gives to any app that claims it, so no
 * provisioning profile lists it: the microphone, which dictation opens. An
 * entitlement that is not named here must be in the profile. */
const UNRESTRICTED_ENTITLEMENTS = new Set(["com.apple.security.device.audio-input"]);

const DAY_MS = 24 * 60 * 60 * 1000;
const SWITCH = new Map([
	["", true],
	["on", true],
	["off", false],
]);

/** Whether this release signs its main executable with the entitlement. The
 * profile secret turns it on. The repository variable
 * `DURE_RELEASE_ENTITLEMENTS=off` turns it back off without touching the
 * secret, and any other value is a typo that must not pass for either. */
export function releaseEntitlementMode({ profileConfigured, switchValue = "" }) {
	if (!SWITCH.has(switchValue)) {
		throw new Error(
			`release_entitlement_switch_invalid: DURE_RELEASE_ENTITLEMENTS is ${JSON.stringify(switchValue)}; use on, off or leave it unset`,
		);
	}
	if (!SWITCH.get(switchValue)) {
		return {
			entitled: false,
			summary:
				"Signed without the keychain entitlement: the repository variable DURE_RELEASE_ENTITLEMENTS is off.",
		};
	}
	if (!profileConfigured) {
		return {
			entitled: false,
			summary:
				"Signed without the keychain entitlement, as before #1441: APPLE_PROVISIONING_PROFILE is not set in the macos-release environment.",
		};
	}
	return {
		entitled: true,
		summary:
			"The main executable is signed with the keychain entitlement under the Developer ID provisioning profile (#1441).",
	};
}

/** Whether a profile's value for an entitlement lets the app claim its own:
 * the same value, or a string ending in `*` that the claim begins with, as
 * `TEAMID.*` allows every access group of that team. Every item of a claimed
 * list needs an item that allows it. */
export function allows(granted, claimed) {
	if (Array.isArray(claimed)) {
		return (
			Array.isArray(granted) &&
			claimed.every((item) => granted.some((grant) => allows(grant, item)))
		);
	}
	if (typeof granted === "string" && typeof claimed === "string") {
		return (
			granted === claimed ||
			(granted.endsWith("*") && claimed.startsWith(granted.slice(0, -1)))
		);
	}
	return granted === claimed;
}

/** The keychain access group the release's main executable gets: its first
 * listed group, or the App ID itself, which is always one. */
export function keychainGroup(entitlements) {
	return (
		entitlements["keychain-access-groups"]?.[0] ??
		entitlements["com.apple.application-identifier"]
	);
}

/** Everything that keeps `profile` from authorizing `entitlements` for a
 * release that `team` signs as `bundleIdentifier` at `now`. Empty when
 * nothing does. A `certificate` (SHA-1 hex) is checked only when given: before
 * the tag the runner may not hold the identity yet. */
export function provisioningProblems({
	profile,
	team,
	bundleIdentifier,
	entitlements,
	now,
	certificate,
}) {
	const problems = [];
	const appIdentifier = `${team}.${bundleIdentifier}`;
	if (entitlements["com.apple.application-identifier"] !== appIdentifier) {
		problems.push(
			`the entitlements file names the App ID ${entitlements["com.apple.application-identifier"]}, but this release signs as ${appIdentifier}`,
		);
	}
	if (!profile.platforms.includes("OSX")) {
		problems.push("it is not a macOS profile");
	}
	if (profile.provisionsAllDevices !== true) {
		problems.push("it is not a Developer ID profile: it is limited to listed devices");
	}
	if (!profile.teams.includes(team)) {
		problems.push(
			`it belongs to team ${profile.teams.join(", ") || "(none)"}, not ${team}`,
		);
	}
	const profileApp = profile.entitlements["com.apple.application-identifier"];
	if (profileApp !== appIdentifier) {
		problems.push(`its App ID is ${profileApp ?? "(none)"}, not ${appIdentifier}`);
	}
	for (const [key, value] of Object.entries(entitlements)) {
		if (UNRESTRICTED_ENTITLEMENTS.has(key)) continue;
		if (!allows(profile.entitlements[key], value)) {
			problems.push(`it does not authorize ${key} = ${JSON.stringify(value)}`);
		}
	}
	const days = Math.floor((profile.expiration.getTime() - now.getTime()) / DAY_MS);
	if (!(days >= PROFILE_MINIMUM_DAYS)) {
		const date = Number.isNaN(days)
			? "an unreadable date"
			: profile.expiration.toISOString().slice(0, 10);
		problems.push(
			`it expires on ${date}, in ${Number.isNaN(days) ? "?" : days} days; a release needs at least ${PROFILE_MINIMUM_DAYS}`,
		);
	}
	if (certificate !== undefined && !profile.certificates.includes(certificate)) {
		problems.push(
			"it does not list the Developer ID Application certificate this release signs with",
		);
	}
	return problems;
}

/** One message for a refused profile, naming every problem and where the
 * maintainer steps are. */
export function provisioningRefusal(problems) {
	return [
		"macos_provisioning_profile_refused: APPLE_PROVISIONING_PROFILE cannot sign this release:",
		...problems.map((problem) => `- ${problem}`),
		"Make a new Developer ID profile as docs/maintainers/releasing.md#keychain-entitlement says, or set DURE_RELEASE_ENTITLEMENTS=off to release without the entitlement.",
	].join("\n");
}

function plist(command, args) {
	return execFileSync(command, args, {
		encoding: "utf8",
		stdio: ["ignore", "pipe", "pipe"],
	});
}

/** A command's output. When it fails, an error whose message is `problem`
 * followed by what the command itself said: plutil on macOS 15 says it on
 * standard output. */
function readOrRefuse(problem, command, args) {
	try {
		return plist(command, args);
	} catch (error) {
		const said =
			[error?.stderr, error?.stdout]
				.map((stream) => String(stream ?? "").trim())
				.filter(Boolean)
				.join(" ") || String(error?.message ?? error);
		throw new Error(`${problem}: ${said}`);
	}
}

const isStrings = (value) =>
	Array.isArray(value) && value.every((item) => typeof item === "string");
const isDictionary = (value) =>
	value !== null && typeof value === "object" && !Array.isArray(value);

/** The parts of a provisioning profile the release checks. `security cms`
 * takes the property list out of Apple's signed envelope; the system checks
 * that envelope again whenever the app starts.
 *
 * Each part is read in a form plutil gives on every supported macOS. plutil
 * on macOS 15 refuses `-extract <key> json` whenever the document holds a
 * date or data anywhere, and every profile holds both. So an array or a
 * dictionary is taken out as a property list of its own and then converted
 * to JSON. A date, a boolean or the certificates' data, which JSON can't
 * hold, are read from the part's own property list, whose root must be of
 * that type. A part that is missing, can't be read or isn't the expected type
 * throws an error naming it: a profile is never judged on a value that wasn't
 * read. */
export function readProvisioningProfile(profilePath, xmlPath) {
	readOrRefuse(
		"it is not a provisioning profile Apple signed: security cms could not read it",
		"security",
		["cms", "-D", "-i", profilePath, "-o", xmlPath],
	);
	const unreadable = (key) => `its ${key} could not be read`;
	// A fragment of its own for each part, made fresh and removed after: a part
	// is never judged on another part's fragment, even by a plutil that fails
	// without saying so.
	const fragments = [];
	const collection = (key, expected, fits) => {
		const fragment = `${xmlPath}.${fragments.length}.plist`;
		fragments.push(fragment);
		fs.rmSync(fragment, { force: true });
		readOrRefuse(unreadable(key), "plutil", ["-extract", key, "xml1", "-o", fragment, xmlPath]);
		const json = readOrRefuse(unreadable(key), "plutil", ["-convert", "json", "-o", "-", fragment]);
		let value;
		try {
			value = JSON.parse(json);
		} catch (error) {
			throw new Error(`${unreadable(key)}: ${error.message}`);
		}
		if (!fits(value)) throw new Error(`${unreadable(key)}: it is not ${expected}`);
		return value;
	};
	// The part's own property list, whose root must match `root`: its
	// captures, or an error naming the part.
	const element = (key, expected, root) => {
		const xml = readOrRefuse(unreadable(key), "plutil", ["-extract", key, "xml1", "-o", "-", xmlPath]);
		const match = new RegExp(`<plist version="1\\.0">\\s*(?:${root.source})\\s*</plist>`).exec(xml);
		if (!match) throw new Error(`${unreadable(key)}: it is not ${expected}`);
		return match;
	};
	try {
		const platforms = collection("Platform", "a list of names", isStrings);
		const teams = collection("TeamIdentifier", "a list of names", isStrings);
		const entitlements = collection("Entitlements", "a dictionary", isDictionary);
		const [, provisionsAllDevices] = element("ProvisionsAllDevices", "true or false", /<(true|false)\/>/);
		const [, date] = element("ExpirationDate", "a date", /<date>([^<]+)<\/date>/);
		const expiration = new Date(date);
		if (Number.isNaN(expiration.getTime())) {
			throw new Error(`${unreadable("ExpirationDate")}: it is not a date`);
		}
		const [, list] = element(
			"DeveloperCertificates",
			"a list of one or more certificates",
			/<array>((?:\s*<data>[^<]*<\/data>)+)\s*<\/array>/,
		);
		const certificates = [...list.matchAll(/<data>([^<]*)<\/data>/g)].map((match) =>
			createHash("sha1")
				.update(Buffer.from(match[1].replace(/\s+/g, ""), "base64"))
				.digest("hex")
				.toUpperCase(),
		);
		return Object.freeze({
			platforms,
			provisionsAllDevices: provisionsAllDevices === "true",
			teams,
			entitlements,
			expiration,
			certificates,
		});
	} finally {
		for (const fragment of fragments) fs.rmSync(fragment, { force: true });
	}
}

/** The entitlements a file asks for, as plain values. */
export function readEntitlements(entitlementsPath) {
	return JSON.parse(
		plist("plutil", ["-convert", "json", "-o", "-", entitlementsPath]),
	);
}
