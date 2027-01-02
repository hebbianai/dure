import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { buildsDictationHelper, verifyDictationHelper } from "./macos-dictation-helper.mjs";

const HELPER = "Contents/Resources/resources/dictation/Dure Dictation.app/Contents/MacOS/dure-dictation-microphone";
const microphone = { "com.apple.security.device.audio-input": true };
let app;

function program(relative, extra = "") {
	const file = path.join(app, relative);
	fs.mkdirSync(path.dirname(file), { recursive: true });
	const header = Buffer.alloc(32);
	header.writeUInt32LE(0xfeedfacf, 0);
	header.writeUInt32LE(2, 12); // MH_EXECUTE
	fs.writeFileSync(file, Buffer.concat([header, Buffer.from(extra)]));
}

beforeEach(() => {
	app = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "dure-dictation-helper-")), "Dure.app");
	program("Contents/MacOS/dure");
	program("Contents/Resources/resources/dure-cli/bin/node");
	program(HELPER);
});
afterEach(() => fs.rmSync(path.dirname(app), { recursive: true, force: true }));

const verify = (claims = { [HELPER]: microphone }, info = {}, expected = true) =>
	verifyDictationHelper(app, {
		expected,
		readEntitlements: (file) => claims[path.relative(app, file)] ?? {},
		info: () => ({ CFBundleIdentifier: "io.hebbian.ade.dictation", NSMicrophoneUsageDescription: "Why", ...info }),
	});

test("the helper alone claims the microphone", () => {
	expect(() => verify()).not.toThrow();
});

test.each(["Contents/MacOS/dure", "Contents/Resources/resources/dure-cli/bin/node"])(
	"%s may not claim the microphone",
	(other) => {
		expect(() => verify({ [HELPER]: microphone, [other]: microphone })).toThrow(`macos_dictation_microphone_leak: ${other}`);
	},
);

test("a helper without the microphone, or with more than it, is refused", () => {
	expect(() => verify({})).toThrow("macos_dictation_helper_unexpected");
	expect(() => verify({ [HELPER]: { ...microphone, "com.apple.security.get-task-allow": true } })).toThrow(
		"macos_dictation_helper_unexpected",
	);
});

test("a checkout's helper is refused by its identifier and by the mark in its bytes", () => {
	expect(() => verify(undefined, { CFBundleIdentifier: "io.hebbian.ade.dev.dictation" })).toThrow("io.hebbian.ade.dev.dictation");
	program(HELPER, "dure-development-caller:/checkout");
	expect(() => verify()).toThrow("serves the unsigned app of a checkout");
});

test("an app that opens a checkout's helper is refused", () => {
	program("Contents/MacOS/dure", 'identifier "io.hebbian.ade.dev.dictation"');
	expect(() => verify()).toThrow("dure opens the helper of a checkout");
});

test("a shared-executable app library that opens a checkout's helper is refused", () => {
	const lib = path.join(app, "Contents/Frameworks/libdure_app.dylib");
	fs.mkdirSync(path.dirname(lib), { recursive: true });
	const header = Buffer.alloc(32);
	header.writeUInt32LE(0xfeedfacf, 0);
	header.writeUInt32LE(6, 12); // MH_DYLIB
	fs.writeFileSync(lib, Buffer.concat([header, Buffer.from('identifier "io.hebbian.ade.dev.dictation"')]));
	expect(() => verify()).toThrow("Contents/Frameworks/libdure_app.dylib opens the helper of a checkout");
});

test("an app without the helper is refused", () => {
	fs.rmSync(path.join(app, HELPER));
	expect(() => verify()).toThrow("macos_dictation_helper_missing");
});

test("a source from before the helper needs none, and still may not claim the microphone", () => {
	fs.rmSync(path.join(app, "Contents/Resources/resources/dictation"), { recursive: true });
	expect(() => verify({}, {}, false)).not.toThrow();
	expect(() => verify({ "Contents/MacOS/dure": microphone }, {}, false)).toThrow("macos_dictation_microphone_leak");
});

test("this source builds the helper", () => {
	expect(buildsDictationHelper(path.resolve(import.meta.dirname, "../.."))).toBe(true);
	const older = path.dirname(app);
	fs.writeFileSync(path.join(older, "package.json"), '{"scripts":{"build:implementation":"node scripts/stage-dure-cli.mjs"}}');
	expect(buildsDictationHelper(older)).toBe(false);
});
