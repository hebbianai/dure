// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import {
	conversationKey,
	type TeamAttachment,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
} from "@/lib/team/teamModel";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	openExternalUrl: vi.fn(),
	readAttachment: vi.fn<
		() => Promise<{ mime: string; dataB64: string }>
	>(),
	openAttachment: vi.fn<() => Promise<void>>(),
}));

vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: (url: string) => mocks.openExternalUrl(url),
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: () => <div data-testid="work-session" />,
}));

const ORG = "org-1";
const CONV_ID = "dm-login-fix";
const CONV_KEY = conversationKey(ORG, CONV_ID);

const project: Project = {
	id: "proj-dure",
	name: "dure",
	kind: "local",
	path: "/work/dure",
	isRepo: true,
};

const agent: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: project.id,
	sessionId: "sess-a",
	sessionKind: "pty",
	worktreePath: "/work/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
};

const notesFile: TeamAttachment = {
	id: "file-notes",
	name: "release-notes.md",
	mediaType: "text/markdown",
	bytes: 2048,
	sha256: "a".repeat(64),
};

const traceFile: TeamAttachment = {
	id: "file-trace",
	name: "auth-trace.log",
	mediaType: "text/plain",
	bytes: 512,
	sha256: "b".repeat(64),
};

function buildSource() {
	const messages: TeamMessage[] = [
		{
			id: "m-1",
			conversation: CONV_ID,
			seq: 1,
			author: "prn-agent",
			createdAtMs: Date.now() - 60_000,
			body: "Trace from https://github.com/hebbianai/dure/issues/412.",
			mentions: [],
			clientId: "cid-1",
			replies: 0,
			shownAs: "agent",
			reactions: [],
			attachments: [traceFile],
		},
		{
			id: "m-2",
			conversation: CONV_ID,
			seq: 2,
			author: "prn-agent",
			createdAtMs: Date.now() - 10_000,
			body: "Drafted notes in https://github.com/hebbianai/dure/pull/418.",
			mentions: [],
			clientId: "cid-2",
			replies: 0,
			shownAs: "agent",
			reactions: [],
			attachments: [notesFile],
		},
	];
	const snapshot: TeamChannelsSnapshot = {
		organizations: [
			{
				id: ORG,
				name: "Personal",
				personal: true,
				granted: ["organization.read"],
			},
		],
		organizationMembers: new Map([[ORG, ["prn-me", "prn-agent"]]]),
		viewer: "prn-me",
		directory: new Map([
			["prn-me", { id: "prn-me", kind: "person", name: "You", handle: "you" }],
			[
				"prn-agent",
				{
					id: "prn-agent",
					kind: "agent",
					owner: "prn-me",
					name: agent.name,
					handle: agent.name,
					agentId: agent.id,
				},
			],
		]),
		conversations: new Map([
			[
				ORG,
				[
					{
						key: CONV_KEY,
						conversation: {
							id: CONV_ID,
							kind: "dm",
							visibility: "private",
							name: agent.name,
							lastSeq: 2,
						},
						granted: ["conversation.read", "message.post"],
						unread: 0,
						mentions: 0,
						lastReadSeq: 2,
					},
				],
			],
		]),
		messages: new Map([[CONV_KEY, messages]]),
		members: new Map([[CONV_KEY, ["prn-me", "prn-agent"]]]),
		milestones: new Map(),
		unsent: new Map(),
		refused: new Map(),
	};
	const ok = async () => ({ taken: true as const });
	const actions: TeamChannelsActions = {
		show: vi.fn(),
		showMoreMembers: vi.fn(ok),
		showEarlier: vi.fn(async () => ({ taken: true as const, came: false })),
		markRead: vi.fn(ok),
		post: vi.fn(ok),
		edit: vi.fn(ok),
		remove: vi.fn(ok),
		takeDown: vi.fn(ok),
		react: vi.fn(ok),
		answer: vi.fn(ok),
		readAttachment: () => mocks.readAttachment(),
		readAttachmentHead: vi.fn(async () => ({
			bytes: new Uint8Array(),
			whole: true,
		})),
		openAttachment: () => mocks.openAttachment(),
		createChannel: vi.fn(async () => ({ taken: true as const, conversation: CONV_KEY })),
		openDirectMessage: vi.fn(async () => ({ taken: true as const, conversation: CONV_KEY })),
		tryAgain: vi.fn(ok),
		tryAllAgain: vi.fn(ok),
		closeRefused: vi.fn(),
		resetMemory: vi.fn(ok),
		signAgain: vi.fn(async () => ({ taken: true as const, signed: 0 })),
		writeAnyway: vi.fn(),
	};
	return { snapshot, actions };
}

const row: WorkRow = {
	key: `local\n${agent.id}`,
	waits: false,
	agent: {
		id: agent.id,
		profile: "local",
		managed: false,
		leads: false,
		needsPerson: false,
		session: "live",
		app: agent,
	},
	direct: {
		key: `local\n${CONV_ID}`,
		conversation: CONV_ID,
		kind: "dm",
		with: [
			{
				principal: "prn-agent",
				kind: "agent",
				agentId: agent.id,
				name: agent.name,
			},
		],
		newest: {
			seq: 2,
			atMs: Date.now() - 10_000,
			author: "prn-agent",
			text: "Drafted notes",
			files: 1,
		},
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

describe("WorkSideFiles", () => {
	beforeEach(() => {
		mocks.openExternalUrl.mockReset();
		mocks.readAttachment.mockReset();
		mocks.readAttachment.mockResolvedValue({
			mime: "text/markdown",
			dataB64: btoa("# Release 0.2.154\n\nFixes sign-in error."),
		});
		mocks.openAttachment.mockReset();
		mocks.openAttachment.mockResolvedValue(undefined);
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useWorkSideStore.getState().openTab(row.key, "files");
		useChannelsView.setState({ messageJump: null });
		useStore.setState({ projects: [project], agents: [agent] });
	});

	afterEach(() => {
		cleanup();
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useChannelsView.setState({ messageJump: null });
	});

	it("lists agent files newest first with PR/issue links, previews in the same side, and jumps to the message", async () => {
		render(
			<TooltipProvider>
				<TeamChannelsProvider source={buildSource()}>
					<WorkDirectConversation row={row} />
				</TeamChannelsProvider>
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		const fileButtons = within(aside).getAllByRole("button");
		const names = fileButtons.map((button) => button.textContent ?? "");
		const notesIdx = names.findIndex((text) => text.includes("release-notes.md"));
		const traceIdx = names.findIndex((text) => text.includes("auth-trace.log"));
		expect(notesIdx).toBeGreaterThanOrEqual(0);
		expect(traceIdx).toBeGreaterThan(notesIdx);

		// PR and issue links appear under Links and open externally.
		const prLink = within(aside).getByRole("button", {
			name: /PR #418/,
		});
		fireEvent.click(prLink);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"https://github.com/hebbianai/dure/pull/418",
		);

		// Clicking a file opens its preview inside the same right side.
		fireEvent.click(
			within(aside).getByRole("button", { name: /release-notes\.md/ }),
		);
		expect(
			await within(aside).findByText(/# Release 0\.2\.154/),
		).toBeTruthy();

		// "Go to message" dispatches the shared jump request for seq 2.
		const jumps: { conversation: string; seq: number }[] = [];
		const unsubscribe = useChannelsView.subscribe((state) => {
			if (state.messageJump) {
				jumps.push({
					conversation: String(state.messageJump.conversation),
					seq: state.messageJump.seq,
				});
			}
		});
		fireEvent.click(
			within(aside).getByRole("button", {
				name: t("work.side.files.goToMessage"),
			}),
		);
		unsubscribe();
		expect(jumps).toContainEqual({
			conversation: String(CONV_KEY),
			seq: 2,
		});
		// TeamTimeline consumes and clears the jump request for the mounted conversation.
		await waitFor(() => {
			expect(useChannelsView.getState().messageJump).toBeNull();
		});

		// "Open" calls the channel's native openAttachment action.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.files.open") }),
		);
		expect(mocks.openAttachment).toHaveBeenCalledTimes(1);

		// Back returns to the Files list.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("work.side.tab.files") }),
		);
		expect(within(aside).getByText("auth-trace.log")).toBeTruthy();
	});
});
