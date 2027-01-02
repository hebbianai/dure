// "Dure Dictation.app", the one program of Dure's that may open the
// microphone on macOS (#4198): where the app carries it, and what a release
// must prove about it.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { signedEntitlements } from "./macos-distribution-verification.mjs";
import { machOExecutablesUnder } from "./macos-executable-signing.mjs";
import { APP_LIBRARY_RELATIVE_PATH } from "./macos-session-starter.mjs";

export const HELPER_NAME = "Dure Dictation.app";
export const HELPER_PROGRAM = "dure-dictation-microphone";
export const HELPER_IDENTIFIER = "io.hebbian.ade.dictation";
/** A build from a checkout is another program to the system than a release. */
export const DEVELOPMENT_HELPER_IDENTIFIER = "io.hebbian.ade.dev.dictation";
/** What a helper that serves a checkout's unsigned app holds in its bytes
 * (crates/dure-app/dictation/src/helper/caller.rs). */
const DEVELOPMENT_MARK = "dure-development-caller:";
const MICROPHONE = "com.apple.security.device.audio-input";

function readInfo(app) {
	const file = path.join(app, "Contents", "Info.plist");
	return JSON.parse(execFileSync("plutil", ["-convert", "json", "-o", "-", file], { encoding: "utf8" }));
}

/** Whether the source in `root` builds the helper. A release's checks come from
 * main, and its source can be older than the helper. */
export const buildsDictationHelper = (root) =>
	fs.readFileSync(path.join(root, "package.json"), "utf8").includes("scripts/stage-dictation-helper.mjs");

/** The helper alone claims the microphone, claims nothing else, and serves
 * the released app only. Any other program that claims it, the main app
 * included, would hand the person's yes to everything in Dure's terminals. */
export function verifyDictationHelper(app, { expected = true, readEntitlements = signedEntitlements, info = readInfo } = {}) {
	const contents = path.join(app, "Contents");
	const helper = path.join(contents, "Resources", "resources", "dictation", HELPER_NAME);
	const program = path.join(helper, "Contents", "MacOS", HELPER_PROGRAM);
	if (expected) verifyHelper(helper, program, readEntitlements, info);
	const programs = path.join(contents, "MacOS");
	for (const name of fs.readdirSync(programs)) {
		if (fs.readFileSync(path.join(programs, name)).includes(DEVELOPMENT_HELPER_IDENTIFIER)) {
			throw new Error(`macos_dictation_helper_unexpected: ${name} opens the helper of a checkout`);
		}
	}
	const appLibrary = path.join(app, APP_LIBRARY_RELATIVE_PATH);
	let appLibraryStat = null;
	try {
		appLibraryStat = fs.lstatSync(appLibrary);
	} catch {}
	if (appLibraryStat?.isFile() && fs.readFileSync(appLibrary).includes(DEVELOPMENT_HELPER_IDENTIFIER)) {
		throw new Error(`macos_dictation_helper_unexpected: ${APP_LIBRARY_RELATIVE_PATH} opens the helper of a checkout`);
	}
	for (const file of machOExecutablesUnder(contents)) {
		if ((!expected || file !== program) && MICROPHONE in readEntitlements(file)) {
			throw new Error(`macos_dictation_microphone_leak: ${path.relative(app, file)} claims the microphone; only the dictation helper may`);
		}
	}
}

function verifyHelper(helper, program, readEntitlements, info) {
	if (!fs.existsSync(program)) throw new Error("macos_dictation_helper_missing: the app carries no Dure Dictation.app");
	const { CFBundleIdentifier, NSMicrophoneUsageDescription } = info(helper);
	if (CFBundleIdentifier !== HELPER_IDENTIFIER || !NSMicrophoneUsageDescription) {
		throw new Error(`macos_dictation_helper_unexpected: it is ${CFBundleIdentifier}, not ${HELPER_IDENTIFIER}, or says nothing about the microphone`);
	}
	if (fs.readFileSync(program).includes(DEVELOPMENT_MARK)) {
		throw new Error("macos_dictation_helper_unexpected: it serves the unsigned app of a checkout");
	}
	const claimed = readEntitlements(program);
	if (!isDeepStrictEqual(claimed, { [MICROPHONE]: true })) {
		throw new Error(`macos_dictation_helper_unexpected: it claims ${JSON.stringify(claimed)}, not the microphone alone`);
	}
}
