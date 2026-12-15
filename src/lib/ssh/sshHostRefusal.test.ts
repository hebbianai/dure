import { beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import type { SshHostRefusal } from "@/lib/ipc";

const mocks = vi.hoisted(() => ({
	sshHostRefusal: vi.fn(),
	backendSupports: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({
	BACKEND_FEATURES: { sshHostRefusal: "ssh.host-refusal-v1" },
	backendSupports: mocks.backendSupports,
	sshHostRefusal: mocks.sshHostRefusal,
}));

import {
	isSshRefusal,
	noteSshRetry,
	sshFailureText,
	sshRefusalOf,
	sshRefusalText,
	sshRefusalView,
} from "./sshHostRefusal";

const CONNECT = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -- db.corp";
const TEXT = `remote_hmux_host_untrusted: db.corp has no enrolled known_hosts key. Connect once with \`${CONNECT}\`, check and accept its host key, then try again`;
const host = { name: "db.corp", jumpHost: false };
const unknown: SshHostRefusal = { ...host, reason: "unknown", connect: CONNECT };

beforeEach(() => {
	setLang("en");
	mocks.backendSupports.mockReset().mockResolvedValue(true);
	mocks.sshHostRefusal.mockReset().mockResolvedValue(unknown);
});

describe("sshRefusalOf", () => {
	it("words the refusal from its parts, also behind a caller's own context", async () => {
		const text = `git: ${TEXT}`;
		expect(await sshRefusalOf(new Error(text))).toEqual({
			message:
				"This computer has no trusted key for “db.corp”, so Dure didn't log in.",
			steps: [expect.objectContaining({ command: CONNECT })],
			askName: "db.corp",
		});
		expect(mocks.sshHostRefusal).toHaveBeenCalledWith(text);
	});

	it("never asks about another failure", async () => {
		expect(isSshRefusal("connect db.corp:22: timed out")).toBe(false);
		expect(await sshRefusalOf("connect db.corp:22: timed out")).toBeNull();
		expect(mocks.backendSupports).not.toHaveBeenCalled();
	});

	it.each([
		["a backend without the command", () => mocks.backendSupports.mockResolvedValue(false)],
		["a refusal from an earlier run", () => mocks.sshHostRefusal.mockResolvedValue(null)],
		["a failed lookup", () => mocks.sshHostRefusal.mockRejectedValue(new Error("gone"))],
	])("keeps the backend's own sentence for %s", async (_case, arrange) => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		arrange();
		expect(await sshRefusalOf(TEXT)).toBeNull();
		expect(await sshFailureText(TEXT)).toBe(TEXT);
		warn.mockRestore();
	});

	it("puts each command on its own line where there is room for text only", async () => {
		const lines = (await sshFailureText(TEXT)).split("\n");
		expect(lines).toHaveLength(3);
		expect(lines[2]).toBe(CONNECT);
	});
});

describe("sshRefusalView", () => {
	const refusals: SshHostRefusal[] = [
		unknown,
		{ ...host, reason: "certificateAuthority", connect: CONNECT },
		{ ...host, reason: "knownHostsCommand", connect: CONNECT },
		{ ...host, reason: "notKept", connect: CONNECT },
		{ ...host, reason: "revoked" },
		{ ...host, reason: "shownRevoked" },
		{ ...host, reason: "unreadable", detail: "ssh-keygen: not found" },
		{ ...host, reason: "anotherType", shown: "ED25519", known: ["RSA"], connect: CONNECT },
		{ ...host, reason: "anotherType", shown: null, known: ["RSA"], connect: CONNECT },
		{
			...host,
			reason: "changed",
			onFile: [
				{ file: "/h/known_hosts", lines: [3], forget: "ssh-keygen -R db.corp -f /h/known_hosts" },
				{ file: "/etc/ssh/ssh_known_hosts", lines: [1, 9], forget: null },
			],
			connect: CONNECT,
		},
	];

	it.each(["en", "ko", "ja", "zh", "es", "fr", "pt"] as const)(
		"fills every text in %s",
		(lang) => {
			setLang(lang);
			for (const refusal of refusals) {
				const { message, steps, notes = [] } = sshRefusalView(refusal, "SHA256:x");
				for (const text of [message, ...steps.flatMap((step) => [step.text, step.textToOpen ?? ""]), ...notes]) {
					expect(text).not.toMatch(/ssh\.refusal\.|[{}]/);
				}
				expect(message).toContain("db.corp");
			}
		},
	);

	it("asks whoever runs the server before it removes a changed key", () => {
		const { steps } = sshRefusalView({
			...host,
			reason: "changed",
			onFile: [
				{ file: "/h/known_hosts", lines: [3, 7], forget: "ssh-keygen -R db.corp -f /h/known_hosts" },
				{ file: "/etc/ssh/ssh_known_hosts", lines: [1], forget: null },
			],
			connect: CONNECT,
		});
		expect(steps.map((step) => step.command)).toEqual([
			undefined,
			"ssh-keygen -R db.corp -f /h/known_hosts",
			undefined,
			CONNECT,
		]);
		expect(steps[0]?.text).toMatch(/^First ask whoever runs the server whether its key was changed/);
		expect(steps[1]?.text).toContain("/h/known_hosts (lines 3, 7)");
		expect(steps[2]?.text).toContain("/etc/ssh/ssh_known_hosts (line 1)");
	});

	it("names no step for a key the person accepted in Dure, which the new key replaces once accepted", () => {
		const { steps } = sshRefusalView({
			...host,
			reason: "changed",
			onFile: [
				{ file: "/h/.dure/ssh/known_hosts", lines: [1], forget: null, keptBy: "dure" },
			],
			connect: CONNECT,
		});
		expect(steps.map((step) => step.command)).toEqual([undefined, CONNECT]);
		expect(steps.map((step) => step.text).join(" ")).not.toContain(".dure");
	});

	it("says where ssh would forget the new key before it offers the command", () => {
		const { steps } = sshRefusalView({
			...host,
			reason: "changed",
			onFile: [
				{ file: "/h/.dure/ssh/known_hosts", lines: [1], forget: null, keptBy: "dure" },
			],
			connect: CONNECT,
			keepsKeys: false,
		});
		expect(steps.map((step) => step.command)).toEqual([undefined, undefined, CONNECT]);
		expect(steps[1]?.text).toMatch(/keeps no known_hosts file/);
	});

	it("says what else it can be only when a retry brought the refusal back", async () => {
		const text =
			"ssh host key rejected: db.corp:22 offered an SSH host key that is not trusted for it (SHA256:x). db.corp showed …";
		mocks.sshHostRefusal.mockResolvedValue({
			...host,
			reason: "anotherType",
			shown: "ED25519",
			known: ["RSA"],
			connect: CONNECT,
		});
		expect((await sshRefusalOf(text))?.notes).toHaveLength(1);
		noteSshRetry("timed out");
		noteSshRetry(new Error(text));
		const back = await sshRefusalOf(text);
		expect(back?.notes).toHaveLength(2);
		expect(back?.notes?.[1]).toMatch(/may be on file under another name.*Compare the key SHA256:x with/s);
	});

	it("says what the button does where the command is opened, not shown", () => {
		expect(sshRefusalText(sshRefusalView(unknown), { opened: true })).toBe(
			"This computer has no trusted key for “db.corp”, so Dure didn't log in.\nOpen the command in a terminal, compare the key it shows with the server's and answer yes.",
		);
	});

	it("tells a jump host from the Host itself", () => {
		const { message } = sshRefusalView({ ...unknown, name: "gate", jumpHost: true });
		expect(message).toContain("“gate” (jump host)");
	});

	it("names a key Dure can ask about on a card only for the Host's own unknown key", () => {
		expect(sshRefusalView(unknown).askName).toBe("db.corp");
		// A jump host's key, and one a certificate authority or a command
		// vouches for, stay with the terminal.
		expect(sshRefusalView({ ...unknown, jumpHost: true }).askName).toBeUndefined();
		expect(sshRefusalView({ ...unknown, reason: "certificateAuthority" }).askName).toBeUndefined();
		expect(sshRefusalView({ ...unknown, reason: "knownHostsCommand" }).askName).toBeUndefined();
	});
});
