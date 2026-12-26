// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { NewAgentCheckout } from "@/lib/work/newAgentDraft";
import type { useWorkNew } from "./useWorkNew";
import { WorkNewRunLine } from "./WorkNewRunLine";

vi.mock("@/lib/agents/repoBranchLoad", () => ({
	readRepoBranchState: async () => ({ branches: [], worktrees: [] }),
}));
afterEach(cleanup);

function line(isRepo: boolean, checkout: NewAgentCheckout) {
	const folder = { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo };
	const state = {
		choices: { provider: "codex", projectId: "cedar", permission: "inherit", hostId: null },
		change: vi.fn(),
		hosts: [],
		accountChoices: [],
		models: { options: [] },
		efforts: [],
		providers: ["codex"],
		catalog: { onOpenChange: vi.fn() },
		environments: { choices: {} },
		logins: {},
		repository: {},
		conversations: { rows: [] },
		weeklyPercent: 42,
		folder,
		isRepo,
		checkout,
	} as unknown as ReturnType<typeof useWorkNew>;
	render(<WorkNewRunLine state={state} disabled={false} onFolder={vi.fn()} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	const text = button.textContent;
	fireEvent.keyDown(button, { key: "Enter" });
	return text;
}
const item = (label: string) =>
	screen.queryByRole("menuitem", { name: new RegExp(`^${label}`) });

it("offers no worktree or branch in a folder that is no repository", () => {
	const text = line(false, { kind: "own" });
	expect(text).not.toContain(t("work.new.ownCheckout"));
	expect(item(t("work.new.folder"))).not.toBeNull();
	expect(item(t("work.new.worksIn"))).toBeNull();
	expect(item(t("work.new.startsFrom"))).toBeNull();
});

it("says where the agent works once that is not the usual new worktree", () => {
	expect(line(true, { kind: "new" })).not.toContain(t("work.new.newWorktree"));
	expect(item(t("work.new.startsFrom"))).not.toBeNull();
	cleanup();
	const text = line(true, { kind: "existing", path: "/work/fix", branch: "agent/fix" });
	expect(text).toContain(t("work.new.inWorktree", { name: "agent/fix" }));
	expect(item(t("work.new.startsFrom"))).toBeNull();
});
