// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { agentTitle } from "@/lib/agents/agentTitle";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import type { NewAgentCheckout } from "@/lib/work/newAgentDraft";
import type { useWorkNew } from "./useWorkNew";
import { WorkNewRunLine } from "./WorkNewRunLine";

vi.mock("@/lib/agents/repoBranchLoad", () => ({
	readRepoBranchState: async () => ({ branches: [], worktrees: [] }),
}));
afterEach(cleanup);

function line(isRepo: boolean, checkout: NewAgentCheckout, rows: object[] = []) {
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
		conversations: { rows },
		profile: "local",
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
	expect(text).not.toContain(t("work.new.inOwnCheckout"));
	expect(item(t("work.new.folder"))).not.toBeNull();
	expect(item(t("work.new.worksIn"))).toBeNull();
	expect(item(t("work.new.startsFrom"))).toBeNull();
});

it("says where the agent works once that is not the usual new worktree", () => {
	expect(line(true, { kind: "new" })).not.toContain(t("work.new.newWorktree"));
	const rows = screen.getAllByRole("menuitem").map((row) => row.textContent ?? "");
	const at = (label: string) => rows.findIndex((row) => row.startsWith(label));
	expect(at(t("work.new.folder"))).toBe(at(t("work.new.worksIn")) - 1);
	expect(at(t("work.new.startsFrom"))).toBe(at(t("work.new.worksIn")) + 1);
	cleanup();
	const text = line(true, { kind: "existing", path: "/work/fix", branch: "agent/fix" });
	expect(text).toContain(t("work.new.inWorktree", { name: "agent/fix" }));
	expect(item(t("work.new.startsFrom"))).toBeNull();
});

it("names the agent in a place as its Work row does", async () => {
	const app = agentFixture({ name: "launch-name", worktreePath: "/work/cedar", conversationId: undefined });
	const row = { key: "one", waits: false, agent: { id: app.id, app, profile: "local", session: "live" } };
	line(true, { kind: "new" }, [row]);
	fireEvent.keyDown(item(t("work.new.worksIn"))!, { key: "Enter" });
	const own = await screen.findByRole("menuitemradio", { name: new RegExp(t("work.new.ownCheckout")) });
	expect(own.textContent).toContain(
		t("work.new.agentWorksHere", { name: agentTitle(app, { sessionTitle: {}, sessionCwd: {} }) }),
	);
	expect(own.textContent).not.toContain("launch-name");
});
