// @vitest-environment jsdom
// The screens a person meets a refused Host on first, over a backend stubbed only
// where the app calls it: one of them that loses the notice fails here.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	ensure: vi.fn(),
	host: undefined as SshHostConfig | undefined,
	typed: vi.fn(),
	connect: vi.fn(),
}));
vi.mock("@/lib/ipc/dureWorkspaceEnvironment", () => ({
	listEnvironments: async () => ({ resumeAvailable: true, environments: [ENVIRONMENT] }),
}));
vi.mock("@/lib/environments/connectWorkspaceEnvironment", async (original) => ({
	...(await original<typeof import("@/lib/environments/connectWorkspaceEnvironment")>()),
	connectWorkspaceEnvironment: mocks.connect,
}));
vi.mock("@/lib/workspace/dock/typedCommandTerminal", () => ({ typedCommandTerminal: mocks.typed }));
vi.mock("@tauri-apps/api/core", () => ({
	invoke: mocks.invoke,
	Channel: class {},
	convertFileSrc: (path: string) => path,
	isTauri: () => true,
}));
vi.mock("@/components/ssh/useSshHostDialogsState", () => ({
	useAddRemoteProjectDialogState: () => ({ host: mocks.host ?? HOST, addServerProject: mocks.ensure }),
}));

import { FileTree } from "@/components/files/FileTree";
import { GitAvailabilityNotice } from "@/components/scm/GitAvailabilityNotice";
import { GitFailureNote } from "@/components/scm/GitFailureNote";
import { EnvironmentsPage } from "@/components/settings/EnvironmentsPage";
import { AddRemoteProjectDialog } from "@/components/ssh/SshHostDialogs";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { WorkspaceEnvironmentConnectError } from "@/lib/environments/connectWorkspaceEnvironment";
import type { WorkspaceEnvironment } from "@/lib/environments/workspaceEnvironmentContract";
import { setLang } from "@/lib/i18n";
import { actionError } from "@/lib/scm/desktopGit";
import * as toasts from "@/lib/toast";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const HOST = { id: "h", registrationGeneration: "g", name: "H", host: "h.test", port: 22, user: "dev", auth: "auto" } as SshHostConfig;
const ENVIRONMENT = {
	id: `env-${"a".repeat(64)}`, revision: 2, name: "task-42", projectPath: "/repo", recipeId: "vm", recipeName: "VM",
	status: "running", error: null, createdAtMs: 1, updatedAtMs: 2, canSuspend: false,
	connection: { host: "h.test", port: 22, user: "dev", keyPath: null, projectRoot: "/srv/app" },
} as WorkspaceEnvironment;
const COMMAND = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -l dev -- h.test";
const TEXT = `remote_hmux_host_untrusted: h.test has no enrolled known_hosts key. Connect once with \`${COMMAND}\`, check and accept its host key, then try again`;
const REASON = "This computer has no trusted key for “h.test”, so Dure didn't log in.";
let trusted: boolean;
let browsed: unknown[];
let dialled: string[];

beforeEach(() => {
	setLang("en");
	trusted = false;
	browsed = [];
	dialled = [];
	mocks.host = undefined;
	mocks.typed.mockReset();
	useStore.setState({ sshHosts: [HOST] });
	mocks.ensure.mockReset().mockResolvedValue({ project: { id: "p" }, untrusted: null });
	mocks.invoke.mockReset().mockImplementation(async (command: string, args: Record<string, unknown>) => {
		if (command === "app_caps") return { protocolVersion: 1, features: ["ssh.host-refusal-v1"] };
		if (command === "ssh_host_refusal") {
			return String(args.text).includes(TEXT)
				? { name: "h.test", jumpHost: false, reason: "unknown", connect: COMMAND }
				: null;
		}
		if (command === "ssh_browse_directory") {
			browsed.push(args.path ?? null);
			dialled.push((args.opts as { host: string }).host);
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
	await waitFor(() => expect(mocks.ensure).toHaveBeenCalledWith("h", browsed[1]));
});

it("the folder browser asks the Host as it is now", async () => {
	const dialog = <AddRemoteProjectDialog hostId="h" onClose={vi.fn()} />;
	const { rerender } = render(dialog);
	await expectNotice();
	mocks.host = { ...HOST, host: "moved.test" };
	rerender(<AddRemoteProjectDialog hostId="h" onClose={vi.fn()} />);
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	await waitFor(() => expect(dialled).toEqual(["h.test", "moved.test"]));
});

it("the folder browser leaves for a terminal only where nothing is lost", async () => {
	const open = vi.fn();
	mocks.typed.mockReturnValue(open);
	const onLeave = vi.fn();
	const { unmount } = render(
		<AddRemoteProjectDialog hostId="h" onClose={vi.fn()} onLeave={onLeave} />,
	);
	await expectNotice();
	fireEvent.click(screen.getByRole("button", { name: "Open in terminal" }));
	expect(onLeave).toHaveBeenCalledOnce();
	expect(open).toHaveBeenCalledOnce();
	unmount();
	// Over a form, as the new-agent dialog opens it.
	render(<AddRemoteProjectDialog hostId="h" onClose={vi.fn()} />);
	await expectNotice();
	expect(screen.queryByRole("button", { name: "Open in terminal" })).toBeNull();
});

it("a VM environment opened from Settings, which its key card needs out of the way", async () => {
	mocks.connect.mockReset().mockRejectedValueOnce(TEXT).mockReturnValue(new Promise(() => {}));
	const open = vi.fn();
	mocks.typed.mockReturnValue(open);
	const onClose = vi.fn();
	render(<Dialog open><DialogContent><EnvironmentsPage onClose={onClose} /></DialogContent></Dialog>);
	fireEvent.click(await screen.findByRole("button", { name: "Open workspace" }));
	await expectNotice();
	fireEvent.click(screen.getByRole("button", { name: "Open in terminal" }));
	expect(onClose).toHaveBeenCalledOnce();
	expect(open).toHaveBeenCalledOnce();
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	await waitFor(() => expect(mocks.connect).toHaveBeenCalledTimes(2));
	expect(mocks.connect).toHaveBeenLastCalledWith(ENVIRONMENT);
	expect(screen.queryByText(REASON)).toBeNull();
});

it("a VM environment opened from Settings offers Check in Dure even when another Host shares its address", async () => {
	const second = { ...HOST, id: "h-2", name: "H2" } as SshHostConfig;
	useStore.setState({ sshHosts: [HOST, second] });
	mocks.connect
		.mockReset()
		.mockRejectedValueOnce(new WorkspaceEnvironmentConnectError(second.id, TEXT));
	render(
		<Dialog open>
			<DialogContent>
				<EnvironmentsPage onClose={vi.fn()} />
			</DialogContent>
		</Dialog>,
	);
	fireEvent.click(await screen.findByRole("button", { name: "Open workspace" }));
	await expectNotice();
	expect(screen.getByRole("button", { name: "Check in Dure" })).toBeTruthy();
});

it("a file dropped on the Files sidebar", async () => {
	const toast = vi.spyOn(toasts, "showErrorToast").mockReturnValue(1);
	const { container } = render(<FileTree cwd="/srv" source="ssh" hostId="h" onOpenFile={vi.fn()} />);
	await expectNotice();
	fireEvent.drop(container.querySelector('[data-slot="scroll-area"]') as HTMLElement, {
		dataTransfer: { files: [new File([new Uint8Array([9])], "a.txt")], types: ["Files"] },
	});
	await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining(REASON), undefined));
	toast.mockRestore();
});
