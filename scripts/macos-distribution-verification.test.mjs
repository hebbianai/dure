import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { verifyDistributedCopies, verifyMacosDistribution, verifyMacosHostTools, verifyReleaseEntitlements } from "./lib/macos-distribution-verification.mjs";

const identity = "Developer ID Application: Fixture (TEAM123456)";
let root;
let assets;
beforeEach(() => {
	root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-apple-validation-"));
	assets = { app: path.join(root, "Dure.app"), dmg: path.join(root, "Dure.dmg") };
	fs.mkdirSync(path.join(assets.app, "Contents/Resources"), { recursive: true });
});
afterEach(() => fs.rmSync(root, { recursive: true, force: true }));
const hardened = "CodeDirectory v=20500 size=100 flags=0x10000(runtime) hashes=1+1 location=embedded\nTimestamp=Sep 10, 2026 at 12:00:00 PM";

test("requires Apple identity, nested code integrity, runtime protection, ticket and Gatekeeper before acceptance", () => {
	const check = vi.fn(() => hardened);
	expect(verifyMacosDistribution(assets, identity, check)).toEqual({
		appSignature: true, hardenedRuntime: true, appTicket: true, gatekeeper: true, dmgSignature: true,
	});
	expect(check.mock.calls.map(([stage]) => stage)).toEqual([
		"app_signature", "app_identity", "app_ticket", "app_gatekeeper", "dmg_signature",
	]);
	expect(check.mock.calls[0][2]).toEqual([
		"--verify", "--deep", "--strict", "--test-requirement",
		'=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "TEAM123456"',
		assets.app,
	]);
	expect(check.mock.calls[2].slice(1)).toEqual(["xcrun", ["stapler", "validate", assets.app]]);
	expect(check.mock.calls[3].slice(1)).toEqual(["spctl", ["--assess", "--type", "execute", "--verbose=2", assets.app]]);
	expect(check.mock.calls[4][2]).toEqual(["--verify", "--strict", "--test-requirement", check.mock.calls[0][2][4], assets.dmg]);
});

test.each([undefined, "-", "Apple Development: Fixture (TEAM123456)", 'Developer ID Application: Fixture (TEAM123456)" or true'])("refuses non-distribution or malformed identities before command execution", (candidate) => {
	const check = vi.fn();
	expect(() => verifyMacosDistribution(assets, candidate, check)).toThrow("developer_id_required");
	expect(check).not.toHaveBeenCalled();
});

test.each(["app_signature", "app_identity", "app_ticket", "app_gatekeeper", "dmg_signature"])("stops at the actual failed %s authority", (failedStage) => {
	const calls = [];
	const failure = new Error(`${failedStage}: rejected by native tool`);
	expect(() => verifyMacosDistribution(assets, identity, (stage) => {
		calls.push(stage);
		if (stage === failedStage) throw failure;
		return hardened;
	})).toThrow(failure);
	expect(calls.at(-1)).toBe(failedStage);
});

test.each(["", "Signature=adhoc", "CodeDirectory v=20400 flags=0x0(none)"])("refuses absent hardened runtime before consulting notarization", (description) => {
	const check = vi.fn(() => description);
	expect(() => verifyMacosDistribution(assets, identity, check)).toThrow("hardened_runtime_required");
	expect(check).toHaveBeenCalledTimes(2);
});

test("rejects an unsigned Mach-O executable hidden in resources even when outer app verification passes", () => {
	const file = path.join(assets.app, "Contents/Resources/embedded-cli");
	const header = Buffer.alloc(32);
	header.writeUInt32LE(0xfeedfacf, 0);
	header.writeUInt32LE(2, 12); // MH_EXECUTE
	fs.writeFileSync(file, header, { mode: 0o755 });
	const failure = new Error("embedded CLI lacks Developer ID");
	const check = vi.fn((stage, _command, args) => {
		if (args.includes(file)) throw failure;
		return hardened;
	});
	expect(() => verifyMacosDistribution(assets, identity, check)).toThrow(failure);
	expect(check.mock.calls.some(([stage]) => stage === "app_ticket")).toBe(false);
});

test.each([
	["hardened runtime", "CodeDirectory flags=0x0(none)\nTimestamp=Sep 10, 2026", "hardened_runtime_required"],
	["secure timestamp", "CodeDirectory flags=0x10000(runtime)", "secure_timestamp_required"],
])("requires a resource executable's %s before notarization acceptance", (_label, description, error) => {
	const file = path.join(assets.app, "Contents/Resources/embedded-cli");
	const header = Buffer.alloc(32);
	header.writeUInt32BE(0xfeedfacf, 0);
	header.writeUInt32BE(2, 12);
	fs.writeFileSync(file, header);
	const check = vi.fn((stage) => stage === "resource_identity" ? description : hardened);
	expect(() => verifyMacosDistribution(assets, identity, check)).toThrow(error);
	expect(check.mock.calls.some(([stage]) => stage === "app_ticket")).toBe(false);
});

test.each([false, true])("inspects executable slices in a universal Mach-O resource (64-bit table: %s)", (wide) => {
	const file = path.join(assets.app, "Contents/Resources/vendor-node");
	const bytes = Buffer.alloc(96);
	bytes.writeUInt32BE(wide ? 0xcafebabf : 0xcafebabe, 0);
	bytes.writeUInt32BE(1, 4);
	if (wide) bytes.writeBigUInt64BE(64n, 16);
	else bytes.writeUInt32BE(64, 16);
	bytes.writeUInt32LE(0xfeedfacf, 64);
	bytes.writeUInt32LE(2, 76);
	fs.writeFileSync(file, bytes);
	fs.writeFileSync(path.join(assets.app, "Contents/Resources/plain-script"), "#!/bin/sh\nexit 0\n");
	fs.symlinkSync("vendor-node", path.join(assets.app, "Contents/Resources/current-node"));
	const check = vi.fn(() => hardened);
	expect(verifyMacosDistribution(assets, identity, check).appSignature).toBe(true);
	const calls = check.mock.calls.filter(([stage]) => stage.startsWith("resource_"));
	expect(calls.map(([stage]) => stage)).toEqual(["resource_signature", "resource_identity"]);
	expect(calls[0][2]).toContain(file);
	expect(calls[0][2].join(" ")).not.toContain("TEAM123456");
	expect(calls[0][2].join(" ")).toContain("certificate leaf[field.1.2.840.113635.100.6.1.13] exists");
});

describe("the programs a Mac Host gets (#4117)", () => {
	const names = ["dure-git-checkout-helper", "hmux", "hmux-runtime"];
	const program = Buffer.alloc(32);
	program.writeUInt32LE(0xfeedfacf, 0);
	program.writeUInt32LE(2, 12);
	const verify = (contents, answer = () => hardened, entitlements = () => ({})) => {
		const check = vi.fn((stage, _command, args) => {
			if (stage !== "host_tools_unpack") return answer(stage, args);
			const folder = path.join(args.at(-1), "host-tools");
			fs.mkdirSync(folder);
			for (const [name, bytes] of Object.entries(contents)) fs.writeFileSync(path.join(folder, name), bytes);
			return "";
		});
		verifyMacosHostTools("tools.tar.gz", check, entitlements);
		return check.mock.calls.slice(1).map(([stage, , args]) => [stage, path.basename(args.at(-1))]);
	};
	const signed = Object.fromEntries(names.map((name) => [name, program]));

	test("each one is checked as the app's own programs are", () => {
		expect(verify(signed)).toEqual(names.flatMap((name) => [["resource_signature", name], ["resource_identity", name]]));
	});

	test("one signed ad hoc, not a Mac program, missing or with an entitlement is refused", () => {
		expect(() => verify(signed, (stage) => {
			if (stage === "resource_signature") throw new Error("ad hoc");
			return hardened;
		})).toThrow("ad hoc");
		expect(() => verify(signed, () => "Signature=adhoc")).toThrow("hardened_runtime_required");
		expect(() => verify({ ...signed, hmux: "#!/bin/sh\n" })).toThrow("host_tools_not_programs");
		expect(() => verify({ hmux: program })).toThrow("host_tools_not_programs");
		expect(() => verify(signed, undefined, () => ({ "keychain-access-groups": ["x"] }))).toThrow("entitlement_leak");
	});
});

test("refuses a truncated Mach-O resource instead of skipping its signature", () => {
	const file = path.join(assets.app, "Contents/Resources/truncated-cli");
	fs.writeFileSync(file, Buffer.from([0xcf, 0xfa, 0xed, 0xfe]));
	const check = vi.fn(() => hardened);
	expect(() => verifyMacosDistribution(assets, identity, check)).toThrow("header_invalid");
	expect(check.mock.calls.some(([stage]) => stage === "app_ticket")).toBe(false);
});

describe("the keychain entitlement in the bundle (#1441)", () => {
	const keychain = Object.freeze({
		"com.apple.application-identifier": "TEAM123456.io.hebbian.ade",
		"keychain-access-groups": ["TEAM123456.io.hebbian.ade"],
	});
	let bundle;
	let profilePath;
	beforeEach(() => {
		const executable = (relative) => {
			const file = path.join(assets.app, relative);
			fs.mkdirSync(path.dirname(file), { recursive: true });
			const header = Buffer.alloc(32);
			header.writeUInt32LE(0xfeedfacf, 0);
			header.writeUInt32LE(2, 12); // MH_EXECUTE
			fs.writeFileSync(file, header, { mode: 0o755 });
			return file;
		};
		bundle = { app: assets.app, executable: executable("Contents/MacOS/dure") };
		executable("Contents/MacOS/hmux-runtime");
		executable("Contents/Resources/resources/dure-cli/bin/node");
		profilePath = path.join(root, "checked.provisionprofile");
		fs.writeFileSync(profilePath, "checked profile bytes");
	});
	const embed = (bytes) => fs.writeFileSync(path.join(assets.app, "Contents/embedded.provisionprofile"), bytes);
	const reading = (byFile) => (file) => byFile[path.relative(assets.app, file)] ?? {};

	test("an entitled release has the entitlement on its main executable only, beside the checked profile", () => {
		embed("checked profile bytes");
		const read = vi.fn(reading({
			"Contents/MacOS/dure": keychain,
			// Vendor-signed Node keeps its own, unrelated entitlements.
			"Contents/Resources/resources/dure-cli/bin/node": { "com.apple.security.cs.allow-jit": true },
		}));
		verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, read);
		expect(read.mock.calls.map(([file]) => path.relative(assets.app, file))).toEqual([
			"Contents/MacOS/dure",
			"Contents/MacOS/hmux-runtime",
			"Contents/Resources/resources/dure-cli/bin/node",
		]);
	});

	test("a sidecar that claims any of it is refused", () => {
		embed("checked profile bytes");
		const read = reading({
			"Contents/MacOS/dure": keychain,
			"Contents/MacOS/hmux-runtime": { "keychain-access-groups": ["TEAM123456.io.hebbian.ade"] },
		});
		expect(() => verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, read)).toThrow(
			"macos_distribution_entitlement_leak: Contents/MacOS/hmux-runtime claims keychain-access-groups",
		);
	});

	test("a main executable without it, or with more, is refused", () => {
		embed("checked profile bytes");
		for (const claimed of [{}, { ...keychain, "com.apple.security.get-task-allow": true }]) {
			expect(() =>
				verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, reading({ "Contents/MacOS/dure": claimed })),
			).toThrow("macos_distribution_entitlements_drift");
		}
	});

	test("a missing or different embedded profile is refused", () => {
		const read = reading({ "Contents/MacOS/dure": keychain });
		expect(() => verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, read)).toThrow("profile_drift");
		embed("another profile");
		expect(() => verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, read)).toThrow("profile_drift");
	});

	test("a release without the entitlement carries none and embeds no profile, as before", () => {
		verifyReleaseEntitlements(bundle, null, reading({}));
		expect(() => verifyReleaseEntitlements(bundle, null, reading({ "Contents/MacOS/dure": keychain }))).toThrow(
			"macos_distribution_entitlements_drift",
		);
		embed("checked profile bytes");
		expect(() => verifyReleaseEntitlements(bundle, null, reading({}))).toThrow("macos_distribution_profile_unexpected");
	});

	test("refuses disable-library-validation on main or nested executables and checks libdure_app.dylib (#4060)", () => {
		const dylibHeader = Buffer.alloc(32);
		dylibHeader.writeUInt32LE(0xfeedfacf, 0);
		dylibHeader.writeUInt32LE(6, 12); // MH_DYLIB
		const appLib = path.join(assets.app, "Contents/Frameworks/libdure_app.dylib");
		fs.mkdirSync(path.dirname(appLib), { recursive: true });
		fs.writeFileSync(appLib, dylibHeader);

		embed("checked profile bytes");
		verifyReleaseEntitlements(bundle, { entitlements: keychain, profilePath }, reading({ "Contents/MacOS/dure": keychain }));

		// Main executable claiming disable-library-validation is always refused.
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({
					"Contents/MacOS/dure": { ...keychain, "com.apple.security.cs.disable-library-validation": true },
				}),
			),
		).toThrow("macos_distribution_library_validation_disabled");

		// Nested executable claiming disable-library-validation is refused.
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({
					"Contents/MacOS/dure": keychain,
					"Contents/MacOS/hmux-runtime": { "com.apple.security.cs.disable-library-validation": true },
				}),
			),
		).toThrow("macos_distribution_library_validation_disabled");

		// Official vendor-signed Node claims disable-library-validation for native addons;
		// it is allowed there, while leaking keychain entitlements is still refused.
		const vendorNodeEntitlements = {
			"com.apple.security.cs.allow-jit": true,
			"com.apple.security.cs.allow-unsigned-executable-memory": true,
			"com.apple.security.cs.disable-library-validation": true,
		};
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({
					"Contents/MacOS/dure": keychain,
					"Contents/Resources/resources/dure-cli/bin/node": vendorNodeEntitlements,
				}),
			),
		).not.toThrow();
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({
					"Contents/MacOS/dure": keychain,
					"Contents/Resources/resources/dure-cli/bin/node": { ...vendorNodeEntitlements, ...keychain },
				}),
			),
		).toThrow("macos_distribution_entitlement_leak");

		// Unentitled releases (expected === null) still refuse disable-library-validation
		// on Dure's own nested executables, and still allow vendor Node's.
		fs.rmSync(path.join(assets.app, "Contents/embedded.provisionprofile"));
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				null,
				reading({
					"Contents/Resources/resources/dure-cli/bin/node": vendorNodeEntitlements,
				}),
			),
		).not.toThrow();
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				null,
				reading({
					"Contents/MacOS/hmux-runtime": { "com.apple.security.cs.disable-library-validation": true },
				}),
			),
		).toThrow("macos_distribution_library_validation_disabled");
		embed("checked profile bytes");

		// Bundled libdure_app.dylib claiming any entitlement is refused.
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({
					"Contents/MacOS/dure": keychain,
					"Contents/Frameworks/libdure_app.dylib": { "com.apple.security.cs.allow-jit": true },
				}),
			),
		).toThrow("macos_distribution_entitlement_leak");

		// verifyMacosDistribution requires both runtime and library-validation on the app
		// in the shared layout, and checks libdure_app.dylib's signature, hardened runtime, and timestamp.
		expect(() => verifyMacosDistribution(assets, identity, vi.fn(() => hardened))).toThrow(
			"macos_distribution_app_library_validation_required",
		);
		const hardenedWithLv = hardened.replace("flags=0x10000(runtime)", "flags=0x12000(library-validation,runtime)");
		const check = vi.fn((stage) => (stage === "app_identity" ? hardenedWithLv : hardened));
		expect(verifyMacosDistribution(assets, identity, check).appSignature).toBe(true);
		expect(check.mock.calls.map(([stage]) => stage)).toEqual([
			"app_signature",
			"app_identity",
			"app_library_signature",
			"app_library_identity",
			"resource_signature",
			"resource_identity",
			"app_ticket",
			"app_gatekeeper",
			"dmg_signature",
		]);
		const libSigCall = check.mock.calls.find(([stage]) => stage === "app_library_signature");
		expect(libSigCall[2]).toContain(appLib);
		expect(libSigCall[2].join(" ")).toContain('certificate leaf[subject.OU] = "TEAM123456"');

		// Symlinked Contents/Frameworks directory is refused.
		const outsideFw = path.join(root, "outside-frameworks");
		fs.mkdirSync(outsideFw);
		fs.writeFileSync(path.join(outsideFw, "libdure_app.dylib"), dylibHeader);
		fs.rmSync(path.join(assets.app, "Contents/Frameworks"), { recursive: true });
		fs.symlinkSync(outsideFw, path.join(assets.app, "Contents/Frameworks"));
		expect(() =>
			verifyReleaseEntitlements(
				bundle,
				{ entitlements: keychain, profilePath },
				reading({ "Contents/MacOS/dure": keychain }),
			),
		).toThrow("macos_distribution_app_library_invalid");
		expect(() => verifyMacosDistribution(assets, identity, check)).toThrow("macos_distribution_app_library_invalid");
	});
});

describe("the copies people receive (#1441)", () => {
	const distributed = () => ({
		...assets,
		app: path.join(root, "bundle", "Dure.app"),
		tarball: path.join(root, "bundle", "Dure.app.tar.gz"),
	});
	// Stand-ins for tar and hdiutil lay out the unpacked and mounted apps.
	const laidOut = (calls, fail) => (stage, command, args) => {
		calls.push([stage, command, args]);
		if (stage === "archive_unpack") fs.mkdirSync(path.join(args[3], "Contents/Resources"), { recursive: true });
		if (stage === "dmg_attach") fs.mkdirSync(path.join(args[5], "Dure.app/Contents/Resources"), { recursive: true });
		if (stage === "dmg_detach") fs.rmSync(path.join(args[1], "Dure.app"), { recursive: true });
		if (fail?.(stage, args)) throw new Error(`${stage}: refused`);
		return hardened;
	};

	test("the app unpacked from the archive as the updater does, and the DMG's app, each pass Apple's acceptance", () => {
		const calls = [];
		verifyDistributedCopies(distributed(), identity, laidOut(calls));
		const [unpack] = calls;
		expect(unpack.slice(1, 2)).toEqual(["tar"]);
		expect(unpack[2]).toEqual(["-xzf", distributed().tarball, "-C", unpack[2][3], "--strip-components", "1"]);
		expect(path.basename(unpack[2][3])).toBe("Dure.app");
		const attach = calls.find(([stage]) => stage === "dmg_attach");
		expect(attach[2]).toEqual(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", attach[2][5], assets.dmg]);
		expect(calls.at(-1).slice(0, 2)).toEqual(["dmg_detach", "hdiutil"]);
		const acceptedOn = (copy) => calls.filter(([, , args]) => args.at(-1) === copy).map(([stage]) => stage);
		for (const copy of [unpack[2][3], path.join(attach[2][5], "Dure.app")])
			expect(acceptedOn(copy)).toEqual(["app_signature", "app_identity", "app_ticket", "app_gatekeeper"]);
		// Nothing is left behind once the volume is detached.
		expect(fs.existsSync(path.dirname(path.dirname(unpack[2][3])))).toBe(false);
	});

	test("a volume that won't detach is left alone, with what it holds", () => {
		const calls = [];
		const stuck = laidOut(calls, (stage) => stage === "dmg_detach");
		verifyDistributedCopies(distributed(), identity, (stage, command, args) => {
			if (stage === "dmg_detach") {
				calls.push([stage, command, args]);
				throw new Error("busy");
			}
			return stuck(stage, command, args);
		});
		const mount = calls.find(([stage]) => stage === "dmg_attach")[2][5];
		expect(fs.existsSync(path.join(mount, "Dure.app"))).toBe(true);
		fs.rmSync(path.dirname(mount), { recursive: true });
	});

	test("a copy that fails acceptance names which copy", () => {
		expect(() =>
			verifyDistributedCopies(distributed(), identity, laidOut([], (stage, args) => stage === "app_gatekeeper" && args.at(-1).includes("/updated/"))),
		).toThrow("macos_distribution_archive_copy_refused: app_gatekeeper: refused");
		expect(() =>
			verifyDistributedCopies(distributed(), identity, laidOut([], (stage, args) => stage === "app_ticket" && args.at(-1).includes("/mount/"))),
		).toThrow("macos_distribution_dmg_copy_refused: app_ticket: refused");
	});
});
