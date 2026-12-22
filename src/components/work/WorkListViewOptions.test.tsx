// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { DEFAULT_WORK_LIST_VIEW_OPTIONS } from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import { noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({
	rows: [] as WorkRow[],
}));

vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => {
		const choices = useWorkListChoices();
		const list = { rows: listed.rows, every: listed.rows };
		const projectOf = (row: WorkRow) => {
			const id = row.agent?.app.projectId;
			return id ? { id, name: id } : undefined;
		};
		return {
			...list,
			...organizeWorkRows(list, choices, projectOf),
			choices,
			projectOf,
			selected: undefined,
		};
	},
	useRowName: (row: WorkRow | undefined) =>
		row?.agent?.app.displayName ?? row?.agent?.id ?? row?.key ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

const initialStore = useStore.getState();

function makeRow(
	id: string,
	options: {
		project?: string;
		label?: string;
		profile?: string;
		pinned?: number;
		preview?: string;
		sshHostId?: string;
	} = {},
): WorkRow {
	const profile = options.profile ?? "local";
	const preview = options.preview ?? `${id} preview`;
	return {
		key: `${profile}\n${id}`,
		waits: false,
		atMs: 1_000,
		agent: {
			id,
			profile,
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			...(options.pinned !== undefined ? { pinned: options.pinned } : {}),
			app: agentFixture({
				id,
				name: id,
				displayName: options.label ?? id,
				projectId: options.project ?? "web",
				...(options.sshHostId
					? {
							sessionKind: "ssh",
							runtimeBinding: {
								schemaVersion: 1,
								runtime: "hmux_managed_v1",
								source: "ssh",
								hostId: options.sshHostId,
								backendProfileId: options.sshHostId,
								sessionId: `sess-${id}`,
								workspaceId: "ws-ssh",
								createIdempotencyKey: `create-${id}`,
								commandBridgeNonce: `nonce-${id}`,
							},
						}
					: {}),
			}),
		},
		direct: {
			key: `${profile} dm-${id}`,
			conversation: `dm-${id}`,
			kind: "dm",
			with: [{ principal: `p-${id}`, kind: "agent", agentId: id, name: id }],
			newest: { seq: 1, atMs: 1_000, author: `p-${id}`, text: preview, files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile },
			notSent: false,
		},
	};
}

describe("Work sidebar organize menu and bands", () => {
	beforeEach(() => {
		useStore.setState(initialStore, true);
		useWorkListChoices.setState(noChoices);
		useWorkListViewStore.setState(DEFAULT_WORK_LIST_VIEW_OPTIONS);
		useWorkConversationStore.setState({ query: null, all: false });
		useAgentAttention.setState({ displayStates: {} });
		listed.rows = [];
	});

	afterEach(() => {
		cleanup();
		useStore.setState(initialStore, true);
		useWorkListChoices.setState(noChoices);
		useWorkListViewStore.setState(DEFAULT_WORK_LIST_VIEW_OPTIONS);
		useWorkConversationStore.setState({ query: null, all: false });
		useAgentAttention.setState({ displayStates: {} });
	});

	it("renders a collapsible Projects band above multiple projects and switches between Projects, Connections, and In one list", () => {
		useStore.setState({
			sshHosts: [
				{
					id: "build-box",
					name: "Build Box",
					host: "build.example",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
		});
		listed.rows = [
			makeRow("a", { project: "web", label: "Web Worker" }),
			makeRow("b", {
				project: "api",
				label: "API Runner",
				profile: "build-box",
				sshHostId: "build-box",
			}),
		];

		render(<WorkConversationList />);

		const projectsBand = screen.getByRole("button", {
			name: t("work.list.view.sectionProjects"),
		});
		expect(projectsBand.getAttribute("aria-expanded")).toBe("true");
		expect(screen.getByText("Web Worker")).toBeTruthy();

		// Collapsing the Projects band hides its project groups and shows row count.
		fireEvent.click(projectsBand);
		expect(projectsBand.getAttribute("aria-expanded")).toBe("false");
		expect(screen.queryByText("Web Worker")).toBeNull();
		fireEvent.click(projectsBand);
		expect(screen.getByText("Web Worker")).toBeTruthy();

		// Switching organize mode to By connection groups by computer.
		act(() => useWorkListViewStore.getState().setOrganizeBy("connection"));
		expect(
			screen.getByRole("button", {
				name: t("work.list.view.sectionConnections"),
			}),
		).toBeTruthy();
		expect(
			screen.getByRole("button", {
				name: new RegExp(`^${t("common.backend.thisComputer")}`),
			}),
		).toBeTruthy();
		expect(screen.getByRole("button", { name: /^Build Box/ })).toBeTruthy();

		// Switching to In one list shows a flat Recents band without project/connection folders.
		act(() => useWorkListViewStore.getState().setOrganizeBy("list"));
		expect(
			screen.getByRole("button", {
				name: t("work.list.view.sectionRecents"),
			}),
		).toBeTruthy();
		expect(screen.queryByRole("button", { name: /^Build Box/ })).toBeNull();
		expect(screen.getByText("Web Worker")).toBeTruthy();
		expect(screen.getByText("API Runner")).toBeTruthy();
	});

	it("shows active filter strip, handles filtered-empty state, and clears filter on click", () => {
		listed.rows = [
			makeRow("busy", { project: "web", label: "Busy Agent" }),
			makeRow("idle", { project: "web", label: "Idle Agent" }),
		];
		useAgentAttention.setState({
			displayStates: { busy: "working", idle: "waiting" },
		});

		render(<WorkConversationList />);

		act(() => useWorkListViewStore.getState().setFilterBy("working"));
		expect(screen.getByText("Busy Agent")).toBeTruthy();
		expect(screen.queryByText("Idle Agent")).toBeNull();
		const activeStrip = document.querySelector<HTMLElement>(
			'[data-slot="work-active-filter"]',
		);
		expect(activeStrip?.textContent).toContain(
			t("work.list.view.filterWorking"),
		);

		// Switching to Unread with no unread conversations renders filtered-empty state.
		act(() => useWorkListViewStore.getState().setFilterBy("unread"));
		expect(screen.getByText(t("work.list.view.noFilterMatches"))).toBeTruthy();

		const clearButtons = screen.getAllByRole("button", {
			name: t("work.list.view.clearFilter"),
		});
		fireEvent.click(clearButtons[clearButtons.length - 1] as HTMLButtonElement);
		expect(useWorkListViewStore.getState().filterBy).toBe("all");
		expect(screen.getByText("Busy Agent")).toBeTruthy();
		expect(screen.getByText("Idle Agent")).toBeTruthy();
	});

	it("toggles compact single-line rows by hiding message previews", () => {
		listed.rows = [
			makeRow("a", { project: "web", label: "Agent A", preview: "Preview A" }),
		];
		render(<WorkConversationList />);
		expect(screen.getByText("Preview A")).toBeTruthy();

		act(() => useWorkListViewStore.getState().setShowPreviews(false));
		expect(screen.queryByText("Preview A")).toBeNull();
		expect(
			screen.getByText("Agent A").closest("button")?.getAttribute("data-compact"),
		).toBe("true");
	});

	it("creates an empty custom section from the organize menu dialog and removes it directly", async () => {
		listed.rows = [makeRow("a", { project: "web", label: "Agent A" })];
		render(<WorkConversationList />);

		const organizeButton = screen.getByRole("button", {
			name: t("work.list.view.label"),
		});
		fireEvent.keyDown(organizeButton, { key: "Enter" });
		const createItem = await screen.findByRole("menuitem", {
			name: t("work.row.create"),
		});
		fireEvent.click(createItem);

		const dialog = await screen.findByRole("dialog", {
			name: t("work.row.create"),
		});
		const input = within(dialog).getByRole("textbox", {
			name: t("work.row.sectionName"),
		});
		fireEvent.change(input, { target: { value: "Sprint 12" } });
		fireEvent.click(
			within(dialog).getByRole("button", {
				name: t("work.list.view.createConfirm"),
			}),
		);

		expect(screen.getByRole("button", { name: /^Sprint 12/ })).toBeTruthy();
		expect(screen.getByText(t("work.list.view.emptySection"))).toBeTruthy();

		const removeBtn = screen.getByRole("button", {
			name: t("work.list.view.removeSection"),
		});
		fireEvent.click(removeBtn);
		expect(screen.queryByRole("button", { name: /^Sprint 12/ })).toBeNull();
	});
});
