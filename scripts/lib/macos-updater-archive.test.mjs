import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { withoutNotarization } from "./macos-notarization.mjs";
import { packUpdaterArchive, signedVersion, sparseEntries } from "./macos-updater-archive.mjs";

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

/** One tar entry: a ustar header and its body, padded to 512 bytes. */
function entry(name, type, body = "") {
	const header = Buffer.alloc(512);
	header.write(name, 0, "utf8");
	header.write(`${Buffer.byteLength(body).toString(8).padStart(11, "0")}\0`, 124, "ascii");
	header.write(type, 156, "ascii");
	header.write("ustar\0", 257, "ascii");
	const data = Buffer.alloc(Math.ceil(Buffer.byteLength(body) / 512) * 512);
	data.write(body, 0, "utf8");
	return Buffer.concat([header, data]);
}
const archive = (...entries) => zlib.gzipSync(Buffer.concat([...entries, Buffer.alloc(1024)]));

test("every GNU form of a sparse entry is found, and whole files are not", () => {
	const whole = entry("Dure.app/Contents/MacOS/dure", "0", "binary");
	expect(sparseEntries(archive(whole, entry("Dure.app/Contents/Info.plist", "0", "<plist/>")))).toEqual([]);
	expect(sparseEntries(archive(whole, entry("Dure.app/old", "S", "map")))).toEqual(["Dure.app/old"]);
	expect(sparseEntries(archive(entry("Dure.app/GNUSparseFile.0/holey", "0", "map")))).toEqual([
		"Dure.app/GNUSparseFile.0/holey",
	]);
	expect(sparseEntries(archive(entry("Dure.app/PaxHeader/holey", "x", "22 GNU.sparse.major=1\n"), whole))).toEqual([
		"Dure.app/PaxHeader/holey",
	]);
	// A pax header about something else is no sparse entry.
	expect(sparseEntries(archive(entry("Dure.app/PaxHeader/long", "x", "30 path=Dure.app/a/long/name\n"), whole))).toEqual([]);
});

test("commands that don't notarize get neither notarization route", () => {
	expect(
		withoutNotarization({
			PATH: "/usr/bin", TAURI_SIGNING_PRIVATE_KEY: "key", APPLE_SIGNING_IDENTITY: "identity",
			APPLE_ID: "a", APPLE_PASSWORD: "b", APPLE_TEAM_ID: "c", APPLE_API_ISSUER: "d", APPLE_API_KEY: "e", APPLE_API_KEY_PATH: "f",
		}),
	).toEqual({ PATH: "/usr/bin", TAURI_SIGNING_PRIVATE_KEY: "key", APPLE_SIGNING_IDENTITY: "identity" });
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
		// A file with a hole, which tar would otherwise store sparse.
		const holey = fs.openSync(path.join(app, "Contents", "Resources-holey"), "w");
		fs.writeSync(holey, "end", 64 * 1024 * 1024);
		fs.closeSync(holey);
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
		expect(sparseEntries(fs.readFileSync(archive))).toEqual([]);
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

	test("the updater key signs without the notarization credentials", () => {
		const app = path.join(root, "bundle", "Dure.app");
		fs.mkdirSync(path.join(app, "Contents"), { recursive: true });
		fs.writeFileSync(path.join(app, "Contents", "Info.plist"), "<plist/>");
		// A stand-in corepack records what the signer would see and writes a
		// signature binding the version it was given:
		// pnpm exec tauri signer sign --app-version <version> <archive>.
		const bin = path.join(root, "bin");
		fs.mkdirSync(bin);
		const seen = path.join(root, "seen-env");
		const comment = "untrusted comment: x\\nRUSA=\\ntrusted comment: timestamp:1\\tfile:Dure.app.tar.gz\\tversion:$7\\nB==\\n";
		fs.writeFileSync(
			path.join(bin, "corepack"),
			`#!/bin/sh\nenv > "${seen}"\nprintf "${comment}" | base64 > "$8.sig"\n`,
			{ mode: 0o755 },
		);
		const env = { PATH: `${bin}:/usr/bin:/bin`, TAURI_SIGNING_PRIVATE_KEY: "key", APPLE_ID: "id", APPLE_PASSWORD: "secret", APPLE_TEAM_ID: "team", APPLE_API_KEY_PATH: "/k" };
		packUpdaterArchive(app, "2.0.0", { cwd: root, env });
		const signerEnv = fs.readFileSync(seen, "utf8");
		expect(signerEnv).toContain("TAURI_SIGNING_PRIVATE_KEY=key");
		expect(signerEnv).not.toMatch(/^APPLE_(ID|PASSWORD|TEAM_ID|API_KEY_PATH)=/m);
	});
});
