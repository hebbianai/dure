import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { packUpdaterArchive, signedVersion } from "./macos-updater-archive.mjs";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const sig = (comment) =>
	Buffer.from(
		`untrusted comment: signature from tauri secret key\nRUSAAAA=\ntrusted comment: ${comment}\nBBBB==\n`,
	).toString("base64");

test("the version a Tauri signature binds is read from its trusted comment", () => {
	expect(signedVersion(sig("timestamp:1797085929\tfile:Dure.app.tar.gz\tversion:0.2.114"))).toBe("0.2.114");
	expect(signedVersion(`${sig("version:0.3.0\tfile:Dure.app.tar.gz")}\n`)).toBe("0.3.0");
	expect(() => signedVersion(sig("timestamp:1797085929\tfile:Dure.app.tar.gz"))).toThrow(
		"macos_updater_signature_unversioned",
	);
});

describe.runIf(process.platform === "darwin")("packing on macOS", () => {
	let root;
	beforeEach(() => {
		root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-updater-archive-"));
	});
	afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

	test("the archive holds the bundle at its root with links and modes, and its signature binds the version", () => {
		const app = path.join(root, "bundle", "Dure.app");
		fs.mkdirSync(path.join(app, "Contents", "MacOS"), { recursive: true });
		fs.mkdirSync(path.join(app, "Contents", "Frameworks", "A"), { recursive: true });
		fs.writeFileSync(path.join(app, "Contents", "MacOS", "dure"), "#!/bin/sh\n");
		fs.chmodSync(path.join(app, "Contents", "MacOS", "dure"), 0o755);
		fs.writeFileSync(path.join(app, "Contents", "Frameworks", "A", "lib"), "lib");
		fs.symlinkSync("A", path.join(app, "Contents", "Frameworks", "Current"));
		spawnSync("xattr", ["-w", "com.apple.quarantine", "0081;0;test;", path.join(app, "Contents", "MacOS", "dure")]);
		fs.writeFileSync(`${app}.tar.gz`, "Tauri's archive");
		fs.writeFileSync(`${app}.tar.gz.sig`, "Tauri's signature");

		const key = path.join(root, "updater.key");
		const generated = spawnSync(
			"corepack",
			["pnpm", "exec", "tauri", "signer", "generate", "--ci", "-p", "", "-w", key],
			{ cwd: repo, encoding: "utf8" },
		);
		expect(generated.status, generated.stderr).toBe(0);
		const env = { ...process.env, TAURI_SIGNING_PRIVATE_KEY: fs.readFileSync(key, "utf8"), TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "" };

		const { archive, signature } = packUpdaterArchive(app, "1.2.3", { cwd: repo, env });
		expect(signedVersion(fs.readFileSync(signature, "utf8"))).toBe("1.2.3");
		const listed = spawnSync("tar", ["-tvzf", archive], { encoding: "utf8" }).stdout.trim().split("\n");
		const names = listed.map((line) => line.split(/\s+/).slice(8).join(" "));
		expect(names.every((name) => name.startsWith("Dure.app"))).toBe(true);
		expect(names.some((name) => name.includes("._"))).toBe(false);
		expect(listed.find((line) => line.endsWith("Contents/MacOS/dure"))).toMatch(/^-rwxr-xr-x/);
		expect(listed.find((line) => line.includes("Frameworks/Current"))).toMatch(/^l.* -> A$/);

		const out = path.join(root, "out");
		fs.mkdirSync(out);
		expect(spawnSync("tar", ["-xzf", archive, "-C", out]).status).toBe(0);
		// macOS adds its own provenance mark to files this process writes; what
		// matters is that the archive carried none, the quarantine included.
		expect(spawnSync("xattr", [path.join(out, "Dure.app", "Contents", "MacOS", "dure")], { encoding: "utf8" }).stdout).not.toContain(
			"com.apple.quarantine",
		);
	}, 60_000);
});
