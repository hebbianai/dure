import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import {
	allows,
	keychainGroup,
	PROFILE_MINIMUM_DAYS,
	provisioningProblems,
	provisioningRefusal,
	readEntitlements,
	readProvisioningProfile,
	releaseEntitlementMode,
} from "./macos-provisioning.mjs";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const team = "TEAM123456";
const appEntitlements = Object.freeze({
	"com.apple.application-identifier": `${team}.io.hebbian.ade`,
	"com.apple.developer.team-identifier": team,
	"keychain-access-groups": [`${team}.io.hebbian.ade`],
});
const now = new Date("2026-12-13T00:00:00Z");
const daysFromNow = (days) => new Date(now.getTime() + days * 24 * 60 * 60 * 1000);

/** A Developer ID profile for the release, as Apple makes one. */
function profile(overrides = {}) {
	return {
		platforms: ["OSX"],
		provisionsAllDevices: true,
		teams: [team],
		entitlements: {
			"com.apple.application-identifier": `${team}.io.hebbian.ade`,
			"com.apple.developer.team-identifier": team,
			"keychain-access-groups": [`${team}.*`],
		},
		expiration: daysFromNow(18 * 365),
		certificates: ["AB12"],
		...overrides,
	};
}

function problems(overrides = {}, request = {}) {
	return provisioningProblems({
		profile: profile(overrides),
		team,
		bundleIdentifier: "io.hebbian.ade",
		entitlements: appEntitlements,
		now,
		...request,
	});
}

describe("the release entitlement switch", () => {
	test("only the profile secret turns the entitlement on", () => {
		expect(releaseEntitlementMode({ profileConfigured: true }).entitled).toBe(true);
		expect(
			releaseEntitlementMode({ profileConfigured: true, switchValue: "on" }).entitled,
		).toBe(true);
		const before = releaseEntitlementMode({ profileConfigured: false });
		expect(before.entitled).toBe(false);
		expect(before.summary).toContain("APPLE_PROVISIONING_PROFILE is not set");
	});

	test("off goes back to the unentitled build even with the secret", () => {
		const off = releaseEntitlementMode({ profileConfigured: true, switchValue: "off" });
		expect(off.entitled).toBe(false);
		expect(off.summary).toContain("DURE_RELEASE_ENTITLEMENTS is off");
	});

	test("a value that is neither on nor off is refused, not read as either", () => {
		for (const value of ["false", "OFF", "0", "no", " off"]) {
			expect(() =>
				releaseEntitlementMode({ profileConfigured: true, switchValue: value }),
			).toThrow(/release_entitlement_switch_invalid/);
		}
	});
});

describe("what a profile allows", () => {
	test("a team wildcard allows that team's groups only", () => {
		expect(allows([`${team}.*`], [`${team}.io.hebbian.ade`])).toBe(true);
		expect(allows([`${team}.*`], ["OTHER12345.io.hebbian.ade"])).toBe(false);
		expect(allows([`${team}.io.hebbian.ade`], [`${team}.io.hebbian.ade`])).toBe(true);
		expect(allows([`${team}.io.hebbian.adex`], [`${team}.io.hebbian.ade`])).toBe(false);
	});

	test("every claimed item needs a grant, and a missing grant allows nothing", () => {
		expect(allows([`${team}.a`], [`${team}.a`, `${team}.b`])).toBe(false);
		expect(allows(undefined, [`${team}.a`])).toBe(false);
		expect(allows(`${team}.*`, [`${team}.a`])).toBe(false);
		expect(allows(undefined, team)).toBe(false);
	});

	test("the access group is the first listed one, or else the App ID", () => {
		expect(keychainGroup(appEntitlements)).toBe(`${team}.io.hebbian.ade`);
		const { "keychain-access-groups": _groups, ...appOnly } = appEntitlements;
		expect(keychainGroup(appOnly)).toBe(`${team}.io.hebbian.ade`);
	});
});

describe("a profile the release accepts", () => {
	test("a Developer ID profile for the App ID with years left passes", () => {
		expect(problems()).toEqual([]);
		expect(problems({}, { certificate: "AB12" })).toEqual([]);
	});

	test("each wrong profile is refused with what is wrong", () => {
		const cases = [
			[{ platforms: ["iOS"] }, "not a macOS profile"],
			[{ provisionsAllDevices: false }, "not a Developer ID profile"],
			[{ teams: ["OTHER12345"] }, "belongs to team OTHER12345"],
			[
				{
					entitlements: {
						...profile().entitlements,
						"com.apple.application-identifier": `${team}.*`,
					},
				},
				`its App ID is ${team}.*`,
			],
			[
				{
					entitlements: {
						...profile().entitlements,
						"keychain-access-groups": [`${team}.io.hebbian.other`],
					},
				},
				"does not authorize keychain-access-groups",
			],
			[
				{
					entitlements: {
						"com.apple.application-identifier": `${team}.io.hebbian.ade`,
						"com.apple.developer.team-identifier": team,
					},
				},
				"does not authorize keychain-access-groups",
			],
		];
		for (const [overrides, expected] of cases) {
			expect(problems(overrides).join("\n")).toContain(expected);
		}
	});

	test("a profile with less than a year left is refused, and an expired one", () => {
		expect(problems({ expiration: daysFromNow(PROFILE_MINIMUM_DAYS) })).toEqual([]);
		for (const days of [PROFILE_MINIMUM_DAYS - 1, 30, -1]) {
			expect(problems({ expiration: daysFromNow(days) }).join("\n")).toMatch(
				/expires on \d{4}-\d{2}-\d{2}, in -?\d+ days; a release needs at least 365/,
			);
		}
		expect(problems({ expiration: new Date("not a date") }).join("\n")).toContain(
			"unreadable date",
		);
	});

	test("the signing certificate must be listed once the runner holds it", () => {
		expect(problems({}, { certificate: "CD34" }).join("\n")).toContain(
			"does not list the Developer ID Application certificate",
		);
	});

	test("the microphone needs no profile, and any other entitlement the profile lacks is refused", () => {
		const microphone = { ...appEntitlements, "com.apple.security.device.audio-input": true };
		expect(problems({}, { entitlements: microphone })).toEqual([]);
		const camera = { ...microphone, "com.apple.security.device.camera": true };
		expect(problems({}, { entitlements: camera })).toEqual([
			"it does not authorize com.apple.security.device.camera = true",
		]);
	});

	test("an entitlements file for another team is refused before the profile", () => {
		expect(problems({}, { team: "OTHER12345" }).join("\n")).toContain(
			"the entitlements file names the App ID TEAM123456.io.hebbian.ade, but this release signs as OTHER12345.io.hebbian.ade",
		);
	});

	test("the refusal names each problem and the way to the maintainer steps", () => {
		const message = provisioningRefusal(["one", "two"]);
		expect(message).toMatch(/^macos_provisioning_profile_refused/);
		expect(message).toContain("- one\n- two");
		expect(message).toContain("releasing.md#keychain-entitlement");
		expect(message).toContain("DURE_RELEASE_ENTITLEMENTS=off");
	});
});

describe.runIf(process.platform === "darwin")("reading on macOS", () => {
	test("the release's entitlements file asks for the App ID's own group and the microphone only", () => {
		const entitlements = readEntitlements(
			path.join(repo, "src-tauri/macos-release.entitlements"),
		);
		expect(entitlements).toEqual({
			"com.apple.application-identifier": "8L5WFHS4F9.io.hebbian.ade",
			"com.apple.developer.team-identifier": "8L5WFHS4F9",
			"keychain-access-groups": ["8L5WFHS4F9.io.hebbian.ade"],
			"com.apple.security.device.audio-input": true,
		});
	});

	test("a profile's fields and certificate fingerprints are read from its property list", () => {
		const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-provisioning-"));
		try {
			const certificate = Buffer.from("not a real certificate");
			const xml = path.join(root, "profile.plist");
			fs.writeFileSync(
				xml,
				`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>DeveloperCertificates</key><array><data>${certificate.toString("base64")}</data></array>
<key>Entitlements</key><dict>
<key>com.apple.application-identifier</key><string>${team}.io.hebbian.ade</string>
<key>keychain-access-groups</key><array><string>${team}.*</string></array>
</dict>
<key>ExpirationDate</key><date>2044-12-13T00:00:00Z</date>
<key>Platform</key><array><string>OSX</string></array>
<key>ProvisionsAllDevices</key><true/>
<key>TeamIdentifier</key><array><string>${team}</string></array>
</dict></plist>`,
			);
			const read = readThroughStandInSecurity(xml);
			expect(read).toEqual({
				platforms: ["OSX"],
				provisionsAllDevices: true,
				teams: [team],
				entitlements: {
					"com.apple.application-identifier": `${team}.io.hebbian.ade`,
					"keychain-access-groups": [`${team}.*`],
				},
				expiration: new Date("2044-12-13T00:00:00Z"),
				certificates: [
					createHash("sha1").update(certificate).digest("hex").toUpperCase(),
				],
			});
		} finally {
			fs.rmSync(root, { recursive: true, force: true });
		}
	});
});

describe.runIf(process.platform === "darwin")("a profile that can't be read in full", () => {
	const fields = {
		DeveloperCertificates: "<array><data>bm90IGEgcmVhbCBjZXJ0aWZpY2F0ZQ==</data></array>",
		Entitlements: `<dict><key>com.apple.application-identifier</key><string>${team}.io.hebbian.ade</string></dict>`,
		ExpirationDate: "<date>2044-12-13T00:00:00Z</date>",
		Platform: "<array><string>OSX</string></array>",
		ProvisionsAllDevices: "<true/>",
		TeamIdentifier: `<array><string>${team}</string></array>`,
	};
	const plistOf = (entries) =>
		`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CreationDate</key><date>2026-12-13T00:00:00Z</date>
<key>DER-Encoded-Profile</key><data>bm90IGEgcmVhbCBwcm9maWxl</data>
${Object.entries(entries)
	.map(([key, value]) => `<key>${key}</key>${value}`)
	.join("\n")}
</dict></plist>`;
	const readFrom = (entries, options) => {
		const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-provisioning-"));
		try {
			const xml = path.join(root, "profile.plist");
			fs.writeFileSync(xml, plistOf(entries));
			return readThroughStandInSecurity(xml, options);
		} finally {
			fs.rmSync(root, { recursive: true, force: true });
		}
	};

	test("a plutil that gives no JSON extract still reads every part (macOS 15)", () => {
		const read = readFrom(fields, { plutilRefusesJsonExtract: true });
		expect(read).toMatchObject({
			platforms: ["OSX"],
			provisionsAllDevices: true,
			teams: [team],
			entitlements: { "com.apple.application-identifier": `${team}.io.hebbian.ade` },
			expiration: new Date("2044-12-13T00:00:00Z"),
		});
		expect(read.certificates).toHaveLength(1);
	});

	test("what plutil says on standard output, as macOS 15's does, reaches the error", () => {
		expect(() => readFrom(fields, { plutilSaysOnStandardOutput: "TeamIdentifier" })).toThrow(
			/^its TeamIdentifier could not be read: .*said on standard output/s,
		);
	});

	test("a missing part is an error that names it, never an empty value", () => {
		for (const key of Object.keys(fields)) {
			const { [key]: _missing, ...rest } = fields;
			expect(() => readFrom(rest), key).toThrow(new RegExp(`^its ${key} could not be read: .*${key}`, "s"));
		}
	});

	test("a part of another type is an error that names it", () => {
		const wrong = [
			["Platform", "<string>OSX</string>"],
			["TeamIdentifier", "<array><integer>1</integer></array>"],
			["Entitlements", "<array><string>keychain-access-groups</string></array>"],
			["ProvisionsAllDevices", "<string>yes</string>"],
			// A raw read would print each of these and pass it.
			["ProvisionsAllDevices", "<string>true</string>"],
			["ExpirationDate", "<string>never</string>"],
			["ExpirationDate", "<string>2099-01-01</string>"],
			["ExpirationDate", "<integer>12345</integer>"],
			["DeveloperCertificates", "<data>bm90IGEgbGlzdA==</data>"],
			["DeveloperCertificates", "<dict><key>one</key><data>bm90IGEgbGlzdA==</data></dict>"],
			["DeveloperCertificates", "<array><string>bm90IGRhdGE=</string></array>"],
			["DeveloperCertificates", "<array/>"],
		];
		for (const [key, value] of wrong) {
			expect(() => readFrom({ ...fields, [key]: value }), `${key} ${value}`).toThrow(`its ${key} could not be read: `);
		}
	});

	test("every certificate the profile lists is read", () => {
		const two = "<array><data>Zmlyc3Q=</data><data>c2Vjb25k</data></array>";
		const sha1 = (text) => createHash("sha1").update(text).digest("hex").toUpperCase();
		expect(readFrom({ ...fields, DeveloperCertificates: two }).certificates).toEqual([sha1("first"), sha1("second")]);
	});

	test("a part is never judged on another part's fragment, even when plutil fails without saying so", () => {
		// TeamIdentifier's extract writes nothing and exits 0; Platform's
		// fragment, read just before, holds ["OSX"].
		expect(() => readFrom(fields, { plutilQuietlyWritesNothingFor: "TeamIdentifier" })).toThrow(
			/^its TeamIdentifier could not be read: /,
		);
	});

	test("an envelope security cms can't open says so, with what it said", () => {
		expect(() => readFrom(fields, { securityFails: true })).toThrow(
			/^it is not a provisioning profile Apple signed: security cms could not read it: .*not a CMS message/s,
		);
	});
});

/** `readProvisioningProfile` on a property list that a stand-in `security`
 * hands over as if it came out of Apple's signed envelope: making a real one
 * needs Apple's signature. `plutilRefusesJsonExtract` puts a plutil in front
 * that fails every `-extract <key> json` and says so on standard output, as
 * macOS 15's does for a profile, which always holds dates and data;
 * `plutilSaysOnStandardOutput` names a key whose extract fails with a message
 * on standard output only; `plutilQuietlyWritesNothingFor` names a key whose
 * extract writes nothing and still exits 0; `securityFails` makes
 * `security cms` fail. */
function readThroughStandInSecurity(
	xml,
	{
		plutilRefusesJsonExtract = false,
		plutilSaysOnStandardOutput = "",
		plutilQuietlyWritesNothingFor = "",
		securityFails = false,
	} = {},
) {
	const bin = fs.mkdtempSync(path.join(os.tmpdir(), "dure-stand-in-security-"));
	const original = process.env.PATH;
	try {
		// security cms -D -i <profile> -o <out>: the out path is the 6th argument.
		const security = securityFails
			? `#!/bin/sh\necho "security: not a CMS message" >&2\nexit 1\n`
			: `#!/bin/sh\ncp "${xml}" "$6"\n`;
		fs.writeFileSync(path.join(bin, "security"), security, { mode: 0o755 });
		if (plutilQuietlyWritesNothingFor) {
			fs.writeFileSync(
				path.join(bin, "plutil"),
				`#!/bin/sh\nif [ "$1" = -extract ] && [ "$2" = ${plutilQuietlyWritesNothingFor} ]; then\n  exit 0\nfi\nexec /usr/bin/plutil "$@"\n`,
				{ mode: 0o755 },
			);
		}
		if (plutilSaysOnStandardOutput) {
			fs.writeFileSync(
				path.join(bin, "plutil"),
				`#!/bin/sh\nif [ "$1" = -extract ] && [ "$2" = ${plutilSaysOnStandardOutput} ]; then\n  echo "$2: what plutil said on standard output"\n  exit 1\nfi\nexec /usr/bin/plutil "$@"\n`,
				{ mode: 0o755 },
			);
		}
		if (plutilRefusesJsonExtract) {
			fs.writeFileSync(
				path.join(bin, "plutil"),
				`#!/bin/sh\nif [ "$1" = -extract ] && [ "$3" = json ]; then\n  echo "$6: invalid object in plist for destination format"\n  exit 1\nfi\nexec /usr/bin/plutil "$@"\n`,
				{ mode: 0o755 },
			);
		}
		process.env.PATH = `${bin}:${original}`;
		return readProvisioningProfile("unused.provisionprofile", path.join(bin, "out.plist"));
	} finally {
		process.env.PATH = original;
		fs.rmSync(bin, { recursive: true, force: true });
	}
}
