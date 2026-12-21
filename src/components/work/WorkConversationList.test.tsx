// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { noChoices, organizeWorkRows } from "@/lib/work/workSections";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({ rows: [] as WorkRow[] }));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({
		choices: noChoices,
		...organizeWorkRows({ rows: listed.rows, every: listed.rows }, noChoices),
		every: listed.rows,
		selected: undefined,
	}),
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	useAgentAttention.setState({ displayStates: {} });
});

/** A row's button, by the words it shows. */
const named = (key: string) => screen.getByText(`${key} says`).closest("button") as HTMLButtonElement;

/** The same row for one of the app's agents, whose session is in `state`. */
function agentRow(key: string, unread: number, state: AgentDisplayState): WorkRow {
	useAgentAttention.setState((current) => ({ displayStates: { ...current.displayStates, [key]: state } }));
	return {
		...row(key, unread),
		agent: {
			id: key,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id: key, provider: "claude" }),
		},
	};
}

/** The tone of the dot on a row's mark; undefined when it has none. */
const dotTone = (key: string) => named(key).querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone;

function row(key: string, unread: number, extra: Partial<DirectConversation> = {}, waits = unread > 0): WorkRow {
	return {
		key,
		waits,
		atMs: 1_000,
		direct: {
			key,
			conversation: key,
			kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: key, name: key }],
			newest: { seq: 4, atMs: 1_000, author: "agent", text: `${key} says`, files: 0 },
			unread,
			lastReadSeq: 4 - unread,
			source: { profile: "local" },
			notSent: false,
			...extra,
		},
	};
}

describe("the Work list's rows (#2970)", () => {
	it("shows how many words are unread under the time from two up, and says it in words", () => {
		listed.rows = [row("one", 1), row("three", 3), row("asks", 0, { asking: 1 }, true), row("read", 0)];
		render(<WorkConversationList />);
		expect(named("one").textContent).toContain(t("work.conversations.unread", { count: 1 }));
		expect(named("three").textContent).toContain(t("work.conversations.unread", { count: 3 }));
		expect(named("three").querySelector("[aria-hidden='true'].bg-status-warn")?.textContent).toBe("3");
		// One unread has one orange sign, the dot on the row's mark.
		expect(named("one").querySelector(".bg-status-warn")).toBeNull();
		expect(dotTone("one")).toBe("attention");
		// A row that waits for an answer has its own mark, and no unread one.
		for (const key of ["asks", "read"]) {
			expect(named(key).querySelector(".bg-status-warn")).toBeNull();
			expect(named(key).textContent).not.toContain(t("work.conversations.unread", { count: 0 }));
		}
	});
});

describe("the mark on a Work row (#2651)", () => {
	it("is orange while the row waits for the person, also for words no session state knows", () => {
		listed.rows = [
			agentRow("unread", 2, "waiting"),
			agentRow("busy-unread", 1, "working"),
			agentRow("approval", 0, "blocked"),
			agentRow("busy", 0, "working"),
			agentRow("rests", 0, "waiting"),
			// An agent this app doesn't list has no session to read.
			row("elsewhere", 1),
			row("elsewhere-read", 0),
		];
		render(<WorkConversationList />);
		expect(dotTone("unread")).toBe("attention");
		expect(dotTone("busy-unread")).toBe("attention");
		expect(dotTone("approval")).toBe("attention");
		expect(dotTone("busy")).toBe("live");
		expect(dotTone("rests")).toBeUndefined();
		expect(dotTone("elsewhere")).toBe("attention");
		expect(dotTone("elsewhere-read")).toBeUndefined();
		// It is an agent's row all the same, never a terminal's.
		expect(named("elsewhere").querySelector(".terminal-glyph")).toBeNull();
	});

	it("keeps a failed session's red over the orange", () => {
		listed.rows = [agentRow("failed", 1, "error")];
		render(<WorkConversationList />);
		expect(dotTone("failed")).toBe("danger");
	});

	it("puts a red sign before the time on an answer that wasn't sent", () => {
		listed.rows = [row("kept", 0, { notSent: true }), row("sent", 0)];
		render(<WorkConversationList />);
		const sign = screen.getByLabelText(t("work.conversations.notSent"));
		expect(named("kept").contains(sign)).toBe(true);
		expect(sign.classList.contains("text-status-error")).toBe(true);
		expect(sign.compareDocumentPosition(named("kept").querySelector("time") as Element)).toBe(
			Node.DOCUMENT_POSITION_FOLLOWING,
		);
	});
});
