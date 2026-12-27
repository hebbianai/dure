#!/usr/bin/env node
// Builds and signs "Dure permission test.app" of #4060 into the app's
// resources. Only on the branch of that test: never merged, never released.
// Under a Developer ID (APPLE_SIGNING_IDENTITY) the session program inside has
// Dure's own ID; without one it has the development build's.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { developerIdTeam } from "../lib/macos-signing-readiness.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const source = path.join(root, "scripts/permission-test");
const folder = path.join(root, "src-tauri/resources/permission-test");
if (process.platform !== "darwin") throw new Error("The permission test is built on macOS");
const run = (command, args) => execFileSync(command, args, { stdio: "inherit" });
const release = developerIdTeam(process.env.APPLE_SIGNING_IDENTITY) !== null;
const identity = release ? process.env.APPLE_SIGNING_IDENTITY : "-";
const sessionId = release ? "io.hebbian.ade" : "io.hebbian.ade.dev";
const testId = `${sessionId}.permission-test`;

const plist = (file, values) => {
	fs.writeFileSync(file, JSON.stringify(values));
	run("plutil", ["-convert", "xml1", file]);
};
const sign = (file, identifier) =>
	run("codesign", ["--force", "--sign", identity, "--identifier", identifier, "--options", "runtime", ...(release ? ["--timestamp"] : []), file]);
const compile = (output, name, extra = []) =>
	run("xcrun", [
		"clang", "-Os", "-Wall", "-Wextra", "-Werror", "-arch", "arm64", "-arch", "x86_64", "-mmacosx-version-min=11.0",
		`-DNAME="${name}"`, ...extra, path.join(source, "session.c"), "-framework", "ApplicationServices", "-o", output,
	]);
const info = (identifier, name, executable) => ({
	CFBundleIdentifier: identifier, CFBundleName: name, CFBundleDisplayName: name, CFBundleExecutable: executable,
	CFBundlePackageType: "APPL", CFBundleShortVersionString: "1.0", CFBundleVersion: "1", CFBundleIconFile: "icon.icns",
	LSMinimumSystemVersion: "11.0",
	NSLocalNetworkUsageDescription: "Agents and tools in your sessions connect to other computers on your network.",
});

fs.rmSync(folder, { recursive: true, force: true });
const app = path.join(folder, "Dure permission test.app");
const contents = path.join(app, "Contents");
const session = path.join(contents, "Resources/Dure.app");
for (const place of [contents, path.join(session, "Contents")]) {
	fs.mkdirSync(path.join(place, "MacOS"), { recursive: true });
	fs.mkdirSync(path.join(place, "Resources"), { recursive: true });
	fs.copyFileSync(path.join(root, "src-tauri/icons/icon.icns"), path.join(place, "Resources/icon.icns"));
}
plist(path.join(contents, "Info.plist"), info(testId, "Dure permission test", "starter"));
plist(path.join(session, "Contents/Info.plist"), {
	...info(sessionId, "Dure", "Dure"),
	LSUIElement: true,
	// Below every release, so that macOS prefers the real Dure when something asks for its ID.
	CFBundleShortVersionString: "0.0.1",
	CFBundleVersion: "0",
});

compile(path.join(session, "Contents/MacOS/Dure"), "session");
compile(path.join(contents, "Resources/session-today"), "today's session", ["-DHEARTBEAT_ONLY"]);
const thin = ["arm64", "x86_64"].map((architecture) => {
	const output = path.join(folder, `starter-${architecture}`);
	run("xcrun", ["swiftc", "-O", "-target", `${architecture}-apple-macos11.0`, path.join(source, "starter.swift"), "-o", output]);
	return output;
});
run("lipo", ["-create", ...thin, "-output", path.join(contents, "MacOS/starter")]);
for (const file of thin) fs.rmSync(file);

sign(path.join(contents, "Resources/session-today"), `${testId}.today`);
sign(session, sessionId);
sign(app, testId);
run("codesign", ["--verify", "--deep", "--strict", app]);
console.log(`Staged ${path.relative(root, app)} (${sessionId})`);
