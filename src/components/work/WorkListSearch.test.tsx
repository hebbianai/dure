// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows, withGroupFolded } from "@/lib/work/workSections";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({ rows: [] as WorkRow[], every: [] as WorkRow[] }));
vi.mock("@/components/work/useWorkConversations", async (original) => ({
	...(await original<typeof import("@/components/work/useWorkConversations")>()),
	useWorkConversations: () => {
		const choices = useWorkListChoices.getState();
		const list = { rows: listed.rows, every: listed.every };
		return { choices, ...organizeWorkRows(list, choices, () => ({ id: "p", name: "one" })), every: listed.every, selected: undefined };
	},
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

const initial = useStore.getState();
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useWorkConversationStore.setState({ query: null, all: false });
});

/** A row of one of the app's agents, named `name`, in the project `project`;
 * with `said`, its conversation's newest words. */
function row(id: string, name: string, project: string, said?: string): WorkRow {
	return {
		key: `local\n${id}`,
		waits: false,
		agent: {
			id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id, name: id, displayName: name, projectId: project }),
		},
		...(said === undefined
			? {}
			: {
					atMs: 1_000,
					direct: {
						key: `local dm-${id}`,
						conversation: `dm-${id}`,
						kind: "dm" as const,
						with: [{ principal: `p-${id}`, kind: "agent" as const, agentId: id, name }],
						newest: { seq: 1, atMs: 1_000, author: `p-${id}`, text: said, files: 0 },
						unread: 0,
						lastReadSeq: 1,
						source: { profile: "local" },
						notSent: false,
					},
				}),
	};
}

function seed() {
	const lead = row("lead", "Release lead", "p-dure", "The login work is split in three.");
	const docs = row("docs", "Docs site", "p-site", "Published.");
	// Managed, and it said nothing: the list leaves it out.
	const worker = row("worker", "QA runner", "p-dure");
	listed.rows = [lead, docs];
	listed.every = [lead, docs, worker];
	useStore.setState({
		projects: [
			{ id: "p-dure", name: "dure", path: "/repo/dure", kind: "local", isRepo: true },
			{ id: "p-site", name: "website", path: "/repo/website", kind: "local", isRepo: true },
		],
		agents: listed.every.flatMap((each) => (each.agent ? [each.agent.app] : [])),
	});
}

const names = () => screen.queryAllByRole("listitem").map((item) => item.textContent ?? "");
const icon = () => screen.getByRole("button", { name: t("work.conversations.search") });
const field = () => screen.getByRole("textbox", { name: t("work.conversations.search") });
const search = (text: string) => fireEvent.change(field(), { target: { value: text } });

describe("search in the Work list (#2651)", () => {
	it("opens from the icon beside the name, with the field ready to type in", () => {
		seed();
		render(<WorkConversationList />);
		expect(screen.queryByRole("textbox")).toBeNull();
		fireEvent.click(icon());
		expect(document.activeElement).toBe(field());
		expect(icon().getAttribute("aria-pressed")).toBe("true");
		// Nothing typed yet: the list is as it was.
		expect(names()).toHaveLength(2);
	});

	it("finds by name, project and the newest words, also an agent the list leaves out", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		expect(names()).toEqual([expect.stringContaining("QA runner")]);
		search("DURE");
		expect(names()).toEqual([expect.stringContaining("Release lead"), expect.stringContaining("QA runner")]);
		search("published");
		expect(names()).toEqual([expect.stringContaining("Docs site")]);
	});

	it("finds a row in a group the person folded, with no heading among what is found", () => {
		seed();
		// A section beside the project gives both a heading; the project is folded.
		const sectioned = changeRow(noChoices, listed.rows[1], { operation: "move", section: "Site" });
		useWorkListChoices.setState(withGroupFolded(sectioned, "project:p", true));
		render(<WorkConversationList />);
		expect(names()).toEqual([expect.stringContaining("Docs site")]);
		expect(screen.getByRole("button", { name: /^one/, expanded: false })).toBeTruthy();
		fireEvent.click(icon());
		search("release");
		expect(names()).toEqual([expect.stringContaining("Release lead")]);
		expect(screen.queryByRole("button", { name: /^one/ })).toBeNull();
		useWorkListChoices.setState(noChoices);
	});

	it("says so when nothing matches", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("no such agent");
		expect(names()).toEqual([]);
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
	});

	it("closes on Escape: the list is back, and the icon has the focus", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		fireEvent.keyDown(field(), { key: "Escape" });
		expect(screen.queryByRole("textbox")).toBeNull();
		expect(names()).toHaveLength(2);
		expect(document.activeElement).toBe(icon());
		expect(useWorkConversationStore.getState().query).toBeNull();
	});

	it("opens the one that was found, though the list leaves it out", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		fireEvent.click(screen.getByRole("button", { name: /QA runner/ }));
		expect(useWorkConversationStore.getState().selected).toBe("local\nworker");
	});
});
