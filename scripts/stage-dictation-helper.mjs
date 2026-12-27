#!/usr/bin/env node
// Builds and signs "Dure Dictation.app", which opens the microphone for
// dictation on macOS, into the app's resources (#4198). Under a Developer ID
// (APPLE_SIGNING_IDENTITY) it serves the released app only. Without one it
// serves the app this checkout builds, and is another program to the system.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { DEVELOPMENT_HELPER_IDENTIFIER, HELPER_IDENTIFIER, HELPER_NAME, HELPER_PROGRAM } from "./lib/macos-dictation-helper.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";

if (process.platform !== "darwin") throw new Error("Dure Dictation.app is built on macOS");
const root = fs.realpathSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), ".."));
const run = (command, args, env = process.env) => execFileSync(command, args, { cwd: root, stdio: "inherit", env });
const release = developerIdTeam(process.env.APPLE_SIGNING_IDENTITY) !== null;
const source = path.join(root, "crates/dure-app/dictation/helper");
const target = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "crates/dure-app/target"), "dictation-helper");

run(
	"cargo",
	[
		"build", "--release", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
		"-p", "dure-dictation", "--bin", HELPER_PROGRAM,
		"--features", release ? "helper-program" : "development-caller",
	],
	{ ...process.env, CARGO_TARGET_DIR: target, DURE_DICTATION_CHECKOUT: root },
);

const folder = path.join(root, "src-tauri/resources/dictation");
fs.mkdirSync(folder, { recursive: true });
const temporary = fs.mkdtempSync(path.join(folder, ".stage-"));
try {
	const app = path.join(temporary, HELPER_NAME);
	const contents = path.join(app, "Contents");
	fs.mkdirSync(path.join(contents, "MacOS"), { recursive: true });
	fs.mkdirSync(path.join(contents, "Resources"));
	const builtFor = process.env.CARGO_BUILD_TARGET ?? "";
	fs.copyFileSync(path.join(target, builtFor, "release", HELPER_PROGRAM), path.join(contents, "MacOS", HELPER_PROGRAM));
	fs.copyFileSync(path.join(root, "src-tauri/icons/icon.icns"), path.join(contents, "Resources/icon.icns"));
	const info = path.join(contents, "Info.plist");
	fs.copyFileSync(path.join(source, "Info.plist"), info);
	const { version } = JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"));
	const identifier = release ? HELPER_IDENTIFIER : DEVELOPMENT_HELPER_IDENTIFIER;
	for (const [key, value] of [["CFBundleIdentifier", identifier], ["CFBundleShortVersionString", version], ["CFBundleVersion", version]]) {
		run("plutil", ["-replace", key, "-string", value, info]);
	}
	run("codesign", [
		"--force", "--sign", release ? process.env.APPLE_SIGNING_IDENTITY : "-", "--options", "runtime",
		...(release ? ["--timestamp"] : []),
		"--entitlements", path.join(source, "microphone.entitlements"), app,
	]);
	const destination = path.join(folder, HELPER_NAME);
	fs.rmSync(destination, { recursive: true, force: true });
	fs.renameSync(app, destination);
	console.log(`Staged ${path.relative(root, destination)} (${identifier})`);
} finally {
	fs.rmSync(temporary, { recursive: true, force: true });
}
