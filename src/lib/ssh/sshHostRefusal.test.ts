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
		{ ...host, reason: "unreadable", detail: "ssh-keygen: not found" },
	];

	it.each(["en", "ko", "ja", "zh", "es", "fr", "pt"] as const)(
		"fills every text in %s",
		(lang) => {
			setLang(lang);
			for (const refusal of refusals) {
				const { message, steps } = sshRefusalView(refusal);
				for (const text of [message, ...steps.flatMap((step) => [step.text, step.textToOpen ?? ""])]) {
					expect(text).not.toMatch(/ssh\.refusal\.|[{}]/);
				}
				expect(message).toContain("db.corp");
			}
		},
	);

	it("says what the button does where the command is opened, not shown", () => {
		expect(sshRefusalText(sshRefusalView(unknown), { opened: true })).toBe(
			"This computer has no trusted key for “db.corp”, so Dure didn't log in.\nOpen the command in a terminal, compare the key it shows with the server's and answer yes.",
		);
	});

	it("tells a jump host from the Host itself", () => {
		const { message } = sshRefusalView({ ...unknown, name: "gate", jumpHost: true });
		expect(message).toContain("“gate” (jump host)");
	});
});
