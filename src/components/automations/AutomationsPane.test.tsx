// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AutomationsPane } from "@/components/automations/AutomationsPane";
import { setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
// The graph editor's own tests cover it; here it stands in, so opening a
// graph does not wait on loading the canvas.
vi.mock("@/components/automations/GraphEditor", () => ({
	GraphEditor: ({ workflowId }: { workflowId?: string }) => (
		<div role="dialog" aria-label={`Graph ${workflowId}`} />
	),
}));

beforeEach(() => {
	setLang("en");
	useStore.setState((state) => ({
		uiPrefs: { ...state.uiPrefs, interfaceMode: "pro" },
	}));
});
afterEach(() => {
	cleanup();
	setLang("ko");
	vi.resetAllMocks();
});

it("keeps the opened editor on its original runtime when a refresh selects another profile", async () => {
	const route = {
		schemaVersion: 1,
		profileId: "local",
		revision: `sha256:${"a".repeat(64)}`,
		backend: { id: "backend-local", generation: "g1" },
		target: { source: "local", hostId: "local" },
	};
	const other = {
		...route,
		profileId: "secondary",
		backend: { id: "backend-secondary", generation: "g2" },
	};
	const schedule = {
		schemaVersion: 1,
		scheduleId: "daily",
		revision: 1,
		name: "Daily review",
		enabled: true,
		expression: "0 9 * * 1-5",
		timezone: "UTC",
		createdAtMs: 1,
		updatedAtMs: 1,
		runTemplate: {
			projectId: "dure",
			providerId: "claude",
			prompt: "Review",
			permissionMode: "default",
		},
	};
	let lists = 0;
	invoke.mockImplementation(async (_command, args) => {
		let authority = args.route.authority ?? route;
		let result: Record<string, unknown>;
		if (args.operation === "schedule.list") {
			authority = ++lists === 1 ? route : other;
			result = { schedules: lists === 1 ? [schedule] : [], complete: true };
		} else if (args.operation === "projects.list") {
			result = {
				projects: [{ id: "dure", displayName: "Dure" }],
				complete: true,
			};
		} else if (args.operation === "schedule.put") {
			const { expectedRevision, idempotencyKey: _key, ...body } = args.body;
			result = {
				schedule: {
					...body,
					revision: expectedRevision + 1,
					createdAtMs: 1,
					updatedAtMs: 2,
				},
			};
		} else throw new Error(`Unexpected operation: ${args.operation}`);
		return {
			schemaVersion: 1,
			backendId: authority.backend.id,
			backendGeneration: authority.backend.generation,
			routeAuthority: authority,
			result: { schemaVersion: 1, ...result },
		};
	});
	render(<AutomationsPane />);
	fireEvent.click(await screen.findByRole("button", { name: /Daily review/ }));
	fireEvent.change(screen.getByLabelText("Name"), {
		target: { value: "First edit" },
	});
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(lists).toBe(2));
	await screen.findByRole("heading", { name: "First edit" });
	fireEvent.change(screen.getByLabelText("Name"), {
		target: { value: "Second edit" },
	});
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await screen.findByRole("heading", { name: "Second edit" });
	const puts = invoke.mock.calls.filter(
		([, args]) => args.operation === "schedule.put",
	);
	expect(puts).toHaveLength(2);
	expect(puts.map(([, args]) => args.route)).toEqual([
		{ kind: "exact", authority: route },
		{ kind: "exact", authority: route },
	]);
});

const local = {
	schemaVersion: 1,
	profileId: "local",
	revision: `sha256:${"a".repeat(64)}`,
	backend: { id: "backend-local", generation: "g1" },
	target: { source: "local", hostId: "local" },
};
const notice =
	"In the next version, automations with steps no longer open or run. Schedules stay: ask an agent to make one for the same work.";

/** One backend with `schedules` whose graph list holds `workflows`, or that
 * has no graph engine and answers as the backend does for any method it
 * doesn't have. */
function backendWith({
	schedules = [],
	runs = [],
	workflows,
}: {
	schedules?: object[];
	runs?: { idempotencyKey: string }[];
	workflows: object[] | "unsupported";
}) {
	invoke.mockImplementation(async (_command, args) => {
		if (args.operation !== "schedule.list" && workflows === "unsupported")
			throw {
				code: "orchestration_method_unsupported",
				message: "orchestration_method_unsupported",
			};
		let result: object;
		switch (args.operation) {
			case "agent_spawn.folder_questions":
				result = { questions: [] };
				break;
			case "schedule.list":
				result = { schedules, complete: true };
				break;
			case "schedule.occurrences":
				result = { occurrences: runs };
				break;
			case "schedule.inspect":
				result = {
					occurrence: runs.find((run) => run.idempotencyKey === args.body.idempotencyKey),
					resultMarkdown: null,
				};
				break;
			case "projects.list":
				result = { projects: [], complete: true };
				break;
			default:
				result = {
					apiVersion: "dure.orchestration/v1",
					method: args.body.method,
					receipt: { schemaVersion: 1, workflows },
				};
		}
		return {
			schemaVersion: 1,
			backendId: local.backend.id,
			backendGeneration: local.backend.generation,
			routeAuthority: local,
			result: { schemaVersion: 1, ...result },
		};
	});
}

it("offers no way to make an automation on a backend without a graph", async () => {
	backendWith({ workflows: [] });
	render(<AutomationsPane />);
	await screen.findByText("No automations yet");
	expect(screen.getByRole("status").textContent).toContain(
		"Schedules start an agent at set times, or send a prompt to an agent you already have. Ask an agent to make one, or run dure schedule create.",
	);
	expect(screen.queryByRole("button", { name: "New automation" })).toBeNull();
});

it("shows only the schedules of a backend without the graph engine", async () => {
	backendWith({
		schedules: [
			{
				schemaVersion: 1,
				scheduleId: "daily",
				revision: 1,
				name: "Daily review",
				enabled: true,
				expression: "0 9 * * 1-5",
				timezone: "UTC",
				createdAtMs: 1,
				updatedAtMs: 1,
				runTemplate: {
					projectId: "dure",
					providerId: "claude",
					prompt: "Review",
					permissionMode: "default",
				},
			},
		],
		workflows: "unsupported",
	});
	render(<AutomationsPane />);
	await screen.findByRole("button", { name: /Daily review/ });
	expect(screen.queryByRole("alert")).toBeNull();
	expect(screen.queryByText(notice)).toBeNull();
	expect(screen.queryByRole("button", { name: "New automation" })).toBeNull();
});

it("names the last blocker and the age of each automatic pause in its row", async () => {
	const reasons = [
		["no_turn", "10 minutes"],
		["sign_in", "sign-in"],
		["usage_limit", "usage limit"],
		["question", "answer"],
		["folder_trust", "folder"],
		["start_failed", "start"],
		["later_reason", "made no progress"],
	];
	const atMs = Date.now() - 300_000;
	backendWith({
		workflows: [],
		schedules: reasons.map(([reason], i) => ({
			schemaVersion: 1, scheduleId: `daily-${i}`, revision: 2, name: `Review ${i}`,
			enabled: false, expression: "0 9 * * *", timezone: "UTC",
			createdAtMs: 1, updatedAtMs: atMs, autoPause: { reason, atMs },
			runTemplate: { projectId: "atlas", providerId: "claude", prompt: "Review" },
		})),
	});
	render(<AutomationsPane />);
	await screen.findAllByText(/Dure paused/);
	for (const [i, [reason, words]] of reasons.entries()) {
		const row = screen.getByRole("button", { name: new RegExp(`Review ${i}`) });
		expect(row.textContent).toContain("Dure paused");
		expect(row.textContent).toContain("three");
		if (reason === "sign_in") expect(row.textContent).toContain("The last one needed a sign-in.");
		expect(row.textContent).toContain(words);
		expect(row.textContent).toContain("Dure paused this schedule 5m ago after three runs");
		expect(row.textContent).not.toContain("later_reason");
	}
});

it("opens Runs on the folder decline that followed an automatic pause and two skips", async () => {
	useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" } }));
	const runs = [3, 2, 1].map((time) => ({
		schemaVersion: 2, scheduleId: "daily", scheduleRevision: 1,
		trigger: { kind: "scheduled", scheduledForMs: time },
		idempotencyKey: `due-${time}`, launchState: "failed", blockedReason: "folder_trust",
		errorCode: time === 1 ? "agent_spawn_folder_not_trusted" : "schedule_skipped_folder_question",
		createdAtMs: time, updatedAtMs: time === 1 ? 5 : time,
	}));
	backendWith({
		workflows: [],
		schedules: [{
			schemaVersion: 1, scheduleId: "daily", revision: 2, name: "Review", enabled: false,
			expression: "0 9 * * *", timezone: "UTC", createdAtMs: 1, updatedAtMs: 4,
			autoPause: { reason: "folder_trust", atMs: 4 },
			runTemplate: { projectId: "atlas", providerId: "claude", prompt: "Review" },
		}],
		runs,
	});
	render(<AutomationsPane />);
	await screen.findByText(t("automations.pausedNotTrusted"));
	fireEvent.click(screen.getByRole("button", { name: /Review/ }));
	await screen.findByRole("heading", { name: t("automations.folderNotTrusted") });
	expect(screen.getByRole("button", { name: /Skipped/ }).getAttribute("aria-pressed")).toBe("false");
});

it("says a stored graph goes in the next version and still opens it", async () => {
	backendWith({
		workflows: [
			{
				schemaVersion: 1,
				workflowId: "nightly",
				revision: 1,
				name: "Nightly checks",
				enabled: true,
				nodeCount: 2,
			},
		],
	});
	render(<AutomationsPane />);
	const row = await screen.findByRole("button", { name: /Nightly checks/ });
	expect(screen.getByText(notice)).toBeTruthy();
	expect(screen.queryByRole("button", { name: "New automation" })).toBeNull();
	expect(row.hasAttribute("disabled")).toBe(false);
	fireEvent.click(row);
	await screen.findByRole("dialog", { name: "Graph nightly" });
});

it("says which agent a schedule sends its prompt to, and that the agent's end paused it (#3508)", async () => {
	const sends = (name: string, enabled: boolean, agentId: string) => ({
		schemaVersion: 1,
		scheduleId: name,
		revision: 1,
		name,
		enabled,
		expression: "0 * * * *",
		timezone: "UTC",
		createdAtMs: 1,
		updatedAtMs: 1,
		agentPrompt: { agentId, prompt: "How is it going?" },
	});
	invoke.mockImplementation(async (_command, args) => {
		let result: Record<string, unknown>;
		if (args?.operation === "schedule.list")
			result = {
				schedules: [
					sends("Check-in", true, "agent-1"),
					sends("Old check-in", false, "agent-gone"),
				],
				complete: true,
			};
		else if (args?.operation === "schedule.occurrences")
			result = {
				occurrences: [
					{
						schemaVersion: 2,
						scheduleId: args.body.scheduleId,
						scheduleRevision: 1,
						trigger: { kind: "scheduled", scheduledForMs: 1 },
						idempotencyKey: "run-1",
						launchState: "failed",
						errorCode: "schedule_agent_ended",
						agentId: "agent-gone",
						createdAtMs: 2,
						updatedAtMs: 2,
					},
				],
			};
		else
			throw {
				code: "orchestration_method_unsupported",
				message: "orchestration_method_unsupported",
			};
		return {
			schemaVersion: 1,
			backendId: local.backend.id,
			backendGeneration: local.backend.generation,
			routeAuthority: local,
			result: { schemaVersion: 1, ...result },
		};
	});
	const agents = useStore.getState().agents;
	useStore.setState({
		agents: [agentFixture({ id: "agent-1", displayName: "Release lead" })],
	});
	vi.spyOn(console, "error").mockImplementation(() => undefined);
	try {
		render(<AutomationsPane />);
		const row = await screen.findByRole("button", { name: /^Check-in/ });
		expect(row.textContent).toContain("Scheduled · Sends to Release lead");
		// This app has no agent with that ID any more: the row keeps the ID.
		const paused = screen.getByRole("button", { name: /^Old check-in/ });
		await waitFor(() =>
			expect(paused.textContent).toContain(
				"Paused: agent-gone was ended or removed",
			),
		);
	} finally {
		useStore.setState({ agents });
	}
});
