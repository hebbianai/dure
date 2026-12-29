// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationRow } from "@/components/work/WorkConversationRow";
import { WorkSide } from "@/components/work/WorkSide";
import { WorkWriteFirst } from "@/components/work/WorkWriteFirst";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { setLang } from "@/lib/i18n";
import { readWorkClaimProgress } from "@/lib/ipc/dureWorkClaims";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { noChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));

const lead = managedAgentFixture({ id: "lead" });
const issue = {
	repository: "/repo/.git", lead: lead.id, issue: "5212", state: "no_worker",
	claimedAtMs: 1, owner: null, evidence: [{ kind: "claim", agentId: lead.id }],
};
const ended = { kind: "run", agentId: "worker", operationId: "op", status: "ended" };
const interrupted = { kind: "queued_start", queueId: "queue", reason: "start_blocked", interrupted: true };
const pr = { kind: "pull_request", agentId: "worker", operationId: "op", number: 53, state: "merged", url: "https://github.com/example/repo/pull/53" };

async function answer(...items: unknown[]) {
	const result = await readWorkClaimProgress("local", async () => ({
		...agentRuntimeBackendEnvelope(), result: { schemaVersion: 1, complete: true, items },
	}));
	act(() => useAgentUnfinished.getState().applyProgress("local", result.items));
}

function show() {
	return render(
		<TooltipProvider>
			<WorkConversationRow
				row={{
					key: "local\nlead", waits: false, atMs: 1,
					agent: { id: lead.id, profile: "local", managed: false, leads: false,
						needsPerson: false, session: "live", app: lead },
				}}
				menu={{ names: [], choices: noChoices, shortId: (id) => id }}
				under={false} pinMark={false} markedUnread={false} selected={false}
			/>
			<WorkWriteFirst profile="local" agentId={lead.id} name={lead.name} />
			<WorkSide agent={lead} tab="team" onSelectTab={() => {}} onClose={() => {}} />
		</TooltipProvider>,
	);
}

const bar = () => document.querySelector<HTMLElement>('[data-slot="work-unfinished-bar"]');

describe("claimed issues in Work", () => {
	beforeEach(() => {
		setLang("en");
		useStore.setState({ agents: [lead], projects: [] });
		useAgentAttention.setState({ displayStates: { lead: "waiting" } });
		useAgentUnfinished.setState({ items: {}, progress: new Map() });
	});
	afterEach(cleanup);

	it.each([
		["no_worker", [{ ...ended, agentId: lead.id, status: "resting" }], "Nobody on it yet", "Nobody is working on #5212 yet"],
		["waiting_for_room", [{ ...interrupted, interrupted: false, reason: "computer_busy" }], "Waiting to start", null],
		["no_worker", [interrupted], "Nobody on it yet", "The start for #5212 was interrupted"],
		["no_worker", [ended], "Nobody on it yet", "The agent on #5212 ended before it delivered"],
		["no_worker", [{ ...ended, status: "interrupted" }], "Nobody on it yet", "The agent on #5212 ended before it delivered"],
		["no_worker", [{ ...ended, agentId: lead.id }], "Nobody on it yet", "Nobody is working on #5212 yet"],
		["no_worker", [ended, pr], "Nobody on it yet", "Nobody is working on #5212 yet"],
		["merged", [pr], "Merged, not released yet", null],
		["running", [{ ...ended, agentId: lead.id, status: "running" }], "Working", null],
		["in_review", [{ ...pr, state: "open" }], "In review", null],
		["future", [], "State unknown", null],
	] as const)("renders %s with %j on the lead and in its Team tab", async (state, evidence, team, notice) => {
		await answer({ ...issue, state, evidence, owner: state === "running" ? lead.id : null });
		const { container } = show();
		expect(screen.getByRole("tab", { name: "Team" }).getAttribute("aria-selected")).toBe("true");
		expect(screen.getByText("In progress")).toBeTruthy();
		expect(screen.getByText(team)).toBeTruthy();
		expect(bar()?.textContent ?? null).toBe(notice);
		if (notice) {
			expect(screen.getByText(notice, { selector: "span" })).toBeTruthy();
			expect(bar()?.querySelector("button, a, [role=alert]")).toBeNull();
		} else {
			expect(container.textContent).not.toMatch(/Nobody is working|was interrupted|before it delivered/);
		}
	});

	it("lists claims in time order, links only known issues and yields to unfinished work", async () => {
		await answer(
			{ ...issue, issue: "example/repo#5214", claimedAtMs: 3 },
			{ ...issue, issue: "example/repo#5215", claimedAtMs: 4 },
			{ ...issue, issue: "example/repo#5213", claimedAtMs: 2 },
			issue,
		);
		show();
		const words = "Nobody is working on #5212, #5213 and 2 more yet";
		expect(screen.getByText(words)).toBeTruthy();
		expect(bar()?.textContent).toBe(words);
		expect(within(bar()!).getAllByRole("link")).toHaveLength(1);
		const link = within(bar()!).getByRole("link", { name: "#5213" });
		// Only the system browser can open it, never the app's own WebView.
		expect(link.hasAttribute("href")).toBe(false);
		expect(link.querySelector("svg")).toBeNull();
		expect(within(bar()!).queryByRole("button")).toBeNull();
		fireEvent.click(link);
		expect(openExternalUrl).toHaveBeenCalledWith("https://github.com/example/repo/issues/5213");
		act(() => useAgentUnfinished.getState().applyBatch("local", [lead.id], new Map([
			[lead.id, { agentId: lead.id, episode: "episode", trigger: "ended", observedAtMs: 1 }],
		])));
		expect(screen.getAllByText("Ended without a result")).toHaveLength(2);
		expect(document.body.textContent).not.toContain(words);
	});

	it("moves from ended workers to interrupted starts to unstaffed claims, counting only the selected reason", async () => {
		const starts = ["5230", "5213", "5212"].map((number, i) => ({
			...issue, issue: `example/repo#${number}`, claimedAtMs: [3, 4, 2][i], evidence: [interrupted],
		}));
		const plain = { ...issue, issue: "5000" };
		const workers = ["5311", "5310"].map((number, i) => ({
			...issue, issue: `example/repo#${number}`, claimedAtMs: 5 + i, evidence: [ended],
		}));
		await answer(plain, ...starts, ...workers);
		show();
		const check = (words: string, links: string[]) => {
			expect(screen.getByText(words, { selector: "span" })).toBeTruthy();
			expect(bar()?.textContent).toBe(words);
			expect(within(bar()!).queryAllByRole("link").map((link) => link.textContent)).toEqual(links);
		};
		check("The agents on #5311 and #5310 ended before they delivered", ["#5311", "#5310"]);
		expect(screen.getAllByText("Nobody on it yet")).toHaveLength(6);
		await answer(plain, ...starts);
		check("The starts for #5212, #5230 and 1 more were interrupted", ["#5212", "#5230"]);
		await answer(...starts.slice(0, 2).map((claim) => ({ ...claim, evidence: [] })));
		check("Nobody is working on #5230 or #5213 yet", ["#5230", "#5213"]);
		await answer(plain);
		check("Nobody is working on #5000 yet", []);
	});

	it("leaves a working lead's row and composer alone while Team keeps the backend state", async () => {
		await answer(issue);
		useAgentAttention.setState({ displayStates: { lead: "working" } });
		show();
		expect(bar()).toBeNull();
		expect(document.body.textContent).not.toContain("Nobody is working");
		expect(screen.getByText("Nobody on it yet")).toBeTruthy();
	});

	it("removes the notice as work starts and drops a returned claim", async () => {
		await answer(issue);
		show();
		expect(bar()).toBeTruthy();
		await answer({ ...issue, state: "running", owner: lead.id });
		expect(bar()).toBeNull();
		expect(screen.getByText("Working")).toBeTruthy();
		await answer();
		expect(screen.queryByRole("tab", { name: "Team" })).toBeNull();
		expect(document.body.textContent).not.toContain("#5212");
	});

	it("folds releases and shows the observed tag even for an old claim", async () => {
		await answer({ ...issue, state: "released", evidence: [pr, { kind: "release", tag: "v0.3.99", mergeCommit: "sha" }] });
		show();
		expect(screen.queryByText("#5212")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: /Finished/ }));
		expect(screen.getByText("In release v0.3.99")).toBeTruthy();
		expect(bar()).toBeNull();
	});
});
