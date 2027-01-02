import example from "../../../crates/dure-app/control-plane/src/cloud_task/digest.json";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import { t } from "@/lib/i18n";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as backend from "@/lib/ipc/dureBackend";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { hereKey, PRIVATE_KINDS } from "../../../cli/lib/contracts/start-place.mjs";
import { readNewAgentAttempt } from "./newAgentAttempt";
import type { NewAgentCheckout } from "./newAgentDraft";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	startNewAgent,
	prepareNewAgentStart,
	NewAgentNotStarted,
	suggestNewAgentName,
	type StartNewAgentRequest,
} from "./startNewAgent";

const fixture = vi.hoisted(() => ({
	request: vi.fn(),
	lasting: vi.fn(),
	checkTask: vi.fn(),
	stop: vi.fn(),
	status: vi.fn(),
	route: vi.fn(),
	save: vi.fn(),
	read: vi.fn(),
	credential: vi.fn(),
	open: vi.fn(),
	listAgent: vi.fn(async () => true),
	rename: vi.fn(async () => "edited"),
	projects: [] as { id: string; path: string }[],
}));
vi.mock("@/store", () => ({
	useStore: { getState: () => ({ projects: fixture.projects, accounts: [] }) },
}));
vi.mock("@/lib/agents/projectBackend", () => ({
	resolveProjectBackend: fixture.route,
}));
vi.mock("@/lib/agents/unlistedAgentListing", () => ({
	listUnlistedAgent: fixture.listAgent,
}));
vi.mock("@/lib/ipc", () => ({ saveQuickDispatchAttachments: fixture.save, readFile: fixture.read }));
vi.mock("@/lib/files/sessionFileTransfer", () => ({
	saveSessionFiles: fixture.save,
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ openWith: fixture.open }),
}));
vi.mock("@/lib/agents/agentRuntimeCredentialSwitch", () => ({
	resolveAgentRuntimeCredentialPreparation: () => fixture.credential,
	createRegisteredLoginPreparation: () => fixture.credential,
}));
vi.mock("@/lib/ipc/dureAgentManager", () => ({
	setAgentName: fixture.rename,
}));
vi.mock("./cloudPlace", async (original) => ({
	...(await original<typeof import("./cloudPlace")>()),
	// Most starts here name no place, and no repository uses the cloud by itself.
	chooseCloudPlace: (body: { onlyIfChosen?: true }) =>
		body.onlyIfChosen ? fixture.lasting(body) : fixture.request("agent_spawn.choose_place", body),
	checkCloudTask: fixture.checkTask,
	tellNoParent: async (operationId: string) => fixture.stop("quiet", operationId),
	discardStart: async (operationId: string) => (await fixture.stop("discard", operationId)) === true,
}));
vi.mock("@/lib/agents/durableAgentRemoval", () => ({
	removeAgentProjectionDurably: async ({ agents }: { agents: { agentId: string }[] }) => fixture.stop("unlist", agents[0]?.agentId),
}));
vi.mock("@/lib/ipc/dureAgentStop", () => ({
	createDureAgentStopClient: () => ({
		status: async (id: string) => ({ receipt: await fixture.stop("status", id), routeAuthority: {} }),
		preview: (id: string) => fixture.stop("preview", id),
		apply: (receipt: { spawnOperationId: string }) => fixture.stop("apply", receipt.spawnOperationId),
	}),
}));
vi.mock("@/lib/ipc/dureAgentStart", () => ({
	createAgentStartClient: () => ({
		status: fixture.status,
		start: (body: unknown, authority: unknown) =>
			fixture.request("agent_spawn.start", body, { kind: "exact", authority }),
		suggestName: async (note: string, authority: unknown) =>
			(
				await fixture.request(
					"agent_spawn.suggest_name",
					{ schemaVersion: 1, note },
					{ kind: "exact", authority },
				)
			).result.name,
	}),
}));

const route = testDureBackendRouteAuthority("backend-1", "generation-1");
const request = (
	patch: Partial<StartNewAgentRequest> = {},
): StartNewAgentRequest => ({
	requestId: crypto.randomUUID(),
	body: "Please review this",
	files: [],
	projectId: null,
	hostId: null,
	provider: "codex",
	accountId: null,
	model: null,
	effort: null,
	permission: "inherit",
	name: null,
	reportsTo: null,
	...patch,
});
const response = (patch: Record<string, unknown> = {}) => ({
	backend: route.backend,
	routeAuthority: route,
	result: {
		schemaVersion: 1,
		receipt: {
			schemaVersion: 1,
			operationId: "start-1",
			state: "succeeded",
			terminalCode: null,
			recovery: { kind: "none", error_code: null },
			plan: {
				agentId: "agent-1",
				request: { agentName: "review-3" },
				authority: {
					backendId: route.backend.id,
					backendGeneration: route.backend.generation,
				},
			},
			...patch,
		},
		place: { kind: "no_project", path: "/owned/agent-1" },
		conversation: { conversation: "dm-1", seq: 1 },
	},
});
beforeEach(() => {
	vi.clearAllMocks();
	localStorage.clear();
	fixture.status.mockResolvedValue({
		...response(),
		result: { schemaVersion: 1, receipt: null },
	});
	fixture.projects = [];
	fixture.route.mockResolvedValue(route);
	fixture.credential.mockResolvedValue({ kind: "provider_default" });
	fixture.save.mockResolvedValue(["/saved/note.txt"]);
	fixture.open.mockResolvedValue({
		conversation: "dm-1",
		principal: "agent-1",
	});
	fixture.listAgent.mockResolvedValue(true);
	fixture.request.mockReset().mockResolvedValue(response());
});

it("checks the launcher platform before preparing a new start, without blocking unknown servers", async () => {
	setDesktopPlatform("windows");
	const local = request({ provider: "antigravity" });
	await expect(prepareNewAgentStart(local)).rejects.toThrow(t("work.new.noTurnEndOnWindows"));
	expect(fixture.route).not.toHaveBeenCalled();
	fixture.route.mockResolvedValue(testDureBackendRouteAuthority("lab", "one", "server"));
	await expect(prepareNewAgentStart({ ...local, hostId: "server" })).resolves.toMatchObject({
		route: expect.objectContaining({ profileId: "server" }),
	});
});

it("sends the place chosen for this project, and none for the usual worktree", async () => {
	fixture.projects = [{ id: "cedar", path: "/work/cedar" }];
	const sent = async (checkout?: NewAgentCheckout) => {
		fixture.request.mockClear();
		await startNewAgent(
			request({ projectId: "cedar", ...(checkout && { checkouts: { cedar: checkout, grove: { kind: "own" } } }) }),
		);
		const [, body] = fixture.request.mock.calls[0] as [string, { place: unknown; worktree?: unknown }];
		expect(body.place).toEqual({ kind: "folder", path: "/work/cedar" });
		return body.worktree;
	};
	expect(await sent()).toBeUndefined();
	expect(await sent({ kind: "new" })).toBeUndefined();
	expect(await sent({ kind: "own" })).toEqual({ kind: "project_root" });
	expect(await sent({ kind: "existing", path: "/work/cedar-fix", branch: "fix" })).toEqual({
		kind: "existing_checkout_path",
		path: "/work/cedar-fix",
	});
});

describe("New's account preview", () => {
	const work = { kind: "credential_reference", reference_id: "work", credential_generation: "work-1" };
	const home = { ...work, reference_id: "home", credential_generation: "home-2" };
	const limit = { reason: "limit", limit: { window: "weekly", scope: "Fable", resetsAtMs: 2_000_000_000_000 } };
	function planned(sent: StartNewAgentRequest, executionProfile: typeof work | { kind: "provider_default" }, accountNotice?: unknown) {
		const call = response({ plan: {
			...response().result.receipt.plan,
			...(sent.manualLogin ? { providerLaunchDefaults: { permissionOverride: "require_approvals" } } : {}),
			request: { agentName: "review-3", providerId: sent.provider, idempotencyKey: sent.requestId, executionProfile,
				worktree: sent.cloud, ...(sent.manualLogin ? { permissionMode: "default" } : {}) },
			...(sent.cloud ? { launch: { interactionProfile: "structured_protocol" } } : {}),
		} });
		return { ...call, result: { ...call.result, accountNotice } };
	}

	it("checks the generation from a manual refusal row before planning and never claims an Auto choice", async () => {
		const sent = request({ accountChoice: "fixed", accountId: work.reference_id, permission: "require_approvals",
			manualLogin: { ...work, kind: "credential_reference" } });
		fixture.credential.mockResolvedValueOnce({ ...work, credential_generation: "replacement" });
		await expect(startNewAgent(sent)).rejects.toBeInstanceOf(NewAgentNotStarted);
		expect(fixture.request).not.toHaveBeenCalled();
		fixture.credential.mockResolvedValueOnce(work);
		fixture.request.mockResolvedValueOnce(planned(sent, work)).mockResolvedValueOnce(planned(sent, work));
		const launched = await startNewAgent(sent);
		expect(launched.providerNotice).toBeUndefined();
		expect(fixture.request.mock.calls[0]?.[1]).toMatchObject({ accountChoice: "fixed", prepareOnly: true });
		expect(fixture.request.mock.calls[1]?.[1]).toMatchObject({ executionProfile: work, permissionOverride: "require_approvals" });
	});

	it("retries a manual choice only on request, with the original key and account", async () => {
		const sent = request({ accountChoice: "fixed", accountId: work.reference_id, permission: "require_approvals",
			manualLogin: { ...work, kind: "credential_reference" } });
		fixture.credential.mockResolvedValueOnce(work);
		fixture.request.mockResolvedValueOnce(planned(sent, work)).mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(sent)).rejects.toThrow();
		await expect(startNewAgent({ ...sent, checkOnly: true })).rejects.toThrow();
		expect(fixture.request).toHaveBeenCalledTimes(2);
		fixture.request.mockResolvedValue(planned(sent, work));
		await expect(startNewAgent(sent)).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.request.mock.calls.slice(2)).toEqual(fixture.request.mock.calls.slice(0, 2));
		expect(fixture.credential).toHaveBeenCalledOnce();
	});

	it("names the provider default when it moves and when it is picked", async () => {
		const own = { kind: "provider_default" } as const;
		const sent = request({ accountChoice: "app_selected" });
		fixture.request.mockResolvedValueOnce(planned(sent, home, limit)).mockResolvedValueOnce(planned(sent, home));
		expect((await startNewAgent(sent)).accountNotice).toMatchObject({ selected: null, chosen: "home" });
		const fixed = request({ accountChoice: "fixed" });
		fixture.request.mockResolvedValueOnce(planned(fixed, own, { ...limit, alternative: "home" }))
			.mockResolvedValueOnce(planned(fixed, own));
		expect((await startNewAgent(fixed)).accountNotice).toMatchObject({
			selected: null, chosen: null, suggestion: { from: null, id: "home" },
		});
	});

	describe("the cloud if possible", () => {
		const cloud = { kind: "cloud", environmentId: "ws~asenvcfg_saved" } as const;
		const asked = (patch: Partial<StartNewAgentRequest> = {}) =>
			request({ accountChoice: "app_selected", accountId: "work", folderPath: "/repo", cloudIfPossible: true, ...patch });
		const operations = () => fixture.request.mock.calls.map(([operation]) => operation);
		beforeEach(() => fixture.credential.mockResolvedValue(work));

		it("shows a refusal at start without keeping the words on the error", async () => {
			const sent = asked({ body: example.note, cloud, cloudIfPossible: undefined, accountChoice: undefined });
			fixture.request.mockRejectedValueOnce(new DureBackendRequestError("cloud_task_private", example.note, {
				kind: "operation", disposition: "terminal",
			}, { findings: [{ kind: "home_path", line: 2 }] }));
			const error = await startNewAgent(sent).catch((cause: unknown) => cause);
			expect(error).toBeInstanceOf(NewAgentNotStarted);
			expect((error as Error).message).toContain("Codex Cloud");
			expect(JSON.stringify(error)).not.toContain("lunarbird");
			expect(readNewAgentAttempt()).toBeNull();
		});

		it("keeps only the confirmed digest with the exact text through a lost answer and restart", async () => {
			const sent = asked({ body: example.note, cloud, cloudIfPossible: undefined, accountChoice: undefined });
			fixture.request.mockRejectedValueOnce(new Error("Response lost"));
			await expect(startNewAgent(sent, undefined, "sendAnyway")).rejects.toThrow();
			const kept = readNewAgentAttempt()!;
			expect(kept.prepared.body.confirmedPromptDigest).toBe(example.digest);
			expect(kept.request).toEqual(sent);
			expect(JSON.stringify(kept).split("lunarbird")).toHaveLength(3); // request.body and prepared.body.note
			expect(fixture.checkTask).not.toHaveBeenCalled();
			await expect(startNewAgent({ ...sent, body: `${sent.body}!` })).rejects.toThrow();
			expect(fixture.request).toHaveBeenCalledOnce();
			fixture.request.mockResolvedValueOnce(planned(sent, work));
			await startNewAgent(kept.request);
			expect(fixture.request.mock.calls[1][1]).toMatchObject({ note: example.note, confirmedPromptDigest: example.digest });
		});

		const privateTask = () => new DureBackendRequestError("cloud_task_private", example.note, {
			kind: "operation", disposition: "terminal",
		}, { findings: [{ kind: "home_path", line: 2 }] });
		const seen = () => t("work.cloud.checkDetails", { cloud: "Codex Cloud", details: t("work.cloud.detailOnLine", { detail: t("work.cloud.detail.home_path"), line: 2 }) });

		it("has words for every kind of private detail", () => {
			expect(PRIVATE_KINDS).not.toHaveLength(0);
			for (const kind of PRIVATE_KINDS) expect(t(`work.cloud.detail.${kind}`)).not.toContain("work.cloud");
		});

		it("says what the cloud would see when a start that can't ask is refused", async () => {
			const sent = asked({ cloudSetFor: "owner/name" });
			fixture.lasting.mockResolvedValueOnce({ ...cloud, executionProfile: home, setFor: "owner/name" });
			fixture.request.mockRejectedValueOnce(privateTask());
			const error = await startNewAgent(sent).catch((cause: unknown) => cause);
			expect(error).toBeInstanceOf(NewAgentNotStarted);
			expect((error as Error).message).toBe(`${seen()} ${t("work.new.notStarted")}`);
			expect(readNewAgentAttempt()).toBeNull();
		});

		it("says what the cloud would see when a kept start without a yes is refused", async () => {
			const sent = asked({ cloud, cloudIfPossible: undefined, accountChoice: undefined });
			fixture.request.mockRejectedValueOnce(new Error("lost")).mockRejectedValueOnce(privateTask());
			await expect(startNewAgent(sent)).rejects.toThrow("lost");
			fixture.request.mockClear();
			await expect(startNewAgent(sent)).rejects.toThrow(`${seen()} ${t("work.place.unknown", { cloud: "Codex Cloud" })}`);
			expect(readNewAgentAttempt()?.request.requestId).toBe(sent.requestId);
		});

		it("checks a cloud pick before keeping any pending start", async () => {
			const sent = asked({ cloud, cloudIfPossible: undefined });
			fixture.checkTask.mockRejectedValueOnce(new Error("This task wasn't sent to Codex Cloud."));
			await expect(startNewAgent(sent)).rejects.toThrow("This task wasn't sent to Codex Cloud.");
			expect(fixture.request).not.toHaveBeenCalled();
			expect(readNewAgentAttempt()).toBeNull();
		});

		it("starts once in the cloud with the login and environment that were checked", async () => {
			const sent = asked();
			fixture.request
				.mockResolvedValueOnce({ ...cloud, executionProfile: home, leftPercent: 82 })
				.mockResolvedValueOnce(planned({ ...sent, cloud }, home));
			const started = await startNewAgent(sent);
			expect(operations()).toEqual(["agent_spawn.choose_place", "agent_spawn.start"]);
			expect(fixture.request.mock.calls[0]?.[1]).toMatchObject({ executionProfile: work, accountFixed: false });
			expect(fixture.request.mock.calls[1]?.[1]).toMatchObject({ executionProfile: home, worktree: cloud });
			expect(started).toMatchObject({ cloud: true, placeNotice: { place: { kind: "cloud", leftPercent: 82 }, account: "home" } });
		});

		describe("without a picked place", () => {
			const notChosen = { kind: "here", why: { reason: "not_chosen" } };
			beforeEach(() => void fixture.lasting.mockReset().mockResolvedValue(notChosen));

			it.each([
				["New shows the repository's choice", { cloudSetFor: "owner/name" }],
				["New hasn't read it yet", { cloudIfPossible: undefined }],
			])("follows the choice as it is at the start when %s", async (_when, patch) => {
				const sent = asked(patch);
				fixture.lasting.mockResolvedValue({ ...cloud, executionProfile: home, setFor: "owner/name" });
				fixture.request.mockResolvedValueOnce(planned({ ...sent, cloud }, home));
				const started = await startNewAgent(sent);
				expect(fixture.lasting).toHaveBeenCalledTimes(1);
				expect(started).toMatchObject({ cloud: true, placeNotice: { place: { setFor: "owner/name" } } });
			});

			it("asks with the note and starts here for a private task", async () => {
				const sent = asked({ cloudSetFor: "owner/name", accountChoice: "fixed" });
				const why = { reason: "cloud_task_private", kind: "login", line: 2 };
				fixture.lasting.mockResolvedValue({ kind: "here", why });
				fixture.request.mockResolvedValue(planned(sent, work));
				const started = await startNewAgent(sent);
				expect(fixture.lasting.mock.calls[0]?.[0]).toMatchObject({ note: sent.body });
				expect(started.cloud).toBeUndefined();
				expect(started.placeNotice?.place).toEqual({ kind: "here", why });
			});

			it("keeps a start that New didn't show there so that it can be read again", async () => {
				const sent = asked({ cloudIfPossible: undefined });
				fixture.lasting.mockResolvedValue({ ...cloud, executionProfile: home, setFor: "owner/name" });
				fixture.request.mockRejectedValueOnce(new Error("lost"));
				await expect(startNewAgent(sent)).rejects.toThrow();
				expect(readNewAgentAttempt()).toMatchObject({
					request: { cloudIfPossible: true, cloudSetFor: "owner/name" },
					prepared: { chosenPlace: { setFor: "owner/name" }, body: { worktree: cloud } },
				});
			});

			it("is an ordinary start once the choice is off, and says nothing of it", async () => {
				const sent = asked({ cloudSetFor: "owner/name", accountChoice: "fixed" });
				fixture.request.mockResolvedValue(planned(sent, work));
				const started = await startNewAgent(sent);
				expect(started.cloud).toBeUndefined();
				expect(started.placeNotice).toBeUndefined();
				// Only the yes was missing, so New may ask for it.
				const { note, ...question } = fixture.lasting.mock.calls[0]?.[0] ?? {};
				expect(note).toBe(sent.body);
				expect(started.cloudOffer).toEqual({ provider: sent.provider, body: question });
			});

			it("says why the choice left the task here, unless New never showed it", async () => {
				fixture.lasting.mockRejectedValue(new Error("no answer"));
				const shown = asked({ cloudSetFor: "owner/name", accountChoice: "fixed" });
				fixture.request.mockResolvedValue(planned(shown, work));
				expect((await startNewAgent(shown)).placeNotice?.place).toEqual({ kind: "here", why: { reason: "unchecked" } });
				const unseen = asked({ cloudIfPossible: undefined, accountChoice: "fixed" });
				fixture.request.mockResolvedValue(planned(unseen, work));
				const quiet = await startNewAgent(unseen);
				expect(quiet.placeNotice).toBeUndefined();
				expect(quiet.cloudOffer).toBeUndefined();
			});

			it("asks nothing once the person picked this computer", async () => {
				const sent = asked({ cloudIfPossible: undefined, placeChosen: true, accountChoice: "fixed" });
				fixture.request.mockResolvedValue(planned(sent, work));
				expect((await startNewAgent(sent)).cloudOffer).toBeUndefined();
				expect(fixture.lasting).not.toHaveBeenCalled();
			});
		});

		it("keeps the place it chose when the first answer is lost", async () => {
			const sent = asked();
			fixture.request
				.mockResolvedValueOnce({ ...cloud, executionProfile: home })
				.mockRejectedValueOnce(new Error("lost"));
			await expect(startNewAgent(sent)).rejects.toThrow();
			expect(readNewAgentAttempt()?.prepared).toMatchObject({ chosenPlace: cloud, body: { worktree: cloud } });
			fixture.request.mockClear();
			fixture.request.mockResolvedValueOnce(planned({ ...sent, cloud }, home));
			await startNewAgent(sent);
			expect(operations()).toEqual(["agent_spawn.start"]);
		});

		describe("when the cloud refuses the task", () => {
			const refusal = { ...cloud, executionProfile: home,
				refused: { code: "cloud_usage_limit", executionProfile: home, agentId: "agent-1", operationId: "start-1" } };
			const failed = (sent: StartNewAgentRequest, code = "cloud_usage_limit", login = home) => {
				const call = planned({ ...sent, cloud }, login);
				return { ...call, result: { ...call.result, receipt: { ...call.result.receipt, state: "retry_required",
					recovery: { kind: "retry_required", stage: "structured_prompt_delivery", failed_attempt: 1, error_code: code } } } };
			};
			const steps: string[] = [];
			let ends = true;
			let discards = false;
			let known: unknown = null;
			/** Answers each question about the place in turn, and each start by its key. */
			const backend = (sent: StartNewAgentRequest, places: unknown[], first = failed(sent)) =>
				fixture.request.mockImplementation(async (operation: string, body: { idempotencyKey: string }) => {
					const second = body.idempotencyKey === hereKey(sent.requestId);
					steps.push(`${operation.replace("agent_spawn.", "")}${second ? " here" : ""}`);
					if (operation === "agent_spawn.choose_place") return places.shift();
					return second ? planned({ ...sent, requestId: body.idempotencyKey }, work) : first;
				});
			beforeEach(() => {
				steps.length = 0;
				ends = true;
				discards = false;
				known = null;
				fixture.stop.mockImplementation(async (step: string, spawnOperationId: string) => {
					steps.push(step);
					if (step === "discard") return discards;
					if (step === "status") return known;
					return { workspaceDisposition: "preserve", spawnOperationId, status: step === "preview" ? "planned" : ends ? "workspace_preserved" : "source_retained" };
				});
			});

			it("quotes an unknown refusal and goes on here once when Dure chose the cloud", async () => {
				const sent = asked();
				const code = "cloud_start_refused";
				const answer = { ...refusal, refused: { ...refusal.refused, code, detail: "Not today", alternative: "work" } };
				backend(sent, [{ ...cloud, executionProfile: home }, answer, answer], failed(sent, code));
				const started = await startNewAgent(sent);
				expect(started.cloud).toBeUndefined();
				expect(started.placeNotice?.place).toMatchObject({ kind: "here", why: { code, detail: "Not today" } });
				expect(steps.filter((step) => step === "apply")).toHaveLength(1);
			});

			it("keeps a named login at its task limit and starts nothing else", async () => {
				const sent = asked({ accountChoice: "fixed" });
				const refused = { ...refusal.refused, code: "cloud_task_limit", executionProfile: work, alternative: "spare" };
				backend(sent, [cloud, { ...cloud, refused }], failed(sent, refused.code, work));
				const error = await startNewAgent(sent).catch((cause: Error) => cause.message);
				expect(error).toContain(t("work.cloud.taskLimit"));
				expect(error).toContain("spare");
				expect(steps).toEqual(["choose_place", "start", "choose_place"]);
			});

			it("asks for a different cloud login after ending the refused agent and checking again", async () => {
				const sent = asked();
				const refused = { ...refusal.refused, code: "cloud_task_limit" };
				const limited = { ...refusal, refused };
				const other = { kind: "cloud", environmentId: "asenvcfg_work" } as const;
				backend(sent, [{ ...cloud, executionProfile: home }, limited, limited, { ...other, executionProfile: work }],
					failed(sent, refused.code));
				const answer = fixture.request.getMockImplementation()!;
				fixture.request.mockImplementation(async (operation: string, body: { idempotencyKey: string }) => {
					if (operation === "agent_spawn.start" && body.idempotencyKey === hereKey(sent.requestId))
						return planned({ ...sent, cloud: other, requestId: body.idempotencyKey }, work);
					return answer(operation, body);
				});
				expect(await startNewAgent(sent)).toMatchObject({ cloud: true, placeNotice: { place: other } });
				expect(steps.slice(-2)).toEqual(["choose_place", "choose_place here"]);
				expect(fixture.request.mock.lastCall?.[1]).toMatchObject({ executionProfile: work, worktree: other });
			});

			it.each(["the same task", "the project moved", "no yes"])("sends a confirmed task on after a task limit, and any other starts here (%s)", async (what) => {
				fixture.projects = [{ id: "cedar", path: "/repo" }];
				const sent = asked({ body: example.note, folderPath: undefined, projectId: "cedar" });
				const refused = { ...refusal.refused, code: "cloud_task_limit" };
				const limited = { ...refusal, refused };
				const other = { kind: "cloud", environmentId: "asenvcfg_work" } as const;
				backend(sent, [{ ...cloud, executionProfile: home }, limited, limited], failed(sent, refused.code));
				const answer = fixture.request.getMockImplementation()!;
				fixture.request.mockImplementation(async (operation: string, body: { idempotencyKey: string; note?: string; worktree?: unknown }) => {
					const second = body.idempotencyKey === hereKey(sent.requestId);
					if (operation === "agent_spawn.choose_place" && second) {
						if (body.note !== undefined) throw privateTask();
						return { ...other, executionProfile: work };
					}
					if (operation === "agent_spawn.start" && !second && what === "the project moved") fixture.projects = [{ id: "cedar", path: "/other" }];
					if (operation === "agent_spawn.start" && second && body.worktree)
						return planned({ ...sent, cloud: other, requestId: body.idempotencyKey }, work);
					return answer(operation, body);
				});
				const started = await startNewAgent(sent, undefined, what === "no yes" ? undefined : "sendAnyway");
				const body = fixture.request.mock.lastCall?.[1] as Record<string, unknown>;
				expect(steps.filter((step) => step === "apply")).toHaveLength(1);
				if (what === "the same task") {
					expect(started.cloud).toBe(true);
					expect(body).toMatchObject({ worktree: other, executionProfile: work, confirmedPromptDigest: example.digest });
				} else {
					expect(started.cloud).toBeUndefined();
					expect(started.placeNotice?.place).toMatchObject({ kind: "here", why: { code: "cloud_task_limit" } });
					expect(body.worktree).toBeUndefined();
					expect(body).not.toHaveProperty("confirmedPromptDigest");
				}
			});

			it.each([
				["cloud_usage_limit", "agents.chat.turnFailure.usageLimit"],
				["cloud_rate_limit", "agents.chat.turnFailure.rateLimit"],
				["cloud_task_limit", "work.cloud.taskLimit"],
			])("keeps a proven %s on the second cloud login without starting again", async (code, key) => {
				const sent = asked();
				const limited = { ...refusal, refused: { ...refusal.refused, code: "cloud_task_limit" } };
				const other = { ...cloud, executionProfile: work };
				const last = { ...other, refused: { ...refusal.refused, code, executionProfile: work, alternative: "spare" } };
				const second = failed({ ...sent, requestId: hereKey(sent.requestId) }, code, work);
				backend(sent, [], failed(sent, limited.refused.code));
				fixture.request.mockResolvedValueOnce({ ...cloud, executionProfile: home })
					.mockResolvedValueOnce(failed(sent, limited.refused.code))
					.mockResolvedValueOnce(limited).mockResolvedValueOnce(limited)
					.mockResolvedValueOnce(other).mockResolvedValueOnce(second).mockResolvedValueOnce(last);
				const error = await startNewAgent(sent).catch((cause: Error) => cause.message);
				expect(error).toContain(t(key));
				expect(error).not.toContain(t("work.place.unknown", { cloud: "Codex Cloud" }));
				if (code === "cloud_task_limit") expect(error).toContain("spare");
				expect(operations().filter((op) => op === "agent_spawn.start")).toHaveLength(2);
				expect(readNewAgentAttempt()?.afterRefusal).toBe(true);
				fixture.status.mockResolvedValue(second);
				backend(sent, [last]);
				await expect(startNewAgent(sent)).rejects.toThrow(t(key));
				expect(steps).not.toContain("start here");
			});

			it("keeps an unproven second cloud delivery uncertain on replay", async () => {
				const sent = asked();
				const second = { ...sent, requestId: hereKey(sent.requestId) };
				const limited = { ...refusal, refused: { ...refusal.refused, code: "cloud_task_limit" } };
				const other = { ...cloud, executionProfile: work };
				const unconfirmed = failed(second, "cloud_task_limit", work);
				fixture.request.mockResolvedValueOnce({ ...cloud, executionProfile: home })
					.mockResolvedValueOnce(failed(sent, limited.refused.code))
					.mockResolvedValueOnce(limited).mockResolvedValueOnce(limited)
					.mockResolvedValueOnce(other).mockResolvedValueOnce(unconfirmed).mockResolvedValueOnce(other);
				const unknown = t("work.place.unknown", { cloud: "Codex Cloud" });
				await expect(startNewAgent(sent)).rejects.toThrow(unknown);
				fixture.status.mockResolvedValue(unconfirmed);
				backend(sent, [other]);
				await expect(startNewAgent(sent)).rejects.toThrow(unknown);
				expect(steps).not.toContain("start here");
			});

			it("ends that agent and goes on here once, with the account that was selected", async () => {
				const sent = asked({ reportsTo: "agent-lead" });
				backend(sent, [{ ...cloud, executionProfile: home }, refusal, refusal]);
				const started = await startNewAgent(sent);
				// The start here is previewed for its account, then sent.
				expect(steps).toEqual(["choose_place", "start", "choose_place", "quiet", "discard", "status", "preview", "apply",
					"unlist", "choose_place", "start here", "start here"]);
				const body = fixture.request.mock.lastCall?.[1] as Record<string, unknown>;
				expect(body).toMatchObject({ idempotencyKey: hereKey(sent.requestId), note: sent.body, executionProfile: work });
				expect(body.worktree).toBeUndefined();
				expect(started.cloud).toBeUndefined();
				expect(started.placeNotice).toMatchObject({ elsewhere: "home",
					place: { kind: "here", why: { reason: "refused", code: "cloud_usage_limit", id: "home" } } });
				expect(readNewAgentAttempt()).toBeNull();
			});

			it("starts nothing here while that agent can't be ended, and goes on at the next press", async () => {
				const sent = asked();
				ends = false;
				backend(sent, [{ ...cloud, executionProfile: home }, refusal]);
				await expect(startNewAgent(sent)).rejects.toThrow(t("work.place.stays", { cloud: "Codex Cloud" }));
				expect(steps).not.toContain("start here");
				expect(steps).not.toContain("unlist");
				expect(readNewAgentAttempt()?.request.requestId).toBe(sent.requestId);

				steps.length = 0;
				ends = true;
				known = { status: "source_retained", workspaceDisposition: "preserve" };
				fixture.status.mockResolvedValue(failed(sent));
				backend(sent, [refusal, refusal]);
				await startNewAgent(sent);
				expect(steps).not.toContain("start");
				expect(steps).toContain("start here");
			});

			it("goes on with the start here when its answer was lost", async () => {
				const sent = asked();
				backend(sent, [{ ...cloud, executionProfile: home }, refusal, refusal]);
				const answers = fixture.request.getMockImplementation()!;
				fixture.request.mockImplementation(async (operation: string, body: { idempotencyKey: string }) => {
					if (operation === "agent_spawn.start" && body.idempotencyKey === hereKey(sent.requestId)) throw new Error("lost");
					return answers(operation, body);
				});
				await expect(startNewAgent(sent)).rejects.toThrow();
				const second = { ...sent, requestId: hereKey(sent.requestId) };
				expect(readNewAgentAttempt()?.request.requestId).toBe(second.requestId);
				fixture.status.mockResolvedValue(planned(second, work));
				fixture.request.mockClear();
				expect((await startNewAgent(sent)).requestId).toBe(second.requestId);
				expect(fixture.request).not.toHaveBeenCalled();
			});

			it("starts nothing here when somebody sent the task there again meanwhile", async () => {
				const sent = asked();
				backend(sent, [{ ...cloud, executionProfile: home }, refusal, { ...cloud, executionProfile: home }]);
				await expect(startNewAgent(sent)).rejects.toThrow(t("work.place.sentAgain", { cloud: "Codex Cloud" }));
				expect(steps).not.toContain("start here");
			});

			it("goes on here when that agent never had a session to stop", async () => {
				const sent = asked();
				discards = true;
				backend(sent, [{ ...cloud, executionProfile: home }, refusal, refusal]);
				await startNewAgent(sent);
				expect(steps).toEqual(["choose_place", "start", "choose_place", "discard", "unlist", "choose_place", "start here", "start here"]);
			});

			it("only reads when New opens again, and says what it knows", async () => {
				const sent = asked();
				backend(sent, [{ ...cloud, executionProfile: home }, { ...cloud, executionProfile: home }], failed(sent, "cloud_turn_failed"));
				await expect(startNewAgent(sent)).rejects.toThrow();
				steps.length = 0;
				fixture.status.mockResolvedValue(failed(sent, "cloud_turn_failed"));
				backend(sent, [{ ...cloud, executionProfile: home }]);
				await expect(startNewAgent({ ...sent, checkOnly: true })).rejects.toThrow(t("work.place.unanswered", { cloud: "Codex Cloud" }));
				fixture.status.mockResolvedValue(failed(sent));
				backend(sent, [refusal]);
				await expect(startNewAgent({ ...sent, checkOnly: true })).rejects.toThrow(t("agents.chat.turnFailure.usageLimit"));
				expect(steps).toEqual(["choose_place", "choose_place"]);
				expect(readNewAgentAttempt()?.request.requestId).toBe(sent.requestId);
			});

			it("says that nobody knows where the task is when the cloud gave no answer", async () => {
				const sent = asked();
				backend(sent, [{ ...cloud, executionProfile: home }, { ...cloud, executionProfile: home }], failed(sent, "cloud_turn_failed"));
				await expect(startNewAgent(sent)).rejects.toThrow(t("work.place.unanswered", { cloud: "Codex Cloud" }));
				expect(fixture.stop).not.toHaveBeenCalled();
				expect(steps).toEqual(["choose_place", "start", "choose_place"]);
			});
		});

		it("asks nothing more for a cloud that the person picked", async () => {
			const sent = request({ accountChoice: "fixed", accountId: "home", folderPath: "/repo", cloud });
			fixture.credential.mockResolvedValue(home);
			fixture.request.mockResolvedValue(planned(sent, home));
			await startNewAgent(sent);
			expect(operations()).not.toContain("agent_spawn.choose_place");
		});

		it("stays here when the check fails, and says so", async () => {
			const sent = asked({ accountChoice: "fixed" });
			fixture.request
				.mockRejectedValueOnce(new Error("no answer"))
				.mockResolvedValue(planned(sent, work));
			const started = await startNewAgent(sent);
			expect(started.cloud).toBeUndefined();
			expect(started.placeNotice?.place).toEqual({ kind: "here", why: { reason: "unchecked" } });
		});

		it("asks nothing when what was picked keeps the task here", async () => {
			const sent = asked({ accountChoice: "fixed", model: "gpt" });
			fixture.request.mockResolvedValue(planned(sent, work));
			const { placeNotice } = await startNewAgent(sent);
			expect(operations()).not.toContain("agent_spawn.choose_place");
			expect(placeNotice?.place).toEqual({ kind: "here", why: { reason: "picked", picked: ["model"] } });
		});
	});

	it("never applies a different login to a named cloud destination", async () => {
		const sent = request({ accountChoice: "app_selected", accountId: "work",
			cloud: { kind: "cloud", environmentId: "asenvcfg_qa" } });
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockResolvedValueOnce(planned(sent, home, limit));
		await expect(startNewAgent(sent)).rejects.toMatchObject({ code: "agent_run_receipt_invalid" });
		expect(fixture.request).toHaveBeenCalledOnce();
	});

	it("restores the default on a cloud replay and refuses a fresh move to it", async () => {
		const sent = request({ accountChoice: "app_selected", accountId: "work", cloud: { kind: "cloud" } });
		const own = { kind: "provider_default" } as const;
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockResolvedValueOnce(planned(sent, own, { reason: "planned" }))
			.mockResolvedValueOnce(planned(sent, own));
		expect((await startNewAgent(sent)).accountNotice).toMatchObject({ selected: "work", chosen: null });
		expect(fixture.request.mock.calls[1]?.[1]).toMatchObject({ executionProfile: own, worktree: sent.cloud });
		const fresh = { ...sent, requestId: crypto.randomUUID() };
		fixture.request.mockResolvedValueOnce(planned(fresh, own, limit));
		await expect(startNewAgent(fresh)).rejects.toMatchObject({ code: "agent_run_receipt_invalid" });
	});

	it("applies a verified cloud preview without choosing twice", async () => {
		const sent = request({ accountChoice: "app_selected", provider: "claude",
			folderPath: "/repo", cloud: { kind: "cloud" } });
		fixture.request.mockResolvedValueOnce(planned(sent, home, limit)).mockResolvedValueOnce(planned(sent, home));
		expect((await startNewAgent(sent)).accountNotice?.chosen).toBe("home");
		expect(fixture.request.mock.calls[1]?.[1]).toMatchObject({ executionProfile: home, worktree: sent.cloud });
		expect(fixture.request.mock.calls[1]?.[1]).not.toHaveProperty("accountChoice");
	});

	it("shares the name preview, applies its exact login and recovers the notice after a lost answer", async () => {
		const sent = request({ accountId: "work", accountChoice: "app_selected", name: "review", reportsTo: "lead" });
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockResolvedValueOnce(planned(sent, home, limit))
			.mockRejectedValueOnce(new Error("Lost reply"));
		await expect(startNewAgent(sent)).rejects.toThrow("Lost reply");
		const [preview, apply] = fixture.request.mock.calls;
		expect(preview?.[1]).toMatchObject({ accountChoice: "automatic", prepareOnly: true, executionProfile: work });
		expect(apply?.[1]).toMatchObject({ executionProfile: home, idempotencyKey: sent.requestId });
		expect(apply?.[1]).not.toHaveProperty("accountChoice");
		expect(apply?.[1]).not.toHaveProperty("prepareOnly");
		expect(fixture.rename).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()?.prepared.body.executionProfile).toEqual(home);
		fixture.status.mockResolvedValueOnce(planned(sent, home));
		await expect(startNewAgent({ ...sent, checkOnly: true })).resolves.toMatchObject({
			accountNotice: { selected: "work", chosen: "home", notice: limit },
		});
		expect(fixture.request).toHaveBeenCalledTimes(2);
	});

	it("keeps a picker choice and names the login with room", async () => {
		const sent = request({ accountId: "work", accountChoice: "fixed" });
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockResolvedValueOnce(planned(sent, work, { ...limit, alternative: "home" }))
			.mockResolvedValueOnce(planned(sent, work));
		await expect(startNewAgent(sent)).resolves.toMatchObject({
			accountNotice: { selected: "work", chosen: "work", suggestion: { from: "work", id: "home", name: "home" } },
		});
		expect(fixture.request.mock.calls[0]?.[1].accountChoice).toBe("fixed");
		expect(fixture.request.mock.calls[1]?.[1].executionProfile).toEqual(work);
	});

	it.each([
		["fixed", limit], ["app_selected", undefined], ["app_selected", { reason: "limit" }],
	] as const)("never applies a contradictory or unexplained %s change", async (accountChoice, notice) => {
		const sent = request({ accountId: "work", accountChoice });
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockResolvedValueOnce(planned(sent, home, notice));
		await expect(startNewAgent(sent)).rejects.toMatchObject({ code: "agent_run_receipt_invalid" });
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(fixture.open).not.toHaveBeenCalled();
	});

	it("sends the original login to an older backend only after a definite capability refusal", async () => {
		const sent = request({ accountId: "work", accountChoice: "app_selected" });
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockRejectedValueOnce(new DureBackendRequestError(
			"backend_transport_capability_missing", "Unsupported", { kind: "transport" },
			{ capability: "agent_spawn.account_choice.v3" },
		)).mockRejectedValueOnce(new DureBackendRequestError(
			"backend_transport_capability_missing", "Unsupported", { kind: "transport" },
			{ capability: "agent_spawn.account_choice.v1" },
		)).mockResolvedValueOnce(planned(sent, work));
		await expect(startNewAgent(sent)).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.request.mock.calls.map(([, body]) => body.accountChoice)).toEqual(["automatic", "app_selected", undefined]);
		expect(fixture.request.mock.calls[2]?.[1].executionProfile).toEqual(work);
		expect(fixture.request.mock.calls[2]?.[1]).not.toHaveProperty("accountChoice");
	});

	it("retains the provider default on a peer supporting only registered previews", async () => {
		const sent = request({ accountChoice: "app_selected" });
		const own = { kind: "provider_default" } as const;
		fixture.request.mockRejectedValueOnce(new DureBackendRequestError(
			"backend_transport_capability_missing", "Unsupported", { kind: "transport" },
			{ capability: "agent_spawn.account_choice.v3" },
		)).mockRejectedValueOnce(new DureBackendRequestError(
			"backend_transport_capability_missing", "Unsupported", { kind: "transport" },
			{ capability: "agent_spawn.account_choice.v2" },
		)).mockResolvedValueOnce(planned(sent, own));
		await expect(startNewAgent(sent)).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.request.mock.calls[2]?.[1].executionProfile).toEqual(own);
		expect(fixture.request.mock.calls[2]?.[1]).not.toHaveProperty("accountChoice");
	});

	it("never applies after losing the account preview", async () => {
		fixture.credential.mockResolvedValue(work);
		fixture.request.mockRejectedValueOnce(new Error("Lost preview"));
		await expect(startNewAgent(request({ accountId: "work", accountChoice: "app_selected" }))).rejects.toThrow("Lost preview");
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()?.prepared.body.executionProfile).toEqual(work);
	});
});

describe("New's shared start adapter", () => {
	it("refuses a remote project on the shipped build before a backend call", async () => {
		const sent = request({
			provider: "antigravity",
			accountId: "remote",
			folderPath: "/repo",
			cloud: { kind: "cloud", environmentId: "project_A" },
		});
		await expect(startNewAgent(sent)).rejects.toThrow(t("work.new.backendRequired"));
		expect(fixture.credential).not.toHaveBeenCalled();
		expect(fixture.request).not.toHaveBeenCalled();
		expect(readNewAgentAttempt()).toBeNull();
	});
	it.each([["codex", undefined], ["codex", "ws~asenvcfg_qa"], ["claude", undefined]] as const)(
		"sends one %s cloud start and verifies its receipt (%s)",
		async (provider, environmentId) => {
			const cloud = { kind: "cloud" as const, environmentId };
			const executionProfile = {
				kind: "credential_reference",
				reference_id: "codex-personal",
				credential_generation: "credential-1",
			};
			fixture.credential.mockResolvedValue(executionProfile);
			fixture.request.mockResolvedValue(
				response({
					plan: {
						...response().result.receipt.plan,
						request: {
							agentName: "review-3",
							providerId: provider,
							worktree: cloud,
							executionProfile,
						},
						launch: { interactionProfile: "structured_protocol" },
					},
				}),
			);
			const sent = request({ cloud, provider, folderPath: "/repo", accountId: "codex-personal" });
			const result = await startNewAgent(sent);
			expect(result.place).toBe(
				provider === "claude" ? "Claude Cloud" : "Codex Cloud",
			);
			expect(fixture.request).toHaveBeenCalledExactlyOnceWith(
				"agent_spawn.start",
				expect.objectContaining({ worktree: cloud, executionProfile }),
				{ kind: "exact", authority: route },
			);
			expect(fixture.save).not.toHaveBeenCalled();
		},
	);
	it("retains the scoped cloud ID after a lost answer and refuses a local receipt", async () => {
		const cloud = { kind: "cloud" as const, environmentId: "ws~asenvcfg_qa" };
		fixture.request.mockRejectedValueOnce(new Error("Lost"));
		const sent = request({ cloud });
		await expect(startNewAgent(sent)).rejects.toThrow("Lost");
		expect(readNewAgentAttempt()?.prepared.body.worktree).toEqual(cloud);
		await expect(startNewAgent(sent)).rejects.toThrow();
		expect(fixture.open).not.toHaveBeenCalled();
	});
	it("refuses unsafe cloud inputs before retaining a request or sending any files", async () => {
		const cloud = { kind: "cloud" as const };
		for (const patch of [
			{ cloud, hostId: "server" },
			{ cloud, provider: "claude" as const },
			{ cloud: { ...cloud, environmentId: "asenvcfg_qa" }, provider: "claude" as const, folderPath: "/repo" },
			{
				cloud,
				files: [
					{ fileName: "a", bytes: 1, mediaType: "text/plain", dataB64: "YQ==" },
				],
			},
			...[
				"https://example.org",
				"sk-secret",
				"asenvcfg_base",
				"asenvcfg_",
				"x".repeat(257),
			].map((environmentId) => ({ cloud: { ...cloud, environmentId } })),
		]) {
			await expect(startNewAgent(request(patch))).rejects.toThrow();
			expect(readNewAgentAttempt()).toBeNull();
		}
		expect(fixture.request).not.toHaveBeenCalled();
		expect(fixture.save).not.toHaveBeenCalled();
	});
	it("uses one start operation for No project, with backend naming and workspace defaults", async () => {
		const sent = request();
		const result = await startNewAgent(sent);
		expect(fixture.request).toHaveBeenCalledTimes(1);
		expect(fixture.request).toHaveBeenCalledWith(
			"agent_spawn.start",
			{
				schemaVersion: 1,
				idempotencyKey: sent.requestId,
				note: sent.body,
				attachments: [],
				place: { kind: "no_project" },
				providerId: "codex",
				executionProfile: { kind: "provider_default" },
			},
			{ kind: "exact", authority: route },
		);
		expect(result).toMatchObject({
			agentId: "agent-1",
			name: "review-3",
			conversation: "dm-1",
		});
		expect(fixture.open).toHaveBeenCalledWith("local", "agent-1");
	});
	it("keeps the exact route, note, key and saved file references after a lost response", async () => {
		fixture.request.mockRejectedValueOnce(new Error("Response lost"));
		const sent = request({
			files: [
				{
					fileName: "note.txt",
					dataB64: "YQ==",
					bytes: 1,
					mediaType: "text/plain",
				},
			],
		});
		await expect(startNewAgent(sent)).rejects.toThrow("Response lost");
		fixture.route.mockRejectedValue(new Error("The selected route changed"));
		await startNewAgent(sent);
		expect(fixture.request.mock.calls[1]).toEqual(
			fixture.request.mock.calls[0],
		);
		expect(fixture.route).toHaveBeenCalledTimes(1);
		expect(fixture.credential).toHaveBeenCalledTimes(1);
		expect(fixture.save).toHaveBeenCalledTimes(1);
		expect(fixture.request.mock.calls[0]?.[1].attachments).toEqual([
			"/saved/note.txt",
		]);
	});
	it.each([
		[{}, { kind: "no_project" }],
		[{ folderPath: "/chosen" }, { kind: "folder", path: "/chosen" }],
		[{ projectId: "app-project" }, { kind: "folder", path: "/work/cedar" }],
	] as const)("sends only folder or no_project for a desktop start with %j", async (selection, place) => {
		// The backend recognizes a person's start by these places even with "Reports to".
		fixture.projects = [{ id: "app-project", path: "/work/cedar" }];
		await startNewAgent(request({ ...selection, name: "Review", reportsTo: "lead-1" }));
		const [preview, start] = fixture.request.mock.calls;
		expect(preview?.[1].place).toEqual(place);
		expect(start?.[1].place).toEqual(place);
		expect(preview?.[1]).not.toHaveProperty("parentClient");
		expect(start?.[1]).not.toHaveProperty("parentClient");
		expect(preview?.[1]).not.toHaveProperty("startedByAgent");
		expect(start?.[1]).not.toHaveProperty("startedByAgent");
	});
	it("passes an exact folder and explicit parent and never derives a branch from the name", async () => {
		fixture.projects = [{ id: "app-project", path: "/work/cedar" }];
		await startNewAgent(
			request({
				projectId: "app-project",
				name: "edited",
				reportsTo: "lead-1",
			}),
		);
		const body = fixture.request.mock.calls[0]?.[1];
		expect(body).toMatchObject({
			place: { kind: "folder", path: "/work/cedar" },
			name: "edited",
			parentClaim: { agentId: "lead-1" },
		});
		expect(body).not.toHaveProperty("worktree");
	});
	it("records a typed name as the person's before an agent that reports to another starts", async () => {
		const named = { name: " Phone messages ", reportsTo: "lead-1" };
		await startNewAgent(request(named));
		expect(fixture.rename.mock.calls).toEqual([
			[
				route.profileId,
				{ agentId: "agent-1", name: "Phone messages", initial: true },
			],
		]);
		const [plan, start] = fixture.request.mock.calls;
		expect(plan?.[1]).toEqual({ ...start?.[1], prepareOnly: true });
		expect(fixture.rename.mock.invocationCallOrder[0]).toBeLessThan(
			fixture.request.mock.invocationCallOrder[1] ?? 0,
		);

		// A backend that can't record it starts the agent all the same.
		fixture.rename.mockRejectedValueOnce(new Error("Backend too old"));
		await startNewAgent(request(named));
		fixture.request.mockRejectedValueOnce(new Error("Plan refused"));
		await startNewAgent(request(named));
		expect(fixture.rename).toHaveBeenCalledTimes(2);

		for (const other of [{ name: "Phone messages" }, { reportsTo: "lead-1" }])
			await startNewAgent(request(other));
		expect(fixture.rename).toHaveBeenCalledTimes(2);
	});
	it("retains a valid non-success receipt and its stage evidence for the same retry", async () => {
		fixture.request.mockResolvedValueOnce(
			response({
				state: "retry_required",
				recovery: {
					kind: "retry_required",
					stage: "runtime_create",
					error_code: "provider_missing",
					error_detail: "Install the provider here.",
				},
			}),
		);
		const sent = request();
		await expect(startNewAgent(sent)).rejects.toMatchObject({
			code: "agent_run_stage_failed",
			details: {
				idempotencyKey: sent.requestId,
				stage: "runtime_create",
				errorCode: "provider_missing",
				detail: "Install the provider here.",
			},
		});
		expect(fixture.open).not.toHaveBeenCalled();
		await startNewAgent(sent);
		expect(fixture.request.mock.calls[1]).toEqual(
			fixture.request.mock.calls[0],
		);
	});
	describe("in a folder its provider doesn't trust", () => {
		const waiting = {
			state: "retry_required",
			recovery: {
				kind: "retry_required",
				stage: "runtime_launch",
				error_code: "agent_spawn_waiting_for_folder_trust",
				error_detail: "waiting for the person to answer in Dure whether to trust /work/cedar",
			},
		};

		it("waits for the person's answer and then opens the conversation, starting once", async () => {
			vi.useFakeTimers();
			try {
				fixture.request.mockResolvedValueOnce(response(waiting));
				fixture.status
					.mockResolvedValueOnce(response(waiting))
					// Answered: its launch takes a while.
					.mockResolvedValueOnce(response({ state: "applying" }))
					.mockResolvedValueOnce(response({ state: "inspect_before_retry" }))
					.mockResolvedValueOnce(response());
				const started = startNewAgent(request());
				await vi.advanceTimersByTimeAsync(1_400);
				expect(useWorkNewStore.getState().folderWaits).toBe(true);
				await vi.advanceTimersByTimeAsync(3_400);
				expect(useWorkNewStore.getState().folderWaits).toBe(false);
				expect(fixture.open).not.toHaveBeenCalled();
				await vi.advanceTimersByTimeAsync(1_600);
				await expect(started).resolves.toMatchObject({ agentId: "agent-1" });
				expect(fixture.request).toHaveBeenCalledTimes(1);
			} finally {
				vi.useRealTimers();
			}
		});

		it("goes on waiting while the agent is being given the message (#4292)", async () => {
			vi.useFakeTimers();
			const giving = (error_code: string | null) =>
				response({
					state: "prompt_delivery_uncertain",
					recovery: { kind: "do_not_replay_prompt", error_code },
					updatedAtMs: Date.now(),
				});
			try {
				fixture.request.mockResolvedValueOnce(response(waiting));
				fixture.status
					.mockResolvedValueOnce(giving(null))
					.mockResolvedValueOnce(giving("agent_spawn_prompt_unanswered"));
				const started = startNewAgent(request());
				await vi.advanceTimersByTimeAsync(2_900);
				expect(fixture.open).not.toHaveBeenCalled();
				await vi.advanceTimersByTimeAsync(200);
				await expect(started).resolves.toMatchObject({ agentId: "agent-1" });
				expect(fixture.request).toHaveBeenCalledOnce();
			} finally {
				vi.useRealTimers();
			}
		});

		it.each([
			["waits for the answer about a server's folder, which is given here", true],
			["says where to answer when the server is too old for that", false],
		])("%s", async (_, waits) => {
			vi.useFakeTimers();
			const profiles = [{ id: "box-1", ...(waits && { takesFolderAnswers: true }) }] as never;
			useBackendCompatibilityStore.setState({ profiles });
			try {
				fixture.route.mockResolvedValueOnce(
					testDureBackendRouteAuthority("backend-1", "generation-1", "box-1"),
				);
				fixture.request.mockResolvedValueOnce(response(waiting));
				fixture.status.mockResolvedValue(response());
				const started = startNewAgent(request({ hostId: "box-1" }));
				const ended = waits
					? expect(started).resolves.toMatchObject({ agentId: "agent-1" })
					: expect(
							started.catch((cause: unknown) => quickDispatchFailureMessage(cause, "box-1")),
						).resolves.toBe(t("agents.startFailure.folderWaiting"));
				await vi.advanceTimersByTimeAsync(1_400);
				expect(useWorkNewStore.getState().folderWaits).toBe(waits);
				await vi.advanceTimersByTimeAsync(1_600);
				await ended;
			} finally {
				useBackendCompatibilityStore.setState({ profiles: [] });
				vi.useRealTimers();
			}
		});

		it("says why the agent didn't start when the person doesn't trust the folder", async () => {
			vi.useFakeTimers();
			try {
				fixture.request.mockResolvedValueOnce(response(waiting));
				fixture.status.mockResolvedValueOnce(
					response({ state: "failed", terminalCode: "agent_spawn_folder_not_trusted" }),
				);
				const ended = expect(startNewAgent(request())).rejects.toThrow(
					t("agents.startFailure.folderNotTrusted"),
				);
				await vi.advanceTimersByTimeAsync(1_600);
				await ended;
				expect(useWorkNewStore.getState().folderWaits).toBe(false);
			} finally {
				vi.useRealTimers();
			}
		});
	});
	describe("when the agent hasn't confirmed the message (#4292)", () => {
		const uncertain = (error_code: string | null, result: Record<string, unknown> = {}, receipt: Record<string, unknown> = {}) => {
			const call = response({
				...receipt,
				state: "prompt_delivery_uncertain",
				recovery: { kind: "do_not_replay_prompt", error_code },
			});
			return { ...call, result: { ...call.result, ...result } };
		};
		const asksInTerminal = "agent_spawn_prompt_behind_workspace_trust";
		/** A start whose answer was lost, so that the app kept it. */
		const keptStart = async (patch: Partial<StartNewAgentRequest> = {}) => {
			fixture.request.mockRejectedValueOnce(new Error("Response lost"));
			await expect(startNewAgent(request(patch))).rejects.toThrow("Response lost");
			return { ...readNewAgentAttempt()!.request, checkOnly: true };
		};

		it.each([
			["asks something in its terminal", asksInTerminal],
			["ended before it took the message", "agent_spawn_prompt_unanswered"],
			["was being given the message when its backend stopped", null],
		])("finishes the start of an agent that %s", async (_, code) => {
			fixture.request.mockResolvedValueOnce(uncertain(code, {}, { updatedAtMs: Date.now() - 10 * 60_000 }));
			await expect(startNewAgent(request())).resolves.toMatchObject({
				agentId: "agent-1",
				conversation: "dm-1",
				seq: 1,
			});
			expect(fixture.open).toHaveBeenCalledExactlyOnceWith("local", "agent-1");
			expect(readNewAgentAttempt()).toBeNull();
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it("keeps the start while the agent is being given the message, which can still end unsent", async () => {
			fixture.request.mockResolvedValueOnce(uncertain(null, {}, { updatedAtMs: Date.now() }));
			const sent = request();
			await expect(startNewAgent(sent)).rejects.toThrow(t("work.new.promptUncertain"));
			expect(readNewAgentAttempt()?.request.requestId).toBe(sent.requestId);
			expect(fixture.open).not.toHaveBeenCalled();
		});

		it("finishes a kept start that succeeded, its agent and project gone since", async () => {
			const kept = await keptStart({ folderPath: "/work/cedar" });
			const succeeded = response();
			fixture.status.mockResolvedValueOnce({ ...succeeded, result: { ...succeeded.result, place: null } });
			fixture.open.mockResolvedValueOnce({ refused: { reason: "hosting.agent_unknown" } });
			await expect(startNewAgent(kept)).resolves.toMatchObject({ conversation: "dm-1", place: "/work/cedar" });
			expect(readNewAgentAttempt()).toBeNull();
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it.each([true, false])("finishes a kept start without starting again (only checking: %s)", async (checkOnly) => {
			const kept = await keptStart();
			fixture.status.mockResolvedValueOnce(uncertain(asksInTerminal));
			await expect(startNewAgent({ ...kept, checkOnly })).resolves.toMatchObject({ conversation: "dm-1" });
			expect(readNewAgentAttempt()).toBeNull();
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it.each(["hosting.agent_unknown", "hosting.server_agent_unknown"])(
			"finishes a kept start whose agent was removed since (%s)",
			async (reason) => {
				const kept = await keptStart();
				fixture.status.mockResolvedValueOnce(uncertain(asksInTerminal));
				fixture.open.mockResolvedValueOnce({ refused: { reason } });
				await expect(startNewAgent(kept)).resolves.toMatchObject({ conversation: "dm-1" });
				expect(readNewAgentAttempt()).toBeNull();
				expect(fixture.request).toHaveBeenCalledOnce();
			},
		);

		it("finishes a kept start whose project was taken out of Dure since", async () => {
			const kept = await keptStart({ folderPath: "/work/cedar" });
			fixture.status.mockResolvedValueOnce(uncertain(asksInTerminal, { place: null }));
			await expect(startNewAgent(kept)).resolves.toMatchObject({ place: "/work/cedar" });
			expect(readNewAgentAttempt()).toBeNull();
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it.each([
			["none", null],
			["one without a message", { conversation: "dm-1", seq: 0 }],
		])("keeps the start while no conversation holds the message (%s)", async (_, conversation) => {
			const unheld = uncertain(asksInTerminal, { conversation });
			fixture.request.mockResolvedValueOnce(unheld);
			fixture.status.mockResolvedValue(unheld);
			const sent = request();
			for (const again of [sent, sent, { ...sent, checkOnly: true }])
				await expect(startNewAgent(again)).rejects.toThrow(t("work.new.promptUncertain"));
			expect(readNewAgentAttempt()?.request.body).toBe(sent.body);
			expect(fixture.open).not.toHaveBeenCalled();
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it("keeps the start while its conversation can't be opened", async () => {
			fixture.request.mockResolvedValueOnce(uncertain(asksInTerminal));
			fixture.open.mockResolvedValueOnce({ refused: { reason: "unavailable" } });
			const sent = request();
			await expect(startNewAgent(sent)).rejects.toThrow();
			expect(readNewAgentAttempt()?.request.requestId).toBe(sent.requestId);
			expect(fixture.request).toHaveBeenCalledOnce();
		});

		it.each([
			["its outcome is unknown", "inspect_before_retry", {}],
			// Nothing was written yet: sending again from New is what delivers it.
			["its message is still to be sent", "retry_required", { stage: "prompt_delivery", error_code: asksInTerminal }],
		])("keeps a start in a conversation while %s", async (_, state, recovery) => {
			const kept = await keptStart();
			fixture.status.mockResolvedValueOnce(response({ state, recovery: { kind: state, ...recovery } }));
			await expect(startNewAgent(kept)).rejects.not.toBeInstanceOf(NewAgentNotStarted);
			expect(readNewAgentAttempt()?.request.requestId).toBe(kept.requestId);
			expect(fixture.open).not.toHaveBeenCalled();
			expect(fixture.request).toHaveBeenCalledOnce();
		});
	});
	it("tells a failed cloud start from one on a computer", async () => {
		const cloud = { kind: "cloud" as const, environmentId: "ws~asenvcfg_qa" };
		const executionProfile = {
			kind: "credential_reference",
			reference_id: "codex-personal",
			credential_generation: "credential-1",
		};
		fixture.credential.mockResolvedValueOnce(executionProfile);
		fixture.request.mockResolvedValueOnce(
			response({
				state: "retry_required",
				recovery: {
					kind: "retry_required",
					stage: "structured_launch",
					error_code: "cloud_runtime_unsupported",
				},
				plan: {
					...response().result.receipt.plan,
					request: { agentName: "review", providerId: "codex", worktree: cloud, executionProfile },
					launch: { interactionProfile: "structured_protocol" },
				},
			}),
		);
		await expect(startNewAgent(request({ cloud, folderPath: "/repo", accountId: "codex-personal" }))).rejects.toMatchObject({
			code: "agent_run_stage_failed",
			details: { errorCode: "cloud_runtime_unsupported", cloud: true, sameAccount: true },
		});
	});
	it("rejects a receipt from another backend without opening a conversation", async () => {
		fixture.request.mockResolvedValue(
			response({
				plan: {
					agentId: "agent-1",
					request: { agentName: "review" },
					authority: {
						backendId: "elsewhere",
						backendGeneration: "generation-1",
					},
				},
			}),
		);
		await expect(startNewAgent(request())).rejects.toMatchObject({
			code: "agent_run_receipt_invalid",
		});
		expect(fixture.open).not.toHaveBeenCalled();
	});
	it("reads the suggested name on the selected backend without preparing a start", async () => {
		fixture.request.mockResolvedValue({
			result: { schemaVersion: 1, name: "chosen-by-backend" },
		});
		await expect(suggestNewAgentName("한글 note", "server-1")).resolves.toBe(
			"chosen-by-backend",
		);
		expect(fixture.route).toHaveBeenCalledWith({
			kind: "ssh",
			sshHostId: "server-1",
		});
		expect(fixture.request).toHaveBeenCalledWith(
			"agent_spawn.suggest_name",
			{ schemaVersion: 1, note: "한글 note" },
			{ kind: "exact", authority: route },
		);
		expect(fixture.credential).not.toHaveBeenCalled();
		expect(fixture.open).not.toHaveBeenCalled();
	});
	it("checks the saved key after a reload without starting again", async () => {
		fixture.request.mockRejectedValueOnce(new Error("Response lost"));
		const sent = request({
			files: [
				{
					fileName: "note.txt",
					dataB64: "YQ==",
					bytes: 1,
					mediaType: "text/plain",
				},
			],
		});
		await expect(startNewAgent(sent)).rejects.toThrow();
		const kept = readNewAgentAttempt()!;
		expect(kept.request).toMatchObject({
			requestId: sent.requestId,
			body: sent.body,
		});
		expect(kept.request.files[0]).not.toHaveProperty("dataB64");
		expect(kept.prepared.body.attachments).toEqual(["/saved/note.txt"]);
		fixture.status.mockResolvedValue(response());
		await expect(
			startNewAgent({ ...kept.request, checkOnly: true }),
		).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.status).toHaveBeenCalledWith(sent.requestId, route);
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()).toBeNull();
	});
	it("names a login with room when a fixed cloud start is still cooling down", async () => {
		fixture.request.mockRejectedValueOnce(new DureBackendRequestError(
			"cloud_task_limit", "Unavailable", { kind: "operation", disposition: "terminal" }, { alternative: "spare" },
		));
		const sent = request({ accountChoice: "fixed", cloud: { kind: "cloud" } });
		await expect(startNewAgent(sent)).rejects.toThrow(/Codex Cloud.*spare/);
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()).toBeNull();
	});
	it.each(["cloud_cli_missing", "cloud_cli_old"])(
		"shows the required CLI version for %s and unlocks New",
		async (code) => {
			fixture.request.mockRejectedValueOnce(
				new DureBackendRequestError(code, "Unavailable", {
					kind: "operation",
					disposition: "terminal",
				}),
			);
			await expect(
				startNewAgent(request({ cloud: { kind: "cloud" } })),
			).rejects.toThrow("0.179.0");
			expect(readNewAgentAttempt()).toBeNull();
		},
	);
	it("unlocks only a terminal first attempt whose same-key status confirms no plan", async () => {
		fixture.request.mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_spawn_request_invalid",
				"Correct the name",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		const sent = request();
		await expect(startNewAgent(sent)).rejects.toBeInstanceOf(
			NewAgentNotStarted,
		);
		expect(fixture.status).toHaveBeenCalledWith(sent.requestId, route);
		expect(readNewAgentAttempt()).toBeNull();
	});
	it.each(["status", "start"])(
		"gives the draft back once %s says the agent was removed before it started",
		async (reader) => {
			fixture.request.mockRejectedValueOnce(new Error("Response lost"));
			const sent = request();
			await expect(startNewAgent(sent)).rejects.toThrow();
			expect(readNewAgentAttempt()).not.toBeNull();
			const removed = response({
				state: "failed",
				terminalCode: "agent_spawn_discarded",
			});
			if (reader === "status") fixture.status.mockResolvedValue(removed);
			else fixture.request.mockResolvedValueOnce(removed);
			const again = await startNewAgent(sent).catch((cause) => cause);
			expect(again).toBeInstanceOf(NewAgentNotStarted);
			expect(again.message).toBe(t("work.new.notStarted"));
			expect(readNewAgentAttempt()).toBeNull();
		},
	);
	it("checks the retained key on a successor generation of the same backend", async () => {
		fixture.request.mockRejectedValueOnce(new Error("Response lost"));
		const sent = request();
		await expect(startNewAgent(sent)).rejects.toThrow();
		const successor = testDureBackendRouteAuthority(
			"backend-1",
			"generation-2",
		);
		fixture.route.mockResolvedValue(successor);
		fixture.status.mockRejectedValueOnce(
			new DureBackendRequestError(
				"backend_route_changed",
				"Backend restarted",
				{ kind: "authority_changed" },
			),
		);
		fixture.status.mockResolvedValueOnce({
			...response(),
			backend: successor.backend,
			routeAuthority: successor,
		});
		await expect(
			startNewAgent({ ...sent, checkOnly: true }),
		).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.status.mock.calls).toEqual([
			[sent.requestId, route],
			[sent.requestId, successor],
		]);
		expect(fixture.request).toHaveBeenCalledOnce();
	});
	it("keeps earlier uncertainty even when a later refusal and status find no plan", async () => {
		fixture.request.mockRejectedValueOnce(new Error("Response lost"));
		const sent = request();
		await expect(startNewAgent(sent)).rejects.toThrow();
		fixture.request.mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_spawn_request_invalid",
				"Correct the name",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		await expect(startNewAgent(sent)).rejects.not.toBeInstanceOf(
			NewAgentNotStarted,
		);
		expect(readNewAgentAttempt()).toMatchObject({
			uncertain: true,
			request: { requestId: sent.requestId },
		});
		await expect(startNewAgent({ ...sent, checkOnly: true })).rejects.toThrow();
		expect(fixture.request).toHaveBeenCalledTimes(2);
	});
	it("does not invoke start when its recovery record cannot be written", async () => {
		const write = vi.spyOn(localStorage, "setItem").mockImplementation(() => {
			throw new Error("Full");
		});
		try {
			await expect(startNewAgent(request())).rejects.toBeInstanceOf(
				NewAgentNotStarted,
			);
			expect(fixture.request).not.toHaveBeenCalled();
		} finally {
			write.mockRestore();
		}
	});
	it("keeps a bridge deadline and null status frozen because the start may still be running", async () => {
		fixture.request.mockRejectedValueOnce(
			new DureBackendRequestError("backend_request_deadline", "Check again", {
				kind: "operation",
				disposition: "retry_same",
			}),
		);
		const sent = request();
		await expect(startNewAgent(sent)).rejects.not.toBeInstanceOf(
			NewAgentNotStarted,
		);
		await expect(
			startNewAgent({ ...sent, checkOnly: true }),
		).rejects.not.toBeInstanceOf(NewAgentNotStarted);
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()?.uncertain).toBe(true);
	});
	it("retains an admitted plan even when it follows a terminal refusal", async () => {
		fixture.request.mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_spawn_request_invalid",
				"The accepted plan needs recovery",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		fixture.status.mockResolvedValueOnce(
			response({
				state: "retry_required",
				recovery: {
					kind: "retry_required",
					stage: "runtime_create",
					error_code: "provider_missing",
				},
			}),
		);
		const sent = request();
		await expect(startNewAgent(sent)).rejects.not.toBeInstanceOf(
			NewAgentNotStarted,
		);
		expect(readNewAgentAttempt()?.uncertain).toBe(true);
		await expect(
			startNewAgent({ ...sent, checkOnly: true }),
		).rejects.not.toBeInstanceOf(NewAgentNotStarted);
		expect(fixture.request).toHaveBeenCalledOnce();
	});
	it("finishes the start without waiting for a separate local listing", async () => {
		const started = await startNewAgent(request());
		expect(started.agentId).toBe("agent-1");
		expect(started.conversation).toBe("dm-1");
		expect(fixture.open).toHaveBeenCalledExactlyOnceWith("local", "agent-1");
		expect(fixture.listAgent).not.toHaveBeenCalled();
	});
	it("cannot start on an SSH host without a backend and never falls back to local", async () => {
		fixture.route.mockResolvedValueOnce(undefined);
		await expect(startNewAgent(request({ hostId: "box-1", folderPath: "/repo" })))
			.rejects.toThrow(t("work.new.backendRequired"));
		expect(fixture.route).toHaveBeenCalledExactlyOnceWith({ kind: "ssh", sshHostId: "box-1" });
		expect(fixture.request).not.toHaveBeenCalled();
	});
	it("does not call the local agent lister for remote SSH starts", async () => {
		const remoteRoute = testDureBackendRouteAuthority(
			"backend-1",
			"generation-1",
			"box-1",
		);
		fixture.route.mockResolvedValueOnce(remoteRoute);
		const started = await startNewAgent(request({ hostId: "box-1" }));
		expect(started.profile).toBe("box-1");
		expect(fixture.listAgent).not.toHaveBeenCalled();
	});
	it("records the separate worktree path when the receipt creates an isolated checkout", async () => {
		fixture.projects = [{ id: "cedar", path: "/work/cedar" }];
		fixture.request.mockResolvedValueOnce({
			...response({
				checkoutRegistration: {
					repositoryPath: "/work/cedar",
					instance: {
						schemaVersion: 1,
						canonicalPath: "/work/cedar/.worktrees/review-3",
						gitCommonDir: "/work/cedar/.git",
						gitDir: "/work/cedar/.git/worktrees/review-3",
						instanceToken: "tok-1",
					},
				},
			}),
			result: {
				...response({
					checkoutRegistration: {
						repositoryPath: "/work/cedar",
						instance: {
							schemaVersion: 1,
							canonicalPath: "/work/cedar/.worktrees/review-3",
							gitCommonDir: "/work/cedar/.git",
							gitDir: "/work/cedar/.git/worktrees/review-3",
							instanceToken: "tok-1",
						},
					},
				}).result,
				place: { kind: "project", path: "/work/cedar", projectId: "cedar" },
			},
		});
		const started = await startNewAgent(request({ projectId: "cedar" }));
		expect(started.place).toBe("/work/cedar");
		expect(started.worktreePath).toBe("/work/cedar/.worktrees/review-3");
		expect(started.cloud).toBeUndefined();
	});
});

describe("Work Auto", () => {
	const profile = { kind: "credential_reference", reference_id: "fixture", credential_generation: "gen-1" };
	const notice = { reason: "room", window: "weekly", leftPercent: 77, accountName: "Work" };
	const automatic = () => request({ autoProvider: true, accountChoice: "app_selected" });
	function selection(key: string, patch = {}) {
		const plan = response().result.receipt.plan;
		return response({ plan: {
			...plan,
			providerLaunchDefaults: { permissionOverride: "require_approvals" },
			request: { ...plan.request, idempotencyKey: key, providerId: "claude", executionProfile: profile,
				permissionMode: "default", ...patch },
		} });
	}
	const checking = () => new DureBackendRequestError(
		"agent_spawn_provider_checking", "Checking", { kind: "operation", disposition: "retry_same" },
	);
	it.each([true, false])("prepares a kind and applies only the recorded model, login and effort (explicit: %s)", async (explicit) => {
		const workLevel = { kind: "hard" as const, levelRevision: 3, ...(explicit && {
			providerId: "claude", executionProfile: { ...profile, kind: "credential_reference" as const },
		}) };
		const start = { ...automatic(), workLevel, workLevelRoute: route, effort: explicit ? "low" : null };
		const effort = explicit ? "low" : "high";
		const ready = selection(start.requestId, { model: "one", effort });
		const providerNotice = { ...notice, workLevel: { kind: "hard", levelRevision: 3, effort, reason: explicit ? "override" : "fixed" } };
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice } }).mockResolvedValueOnce(ready);
		await expect(startNewAgent(start)).resolves.toMatchObject({ providerNotice: { provider: "claude", notice: providerNotice } });
		const [prepare, apply] = fixture.request.mock.calls.map(([, body]) => body);
		expect(prepare).toMatchObject({ providerId: "auto", workLevel, prepareOnly: true });
		expect(prepare.effort).toBe(explicit ? "low" : undefined);
		expect(prepare.executionProfile).toBeUndefined();
		expect(apply).toMatchObject({ providerId: "claude", model: "one", executionProfile: profile, effort });
		expect(apply.workLevel).toBeUndefined();
		expect(automatic().workLevel).toBeUndefined();
	});

	it("never sends a preview from the previous host generation", async () => {
		const start = { ...automatic(), workLevel: { kind: "easy" as const, levelRevision: 2 },
			workLevelRoute: testDureBackendRouteAuthority("backend-1", "older") };
		await expect(startNewAgent(start)).rejects.toThrow();
		expect(fixture.request).not.toHaveBeenCalled();
	});

	it("lets the host resolve Auto even if Windows cannot run the placeholder provider", async () => {
		setDesktopPlatform("windows");
		const start = { ...automatic(), provider: "antigravity" as const };
		const ready = selection(start.requestId);
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockResolvedValueOnce(ready);
		await expect(startNewAgent(start)).resolves.toMatchObject({ providerNotice: { provider: "claude" } });
		expect(fixture.request.mock.calls.map(([, body]) => body.providerId)).toEqual(["auto", "claude"]);
	});

	it("repeats only Auto preparation once with its key and applies only once", async () => {
		const start = automatic();
		const ready = selection(start.requestId);
		fixture.request.mockRejectedValueOnce(checking())
			.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockResolvedValueOnce(ready);
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
		try {
			const result = startNewAgent(start);
			await vi.advanceTimersByTimeAsync(2999);
			expect(fixture.request).toHaveBeenCalledOnce();
			await vi.advanceTimersByTimeAsync(1);
			await expect(result).resolves.toMatchObject({ providerNotice: { provider: "claude" } });
			const calls = fixture.request.mock.calls.map(([, body]) => body);
			expect(calls).toHaveLength(3);
			expect(calls[0]).toEqual(calls[1]);
			expect(calls[1]).toMatchObject({ idempotencyKey: start.requestId, prepareOnly: true });
			expect(calls[2].prepareOnly).toBeUndefined();
		} finally { vi.useRealTimers(); }
	});
	it.each([false, true])("unlocks the original draft on unfinished checks, cancelled %s", async (cancel) => {
		const start = automatic();
		const controller = new AbortController();
		fixture.request.mockRejectedValue(checking());
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
		try {
			const result = startNewAgent(start, { signal: controller.signal, checking: vi.fn() }).catch((error) => error);
			await vi.advanceTimersByTimeAsync(100);
			if (cancel) controller.abort();
			await vi.advanceTimersByTimeAsync(6100);
			const error = await result;
			expect(error).toBeInstanceOf(NewAgentNotStarted);
			expect(error.draft.body).toBe(start.body);
			expect(fixture.request).toHaveBeenCalledTimes(cancel ? 1 : 2);
			expect(readNewAgentAttempt()).toBeFalsy();
		} finally { vi.useRealTimers(); }
	});
	it("prepares on the target and applies exactly its answer with a single provider receipt", async () => {
		const start = { ...automatic(), folderPath: "/work/cedar" };
		fixture.lasting.mockResolvedValue({ kind: "cloud", setFor: "owner/cedar" });
		const ready = selection(start.requestId);
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockResolvedValueOnce(ready);
		const result = await startNewAgent(start);
		expect(fixture.credential).not.toHaveBeenCalled();
		expect(fixture.request).toHaveBeenCalledTimes(2);
		const [preview, apply] = fixture.request.mock.calls.map((call) => call[1]);
		expect(preview).toMatchObject({ providerId: "auto", prepareOnly: true, permissionOverride: "require_approvals" });
		expect(preview.executionProfile).toBeUndefined();
		expect(preview.accountChoice).toBeUndefined();
		expect(apply).toMatchObject({ providerId: "claude", executionProfile: profile, idempotencyKey: start.requestId,
			permissionOverride: "require_approvals" });
		expect(result.accountNotice).toBeUndefined();
		expect(result.providerNotice).toEqual({ provider: "claude", notice });
		expect(fixture.lasting).not.toHaveBeenCalled();
		expect(result.cloudOffer).toBeUndefined();
	});
	it.each(["native_cli", "structured_protocol"])("enforces a terminal preference on a %s plan", async (interactionProfile) => {
		const start = { ...automatic(), interactionPreference: "native_cli" as const };
		const selected = selection(start.requestId, { interactionPreference: "native_cli" });
		const ready = response({ plan: { ...selected.result.receipt.plan, launch: { interactionProfile } } });
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } });
		if (interactionProfile === "native_cli") {
			fixture.request.mockResolvedValueOnce(ready);
			await expect(startNewAgent(start)).resolves.toMatchObject({ providerNotice: { provider: "claude" } });
			expect(fixture.request).toHaveBeenCalledTimes(2);
		} else {
			await expect(startNewAgent(start)).rejects.toThrow();
			expect(fixture.request).toHaveBeenCalledOnce();
		}
		for (const [, body] of fixture.request.mock.calls)
			expect(body.interactionPreference).toBe("native_cli");
	});
	it.each([{ permissionMode: "skip_permissions" }, { model: "unexpected" }, { interactionPreference: "native_cli" },
		{ executionProfile: { kind: "credential_reference", reference_id: "unbound" } }])(
		"never applies an invalid selection %j", async (change) => {
			const start = automatic();
			const ready = selection(start.requestId, change);
			fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } });
			await expect(startNewAgent(start)).rejects.toThrow();
			expect(fixture.request).toHaveBeenCalledTimes(1);
		});
	it.each([false, true])("releases a lost preparation on a confirmed missing receipt (reload %s)", async (reload) => {
		const start = automatic();
		fixture.request.mockRejectedValueOnce(new Error("backend_request_deadline_exceeded"));
		await expect(startNewAgent(start)).rejects.toThrow();
		const restored = readNewAgentAttempt()!.request;
		expect(fixture.request.mock.calls[0][1]).toMatchObject({ providerId: "auto", prepareOnly: true });
		await expect(startNewAgent(reload ? { ...restored, checkOnly: true } : start))
			.rejects.toMatchObject({ draft: { body: start.body } });
		expect(readNewAgentAttempt()).toBeNull();
		expect(fixture.request).toHaveBeenCalledOnce();
		const next = automatic();
		const ready = selection(next.requestId);
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockResolvedValueOnce(ready);
		await expect(startNewAgent(next)).resolves.toMatchObject({ providerNotice: { provider: "claude" } });
		expect(fixture.request).toHaveBeenCalledTimes(3);
	});

	it("allows an explicit retry of a lost apply only after a clear missing receipt on the pinned route", async () => {
		const start = automatic();
		const ready = selection(start.requestId);
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(start)).rejects.toThrow();
		fixture.status.mockRejectedValueOnce(new Error("unavailable"))
			.mockResolvedValueOnce({ ...ready, result: { schemaVersion: 1 } })
			.mockResolvedValueOnce({ ...ready, result: { schemaVersion: 1, receipt: {} } })
			.mockResolvedValueOnce({ ...ready, routeAuthority: testDureBackendRouteAuthority("backend-1", "other"),
				result: { schemaVersion: 1, receipt: null } });
		for (let n = 0; n < 4; n++) await expect(startNewAgent(start)).rejects.toThrow();
		expect(fixture.request).toHaveBeenCalledTimes(2);
		fixture.request.mockResolvedValueOnce(ready);
		await expect(startNewAgent(start)).resolves.toMatchObject({ providerNotice: { provider: "claude" } });
		expect(fixture.request).toHaveBeenCalledTimes(3);
		expect(fixture.request.mock.calls[2]).toEqual(fixture.request.mock.calls[1]);
	});

	it("releases the draft if a restored preparation is definitively refused", async () => {
		const start = automatic();
		const ready = selection(start.requestId);
		fixture.request.mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(start)).rejects.toThrow();
		fixture.status.mockResolvedValueOnce(response({
			plan: ready.result.receipt.plan, state: "applying", recovery: { kind: "continue" },
		}));
		fixture.request.mockRejectedValueOnce(new DureBackendRequestError(
			"agent_spawn_no_provider_room", "No room", { kind: "operation", disposition: "terminal" },
		));
		await expect(startNewAgent(start)).rejects.toMatchObject({ draft: { body: start.body } });
		expect(readNewAgentAttempt()).toBeNull();
		expect(fixture.request.mock.calls.map(([, body]) => body.prepareOnly)).toEqual([true, true]);
	});

	it.each(["same", "moved", "route changed again"])(
		"restores a draft after a lost preparation and a restart on the same target (%s)", async (scenario) => {
			const start = { ...automatic(), files: [
				{ fileName: "note.txt", dataB64: "YQ==", bytes: 1, mediaType: "text/plain" },
			] };
			fixture.request.mockRejectedValueOnce(new Error("lost"));
			await expect(startNewAgent(start)).rejects.toThrow();
			const saved = readNewAgentAttempt()!.request;
			expect(saved.files[0].dataB64).toBeUndefined();
			const successor = testDureBackendRouteAuthority(scenario === "moved" ? "other" : "backend-1", "generation-2");
			fixture.route.mockResolvedValue(successor);
			fixture.status.mockRejectedValueOnce(new DureBackendRequestError(
				"backend_route_changed", "Restarted", { kind: "authority_changed" },
			));
			if (scenario !== "moved") fixture.status.mockResolvedValueOnce({
				backend: successor.backend, routeAuthority: successor, result: { schemaVersion: 1, receipt: null },
			});
			const verify = vi.spyOn(backend, "assertDureBackendRouteAuthority");
			if (scenario === "route changed again") verify.mockRejectedValueOnce(new Error("changed"));
			else verify.mockResolvedValueOnce(successor);
			fixture.read.mockResolvedValue({ kind: "binary", size: 1, content: "YQ==" });
			try {
				const restored = startNewAgent({ ...saved, checkOnly: true });
				if (scenario === "same") {
					await expect(restored).rejects.toMatchObject({ draft: { files: start.files, body: start.body } });
					expect(verify).toHaveBeenCalledWith(successor);
					expect(fixture.read).toHaveBeenCalledWith("/saved/note.txt");
					expect(readNewAgentAttempt()).toBeNull();
				} else {
					await expect(restored).rejects.toThrow();
					expect(fixture.read).not.toHaveBeenCalled();
					expect(readNewAgentAttempt()?.prepared.route).toEqual(route);
				}
				expect(fixture.request).toHaveBeenCalledOnce();
			} finally { verify.mockRestore(); }
		},
	);

	it("never lets a cloud account action replace a pending Auto preparation", async () => {
		const start = automatic();
		fixture.request.mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(start)).rejects.toThrow();
		const saved = readNewAgentAttempt()!;
		for (const autoProvider of [true, false]) {
			await expect(startNewAgent({ ...saved.request, autoProvider, startOn: "other" })).rejects.toThrow();
		}
		expect(fixture.status).not.toHaveBeenCalled();
		expect(fixture.request).toHaveBeenCalledOnce();
		expect(readNewAgentAttempt()).toEqual(saved);
	});

	it("recovers a lost preparation recorded before restart without sending on reload", async () => {
		const start = automatic();
		const ready = selection(start.requestId);
		fixture.request.mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(start)).rejects.toThrow();
		const saved = readNewAgentAttempt()!.request;
		const successor = testDureBackendRouteAuthority("backend-1", "generation-2");
		fixture.route.mockResolvedValue(successor);
		const reply = { ...ready, backend: successor.backend, routeAuthority: successor };
		fixture.status.mockImplementation(async (_key, authority) => {
			if (authority.backend.generation === "generation-1") throw new DureBackendRequestError(
				"backend_route_changed", "Restarted", { kind: "authority_changed" },
			);
			return { ...reply, result: { schemaVersion: 1, receipt: {
				...ready.result.receipt, state: "applying", recovery: { kind: "continue" },
			} } };
		});
		await expect(startNewAgent({ ...saved, checkOnly: true })).rejects.toThrow();
		expect(fixture.request).toHaveBeenCalledOnce();
		fixture.request.mockResolvedValueOnce({ ...reply, result: { ...ready.result, providerNotice: notice } })
			.mockResolvedValueOnce(reply);
		await expect(startNewAgent(saved)).resolves.toMatchObject({ agentId: "agent-1" });
		expect(fixture.request.mock.calls.slice(1).map(([, body, target]) => [
			target.authority, body.idempotencyKey, body.providerId, body.prepareOnly,
		])).toEqual([[successor, start.requestId, "auto", true], [successor, start.requestId, "claude", undefined]]);
		expect(fixture.open).toHaveBeenCalledOnce();
	});

	for (const how of ["Auto", "manualLogin"]) {
		it.each(["missing", "unfinished", "other backend", "other target", "two restarts", "empty generation", "wrong mode", "uncertain"])(
			`checks a saved %s receipt after restart, applying only on explicit retry (${how})`, async (scenario) => {
				const start = how === "Auto" ? automatic() : request({
					provider: "claude", accountId: profile.reference_id, accountChoice: "fixed", permission: "require_approvals",
					manualLogin: { ...profile, kind: "credential_reference" },
				});
				const ready = selection(start.requestId);
				fixture.credential.mockResolvedValue(profile);
				fixture.request.mockResolvedValueOnce(how === "Auto"
					? { ...ready, result: { ...ready.result, providerNotice: notice } } : ready)
					.mockRejectedValueOnce(new Error("lost"));
				await expect(startNewAgent(start)).rejects.toThrow();
				const stored = readNewAgentAttempt()!;
				expect(stored.prepared.body.providerId).toBe("claude");
				const successor = testDureBackendRouteAuthority(
					scenario === "other backend" ? "other" : "backend-1", scenario === "two restarts" ? "generation-3" : "generation-2",
					scenario === "other target" ? "other" : undefined,
				);
				fixture.route.mockResolvedValue(successor);
				const plan = ready.result.receipt.plan;
				const recorded = scenario === "two restarts" || scenario === "empty generation"
					? { ...plan, authority: { ...plan.authority, backendGeneration: scenario === "two restarts" ? "generation-2" : "" } }
					: scenario === "wrong mode" ? { ...plan, request: { ...plan.request, permissionMode: "skip_permissions" } } : plan;
				const fromSuccessor = (call: ReturnType<typeof response>) =>
					({ ...call, backend: successor.backend, routeAuthority: successor });
				const status = scenario === "missing" ? {
					backend: successor.backend, routeAuthority: successor, result: { schemaVersion: 1, receipt: null },
				} : fromSuccessor(response({
					plan: recorded,
					...(scenario === "uncertain" ? { state: "prompt_delivery_uncertain",
						recovery: { kind: "do_not_replay_prompt", error_code: "agent_spawn_prompt_unanswered" } } : {
						state: "retry_required", recovery: { kind: "retry_required",
							stage: "runtime_create", failed_attempt: 1, error_code: "provider_busy" },
					}),
				}));
				fixture.status.mockImplementation(async (_key, authority) => {
					if (authority.backend.generation === "generation-1") throw new DureBackendRequestError(
						"backend_route_changed", "Restarted", { kind: "authority_changed" },
					);
					return status;
				});
				const read = startNewAgent({ ...stored.request, checkOnly: true });
				if (scenario === "uncertain") {
					// The note already belongs to its conversation. Open it, never resend it.
					await expect(read).resolves.toMatchObject({ agentId: "agent-1" });
					expect(fixture.request).toHaveBeenCalledTimes(2);
					expect(fixture.open).toHaveBeenCalledOnce();
					return;
				}
				await expect(read).rejects.toThrow();
				expect(fixture.request).toHaveBeenCalledTimes(2);
				fixture.request.mockResolvedValue(fromSuccessor(response({
					plan: scenario === "missing" ? { ...plan, authority: {
						...plan.authority, backendGeneration: successor.backend.generation,
					} } : recorded,
				})));
				const retry = startNewAgent(stored.request);
				if (scenario !== "missing" && scenario !== "unfinished" && scenario !== "two restarts") {
					await expect(retry).rejects.toThrow();
					expect(fixture.request).toHaveBeenCalledTimes(2);
					expect(readNewAgentAttempt()!.prepared.route).toEqual(route);
					return;
				}
				await expect(retry).resolves.toMatchObject({ agentId: "agent-1" });
				expect(fixture.request.mock.calls.slice(2)).toEqual([
					["agent_spawn.start", stored.prepared.body, { kind: "exact", authority: successor }],
				]);
				expect(fixture.open).toHaveBeenCalledOnce();
				expect(readNewAgentAttempt()).toBeNull();
			},
		);
	}

	it("keeps the resolved account on a lost reply without preparing or applying again", async () => {
		const start = automatic();
		const ready = selection(start.requestId);
		fixture.request.mockResolvedValueOnce({ ...ready, result: { ...ready.result, providerNotice: notice } })
			.mockRejectedValueOnce(new Error("lost"));
		await expect(startNewAgent(start)).rejects.toThrow();
		expect(readNewAgentAttempt()?.prepared.body.executionProfile).toEqual(profile);
		await expect(startNewAgent({ ...start, checkOnly: true })).rejects.toThrow();
		expect(fixture.request).toHaveBeenCalledTimes(2);
		fixture.status.mockResolvedValueOnce(ready);
		expect((await startNewAgent({ ...start, checkOnly: true })).providerNotice).toEqual({ provider: "claude", notice });
		expect(fixture.request).toHaveBeenCalledTimes(2);
	});
});
