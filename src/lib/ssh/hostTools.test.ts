// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const provision = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/sessions", () => ({
	prepareTrustedSshTarget: vi.fn(async (_hosts, hostId) => ({ hostId })),
	remoteHmuxProvision: provision,
}));

import { setLang } from "@/lib/i18n";
import { accountSwitchFailureSentence } from "@/lib/agents/accountSwitchFailure";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import { noteHostTools, updateHostTools, useHostToolsNote } from "@/lib/ssh/hostTools";
import { hostToolsFailure } from "@/lib/ssh/hostToolsFailure";
import { sshRefusalOf } from "@/lib/ssh/sshHostRefusal";
import { sessionStartFailureReason } from "@/lib/terminal/terminalRecoveryFailure";

const host = { id: "h1", name: "box", host: "10.0.0.1", port: 22, user: "dev" } as SshHostConfig;
const at = { host: "10.0.0.1", port: 22, user: "dev" };
const said = { ...at, done: false, received: 0, total: null, error: null };
const UNREACHABLE = "host_tools_unreachable: Dure couldn't download this Host's tools from GitHub: timed out";

describe("a Host's tools", () => {
	beforeEach(() => {
		setLang("en");
		noteHostTools({ ...said, done: true });
	});

	it("shows how far the download is on its own Host, and nothing once done", () => {
		const { result } = renderHook(() => useHostToolsNote(host));
		const other = renderHook(() => useHostToolsNote({ ...host, user: "root" }));
		expect(result.current).toBeUndefined();
		act(() => noteHostTools(said));
		expect(result.current).toEqual({ text: "Downloading its tools…", failed: false });
		act(() => noteHostTools({ ...said, received: 5 * 1024 * 1024, total: 18 * 1024 * 1024 }));
		expect(result.current?.text).toBe("Downloading its tools: 5MB of 18MB");
		expect(other.result.current).toBeUndefined();
		act(() => noteHostTools({ ...said, done: true }));
		expect(result.current).toBeUndefined();
	});

	it("says in one sentence that a download failed until the Host has its tools", async () => {
		const { result } = renderHook(() => useHostToolsNote(host));
		act(() => noteHostTools({ ...said, error: UNREACHABLE }));
		expect(result.current).toEqual({
			text: "This host's tools couldn't be downloaded from GitHub.",
			failed: true,
		});
		provision.mockRejectedValueOnce(new Error("unreachable host"));
		await act(() => updateHostTools([host], host).catch(() => {}));
		expect(result.current?.failed).toBe(true);
		provision.mockResolvedValueOnce({});
		await act(() => updateHostTools([host], host));
		expect(result.current).toBeUndefined();
	});

	it("gives every screen of an SSH failure the same sentence and what to do", async () => {
		const wrapped = `remote_git_checkout_capability_unavailable: ${UNREACHABLE}`;
		expect(await sshRefusalOf(wrapped)).toEqual({
			message: "This host's tools couldn't be downloaded from GitHub.",
			steps: [{ text: "Check this computer's internet connection, then try again." }],
		});
		const said =
			"This host's tools couldn't be downloaded from GitHub. Check this computer's internet connection, then try again.";
		// A new agent, one that comes back, and one that moves to another account.
		expect(quickDispatchFailureMessage(new Error(UNREACHABLE), null)).toBe(said);
		expect(sessionStartFailureReason(UNREACHABLE)).toBe(said);
		expect(accountSwitchFailureSentence(new Error(wrapped))).toBe(said);
		expect(hostToolsFailure("remote_hmux_provision_probe_failed: x")).toBeUndefined();
	});
});
