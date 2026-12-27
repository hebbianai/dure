// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { RepoBranchState } from "@/lib/agents/repoBranchLoad";
import { listOf, t } from "@/lib/i18n";
import { checkoutLine } from "@/lib/work/newAgentCheckout";
import type { NewAgentCheckout } from "@/lib/work/newAgentDraft";
import type { Project } from "@/types";
import { WorkNewPlaceMenu } from "./WorkNewPlaceMenu";

const read = vi.hoisted(() => vi.fn<() => Promise<RepoBranchState>>());
vi.mock("@/lib/agents/repoBranchLoad", () => ({ readRepoBranchState: read }));

const folder: Project = { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo: true };
const main = { path: "/work/cedar", branch: "main", isMain: true };
const cache = { path: "/work/cedar/.worktrees/cache", branch: "agent/cache", isMain: false };

beforeEach(() => {
	read.mockReset().mockResolvedValue({
		branches: [{ name: "main" }, { name: "release/2" }],
		worktrees: [main, cache],
	});
});
afterEach(cleanup);

async function open(
	checkout: NewAgentCheckout = { kind: "new" },
	agentsIn: (path: string) => readonly string[] = () => [],
) {
	const onChange = vi.fn();
	await act(async () => {
		render(
			<DropdownMenu defaultOpen>
				<DropdownMenuTrigger>menu</DropdownMenuTrigger>
				<DropdownMenuContent>
					<WorkNewPlaceMenu folder={folder} hosts={[]} checkout={checkout} agentsIn={agentsIn} onChange={onChange} />
				</DropdownMenuContent>
			</DropdownMenu>,
		);
	});
	return onChange;
}
const enter = async (label: string) => {
	fireEvent.keyDown(screen.getByRole("menuitem", { name: new RegExp(`^${label}`) }), { key: "Enter" });
	await waitFor(() => expect(screen.getAllByRole("menu")).toHaveLength(2));
};
const options = () =>
	screen.getAllByRole("menuitemradio").map((item) => item.textContent);

it("offers a new worktree, the project's own checkout and each other worktree with plain-language descriptions", async () => {
	const onChange = await open();
	await enter(t("work.new.worksIn"));
	expect(options()).toEqual([
		`${t("work.new.newWorktree")}${t("work.new.newWorktreeDescription")}`,
		`${t("work.new.ownCheckout")}${t("work.new.ownCheckoutDescription")}/work/cedar`,
		"agent/cache/work/cedar/.worktrees/cache",
	]);
	fireEvent.click(screen.getByRole("menuitemradio", { name: /agent\/cache/ }));
	expect(onChange).toHaveBeenCalledExactlyOnceWith({
		kind: "existing", path: cache.path, branch: "agent/cache",
	});
});
it("offers the branches a new worktree can start from, and the current commit", async () => {
	const onChange = await open();
	await enter(t("work.new.startsFrom"));
	expect(options()).toEqual([`${t("work.new.currentCommit")}main`, "main", "release/2"]);
	fireEvent.click(screen.getByRole("menuitemradio", { name: "release/2" }));
	expect(onChange).toHaveBeenCalledExactlyOnceWith({ kind: "new", baseBranch: "release/2" });
});
it.each([{ kind: "own" }, { kind: "existing", path: cache.path, branch: "agent/cache" }] as const)(
	"asks no starting branch for %j",
	async (checkout) => {
		await open(checkout);
		expect(screen.queryByRole("menuitem", { name: new RegExp(t("work.new.startsFrom")) })).toBeNull();
	},
);
it("narrows a long list by what is typed, by keyboard alone", async () => {
	read.mockResolvedValue({
		branches: Array.from({ length: 40 }, (_, n) => ({ name: `agent/task-${n}` })),
		worktrees: [main],
	});
	const onChange = await open();
	await enter(t("work.new.startsFrom"));
	const filter = screen.getByRole("textbox", { name: t("work.new.filter") });
	const first = screen.getAllByRole("menuitemradio")[0]!;
	first.focus();
	fireEvent.keyDown(first, { key: "3" });
	expect(document.activeElement).toBe(filter);
	fireEvent.change(filter, { target: { value: "TASK-39" } });
	expect(options().slice(1)).toEqual(["agent/task-39"]);
	fireEvent.keyDown(filter, { key: "Enter" });
	expect(document.activeElement?.textContent).toBe("agent/task-39");
	expect(onChange).not.toHaveBeenCalled();
	fireEvent.keyDown(document.activeElement!, { key: "Enter" });
	expect(onChange).toHaveBeenCalledExactlyOnceWith({ kind: "new", baseBranch: "agent/task-39" });
});
it("names who already works in a place, which can still be chosen", async () => {
	const onChange = await open({ kind: "new" }, (path) =>
		path === cache.path ? ["login-fix"] : path === folder.path ? ["lead", "docs"] : [],
	);
	await enter(t("work.new.worksIn"));
	expect(options()).toEqual([
		`${t("work.new.newWorktree")}${t("work.new.newWorktreeDescription")}`,
		`${t("work.new.ownCheckout")}${t("work.new.ownCheckoutDescription")}/work/cedar${t("work.new.agentsWorkHere", { names: listOf(["lead", "docs"]) })}`,
		`agent/cache${cache.path}${t("work.new.agentWorksHere", { name: "login-fix" })}`,
	]);
	fireEvent.click(screen.getByRole("menuitemradio", { name: /login-fix/ }));
	expect(onChange).toHaveBeenCalledOnce();
});
it("says when the repository can't be read, keeps the usual choices, and tries again", async () => {
	read.mockRejectedValueOnce(new Error("offline"));
	await open();
	await enter(t("work.new.worksIn"));
	expect(options()).toHaveLength(2);
	expect(screen.getByRole("status").textContent).toBe(t("work.new.checkoutsUnreadable"));
	await act(async () => {
		fireEvent.click(screen.getByText(t("common.retry")));
	});
	expect(options()).toHaveLength(3);
	expect(screen.queryByRole("status")).toBeNull();
	expect(document.activeElement?.textContent).toBe(
		`${t("work.new.newWorktree")}${t("work.new.newWorktreeDescription")}`,
	);
});
it("says on the run line only a place that isn't the usual one", () => {
	expect(checkoutLine({ kind: "new" })).toBeUndefined();
	expect(checkoutLine({ kind: "own" })).toBe(t("work.new.inOwnCheckout"));
	expect(checkoutLine({ kind: "new", baseBranch: "dev" })).toBe(t("work.new.fromBranch", { branch: "dev" }));
	expect(checkoutLine({ kind: "existing", path: cache.path, branch: cache.branch })).toBe(
		t("work.new.inWorktree", { name: "agent/cache" }),
	);
});
