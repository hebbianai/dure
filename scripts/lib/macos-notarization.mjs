// Notarizes and staples the release app after its last signature (#1441).
// Tauri notarizes the app it signed, but the keychain entitlement is added to
// the main executable after Tauri, so an entitled release notarizes here.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const API = ["APPLE_API_ISSUER", "APPLE_API_KEY", "APPLE_API_KEY_PATH"];
const APPLE_ID = ["APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID"];

/** `env` without either notarization route, for commands that don't notarize. */
export function withoutNotarization(env) {
	return Object.fromEntries(Object.entries(env).filter(([name]) => !API.includes(name) && !APPLE_ID.includes(name)));
}

/** notarytool's credential arguments for the route the release step uses:
 * the API key when its path is set, the Apple ID otherwise. Never printed. */
export function notarytoolCredentials(env) {
	const has = (name) => typeof env[name] === "string" && env[name].trim() !== "";
	const route = has("APPLE_API_KEY_PATH") ? API : APPLE_ID;
	const missing = route.filter((name) => !has(name));
	if (missing.length > 0) {
		throw new Error(`macos_notarization_credentials_incomplete: ${missing.join(", ")}`);
	}
	return route === API
		? ["--key", env.APPLE_API_KEY_PATH, "--key-id", env.APPLE_API_KEY, "--issuer", env.APPLE_API_ISSUER]
		: ["--apple-id", env.APPLE_ID, "--password", env.APPLE_PASSWORD, "--team-id", env.APPLE_TEAM_ID];
}

/** The submission's outcome from `notarytool submit --wait --output-format json`. */
export function notarySubmission(stdout) {
	let parsed;
	try {
		parsed = JSON.parse(stdout);
	} catch {
		throw new Error(`macos_notarization_output_unreadable: ${stdout.trim().slice(0, 500)}`);
	}
	return { id: parsed.id, accepted: parsed.status === "Accepted", status: parsed.status ?? "unknown" };
}

function xcrun(args, label) {
	const result = spawnSync("xcrun", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
	if (result.error || result.status !== 0) {
		throw new Error(`macos_notarization_${label}_failed: ${result.error?.message ?? result.stderr.trim()}`);
	}
	return result.stdout;
}

/** Submits the app as Finder would zip it, waits for Apple, then staples the
 * ticket to the app and checks it. */
export function notarizeAndStaple(app, env = process.env) {
	const credentials = notarytoolCredentials(env);
	const temp = fs.mkdtempSync(path.join(env.RUNNER_TEMP || os.tmpdir(), "dure-notarize-"));
	try {
		const zip = path.join(temp, `${path.basename(app, ".app")}.zip`);
		const zipped = spawnSync("ditto", ["-c", "-k", "--keepParent", "--sequesterRsrc", app, zip], {
			encoding: "utf8",
		});
		if (zipped.status !== 0) throw new Error(`macos_notarization_zip_failed: ${zipped.stderr}`);
		const submission = notarySubmission(
			xcrun(["notarytool", "submit", zip, "--wait", "--output-format", "json", ...credentials], "submit"),
		);
		if (!submission.accepted) {
			const log = submission.id
				? spawnSync("xcrun", ["notarytool", "log", submission.id, ...credentials], { encoding: "utf8" }).stdout
				: "";
			throw new Error(`macos_notarization_rejected: status ${submission.status} for ${submission.id}\n${log}`);
		}
		console.log(`Notarized ${path.basename(app)}: submission ${submission.id} accepted.`);
		xcrun(["stapler", "staple", app], "staple");
		xcrun(["stapler", "validate", app], "ticket");
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}
