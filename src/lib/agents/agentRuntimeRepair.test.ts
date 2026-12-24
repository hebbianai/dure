import { describe, expect, it } from "vitest";
import {
	agentRuntimeRepair,
	agentRuntimeRepairChange,
	agentRuntimeRepairSteps,
	presentAgentRuntimeRepair,
	resumeFailureCheck,
	sameAgentRuntimeRepair,
} from "@/lib/agents/agentRuntimeRepair";
import type {
	DureAgentRuntimeInspectResultV1,
	DureAgentRuntimeTransitionIntentV1,
} from "@/lib/ipc/dureAgentRuntime";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const routeAuthority = testDureBackendRouteAuthority("local", "backend-1");
const change = {
	agentId: "agent-1",
	operationId: "switch-1",
	journalRevision: 3,
	targetInteractionProfile: "structured_protocol",
	targetExecutionProfile: {
		kind: "credential_reference",
		reference_id: "account-b",
		credential_generation: "generation-1",
	},
	backend: routeAuthority.backend,
	backendProfileId: routeAuthority.profileId,
	routeAuthority,
} as const;
const parked = {
	...change,
	state: "repair_required",
	failureKind: "credential_unavailable",
	providerCode: "codex_app_server_credential_unavailable",
} as const;
const repair = {
	operationId: "switch-1",
	failureKind: "credential_unavailable" as const,
	providerCode: "codex_app_server_credential_unavailable",
	routeAuthority,
};
const launch = {
	model: "gpt-5.5",
	effort: "high",
	permissionMode: "default",
} as const;
/** The backend's intent: a source on account-a, the target `change`'s. */
function intent(
	patch: Partial<DureAgentRuntimeTransitionIntentV1> = {},
): DureAgentRuntimeTransitionIntentV1 {
	return {
		...parked,
		sourceSelectionRevision: 4,
		sourceInteractionProfile: "structured_protocol",
		sourceExecutionProfile: {
			kind: "credential_reference",
			reference_id: "account-a",
			credential_generation: "generation-0",
		},
		sourceLaunchSelection: launch,
		targetLaunchSelection: launch,
		...patch,
	} as DureAgentRuntimeTransitionIntentV1;
}

describe("a runtime change parked for repair", () => {
	it("reads the change an inspection shows parked", () => {
		expect(agentRuntimeRepair(parked)).toEqual(repair);
	});

	it("reads nothing parked from a change in progress or a settled runtime", () => {
		const inProgress: DureAgentRuntimeInspectResultV1 = {
			...change,
			state: "transitioning",
			stage: "source_stopped",
		};
		const unmanaged: DureAgentRuntimeInspectResultV1 = {
			state: "unmanaged",
			agentId: "agent-1",
			backend: routeAuthority.backend,
			backendProfileId: routeAuthority.profileId,
			routeAuthority,
		};
		expect(agentRuntimeRepair(inProgress)).toBeUndefined();
		expect(agentRuntimeRepair(unmanaged)).toBeUndefined();
	});

	it("names the change by what its intent changes first", () => {
		expect(agentRuntimeRepairChange(intent())).toBe("account");
		expect(
			agentRuntimeRepairChange(
				intent({ targetInteractionProfile: "native_cli" }),
			),
		).toBe("view");
		const sameAccount = {
			targetExecutionProfile: {
				kind: "credential_reference",
				reference_id: "account-a",
				credential_generation: "generation-2",
			},
		} as const;
		expect(
			agentRuntimeRepairChange(
				intent({
					...sameAccount,
					targetLaunchSelection: { ...launch, model: "gpt-5.6" },
				}),
			),
		).toBe("settings");
		// A new sign-in to the same account restarts it as it was.
		expect(agentRuntimeRepairChange(intent(sameAccount))).toBe("restart");
		expect(
			agentRuntimeRepairChange(
				intent({
					workspaceMovePlan: {} as never,
					targetInteractionProfile: "native_cli",
				}),
			),
		).toBe("folder");
	});

	it("offers Resume unless the account it already ran on cannot sign in", () => {
		const surface = {
			signedIn: false,
			canSignIn: true,
			canChooseAccount: true,
		};
		// The new account failed: Resume goes back to the one that worked.
		expect(
			agentRuntimeRepairSteps({ ...repair, change: "account" }, surface),
		).toEqual(["resume"]);
		// Not named yet, or a failure that may clear: Resume.
		expect(agentRuntimeRepairSteps(repair, surface)).toEqual(["resume"]);
		expect(
			agentRuntimeRepairSteps(
				{ failureKind: "launch_failed", change: "restart" },
				surface,
			),
		).toEqual(["resume"]);
		// Its own account's sign-in failed: Resume would fail the same way.
		const lasting = { ...repair, change: "restart" } as const;
		expect(agentRuntimeRepairSteps(lasting, surface)).toEqual([
			"sign_in",
			"choose_account",
		]);
		expect(
			agentRuntimeRepairSteps(lasting, { ...surface, signedIn: true }),
		).toEqual(["resume", "choose_account"]);
		// A surface that cannot sign in cannot see a sign-in made elsewhere,
		// as on an SSH host: Resume stays, after another account.
		expect(
			agentRuntimeRepairSteps(lasting, { ...surface, canSignIn: false }),
		).toEqual(["choose_account", "resume"]);
		expect(
			agentRuntimeRepairSteps(lasting, {
				signedIn: false,
				canSignIn: false,
				canChooseAccount: false,
			}),
		).toEqual(["resume"]);
		// A Resume that failed on preparing that account's sign-in lasts too;
		// one that failed otherwise may clear.
		expect(
			agentRuntimeRepairSteps(
				{ ...repair, change: "account" },
				{
					...surface,
					resumeFailure: {
						code: "provider_credential_profile_unavailable",
						message: "",
					},
				},
			),
		).toEqual(["sign_in", "choose_account"]);
		expect(
			agentRuntimeRepairSteps(lasting, {
				...surface,
				resumeFailure: { code: "backend_transport_failed", message: "" },
			}),
		).toEqual(["resume"]);
		// A change the backend could not name may clear.
		expect(
			agentRuntimeRepairSteps({ ...repair, change: "unknown" }, surface),
		).toEqual(["resume"]);
	});

	it("presents the cause in words and keeps every code in the details", () => {
		const shown = presentAgentRuntimeRepair(
			{ ...repair, change: "account" },
			{
				steps: ["resume"],
				resuming: false,
				resumeFailure: {
					code: "agent_runtime_repair_required",
					message: "the backend rejected the request",
				},
			},
		);
		// The Resume's cause, not the change's, once a Resume failed; its words
		// only when they are a sentence.
		expect(shown).toMatchObject({
			change: "account",
			cause: null,
			steps: ["resume"],
			resuming: false,
			resumeFailed: true,
			resumeReason: "the backend rejected the request",
		});
		expect(
			presentAgentRuntimeRepair(repair, {
				steps: [],
				resuming: false,
				resumeFailure: {
					code: "credential_reference_unavailable",
					message: "credential_reference_unavailable",
				},
			}),
		).toMatchObject({ cause: "sign_in", resumeReason: null });
		expect(shown.details).toContain("codex_app_server_credential_unavailable");
		expect(shown.details).toContain("credential_unavailable");
		expect(shown.details).toContain("switch-1");
		expect(shown.details).toContain("agent_runtime_repair_required");
		expect(
			presentAgentRuntimeRepair(
				{ ...repair, failureKind: "identity_mismatch" },
				{ steps: ["resume"], resuming: false },
			),
		).toMatchObject({ change: null, cause: null, resumeFailed: false });
		expect(
			presentAgentRuntimeRepair(
				{ ...repair, change: "unknown" },
				{
					steps: ["resume"],
					resuming: false,
					resumeFailure: { code: "x", message: "y".repeat(5_000) },
				},
			).details,
		).toHaveLength(4_096);
	});

	it("tells one parked change from another", () => {
		expect(sameAgentRuntimeRepair(repair, { ...repair })).toBe(true);
		expect(sameAgentRuntimeRepair(undefined, undefined)).toBe(true);
		expect(sameAgentRuntimeRepair(repair, undefined)).toBe(false);
		expect(
			sameAgentRuntimeRepair(repair, { ...repair, operationId: "repair-2" }),
		).toBe(false);
		expect(
			sameAgentRuntimeRepair(repair, { ...repair, change: "account" }),
		).toBe(false);
		expect(
			sameAgentRuntimeRepair(repair, {
				...repair,
				routeAuthority: testDureBackendRouteAuthority("local", "backend-2"),
			}),
		).toBe(false);
	});
});

describe("a parked change whose login failed a check of its account's folder (#2662)", () => {
	const checked = {
		...parked,
		failureCheck: "credential_overlay_wrong_type",
	} as const;
	const surface = {
		signedIn: false,
		canSignIn: true,
		canChooseAccount: true,
	};
	const restart = { ...repair, change: "restart" } as const;

	it("carries a check the app words, only for a login that can't be used", () => {
		expect(agentRuntimeRepair(checked)?.check).toBe(
			"credential_overlay_wrong_type",
		);
		expect(
			agentRuntimeRepair({
				...checked,
				failureCheck: "credential_overlay_new_check",
			}),
		).not.toHaveProperty("check");
		// A stale login is chosen again, not fixed in its folder.
		expect(
			agentRuntimeRepair({ ...checked, failureKind: "credential_stale" }),
		).not.toHaveProperty("check");
		expect(agentRuntimeRepair(parked)).not.toHaveProperty("check");
	});

	it("offers Resume first when the fix is in the folder, and a sign-in when one fixes it", () => {
		expect(
			agentRuntimeRepairSteps(
				{ ...restart, check: "credential_overlay_wrong_type" },
				surface,
			),
		).toEqual(["resume", "choose_account"]);
		expect(
			agentRuntimeRepairSteps(
				{ ...restart, check: "provider_account_login_exposed" },
				surface,
			),
		).toEqual(["sign_in", "choose_account"]);
		// A sign-in file that can't be trusted stays with its account's name,
		// so another account comes first; with none to choose, Resume stays.
		for (const check of [
			"credential_file_untrusted",
			"provider_account_login_untrusted",
		]) {
			expect(agentRuntimeRepairSteps({ ...restart, check }, surface)).toEqual([
				"choose_account",
				"resume",
			]);
			expect(
				agentRuntimeRepairSteps(
					{ ...restart, check },
					{ ...surface, canChooseAccount: false },
				),
			).toEqual(["resume"]);
		}
		// A surface that can't sign in keeps Resume after another account.
		expect(
			agentRuntimeRepairSteps(
				{ ...restart, check: "provider_account_login_exposed" },
				{ ...surface, canSignIn: false },
			),
		).toEqual(["choose_account", "resume"]);
		// A Resume refused for the same folder check keeps Resume first.
		expect(
			agentRuntimeRepairSteps(restart, {
				...surface,
				resumeFailure: {
					code: "provider_credential_profile_unavailable",
					message: "",
					check: "credential_overlay_unwritable",
				},
			}),
		).toEqual(["resume", "choose_account"]);
		// A Resume that failed on the sign-in with no check reads as before.
		expect(
			agentRuntimeRepairSteps(
				{ ...restart, check: "credential_overlay_wrong_type" },
				{
					...surface,
					resumeFailure: {
						code: "provider_credential_profile_unavailable",
						message: "",
					},
				},
			),
		).toEqual(["sign_in", "choose_account"]);
	});

	it("shows the check until a Resume fails, and keeps it in the details", () => {
		const account = {
			...repair,
			change: "account",
			check: "credential_overlay_unwritable",
		} as const;
		const shown = presentAgentRuntimeRepair(account, {
			steps: ["resume"],
			resuming: false,
		});
		expect(shown).toMatchObject({
			cause: "sign_in",
			check: "credential_overlay_unwritable",
		});
		expect(shown.details).toContain(
			"failure: credential_unavailable (codex_app_server_credential_unavailable) · credential_overlay_unwritable",
		);
		expect(
			presentAgentRuntimeRepair(account, {
				steps: ["resume"],
				resuming: false,
				resumeFailure: { code: "backend_transport_failed", message: "" },
			}).check,
		).toBeNull();
		// Once a Resume failed, the check its own refusal named.
		expect(
			presentAgentRuntimeRepair(account, {
				steps: ["resume"],
				resuming: false,
				resumeFailure: {
					code: "provider_credential_profile_unavailable",
					message: "",
					check: "credential_overlay_wrong_type",
				},
			}),
		).toMatchObject({
			cause: "sign_in",
			check: "credential_overlay_wrong_type",
		});
		expect(
			presentAgentRuntimeRepair(repair, { steps: [], resuming: false }).check,
		).toBeNull();
		expect(
			sameAgentRuntimeRepair(account, { ...repair, change: "account" }),
		).toBe(false);
	});

	it("reads the check a refused Resume names, only for a login that can't be used", () => {
		const details = { reasonCheck: "credential_overlay_unwritable" };
		expect(
			resumeFailureCheck("provider_credential_profile_unavailable", details),
		).toBe("credential_overlay_unwritable");
		expect(
			resumeFailureCheck("provider_credential_profile_unavailable", {
				reasonCheck: "credential_overlay_new_check",
			}),
		).toBeUndefined();
		expect(
			resumeFailureCheck("provider_credential_profile_unavailable", undefined),
		).toBeUndefined();
		expect(
			resumeFailureCheck("backend_transport_failed", details),
		).toBeUndefined();
	});
});
