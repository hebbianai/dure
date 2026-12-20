// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

const listed = vi.hoisted(() => ({ rows: [] as WorkRow[] }));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({ rows: listed.rows, shown: listed.rows.length, selected: undefined }),
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(cleanup);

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
	it("marks what is unread under the time, with its number past one, and says it in words", () => {
		listed.rows = [row("one", 1), row("three", 3), row("asks", 0, { asking: 1 }, true), row("read", 0)];
		render(<WorkConversationList />);
		const named = (key: string) => screen.getByRole("button", { name: new RegExp(`^${key}`) });
		expect(named("one").textContent).toContain(t("work.conversations.unread", { count: 1 }));
		expect(named("three").textContent).toContain(t("work.conversations.unread", { count: 3 }));
		expect(named("three").querySelector("[aria-hidden='true'].bg-status-warn")?.textContent).toBe("3");
		expect(named("one").querySelector("[aria-hidden='true'].bg-status-warn")?.textContent).toBe("");
		// A row that waits for an answer has its own mark, and no unread one.
		for (const key of ["asks", "read"]) {
			expect(named(key).querySelector(".bg-status-warn")).toBeNull();
			expect(named(key).textContent).not.toContain(t("work.conversations.unread", { count: 0 }));
		}
	});
});
