// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SshHostKeyMark } from "@/components/ssh/SshHostKeyMark";
import { Toaster } from "@/components/Toaster";
import { t } from "@/lib/i18n";
import type { SshKeyAsk } from "@/lib/ipc";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import type { PairedDevice } from "@/lib/ipc/system";
import type { EarlierProjects } from "@/lib/spaces/earlierProjects";
import { forgetSshKeyCardState } from "@/lib/ssh/sshKeyCardState";
import { openUpdateCard, resetUpdateNotices, upsertUpdateNotice } from "@/lib/updates/updateNotice";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	asks: vi.fn(async (): Promise<SshKeyAsk[]> => []),
	askHosts: vi.fn(async (_hosts: unknown) => undefined),
	folders: vi.fn((): readonly FolderQuestion[] => []),
	phones: vi.fn((_asking: boolean): PairedDevice[] => []),
	folderNames: vi.fn(async (_names: unknown) => undefined),
	earlier: vi.fn((_asking: boolean): readonly EarlierProjects[] => []),
}));
vi.mock("@/components/ssh/useEarlierProjects", () => ({
	useEarlierProjects: (asking: boolean) => ({
		waiting: mocks.earlier(asking),
		answered: () => {},
		read: async () => {},
	}),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	nameFolderQuestions: mocks.folderNames,
}));
vi.mock("@/lib/agents/folderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/agents/folderQuestions")>()),
	useFolderQuestions: mocks.folders,
}));
vi.mock("@/components/settings/usePhonesToAllow", () => ({
	usePhonesToAllow: (asking: boolean) => ({
		phones: mocks.phones(asking),
		failed: async () => {},
		answered: async () => {},
	}),
}));
vi.mock("@/lib/ipc/telemetry", () => ({
	telemetryState: vi.fn(async () => ({ effective: "pending", choice: null })),
	telemetrySetChoice: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async (feature: string) => feature === "ssh.host-key-asks-v1"),
	sshHostKeyAsks: mocks.asks,
	sshHostKeyAskHosts: mocks.askHosts,
}));

const host: SshHostConfig = {
	id: "host-1",
	name: "Build box",
	host: "build.example",
	port: 22,
	user: "dev",
	auth: "auto",
};

const waiting = (hostId: string): SshKeyAsk => ({
	name: "build.example",
	hostId,
	keyType: "ssh-ed25519",
	fingerprint: `SHA256:${"b".repeat(43)}`,
	state: "waiting",
	since: "2026-12-14T10:00:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
});

beforeEach(() => {
	useStore.setState({
		sshHosts: [host],
		uiPrefs: { ...DEFAULT_UI_PREFS, onboardingDismissed: true },
	});
});

afterEach(() => {
	cleanup();
	forgetSshKeyCardState();
	resetUpdateNotices();
	mocks.folders.mockReturnValue([]);
	mocks.phones.mockReturnValue([]);
	mocks.earlier.mockReturnValue([]);
	useStore.setState({ sshHosts: [], agents: [], uiPrefs: { ...DEFAULT_UI_PREFS } });
	useBackendCompatibilityStore.setState({ profiles: [] });
});

describe("Toaster key ask card", () => {
	it("tells the app which Hosts' keys wait, for the person's own phones", async () => {
		const { noteSshKeyAsker } = await import("@/lib/ssh/sshKeyCardState");
		mocks.askHosts.mockClear();
		mocks.asks.mockResolvedValue([waiting(host.id)]);
		render(<Toaster brief={false} />);
		const told = () => {
			const calls = mocks.askHosts.mock.calls;
			return calls[calls.length - 1]?.[0] as { askedBy?: string }[] | undefined;
		};
		await vi.waitFor(() =>
			expect(told()).toEqual([
				{
					question: expect.objectContaining({
						host: "build.example",
						port: 22,
						user: "dev",
						hostId: "host-1",
					}),
					label: "Build box",
				},
			]),
		);
		// The Agent that asked joins once the window knows it, and only then.
		const agents = useStore.getState().agents;
		const asker = { ...(agents[0] ?? {}), id: "agent-asker", name: "builder", sessionId: "session-asker" };
		act(() => useStore.setState({ agents: [...agents, asker as (typeof agents)[number]] }));
		act(() => noteSshKeyAsker(waiting(host.id), "agent-asker"));
		await vi.waitFor(() => expect(told()?.[0]?.askedBy).toBe("builder"));
		const calls = mocks.askHosts.mock.calls.length;
		// Nothing new to say, nothing said.
		act(() => useStore.setState({ uiPrefs: { ...useStore.getState().uiPrefs } }));
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(mocks.askHosts.mock.calls.length).toBe(calls);
		act(() => useStore.setState({ agents }));
	});

	it("tells the app no Host once no key waits, so the phones show none", async () => {
		mocks.askHosts.mockClear();
		mocks.asks.mockResolvedValue([]);
		render(<Toaster brief={false} />);
		await vi.waitFor(() => expect(mocks.askHosts).toHaveBeenCalledWith([]));
	});

	it("names a server's folders too, by the server's name, after this computer's", () => {
		mocks.folderNames.mockClear();
		useStore.setState({ sshHosts: [host] });
		useBackendCompatibilityStore.setState({
			profiles: [
				{ id: "ssh-box", kind: "ssh", label: "ssh-box", target: { source: "ssh", appHostId: host.id } },
			] as never,
		});
		const waits = (operationId: string, account: string | null, server?: string): FolderQuestion => ({
			operationId,
			folder: "/srv/cedar",
			provider: "claude",
			account,
			agentName: "review",
			askedBy: null,
			askedAtMs: 1,
			accountGone: false,
			schedule: null,
			server,
		});
		mocks.folders.mockReturnValue([
			waits("run-1", "claude-work", "ssh-box"),
			waits("run-1", null),
			waits("run-2", null, "gone-box"),
		]);
		render(<Toaster brief={false} />);
		const provider = "Claude Code";
		expect(mocks.folderNames.mock.calls).toEqual([
			[
				[
					{ operationId: "run-1", provider },
					{
						operationId: "run-1",
						provider,
						account: "claude-work",
						server: { id: "ssh-box", name: "Build box" },
					},
					{ operationId: "run-2", provider, server: { id: "gone-box", name: "gone-box" } },
				],
			],
		]);
	});

	it("names no agent of this computer as who asked on a server, and hides no server behind another", () => {
		mocks.folderNames.mockClear();
		const here = { id: "agent-1", name: "planner", runtimeBinding: { runtime: "hmux_managed_v1", source: "local" } };
		const there = {
			id: "agent-2",
			name: "lead",
			runtimeBinding: { runtime: "hmux_managed_v1", source: "ssh", backendProfileId: "z-box" },
		};
		useStore.setState({ agents: [here, there] as never });
		const waits = (operationId: string, server: string, agentId: string): FolderQuestion => ({
			operationId,
			folder: "/srv/cedar",
			provider: "claude",
			account: null,
			agentName: "review",
			askedBy: { agentId },
			askedAtMs: 1,
			accountGone: false,
			schedule: null,
			server,
		});
		mocks.folders.mockReturnValue([
			...Array.from({ length: 70 }, (_, n) => waits(`many-${n}`, "a-box", "agent-1")),
			waits("one", "z-box", "agent-2"),
		]);
		render(<Toaster brief={false} />);
		const names = mocks.folderNames.mock.calls[0][0] as { operationId: string; askedBy: string }[];
		expect(names).toHaveLength(64);
		expect(names.slice(0, 3).map((named) => [named.operationId, named.askedBy])).toEqual([
			["many-0", "agent-1"],
			["one", "lead"],
			["many-1", "agent-1"],
		]);
	});

	it("names the folders that wait for the person's own phones, and none once none do", async () => {
		mocks.folderNames.mockClear();
		mocks.folders.mockReturnValue([
			{
				operationId: "run-1",
				folder: "/work/outside",
				provider: "claude",
				account: null,
				agentName: "review",
				askedBy: { agentId: "agent-gone" },
				askedAtMs: 1,
				accountGone: false,
				schedule: null,
			},
		]);
		const view = render(<Toaster brief={false} />);
		expect(mocks.folderNames.mock.calls).toEqual([
			[[{ operationId: "run-1", provider: "Claude Code", askedBy: "agent-gone" }]],
		]);
		mocks.folders.mockReturnValue([]);
		view.rerender(<Toaster brief={false} />);
		expect(mocks.folderNames).toHaveBeenLastCalledWith([]);
	});

	it("takes the corner before the usage-data question while a key waits", async () => {
		mocks.asks.mockResolvedValue([waiting(host.id)]);
		render(<Toaster brief={false} />);
		expect(
			await screen.findByRole("region", { name: t("ssh.keyAsk.title") }),
		).toBeTruthy();
		// The question's state has loaded by now; it waits its turn.
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.queryByText(t("settings.privacy.notice.title"))).toBeNull();
	});

	it("lets nothing that can wait cover what an agent waits on", async () => {
		mocks.asks.mockResolvedValue([]);
		mocks.folders.mockReturnValue([
			{
				operationId: "run-1",
				folder: "/work/outside",
				provider: "claude",
				account: null,
				agentName: "review",
				askedBy: null,
				askedAtMs: 1,
				accountGone: false,
				schedule: null,
			},
		]);
		upsertUpdateNotice({
			sourceRef: "tooling.fixture",
			revision: "1",
			title: "Tooling maintenance",
			description: "Review tooling",
			impact: "No restart",
			primaryAction: { label: "Open Settings", progressLabel: "Opening", completion: "retain", run: vi.fn() },
		});
		openUpdateCard();
		const { rerender } = render(<Toaster brief={false} />);
		const path = screen.getByText((_, element) => element?.tagName === "CODE");
		expect(path.textContent).toBe("/work/outside");
		expect(screen.queryByRole("heading", { name: "Tooling maintenance" })).toBeNull();
		// Answered: the notice that waited comes back.
		mocks.folders.mockReturnValue([]);
		rerender(<Toaster brief={false} />);
		expect(await screen.findByRole("heading", { name: "Tooling maintenance" })).toBeTruthy();
		// A server's key comes before it too.
		cleanup();
		mocks.asks.mockResolvedValue([waiting(host.id)]);
		render(<Toaster brief={false} />);
		expect(await screen.findByRole("region", { name: t("ssh.keyAsk.title") })).toBeTruthy();
		expect(screen.queryByRole("heading", { name: "Tooling maintenance" })).toBeNull();
	});

	it("asks about a phone after what an agent waits on, and before what can wait", async () => {
		mocks.asks.mockResolvedValue([]);
		mocks.phones.mockReturnValue([{ device_id: "device_1", label: "Phone", answers_allowed: false }]);
		const phone = { name: t("settings.mobile.answers.title", { phone: "Phone" }) };
		const { unmount } = render(<Toaster brief={false} />);
		expect(await screen.findByRole("region", phone)).toBeTruthy();
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.queryByText(t("settings.privacy.notice.title"))).toBeNull();
		unmount();
		mocks.asks.mockResolvedValue([waiting(host.id)]);
		render(<Toaster brief={false} />);
		expect(await screen.findByRole("region", { name: t("ssh.keyAsk.title") })).toBeTruthy();
		expect(screen.queryByRole("region", phone)).toBeNull();
	});

	it("asks about a server's earlier projects after a phone, and before what can wait (#4448)", async () => {
		mocks.asks.mockResolvedValue([]);
		const cedar = { folder: "/srv/cedar", name: "cedar", paths: ["/srv/cedar"], ids: ["cedar"] };
		mocks.earlier.mockReturnValue([{ server: "box", projects: [cedar] }]);
		const card = { name: t("agents.earlierProjects.title.one", { count: 1, server: "box" }) };
		const { rerender } = render(<Toaster brief={false} />);
		expect(await screen.findByRole("region", card)).toBeTruthy();
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.queryByText(t("settings.privacy.notice.title"))).toBeNull();
		mocks.phones.mockReturnValue([{ device_id: "device_1", label: "Phone", answers_allowed: false }]);
		rerender(<Toaster brief={false} />);
		expect(screen.queryByRole("region", card)).toBeNull();
	});

	it("stands only for a Host the app lists", async () => {
		mocks.asks.mockResolvedValue([waiting("host-removed")]);
		render(<Toaster brief={false} />);
		expect(await screen.findByText(t("settings.privacy.notice.title"))).toBeTruthy();
		expect(screen.queryByRole("region", { name: t("ssh.keyAsk.title") })).toBeNull();
	});

	it("brings a Host's card to the front from its waiting key mark", async () => {
		const other: SshHostConfig = { ...host, id: "host-2", name: "Deploy box", host: "deploy.example" };
		useStore.setState({ sshHosts: [host, other] });
		const later = { ...waiting(other.id), name: "deploy.example", since: "2026-12-14T11:00:00Z" };
		mocks.asks.mockResolvedValue([waiting(host.id), later]);
		const row = vi.fn();
		render(
			<>
				<Toaster brief={false} />
				{/* The mark sits in the Host's row, which opens a terminal on click. */}
				<div onClick={row} onKeyDown={row}>
					<SshHostKeyMark state={{ kind: "waiting", ask: later }} />
				</div>
			</>,
		);
		const card = await screen.findByRole("region", { name: t("ssh.keyAsk.title") });
		expect(card.textContent).toContain("dev@build.example");
		const mark = screen.getByRole("button", { name: t("ssh.keyAsk.waitingMark") });
		await act(async () => fireEvent.click(mark));
		expect(row).not.toHaveBeenCalled();
		const front = screen.getByRole("region", { name: t("ssh.keyAsk.title") });
		expect(front.textContent).toContain("dev@deploy.example");
		expect(front.textContent).toContain(t("ssh.keyAsk.more", { count: 1 }));
	});
});
