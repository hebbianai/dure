// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	hints: {} as Record<string, string>,
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => {
		const choices = useWorkListChoices();
		const list = { rows: listed.rows, every: listed.rows };
		const projectOf = (row: WorkRow) => {
			const id = row.agent?.app.projectId;
			if (!id) return undefined;
			const hint = listed.hints[id];
			const name = id.split(":")[0];
			return { id, name, ...(hint ? { hint } : {}) };
		};
		return { ...list, ...organizeWorkRows(list, choices, projectOf), choices, selected: undefined };
	},
	useRowName: (row: WorkRow | undefined) => row?.agent?.id ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	listed.hints = {};
	useWorkListChoices.setState(noChoices);
	useWorkConversationStore.setState({ all: false });
});

/** One of the app's agents in `project`, under `manager`. */
function agent(id: string, project: string, manager?: string): WorkRow {
	return {
		key: `local\n${id}`,
		waits: false,
		agent: {
			id,
			profile: "local",
			managed: manager !== undefined,
			...(manager ? { lead: `local\n${manager}` } : {}),
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id, projectId: project }),
		},
	};
}

/** Each group as it shows: its heading, then its rows, one under its lead marked ">". */
function groups() {
	return [...document.querySelectorAll<HTMLElement>('[data-slot="work-group"]')].map((group) => [
		group.querySelector("h3")?.textContent ?? null,
		...within(group)
			.queryAllByRole("listitem")
			.map((item) => `${item.querySelector("[data-under]") ? ">" : ""}${item.textContent}`),
	]);
}

const heading = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`) });

describe("the Work list in groups (#2651)", () => {
	it("stands under a heading for each project, each lead with its workers under it", () => {
		listed.rows = [agent("fix", "web", "lead"), agent("crawler", "data"), agent("lead", "web")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["data", "crawler"],
			["web", "lead", ">fix"],
		]);
	});

	it("is a plain list with one project and no section of the person's", () => {
		listed.rows = [agent("fix", "web"), agent("lead", "web")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([[null, "fix", "lead"]]);
	});

	it("folds a group on a click on its heading, says how many it holds, and keeps it folded", () => {
		listed.rows = [agent("a", "web"), agent("b", "web"), agent("c", "data")];
		render(<WorkConversationList />);
		expect(heading("web").getAttribute("aria-expanded")).toBe("true");
		fireEvent.click(heading("web"));
		expect(groups()).toEqual([["data", "c"], ["web2"]]);
		expect(heading("web").getAttribute("aria-expanded")).toBe("false");
		expect(useWorkListChoices.getState().folded).toEqual({ "project:web": "1" });
		fireEvent.click(heading("web"));
		expect(groups()).toEqual([
			["data", "c"],
			["web", "a", "b"],
		]);
	});

	it("gives a section of the person's the same heading, before the projects", () => {
		listed.rows = [agent("a", "web"), agent("b", "web")];
		useWorkListChoices.setState(changeRow(noChoices, listed.rows[1], { operation: "move", section: "Release" }));
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["Release", "b"],
			["web", "a"],
		]);
		expect(heading("Release").className).toBe(heading("web").className);
	});

	it("shows a long group's first rows until Show all", () => {
		listed.rows = [
			...Array.from({ length: RESTING_SHOWN + 2 }, (_, at) => agent(`w${at}`, "web")),
			agent("d", "data"),
		];
		render(<WorkConversationList />);
		const more = screen.getByRole("button", { name: t("work.conversations.showAll", { count: RESTING_SHOWN + 2 }) });
		expect(groups()[1]).toHaveLength(1 + RESTING_SHOWN);
		fireEvent.click(more);
		expect(groups()[1]).toHaveLength(1 + RESTING_SHOWN + 2);
	});

	it("names the conversations of no known project Other", () => {
		listed.rows = [agent("a", "web"), { key: "far", waits: false }];
		render(<WorkConversationList />);
		expect(groups().map(([name]) => name)).toEqual(["web", t("work.row.other")]);
	});

	it("renders a project hint beside its heading when two projects share a name (#2174)", () => {
		listed.hints = { "dure:local": "dev/dure", "dure:ssh": "build-box" };
		listed.rows = [agent("a", "dure:local"), agent("b", "dure:ssh"), agent("c", "solo")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["dure · build-box", "b"],
			["dure · dev/dure", "a"],
			["solo", "c"],
		]);
		expect(heading("dure · build-box").getAttribute("title")).toBe("dure · build-box");
		expect(heading("solo").getAttribute("title")).toBe("solo");
	});
});
