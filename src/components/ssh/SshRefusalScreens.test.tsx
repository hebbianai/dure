// @vitest-environment jsdom
// Each screen over a backend that refuses the Host, stubbed only where the app
// calls it, so a screen that loses the notice fails here.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), ensure: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
	invoke: mocks.invoke,
	Channel: class {},
	convertFileSrc: (path: string) => path,
	isTauri: () => true,
}));
vi.mock("@/components/ssh/useSshHostDialogsState", () => ({
	useAddRemoteProjectDialogState: () => ({ host: HOST, ensureProjectForPath: mocks.ensure }),
}));

import { FileTree } from "@/components/files/FileTree";
import { GitAvailabilityNotice } from "@/components/scm/GitAvailabilityNotice";
import { GitFailureNote } from "@/components/scm/GitFailureNote";
import { AddRemoteProjectDialog } from "@/components/ssh/SshHostDialogs";
import { setLang } from "@/lib/i18n";
import { actionError } from "@/lib/scm/desktopGit";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const HOST = { id: "h", registrationGeneration: "g", name: "H", host: "h.test", port: 22, user: "dev", auth: "auto" } as SshHostConfig;
const COMMAND = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -l dev -- h.test";
const TEXT = `remote_hmux_host_untrusted: h.test has no enrolled known_hosts key. Connect once with \`${COMMAND}\`, check and accept its host key, then try again`;
const REASON = "This computer has no trusted key for “h.test”, so Dure didn't log in.";
let trusted: boolean;
let browsed: unknown[];

beforeEach(() => {
	setLang("en");
	trusted = false;
	browsed = [];
	useStore.setState({ sshHosts: [HOST] });
	mocks.ensure.mockReset().mockResolvedValue({ id: "p" });
	mocks.invoke.mockReset().mockImplementation(async (command: string, args: Record<string, unknown>) => {
		if (command === "app_caps") return { protocolVersion: 1, features: ["ssh.host-refusal-v1"] };
		if (command === "ssh_host_refusal") {
			return String(args.text).includes(TEXT)
				? { name: "h.test", jumpHost: false, reason: "unknown", connect: COMMAND }
				: null;
		}
		if (command === "ssh_browse_directory") {
			browsed.push(args.path ?? null);
			if (!trusted) throw TEXT;
			const path = args.path ?? "/home/dev";
			return { path, isRepo: false, entries: [{ name: `in ${path}`, path: `${path}/x`, isDir: true, isRepo: false }] };
		}
		if (command.startsWith("ssh_")) throw TEXT;
		return null;
	});
});
afterEach(cleanup);

const expectNotice = async () => {
	expect(await screen.findByText(REASON)).toBeTruthy();
	expect(screen.getByRole("button", { name: `Copy ${COMMAND}` })).toBeTruthy();
	expect(screen.queryByText(/remote_hmux_host_untrusted/)).toBeNull();
};

it("the Files sidebar", async () => {
	render(<FileTree cwd="/srv" source="ssh" hostId="h" onOpenFile={vi.fn()} />);
	await expectNotice();
});

it("a git pane whose Host cannot be asked", async () => {
	const recheck = vi.fn();
	render(<GitAvailabilityNotice state={{ status: "unknown", detail: TEXT }} recheck={recheck} hostName="H" />);
	await expectNotice();
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(recheck).toHaveBeenCalledOnce();
});

it("a commit or a sync", async () => {
	render(<GitFailureNote failure={actionError("commit", TEXT)} />);
	await expectNotice();
});

it("the folder browser, which then opens its first folder", async () => {
	render(<AddRemoteProjectDialog hostId="h" onClose={vi.fn()} />);
	await expectNotice();
	trusted = true;
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(await screen.findByText("in /home/dev")).toBeTruthy();
	expect(screen.getByRole<HTMLInputElement>("textbox").value).toContain("/home/dev");
});

it("the folder browser asks again for the folder that was refused", async () => {
	render(<AddRemoteProjectDialog hostId="h" onClose={vi.fn()} />);
	await expectNotice();
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "/srv/app/" } });
	await waitFor(() => expect(browsed).toHaveLength(2));
	await expectNotice();
	trusted = true;
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(await screen.findByText(/^in \/srv\/app/)).toBeTruthy();
	expect(browsed[2]).toBe(browsed[1]);
	fireEvent.click(screen.getByRole("button", { name: "Open this folder as project" }));
	await waitFor(() => expect(mocks.ensure).toHaveBeenCalledWith(browsed[1], "h"));
});
