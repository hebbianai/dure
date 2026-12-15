// @vitest-environment jsdom
// A refused Host in source control, after the check for git has passed: the
// screens show the refusal notice with its command, not "couldn't reach".
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const backend = vi.hoisted(() => ({ invoke: vi.fn(), refused: true }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: backend.invoke, Channel: class {}, isTauri: () => true }));
vi.mock("@/components/workspace/usePaneFirstReveal", () => ({ usePaneFirstReveal: () => true }));
vi.mock("@/lib/workspace/window/windows", () => ({ openSourceControlWindow: vi.fn(), isMainWindow: () => true }));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({ openGitPanel: vi.fn() }));
vi.mock("@/lib/scm/scmDetailRelay", () => ({ openScmDetailInWindow: vi.fn() }));

import { GitPanel } from "@/components/panels/GitPanel";
import { GitFailureScreen } from "@/components/scm/GitFailureNote";
import { SourceControlPane } from "@/components/scm/SourceControlPane";

const HOST = { id: "h", name: "H", host: "h.test", port: 22, user: "dev", auth: "auto" } as SshHostConfig;
const COMMAND = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -l dev -- h.test";
const TEXT = `remote_hmux_host_untrusted: h.test has no enrolled known_hosts key. Connect once with \`${COMMAND}\`, check and accept its host key, then try again`;
const REASON = "This computer has no trusted key for “h.test”, so Dure didn't log in.";

beforeEach(() => {
	setLang("en");
	backend.refused = true;
	useStore.setState({ sshHosts: [HOST], projects: [] });
	backend.invoke.mockReset().mockImplementation(async (command: string, args: Record<string, unknown>) => {
		if (command === "app_caps") return { protocolVersion: 1, features: ["ssh.host-refusal-v1"] };
		if (command === "git_availability") return { status: "available" };
		if (command === "ssh_host_refusal") {
			return String(args.text).includes(TEXT) ? { name: "h.test", jumpHost: false, reason: "unknown", connect: COMMAND } : null;
		}
		if (command === "ssh_exec_once") {
			if (backend.refused) throw TEXT;
			return { code: 0, stdout: String(args.cmd).includes("'rev-parse'") ? "/srv/repo\n" : "", stderr: "" };
		}
		return null;
	});
});
afterEach(cleanup);

const expectNotice = async () => {
	expect(await screen.findByText(REASON)).toBeTruthy();
	expect(screen.getByRole("button", { name: `Copy ${COMMAND}` })).toBeTruthy();
	// The Host is listed, so its key can wait on the main window's card.
	expect(screen.getByRole("button", { name: t("ssh.refusal.checkInDure") })).toBeTruthy();
	expect(screen.getByText(t("ssh.refusal.acceptInDure"))).toBeTruthy();
	expect(screen.queryByText(t("scm.hostUnreachable", { host: "H" }))).toBeNull();
	expect(screen.queryByText(/remote_hmux_host_untrusted/)).toBeNull();
};

const paneProps = () => {
	const params: Record<string, unknown> = { path: "/srv/repo", source: "ssh", hostId: "h" };
	return { params, api: {} } as IDockviewPanelProps<Record<string, unknown>>;
};

describe("a refused Host", () => {
	it("in the git pane, reading the checkout", async () => {
		render(<GitPanel {...paneProps()} />);
		await expectNotice();
		// One alert: the notice, not the notice inside the screen's own.
		expect(screen.getAllByRole("alert")).toHaveLength(1);
		backend.refused = false;
		fireEvent.click(screen.getByRole("button", { name: "Try again" }));
		await screen.findByText(t("panels.git.cleanWorkingTree"));
	});

	it("in the git pane, on Fetch", async () => {
		backend.refused = false;
		render(<GitPanel {...paneProps()} />);
		await screen.findByText(t("panels.git.cleanWorkingTree"));
		backend.refused = true;
		fireEvent.click(screen.getByRole("button", { name: "Fetch" }));
		await expectNotice();

		// Once the key is accepted, a refresh that reads the checkout takes the
		// notice and its command away.
		backend.refused = false;
		fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
		await waitFor(() => expect(screen.queryByText(REASON)).toBeNull());
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("holds Try again while the screen is already reading", async () => {
		render(<GitFailureScreen failure={{ message: "Couldn't read", detail: TEXT }} onRefresh={() => {}} busy />);
		await expectNotice();
		expect(screen.getByRole("button", { name: "Try again" })).toHaveProperty("disabled", true);
	});

	it("in the sidebar, finding the repository", async () => {
		render(<SourceControlPane ctxOverride={{ key: "p", cwd: "/srv/repo", source: "ssh", hostId: "h", label: "repo" }} />);
		await expectNotice();
	});
});
