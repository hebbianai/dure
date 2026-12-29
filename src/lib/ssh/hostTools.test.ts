// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const { provision, helper } = vi.hoisted(() => ({ provision: vi.fn(), helper: vi.fn() }));
vi.mock("@/lib/ipc/git", () => ({ prepareRemoteGitCheckoutHelper: helper }));
vi.mock("@/lib/ipc/sessions", () => ({
	prepareTrustedSshTarget: vi.fn(async (_hosts, hostId) => ({ hostId })),
	remoteHmuxProvision: provision,
}));

import { setLang } from "@/lib/i18n";
import { accountSwitchFailureSentence } from "@/lib/agents/accountSwitchFailure";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import { noteHostTools, updateHostTools, useHostToolsNote } from "@/lib/ssh/hostTools";
import type { SpawnReceipt } from "@/lib/ipc/spawn";
import { spawnFailureMessage } from "@/lib/sessions/launch/spawnFailure";
import { managedConversationLaunchFailureMessage } from "@/lib/sessions/managed/managedConversationLaunch";
import { hostToolsFailure, hostToolsWorded } from "@/lib/ssh/hostToolsFailure";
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
		expect(result.current).toEqual({ text: "Downloading Dure's tools…", failed: false });
		act(() => noteHostTools({ ...said, received: 5 * 1024 * 1024, total: 18 * 1024 * 1024 }));
		expect(result.current?.text).toBe("Downloading Dure's tools: 5MB of 18MB");
		expect(other.result.current).toBeUndefined();
		act(() => noteHostTools({ ...said, done: true }));
		expect(result.current).toBeUndefined();
	});

	it("says in one sentence that a download failed until the Host has its tools", async () => {
		const { result } = renderHook(() => useHostToolsNote(host));
		act(() => noteHostTools({ ...said, error: UNREACHABLE }));
		expect(result.current).toEqual({
			text: "Dure's tools for this host couldn't be downloaded from GitHub. Check this computer's internet connection, then try again.",
			failed: true,
		});
		// Any way the tools got there says so, to every window.
		act(() => noteHostTools({ ...said, done: true }));
		expect(result.current).toBeUndefined();
	});

	it("tries again for every tool, and leaves a Host its owner's Hmux", async () => {
		helper.mockRejectedValueOnce(new Error(UNREACHABLE));
		await expect(updateHostTools([host], host)).rejects.toThrow(UNREACHABLE);
		expect(provision).not.toHaveBeenCalled();
		helper.mockResolvedValue("/helper");
		provision.mockRejectedValueOnce(new Error("unreachable host"));
		await expect(updateHostTools([host], host)).rejects.toThrow("unreachable host");
		provision.mockRejectedValueOnce(
			"remote_hmux_provision_install_refused: this box has a hand-installed hmux",
		);
		await updateHostTools([host], host);
		expect(provision).toHaveBeenCalledTimes(2);
		// A helper that fails for its own reason doesn't hold Hmux back.
		helper.mockRejectedValueOnce(new Error("no space left on the host"));
		provision.mockResolvedValueOnce({});
		await expect(updateHostTools([host], host)).rejects.toThrow("no space left on the host");
		expect(provision).toHaveBeenCalledTimes(3);
	});

	it("blames the disk only when it is full, and names any other reason", () => {
		expect(hostToolsFailure("host_tools_disk_full: Dure couldn't keep the downloaded tools: this computer's disk is full")).toEqual({
			message: "Dure couldn't save the tools for this host: this computer's disk is full.",
			step: "Free some space, then try again.",
		});
		const denied =
			"host_tools_not_kept: Dure couldn't keep the downloaded tools on this computer: Permission denied (os error 13)";
		const message = "Dure couldn't save the tools for this host on this computer: Permission denied.";
		expect(hostToolsFailure(denied)).toEqual({ message, step: "Try again." });
		// The row has the button for that step.
		const { result } = renderHook(() => useHostToolsNote(host));
		act(() => noteHostTools({ ...said, error: denied }));
		expect(result.current).toEqual({ text: message, failed: true });
	});

	it("gives every screen of an SSH failure the same sentence and what to do", async () => {
		const wrapped = `remote_git_checkout_capability_unavailable: ${UNREACHABLE}`;
		expect(await sshRefusalOf(wrapped)).toEqual({
			message: "Dure's tools for this host couldn't be downloaded from GitHub.",
			steps: [{ text: "Check this computer's internet connection, then try again." }],
		});
		const said =
			"Dure's tools for this host couldn't be downloaded from GitHub. Check this computer's internet connection, then try again.";
		// A new agent, one that comes back, and one that moves to another account.
		expect(quickDispatchFailureMessage(new Error(UNREACHABLE), null)).toBe(said);
		expect(sessionStartFailureReason(UNREACHABLE)).toBe(said);
		expect(accountSwitchFailureSentence(new Error(wrapped))).toBe(said);
		// A conversation that goes on there.
		expect(managedConversationLaunchFailureMessage(new Error(UNREACHABLE))).toBe(said);
		// One stopped or removed, and one started from a phone.
		expect(hostToolsWorded(wrapped)).toEqual(new Error(said));
		expect(hostToolsWorded("other")).toBe("other");
		expect(
			spawnFailureMessage({
				state: "failed",
				steps: [{ status: "failed", error: { message: wrapped } }],
			} as unknown as SpawnReceipt),
		).toBe(said);
		expect(hostToolsFailure("remote_hmux_provision_probe_failed: x")).toBeUndefined();
	});
});
