// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	within,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import {
	TeamFlowsDialogs,
	TeamFlowsMenuItems,
	TeamFlowsRows,
	TeamWorkspaceMain,
} from "@/components/team/flows/TeamFlowsEntry";
import { t } from "@/lib/i18n";
import { clientStorage } from "@/lib/persistence/clientStorage";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import * as agentChannels from "@/lib/team/agentChannels";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamJoin,
	TeamWaitingJoin,
} from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { HOLD_LIMIT_MS } from "@/lib/team/flows/workspaceFlows";
import {
	conversationKey,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamListedConversation,
} from "@/lib/team/teamModel";

const writeText = vi.fn(async (_text: string) => {});
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: (text: string) => writeText(text),
}));

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	vi.clearAllMocks();
	useTeamFlowsView.setState({ dialog: null, held: null });
	useChannelsView.setState(useChannelsView.getInitialState(), true);
});

const TAKEN = { taken: true } as const;

function channel(
	id: string,
	name: string,
	granted: readonly string[],
): TeamListedConversation {
	return {
		key: conversationKey("o", id),
		conversation: { id, kind: "channel", visibility: "open", name, lastSeq: 0 },
		lastReadSeq: 0,
		unread: 0,
		mentions: 0,
		granted,
	};
}

/** With `elsewhere`, another workspace's host gave its channel the same id
 * as Studio's, and it comes first. */
function channels(withWorkspace = true, elsewhere = false): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: withWorkspace
			? [
					{
						id: "o",
						name: "Studio",
						personal: false,
						granted: ["organization.read", "member.invite", "conversation.create"],
					},
					...(elsewhere ? [{ id: "p", name: "Cove", personal: false, granted: ["organization.read"] }] : []),
				]
			: [],
		organizationMembers: new Map([["o", ["mina"]]]),
		directory: new Map([
			["mina", { kind: "person", id: "mina", name: "Mina", handle: "mina" }],
		]),
		conversations: new Map([
			...(elsewhere ? [["p", [channel("c-design", "cove-design", [])]] as const] : []),
			[
				"o",
				[
					channel("c-design", "design", ["conversation.member.add"]),
					channel("c-read", "read-only", ["conversation.read"]),
				],
			],
		]),
		members: new Map(),
		messages: new Map(),
		milestones: new Map(),
	};
}

function channelActions(): TeamChannelsActions {
	return {
		show: vi.fn(),
		post: vi.fn(async () => TAKEN),
		edit: vi.fn(async () => TAKEN),
		remove: vi.fn(async () => TAKEN),
		react: vi.fn(async () => TAKEN),
		answer: vi.fn(async () => TAKEN),
		markRead: vi.fn(async () => TAKEN),
		showEarlier: vi.fn(async () => ({ taken: true as const, came: false })),
		writeAnyway: vi.fn(),
		readAttachment: vi.fn(async () => ({ mime: "image/png", dataB64: "" })),
		readAttachmentHead: vi.fn(async () => ({ bytes: new Uint8Array(), whole: true })),
		openAttachment: vi.fn(),
		createChannel: vi.fn(async () => ({
			taken: true as const,
			conversation: conversationKey("o", "c-new"),
		})),
		openDirectMessage: vi.fn(async () => ({
			taken: true as const,
			conversation: conversationKey("o", "d"),
		})),
		resetMemory: vi.fn(async () => ({ taken: true as const })),
		signAgain: vi.fn(async () => ({ taken: true as const, signed: 0 })),
		tryAgain: vi.fn(async () => ({ taken: true as const })),
		tryAllAgain: vi.fn(async () => ({ taken: true as const })),
		closeRefused: vi.fn(),
		showMoreMembers: vi.fn(async () => ({ taken: true as const })),
		takeDown: vi.fn(async () => ({ taken: true as const })),
	};
}

function flows(extra: Partial<TeamFlowsSnapshot> = {}): TeamFlowsSnapshot {
	return {
		hosting: { available: true, phones: [] },
		invites: new Map(),
		waiting: new Map(),
		joins: [],
		workspaces: [],
		hosted: [],
		...extra,
	};
}

function flowActions(extra: Partial<TeamFlowsActions> = {}): TeamFlowsActions {
	return {
		create: vi.fn(async () => ({
			taken: true as const,
			organization: "o-new",
		})),
		invite: vi.fn(async () => ({
			taken: true as const,
			link: "dure-team:1?i=abc",
			expiresAtMs: Date.now() + 86_400_000,
		})),
		cancelInvite: vi.fn(async () => TAKEN),
		admit: vi.fn(async () => ({ taken: true as const, leftOut: [] })),
		refuse: vi.fn(async () => TAKEN),
		readLink: vi.fn(async () => ({
			taken: true as const,
			invite: {
				organizationName: "Harbor",
				inviterName: "Mina",
				expiresAtMs: Date.now() + 3_600_000,
			},
		})),
		join: vi.fn(async () => ({ taken: true as const, join: "j1" })),
		confirmMatch: vi.fn(async () => TAKEN),
		cancelJoin: vi.fn(async () => TAKEN),
		dismissJoin: vi.fn(),
		removeMember: vi.fn(async () => TAKEN),
		leave: vi.fn(async () => TAKEN),
		freeze: vi.fn(async () => TAKEN),
		unfreeze: vi.fn(async () => TAKEN),
		deleteHosted: vi.fn(async () => TAKEN),
		forget: vi.fn(async () => TAKEN),
		readHosting: vi.fn(async () => {}),
		...extra,
	};
}

/** The Channels view composed with the flows, as the app composes them.
 * `setFlows` stands in for the Rust side reporting progress. */
let setFlows: (next: TeamFlowsSnapshot) => void = () => {};

function Harness({
	initial,
	actions,
	workspace,
	elsewhere,
}: {
	initial: TeamFlowsSnapshot;
	actions: TeamFlowsActions;
	workspace: boolean;
	elsewhere: boolean;
}) {
	const [snapshot, set] = useState(initial);
	setFlows = set;
	return (
		<TeamChannelsProvider
			source={{ snapshot: channels(workspace, elsewhere), actions: channelActions() }}
		>
			<TeamFlowsProvider source={{ snapshot, actions }}>
				<TeamChannelsPane
					menu={<TeamFlowsMenuItems />}
					rows={<TeamFlowsRows />}
				/>
				<TeamWorkspaceMain />
				<TeamFlowsDialogs />
			</TeamFlowsProvider>
		</TeamChannelsProvider>
	);
}

function show({
	initial = flows(),
	actions = flowActions(),
	workspace = true,
	elsewhere = false,
}: {
	initial?: TeamFlowsSnapshot;
	actions?: TeamFlowsActions;
	workspace?: boolean;
	elsewhere?: boolean;
} = {}) {
	render(<Harness initial={initial} actions={actions} workspace={workspace} elsewhere={elsewhere} />);
	return actions;
}

function dialog() {
	return screen.getByRole("dialog");
}

/** The dialog's own corner close, if it offers one. */
function closeButton() {
	return within(dialog())
		.queryAllByRole("button", { name: t("common.close") })
		.find((button) => button.dataset.slot === "dialog-close");
}

describe("starting out", () => {
	it("offers to create or join a workspace before there is one", () => {
		show({ workspace: false });
		expect(screen.getByText(t("team.flows.start.title"))).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.join") }),
		);
		expect(within(dialog()).getByText(t("team.flows.join.title"))).toBeTruthy();
	});
});

describe("creating a workspace", () => {
	it("keeps its form while a create runs, even if hosting stops, then says why", async () => {
		let answer: (value: { taken: false; notice: { reason: string } }) => void =
			() => {};
		const create = vi.fn<TeamFlowsActions["create"]>(
			() => new Promise((resolve) => (answer = resolve)),
		);
		show({ workspace: false, actions: flowActions({ create }) });
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		const [name, displayName] = within(dialog()).getAllByRole("textbox");
		fireEvent.change(name, { target: { value: "Harbor" } });
		fireEvent.change(displayName, { target: { value: "Mina" } });
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.create.confirm"),
			}),
		);
		act(() =>
			setFlows(
				flows({ hosting: { available: false, reason: "hosting.backend" } }),
			),
		);
		expect(within(dialog()).getAllByRole("textbox")).toHaveLength(2);
		await act(async () =>
			answer({ taken: false, notice: { reason: "unavailable" } }),
		);
		expect(
			within(dialog()).getByText(t("team.notice.hostingBackend")),
		).toBeTruthy();
		expect(
			within(dialog()).getByText(t("team.notice.unavailable")),
		).toBeTruthy();
		// The form stays, and Create waits until this computer can host.
		expect(
			within(dialog())
				.getByRole("button", { name: t("team.flows.create.confirm") })
				.hasAttribute("disabled"),
		).toBe(true);
		fireEvent.click(
			within(dialog()).getByRole("button", { name: t("common.cancel") }),
		);
		expect(useTeamFlowsView.getState().dialog).toBeNull();
	});

	it("says why this computer cannot host one before Create, and keeps Create from it", () => {
		show({
			workspace: false,
			initial: flows({
				hosting: { available: false, reason: "hosting.update" },
			}),
		});
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		expect(
			within(dialog()).getByText(t("team.notice.hostingUpdate")),
		).toBeTruthy();
		const [name, displayName] = within(dialog()).getAllByRole("textbox");
		fireEvent.change(name, { target: { value: "Harbor" } });
		fireEvent.change(displayName, { target: { value: "Mina" } });
		expect(
			within(dialog())
				.getByRole("button", { name: t("team.flows.create.confirm") })
				.hasAttribute("disabled"),
		).toBe(true);
	});

	it("names Settings → Phone as a link that opens it, where phones can't reach this computer yet", () => {
		show({
			workspace: false,
			initial: flows({
				hosting: { available: false, reason: "hosting.route" },
			}),
		});
		const opened: (string | undefined)[] = [];
		const stop = onOpenSettings((page) => opened.push(page));
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.notice.hostingRouteSettings", { page: t("settings.nav.phone") }),
			}),
		);
		stop();
		expect(opened).toEqual(["mobile"]);
		expect(useTeamFlowsView.getState().dialog).toBeNull();
	});

	it("lists the phones that would reach it as the owner, and sends their removal to Settings → Phone", () => {
		show({
			workspace: false,
			initial: flows({
				hosting: {
					available: true,
					phones: [{ id: "p1", label: "Old iPhone" }],
				},
			}),
		});
		const opened: (string | undefined)[] = [];
		const stop = onOpenSettings((page) => opened.push(page));
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		const phones = within(dialog()).getByRole("list", {
			name: t("team.flows.create.phonesList"),
		});
		expect(within(phones).getByText("Old iPhone")).toBeTruthy();
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.create.managePhones"),
			}),
		);
		stop();
		expect(opened).toEqual(["mobile"]);
		expect(useTeamFlowsView.getState().dialog).toBeNull();
	});

	it("stays open while its request runs, so what it answers is not lost", async () => {
		let answer: (value: { taken: true; organization: string }) => void =
			() => {};
		const create = vi.fn<TeamFlowsActions["create"]>(
			() => new Promise((resolve) => (answer = resolve)),
		);
		show({
			workspace: false,
			actions: flowActions({ create }),
			initial: flows({
				hosting: { available: true, phones: [{ id: "p1", label: "iPad" }] },
			}),
		});
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		const [name, displayName] = within(dialog()).getAllByRole("textbox");
		fireEvent.change(name, { target: { value: "Harbor" } });
		fireEvent.change(displayName, { target: { value: "Mina" } });
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.create.confirm"),
			}),
		);
		fireEvent.keyDown(dialog(), { key: "Escape" });
		expect(useTeamFlowsView.getState().dialog).toEqual({ kind: "create" });
		expect(closeButton()).toBeUndefined();
		// Nothing in it can send the person away meanwhile.
		expect(
			(
				within(dialog()).getByRole("button", {
					name: t("team.flows.create.managePhones"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		await act(async () => answer({ taken: true, organization: "o-new" }));
		expect(
			within(dialog()).getByText(
				t("team.flows.created.title", { name: "Harbor" }),
			),
		).toBeTruthy();
		act(() => useTeamFlowsView.getState().close());
		expect(useTeamFlowsView.getState().dialog).toBeNull();
	});

	it("sends a retry under the same client id, then offers a second owner", async () => {
		const create = vi
			.fn<TeamFlowsActions["create"]>()
			.mockResolvedValueOnce({
				taken: false,
				notice: { reason: "presence.cancelled" },
			})
			.mockResolvedValueOnce({ taken: true, organization: "o-new" });
		show({ workspace: false, actions: flowActions({ create }) });
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.start.create") }),
		);
		const [name, displayName] = within(dialog()).getAllByRole("textbox");
		const confirm = within(dialog()).getByRole("button", {
			name: t("team.flows.create.confirm"),
		});
		expect((confirm as HTMLButtonElement).disabled).toBe(true);
		fireEvent.change(name, { target: { value: " Harbor " } });
		fireEvent.change(displayName, { target: { value: "Mina" } });
		await act(async () => fireEvent.click(confirm));
		expect(
			within(dialog()).getByText(t("team.notice.presenceCancelled")),
		).toBeTruthy();
		await act(async () => fireEvent.click(confirm));
		const [first, second] = create.mock.calls.map(([draft]) => draft);
		expect(first).toMatchObject({ name: "Harbor", displayName: "Mina" });
		expect(second.clientId).toBe(first.clientId);
		expect(
			within(dialog()).getByText(
				t("team.flows.created.title", { name: "Harbor" }),
			),
		).toBeTruthy();
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.created.inviteOwner"),
			}),
		);
		expect(useTeamFlowsView.getState().dialog).toEqual({
			kind: "invite",
			organization: "o-new",
			role: "owner",
		});
	});
});

describe("inviting someone to ask a local agent", () => {
	const confirm = (label: string) => within(dialog()).getByRole("button", { name: t(label) });
	const key = conversationKey("o-new", "c-new");
	const listed = { ...channel("c-new", "Nova", ["conversation.member.add"]), key };
	const place = { ...listed, conversation: { ...listed.conversation, visibility: "private" as const } };
	const workspace = flows({
		hosted: [{ id: "o-new", name: "Ask Nova through Mina", state: "active", created: true, agentQuestions: true }],
		workspaces: [{
			id: "o-new", name: "Ask Nova through Mina", manages: true, role: "owner",
			members: [{ you: true, role: "owner", displayName: "Mina", handle: "mina", principal: "p" }],
		}],
	});
	afterEach(() => agentChannels.forgetAgentChannel("o-new"));

	async function start() {
		const actions = flowActions();
		const team = channelActions();
		vi.mocked(team.createChannel).mockResolvedValue({ taken: true, conversation: key });
		const seen = (entries: TeamListedConversation[], held = workspace) => (
			<TeamChannelsProvider source={{ actions: team, snapshot: {
				...channels(),
				organizations: [{
					id: "o-new", owner: true,
					granted: entries.length ? ["member.invite"] : ["conversation.create", "member.invite"],
				}],
				conversations: new Map([["o-new", entries]]),
			} }}>
				<TeamFlowsProvider source={{ actions, snapshot: held }}>
					<TeamFlowsDialogs />
				</TeamFlowsProvider>
			</TeamChannelsProvider>
		);
		useTeamFlowsView.getState().open({ kind: "inviteAgent", agentId: "only-here", agentName: "Private name" });
		const view = render(seen([], flows()));
		const [agent, owner] = within(dialog()).getAllByRole("textbox");
		fireEvent.change(agent, { target: { value: "Nova" } });
		fireEvent.change(owner, { target: { value: "Mina" } });
		await act(async () => fireEvent.click(confirm("team.flows.invite.make")));
		return { actions, team, list: (entries: TeamListedConversation[], held = workspace) => view.rerender(seen(entries, held)) };
	}

	it("does not turn a pre-upgrade workspace into a new question link", async () => {
		const { actions, team, list } = await start();
		const ordinary = { ...workspace, hosted: [{ ...workspace.hosted[0], agentQuestions: undefined }] };
		await act(async () => list([], ordinary));
		expect(team.createChannel).not.toHaveBeenCalled();
		expect(actions.invite).not.toHaveBeenCalled();
		await act(async () => list([]));
		expect(team.createChannel).toHaveBeenCalledTimes(1);
		await act(async () => list([place], ordinary));
		expect(actions.invite).not.toHaveBeenCalled();
	});

	it("creates the link in one press only after verifying the new private channel", async () => {
		const { actions, team, list } = await start();
		expect(actions.create).toHaveBeenCalledWith({
			name: t("team.flows.inviteAgent.workspace", { agent: "Nova", owner: "Mina" }),
			displayName: "Mina", clientId: expect.any(String), agentQuestions: true,
		});
		expect(team.createChannel).not.toHaveBeenCalled();
		expect(agentChannels.agentChannel("o-new")).toBeUndefined();
		await act(async () => list([]));
		expect(team.createChannel).toHaveBeenCalledExactlyOnceWith("o-new", {
			name: "Nova", visibility: "private", clientId: expect.any(String),
		});
		for (const entries of [[], [listed], [place, listed], [{ ...place, placeNotice: "closed" as const }]]) {
			list(entries);
			expect(dialog().textContent).toContain(t("team.flows.inviteAgent.checking"));
			expect(actions.invite).not.toHaveBeenCalled();
		}
		await act(async () => list([place]));
		expect(agentChannels.agentChannel("o-new")).toEqual({
			agentId: "only-here", agentName: "Nova", organization: "o-new", conversation: "c-new",
		});
		expect(actions.invite).toHaveBeenCalledExactlyOnceWith("o-new", { role: "member", conversations: ["c-new"] });
		expect(team.post).not.toHaveBeenCalled();
		expect(dialog().textContent).toContain(t("team.flows.inviteAgent.mac"));
		expect(dialog().textContent).toContain(t("team.flows.inviteAgent.member", { agent: "Nova" }));
		expect(within(dialog()).getByRole("textbox")).toHaveProperty("value", "dure-team:1?i=abc");
		fireEvent.click(confirm("common.done"));
		expect(useTeamFlowsView.getState().dialog).toEqual({ kind: "waiting", organization: "o-new" });
	});

	it("keeps the new workspace in Work after a failed first save and Cancel", async () => {
		const { result } = renderHook(() => agentChannels.useAgentChannelSetup("o-new"));
		const write = clientStorage.setItem.bind(clientStorage);
		vi.spyOn(clientStorage, "setItem").mockImplementation((name, value) => {
			if (name.endsWith(":o-new")) throw new Error("storage unavailable");
			write(name, value);
		});
		const { actions, team, list } = await start();
		await act(async () => list([]));
		expect(dialog().textContent).toContain(t("team.notice.hostingStorage"));
		fireEvent.click(confirm("common.cancel"));
		const setup = result.current;
		expect(setup).toMatchObject({
			agentId: "only-here", agentName: "Nova", organization: "o-new", clientId: expect.any(String),
		});
		expect(team.createChannel).not.toHaveBeenCalled();
		expect(actions.invite).not.toHaveBeenCalled();
		vi.mocked(clientStorage.setItem).mockRestore();
		if (!setup || !("clientId" in setup)) throw new Error("Expected the unsaved request");
		await act(async () => useTeamFlowsView.getState().open({ kind: "resumeAgent", setup }));
		expect(team.createChannel).toHaveBeenCalledExactlyOnceWith("o-new", {
			name: "Nova", visibility: "private", clientId: setup.clientId,
		});
		await act(async () => list([place]));
		expect(actions.create).toHaveBeenCalledTimes(1);
		expect(actions.invite).toHaveBeenCalledTimes(1);
		expect(result.current).toEqual(agentChannels.agentChannel("o-new"));
	});

	it("retries a refused local save without duplicating a workspace or channel", async () => {
		const { actions, team, list } = await start();
		await act(async () => list([]));
		vi.spyOn(agentChannels, "rememberAgentChannel").mockResolvedValueOnce(false);
		await act(async () => list([place]));
		expect(actions.invite).not.toHaveBeenCalled();
		expect(dialog().textContent).toContain(t("team.notice.hostingStorage"));
		await act(async () => fireEvent.click(confirm("common.retry")));
		expect(actions.create).toHaveBeenCalledTimes(1);
		expect(team.createChannel).toHaveBeenCalledTimes(1);
		expect(actions.invite).toHaveBeenCalledTimes(1);
	});

	it("resumes a cancelled setup at the same channel request and a cancelled invite at the same channel", async () => {
		const { actions, team, list } = await start();
		const { result } = renderHook(() => agentChannels.useAgentChannelSetup("o-new"));
		const pending = result.current;
		if (!pending || !("clientId" in pending)) throw new Error("Expected pending setup");
		const cancelled = { taken: false, notice: { reason: "presence.cancelled" } } as const;
		vi.mocked(team.createChannel).mockResolvedValueOnce(cancelled);
		await act(async () => list([]));
		fireEvent.click(confirm("common.cancel"));
		vi.mocked(actions.invite).mockResolvedValueOnce(cancelled);
		await act(async () => useTeamFlowsView.getState().open({ kind: "resumeAgent", setup: pending }));
		expect(team.createChannel).toHaveBeenCalledTimes(2);
		expect(vi.mocked(team.createChannel).mock.calls[1]).toEqual(vi.mocked(team.createChannel).mock.calls[0]);
		await act(async () => list([place]));
		fireEvent.click(confirm("common.cancel"));
		const setup = agentChannels.agentChannel("o-new");
		if (!setup) throw new Error("Expected a saved channel");
		await act(async () => useTeamFlowsView.getState().open({ kind: "resumeAgent", setup }));
		expect(actions.create).toHaveBeenCalledTimes(1);
		expect(team.createChannel).toHaveBeenCalledTimes(2);
		expect(actions.invite).toHaveBeenCalledTimes(2);
		expect(within(dialog()).getByRole("textbox")).toHaveProperty("value", "dure-team:1?i=abc");
	});
});

describe("inviting", () => {
	it("holds while the link is made, so closing never loses it", async () => {
		let answer: (value: {
			taken: true;
			link: string;
			expiresAtMs: number;
		}) => void = () => {};
		const invite = vi.fn<TeamFlowsActions["invite"]>(
			() => new Promise((resolve) => (answer = resolve)),
		);
		show({ actions: flowActions({ invite }) });
		act(() =>
			useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
		);
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.invite.make"),
			}),
		);
		fireEvent.keyDown(dialog(), { key: "Escape" });
		expect(closeButton()).toBeUndefined();
		await act(async () =>
			answer({
				taken: true,
				link: "dure-team:1?i=late",
				expiresAtMs: Date.now() + 1,
			}),
		);
		expect(
			(within(dialog()).getByRole("textbox") as HTMLInputElement).value,
		).toBe("dure-team:1?i=late");
	});

	it("lets the person close a request that is overdue, rather than keep the window", async () => {
		vi.useFakeTimers();
		try {
			show({
				actions: flowActions({
					invite: vi.fn(() => new Promise<never>(() => {})),
				}),
			});
			act(() =>
				useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
			);
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.invite.make"),
				}),
			);
			expect(closeButton()).toBeUndefined();
			act(() => vi.advanceTimersByTime(HOLD_LIMIT_MS));
			fireEvent.click(closeButton() as HTMLElement);
			expect(useTeamFlowsView.getState().dialog).toBeNull();
			// The overdue hold went with its dialog: the next one closes as
			// usual, and a new request is held for its own full time.
			act(() =>
				useTeamFlowsView
					.getState()
					.open({ kind: "waiting", organization: "o" }),
			);
			expect(closeButton()).toBeDefined();
			act(() =>
				useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
			);
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.invite.make"),
				}),
			);
			act(() => vi.advanceTimersByTime(HOLD_LIMIT_MS - 1_000));
			expect(closeButton()).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});

	it("is offered only where the host grants an invite and this app can sign it", () => {
		const studio = (manages: boolean) =>
			flows({
				workspaces: [
					{ id: "o", name: "Studio", role: "owner", manages, members: [] },
				],
			});
		show({ initial: studio(true) });
		fireEvent.pointerDown(screen.getByRole("button", { name: /Studio/ }), {
			button: 0,
			ctrlKey: false,
		});
		expect(
			screen.getByRole("menuitem", {
				name: t("team.flows.menu.invite", { name: "Studio" }),
			}),
		).toBeTruthy();
		cleanup();
		show({ initial: studio(false) });
		fireEvent.pointerDown(screen.getByRole("button", { name: /Studio/ }), {
			button: 0,
			ctrlKey: false,
		});
		expect(
			screen.queryByRole("menuitem", {
				name: t("team.flows.menu.invite", { name: "Studio" }),
			}),
		).toBeNull();
	});

	it("keeps invitations for a Work question workspace out of the general role picker", () => {
		show({ initial: flows({
			hosted: [{ id: "o", name: "Studio", state: "active", created: true, agentQuestions: true }],
			workspaces: [{ id: "o", name: "Studio", role: "owner", manages: true, members: [] }],
		}) });
		expect(screen.queryByRole("button", { name: t("team.sidebar.createChannel") })).toBeNull();
		fireEvent.pointerDown(screen.getByRole("button", { name: /Studio/ }), { button: 0, ctrlKey: false });
		expect(screen.getByRole("menuitem", { name: t("team.flows.menu.create") })).toBeTruthy();
		expect(screen.queryByRole("menuitem", {
			name: t("team.flows.menu.invite", { name: "Studio" }),
		})).toBeNull();
	});

	it("brings someone only into channels the inviter can add them to, and shows the link once", async () => {
		const actions = show();
		act(() =>
			useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
		);
		const choices = within(dialog()).getAllByRole("checkbox");
		expect(choices.map((each) => each.textContent)).toEqual(["design"]);
		fireEvent.click(
			within(dialog()).getByRole("radio", {
				name: t("team.flows.role.viewer"),
			}),
		);
		fireEvent.click(choices[0]);
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.invite.make"),
				}),
			);
		});
		expect(actions.invite).toHaveBeenCalledWith("o", {
			role: "viewer",
			conversations: ["c-design"],
		});
		expect(
			(within(dialog()).getByRole("textbox") as HTMLInputElement).value,
		).toBe("dure-team:1?i=abc");
		expect(within(dialog()).getByText(t("team.flows.link.once"))).toBeTruthy();
		// Closing would lose the link, so only Done closes it.
		expect(
			within(dialog()).queryByRole("button", { name: t("common.close") }),
		).toBeNull();
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("common.copyLink"),
				}),
			);
		});
		expect(writeText).toHaveBeenCalledWith("dure-team:1?i=abc");
	});

	it("cancels an open invite by its key", async () => {
		const actions = show({
			initial: flows({
				invites: new Map([
					[
						"o",
						[
							{
								key: "k1",
								role: "member",
								conversations: [],
								expiresAtMs: Date.now() + 1,
							},
						],
					],
				]),
			}),
		});
		act(() =>
			useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
		);
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.invite.cancel"),
				}),
			);
		});
		expect(actions.cancelInvite).toHaveBeenCalledWith("o", "k1");
	});
});

const JOIN: TeamJoin = {
	id: "j1",
	organizationName: "Harbor",
	inviterName: "Mina",
	displayName: "Theo",
	progress: { stage: "waiting" },
};

describe("joining", () => {
	it("opens a join's progress only over the form that sent it", async () => {
		const answers: ((value: { taken: true; join: string }) => void)[] = [];
		const join = vi.fn<TeamFlowsActions["join"]>(
			() => new Promise((resolve) => answers.push(resolve)),
		);
		show({ workspace: false, actions: flowActions({ join }) });
		const send = async () => {
			await act(async () => {
				fireEvent.change(within(dialog()).getByRole("textbox"), {
					target: { value: "dure-team:1?i=x" },
				});
			});
			fireEvent.change(within(dialog()).getAllByRole("textbox")[1], {
				target: { value: "Theo" },
			});
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.join.confirm"),
				}),
			);
		};
		// A form closed and opened again is not the one that sent the join.
		act(() => useTeamFlowsView.getState().open({ kind: "join" }));
		await send();
		act(() => useTeamFlowsView.getState().close());
		act(() => useTeamFlowsView.getState().open({ kind: "join" }));
		await act(async () => answers[0]({ taken: true, join: "j1" }));
		expect(useTeamFlowsView.getState().dialog).toEqual({ kind: "join" });
		// A form shown in place of a join that went is the one that sent it.
		act(() => useTeamFlowsView.getState().open({ kind: "join", join: "gone" }));
		await send();
		await act(async () => answers[1]({ taken: true, join: "j2" }));
		expect(useTeamFlowsView.getState().dialog).toEqual({
			kind: "join",
			join: "j2",
		});
	});

	it("keeps going when its form closes, and a late answer never takes over another flow", async () => {
		let answer: (value: { taken: true; join: string }) => void = () => {};
		const join = vi.fn<TeamFlowsActions["join"]>(
			() => new Promise((resolve) => (answer = resolve)),
		);
		show({ actions: flowActions({ join }) });
		act(() => useTeamFlowsView.getState().open({ kind: "join" }));
		await act(async () => {
			fireEvent.change(within(dialog()).getByRole("textbox"), {
				target: { value: "dure-team:1?i=x" },
			});
		});
		fireEvent.change(within(dialog()).getAllByRole("textbox")[1], {
			target: { value: "Theo" },
		});
		fireEvent.click(
			within(dialog()).getByRole("button", {
				name: t("team.flows.join.confirm"),
			}),
		);
		act(() => useTeamFlowsView.getState().close());
		act(() =>
			useTeamFlowsView.getState().open({ kind: "invite", organization: "o" }),
		);
		await act(async () => answer({ taken: true, join: "j1" }));
		expect(useTeamFlowsView.getState().dialog).toEqual({
			kind: "invite",
			organization: "o",
		});
	});

	it("says what is wrong with a link before anything is made", async () => {
		show({
			workspace: false,
			actions: flowActions({
				readLink: vi.fn(async () => ({
					taken: false as const,
					notice: { reason: "link.held" },
				})),
			}),
		});
		act(() => useTeamFlowsView.getState().open({ kind: "join" }));
		await act(async () => {
			fireEvent.change(within(dialog()).getByRole("textbox"), {
				target: { value: "dure-team:1?i=x" },
			});
		});
		expect(within(dialog()).getByText(t("team.notice.linkHeld"))).toBeTruthy();
		// One paragraph, announced once: never inside the field's error line.
		expect(dialog().querySelector("p p")).toBeNull();
		expect(within(dialog()).queryByRole("alert")).toBeNull();
		expect(
			(
				within(dialog()).getByRole("button", {
					name: t("team.flows.join.confirm"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
	});

	it("tells the joiner what the host can do before they join, then follows the join to the code", async () => {
		const actions = show({ workspace: false });
		act(() => useTeamFlowsView.getState().open({ kind: "join" }));
		await act(async () => {
			fireEvent.change(within(dialog()).getByRole("textbox"), {
				target: { value: " dure-team:1?i=x " },
			});
		});
		expect(
			within(dialog()).getByText(
				t("team.flows.join.hostCanRead", { name: "Harbor" }),
			),
		).toBeTruthy();
		fireEvent.change(within(dialog()).getAllByRole("textbox")[1], {
			target: { value: " Theo " },
		});
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.join.confirm"),
				}),
			);
		});
		expect(actions.join).toHaveBeenCalledWith("dure-team:1?i=x", "Theo");
		act(() => setFlows(flows({ joins: [JOIN] })));
		expect(
			within(dialog()).getByText(
				t("team.flows.join.waitingTitle", { name: "Mina" }),
			),
		).toBeTruthy();
		act(() =>
			setFlows(
				flows({
					joins: [
						{
							...JOIN,
							progress: {
								stage: "code",
								code: "195113",
								admitted: false,
								matched: false,
							},
						},
					],
				}),
			),
		);
		expect(within(dialog()).getByText("195 113")).toBeTruthy();
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.join.matched", { name: "Mina" }),
				}),
			);
		});
		expect(actions.confirmMatch).toHaveBeenCalledWith("j1");
	});

	it("gives up a join when the numbers did not match", async () => {
		const actions = show({
			workspace: false,
			initial: flows({
				joins: [
					{
						...JOIN,
						progress: {
							stage: "code",
							code: "195113",
							admitted: true,
							matched: false,
						},
					},
				],
			}),
		});
		act(() => useTeamFlowsView.getState().open({ kind: "join", join: "j1" }));
		// The host's "admitted" is not shown as the inviter's word before the
		// person's own check: someone who changed the link could make it true.
		expect(within(dialog()).queryByRole("status")).toBeNull();
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.join.noMatch"),
				}),
			);
		});
		expect(actions.cancelJoin).toHaveBeenCalledWith("j1");
		expect(actions.confirmMatch).not.toHaveBeenCalled();
	});

	it("lists a join under way beside the workspaces, asking for the person while there is a number to read", () => {
		show({
			workspace: false,
			initial: flows({
				joins: [
					{
						...JOIN,
						progress: {
							stage: "code",
							code: "195113",
							admitted: false,
							matched: false,
						},
					},
				],
			}),
		});
		const row = screen.getByRole("button", { name: /Harbor/ });
		expect(
			within(row).getByText(t("team.flows.join.status.code")).className,
		).toContain("text-status-warn");
		fireEvent.click(row);
		expect(useTeamFlowsView.getState().dialog).toEqual({
			kind: "join",
			join: "j1",
		});
	});

	it("says why a join ended, and takes it off the list when closed", () => {
		const actions = show({
			workspace: false,
			initial: flows({
				joins: [
					{ ...JOIN, progress: { stage: "ended", reason: "join_refused" } },
				],
			}),
		});
		act(() => useTeamFlowsView.getState().open({ kind: "join", join: "j1" }));
		expect(
			within(dialog()).getByText(t("team.notice.joinRefused")),
		).toBeTruthy();
		const footerClose = within(dialog())
			.getAllByRole("button", { name: t("common.close") })
			.find((button) => button.dataset.slot !== "dialog-close");
		fireEvent.click(footerClose as HTMLElement);
		expect(actions.dismissJoin).toHaveBeenCalledWith("j1");
	});
});

const READY: TeamWaitingJoin = {
	principal: "p-theo",
	displayName: "Theo",
	handle: "theo-2",
	role: "member",
	stage: "ready",
	looksLike: [{ name: "Theo", handle: "theo" }],
	expiresAtMs: Date.now() + 3_600_000,
};

describe("admitting", () => {
	it("still says who is in when the host takes them off the list before the answer", async () => {
		const admit = vi.fn<TeamFlowsActions["admit"]>(async () => {
			act(() => setFlows(flows()));
			return { taken: true, leftOut: [] };
		});
		show({
			initial: flows({ waiting: new Map([["o", [READY]]]) }),
			actions: flowActions({ admit }),
		});
		act(() =>
			useTeamFlowsView.getState().open({ kind: "waiting", organization: "o" }),
		);
		await act(async () => {
			fireEvent.click(
				within(dialog()).getByRole("button", {
					name: t("team.flows.waiting.admit"),
				}),
			);
		});
		expect(
			within(dialog()).getByText(
				t("team.flows.waiting.admitted", { name: "Theo" }),
			),
		).toBeTruthy();
	});

	it("never shows the owner's code in the window, and marks a name that reads like someone already in", () => {
		show({ initial: flows({ waiting: new Map([["o", [READY]]]) }) });
		act(() =>
			useTeamFlowsView.getState().open({ kind: "waiting", organization: "o" }),
		);
		expect(within(dialog()).queryByText(/195/)).toBeNull();
		// The joiner's chosen name is never part of the app's own sentences.
		expect(within(dialog()).getByText("Theo").tagName).toBe("P");
		expect(
			within(dialog()).getByText(
				t("team.flows.waiting.looksLike", { name: "Theo", handle: "theo" }),
			),
		).toBeTruthy();
	});

	it("shows the code only where a test device has no OS prompt to show it", () => {
		show({
			initial: flows({
				waiting: new Map([["o", [{ ...READY, testCode: "195113" }]]]),
			}),
		});
		act(() =>
			useTeamFlowsView.getState().open({ kind: "waiting", organization: "o" }),
		);
		expect(
			within(dialog()).getByText(
				t("team.flows.waiting.testCode", { code: "195 113" }),
			),
		).toBeTruthy();
	});

	it("admits only a join whose code exists, and names the channels the host left out as that workspace does", async () => {
		const actions = show({
			elsewhere: true,
			initial: flows({
				waiting: new Map([
					[
						"o",
						[
							READY,
							{
								...READY,
								principal: "p-ray",
								displayName: "Ray",
								handle: "ray",
								stage: "answered",
								looksLike: [],
							},
						],
					],
				]),
			}),
			actions: flowActions({
				admit: vi.fn(async () => ({
					taken: true as const,
					leftOut: ["c-design"],
				})),
			}),
		});
		fireEvent.click(
			screen.getByRole("button", {
				name: new RegExp(t("team.flows.waiting.row")),
			}),
		);
		const [ready, answering] = within(dialog()).getAllByRole("listitem");
		expect(
			(
				within(answering).getByRole("button", {
					name: t("team.flows.waiting.admit"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		await act(async () => {
			fireEvent.click(
				within(ready).getByRole("button", {
					name: t("team.flows.waiting.admit"),
				}),
			);
		});
		expect(actions.admit).toHaveBeenCalledWith("o", "p-theo");
		expect(
			within(dialog()).getByText(
				t("team.flows.waiting.leftOut", { channels: "#design" }),
			),
		).toBeTruthy();
	});
});
