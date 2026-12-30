import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	backendRuntime: true,
	accountsToShare: vi.fn(),
	switchRuntime: vi.fn(),
	switchManaged: vi.fn(),
	atRest: vi.fn(),
}));

vi.mock("@/lib/agents/providers", () => ({
	supportsBackendRuntime: () => mocks.backendRuntime,
}));
vi.mock("@/lib/agents/accountConversationSharing", async (original) => ({
	...(await original<
		typeof import("@/lib/agents/accountConversationSharing")
	>()),
	readAccountsToShare: mocks.accountsToShare,
}));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	switchAgentRuntimeCredential: mocks.switchRuntime,
	transitionAgentRuntimeAtRest: mocks.atRest,
}));
vi.mock("@/lib/sessions/credentials/deferredCredentialSwitchRuntime", () => ({
	requestManagedCredentialSwitch: mocks.switchManaged,
}));

import {
	accountSwitchFailureSentence,
	missingLoginFailure,
	targetSignedOutFailure,
} from "@/lib/agents/accountSwitchFailure";
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { t } from "@/lib/i18n";
import {
	DureAgentRuntimeChangeRefusal,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { getManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const agent = agentFixture({
	id: "agent-1",
	provider: "codex",
	runtimeBinding: managedBindingFixture(),
});
/** The one request a pick sends: the account, over whatever waits. */
const picked = (targetCredentialId: string | null = "account-2") => ({
	agentId: agent.id,
	edit: { account: { id: targetCredentialId } },
});
const applied = {
	kind: "applied",
	result: { providerConversationRef: "conversation-next" },
};
const waits = {
	kind: "waits",
	atRest: {
		changeId: "change-1",
		askedRevision: 7,
		choice: { account: { id: "account-2" } },
		askedAtMs: 1,
		deadlineMs: 2,
	},
};

beforeEach(() => {
	mocks.backendRuntime = true;
	mocks.accountsToShare.mockReset().mockResolvedValue([]);
	mocks.switchRuntime.mockReset().mockResolvedValue({
		providerConversationRef: "conversation-next",
	});
	mocks.switchManaged.mockReset().mockResolvedValue({
		kind: "scheduled",
		conversationId: "conversation-current",
	});
	mocks.atRest.mockReset().mockResolvedValue(applied);
	useStore.setState({ agents: [agent] });
});

describe("requestAgentCredentialTransition", () => {
	it("does not hand an ambiguous pane to an app-owned switch", async () => {
		mocks.backendRuntime = false;
		useStore.setState({ agents: [
			{ ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "other" }) },
			agent,
		] });
		await expect(agentCredentialPort(agent.id, "local").switch(null)).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(mocks.switchManaged).not.toHaveBeenCalled();
	});

	it.each([false, true])(
		"publishes progress before preparation and clears it on failure=%s",
		async (fails) => {
			mocks.atRest.mockImplementationOnce(async () => {
				expect(getManagedCredentialSwitchTransition(agent.id)).toBe(true);
				if (fails) throw new Error("preparation failed");
				return applied;
			});
			const request = requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			});
			if (fails) await expect(request).rejects.toThrow("preparation failed");
			else await expect(request).resolves.toMatchObject({ kind: "completed" });
			expect(getManagedCredentialSwitchTransition(agent.id)).toBe(false);
		},
	);

	it("asks the agent's backend, which applies the switch at once when the agent rests", async () => {
		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}),
		).resolves.toEqual({
			kind: "completed",
			conversationId: "conversation-next",
			runtime: { providerConversationRef: "conversation-next" },
		});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(picked());
		expect(mocks.switchRuntime).not.toHaveBeenCalled();
		expect(mocks.switchManaged).not.toHaveBeenCalled();
	});

	it("lets the revisioned action recover a route-less structured Agent", async () => {
		useStore.setState({
			agents: [agentFixture({ id: agent.id, provider: "codex" })],
		});

		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}),
		).resolves.toEqual({
			kind: "completed",
			conversationId: "conversation-next",
			runtime: { providerConversationRef: "conversation-next" },
		});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(picked());
	});

	it.each(["claude", "codex"] as const)(
		"uses the owning native SSH runtime for route-less %s",
		async (provider) => {
			useStore.setState({
				agents: [
					agentFixture({
						id: agent.id,
						provider,
						runtimeBinding: {
							...managedBindingFixture(),
							source: "ssh",
							hostId: "host-1",
							commandBridgeNonce: "bridge-1",
							createIdempotencyKey: "create-1",
						},
					}),
				],
			});
			await requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			});
			expect(mocks.switchManaged).toHaveBeenCalledWith(
				agent.id,
				"account-2",
				`agent:${agent.id}`,
			);
			expect(mocks.atRest).not.toHaveBeenCalled();
		},
	);

	it.each([
		undefined,
		{
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "remote-1",
			interactionSessionId: "interaction-1",
		},
	] as const)(
		"keeps routed SSH %s on the backend action",
		async (interactionProfile) => {
			useStore.setState({
				agents: [
					agentFixture({
						id: agent.id,
						provider: "claude",
						interactionProfile,
						runtimeBinding: {
							...managedBindingFixture(),
							source: "ssh",
							hostId: "host-1",
							commandBridgeNonce: "bridge-1",
							createIdempotencyKey: "create-1",
							backendProfileId: "remote-1",
						},
					}),
				],
			});
			await requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			});
			expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(picked());
			expect(mocks.switchManaged).not.toHaveBeenCalled();
		},
	);

	it("waits at a working agent's backend, and interrupts nothing", async () => {
		mocks.atRest.mockResolvedValueOnce(waits);

		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}),
		).resolves.toEqual({ kind: "scheduled", conversationId: null });
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(picked());
		expect(mocks.switchRuntime).not.toHaveBeenCalled();
		expect(mocks.switchManaged).not.toHaveBeenCalled();
	});

	it.each([
		[{ stopAtRevision: 7 }, { sourceStopPolicy: "discard", expectedSourceRevision: 7 }],
		[{ targetProviderId: "claude" as const }, { targetProviderId: "claude" }],
		[{ keepCurrentLogin: true as const }, { keepCurrentLogin: true }],
	])("sends %o at once: it is the request it was, and never waits", async (choice, sent) => {
		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
				...choice,
			}),
		).resolves.toMatchObject({ kind: "completed" });
		expect(mocks.switchRuntime).toHaveBeenCalledExactlyOnceWith(
			agent.id,
			"account-2",
			expect.objectContaining(sent),
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("keeps a started Antigravity conversation on its account where no backend runs", async () => {
		const overSsh = agentFixture({
			id: agent.id,
			provider: "antigravity",
			conversationId: "conversation-1",
			runtimeBinding: {
				...managedBindingFixture(),
				source: "ssh",
				hostId: "host-1",
				commandBridgeNonce: "bridge-1",
				createIdempotencyKey: "create-1",
			},
		});
		useStore.setState({ agents: [overSsh], sessionAgentRuntimeState: {} });
		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}),
		).rejects.toThrow(
			t("agents.account.conversationStaysOnAccount", { label: "Antigravity" }),
		);
		expect(mocks.switchManaged).not.toHaveBeenCalled();
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("keeps the reviewed managed replacement adapter for other providers", async () => {
		mocks.backendRuntime = false;

		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: null,
				sourcePanelId: `agent:${agent.id}`,
			}),
		).resolves.toEqual({
			kind: "scheduled",
			conversationId: "conversation-current",
		});
		expect(mocks.switchManaged).toHaveBeenCalledWith(
			agent.id,
			null,
			`agent:${agent.id}`,
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("asks the backend whatever this app's own record still shows waiting", async () => {
		useStore.setState({
			agents: [
				{
					...agent,
					pendingCredentialSwitch: {
						targetCredentialId: "account-pending",
					} as NonNullable<typeof agent.pendingCredentialSwitch>,
				},
			],
		});

		await expect(
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}),
		).resolves.toEqual({
			kind: "completed",
			conversationId: "conversation-next",
			runtime: { providerConversationRef: "conversation-next" },
		});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith(picked());
		expect(mocks.switchManaged).not.toHaveBeenCalled();
	});
});

describe("accounts that would start to share (#2046)", () => {
	const request = (shareConversations?: true) =>
		requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
			shareConversations,
		});
	beforeEach(() => {
		mocks.accountsToShare.mockResolvedValue([
			{ accountId: "account-2", keptFolder: "~/kept", staysBehind: 0 },
		]);
	});

	it("asks for the agreement before anything is stopped or kept to wait", async () => {
		await expect(request()).rejects.toThrow(
			"account_switch_shares_conversations",
		);
		expect(mocks.switchRuntime).not.toHaveBeenCalled();
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("carries the agreement to the backend, which holds it for a switch that waits", async () => {
		await request(true);
		mocks.atRest.mockResolvedValueOnce(waits);
		await expect(request(true)).resolves.toMatchObject({ kind: "scheduled" });
		expect(mocks.atRest.mock.calls.map(([sent]) => sent)).toEqual([
			{ ...picked(), shareConversations: true },
			{ ...picked(), shareConversations: true },
		]);
	});
});

describe("a working agent whose backend keeps no change for its rest", () => {
	it.each([undefined, 7])(
		"is refused as busy and never stopped for source revision %s",
		async (revision) => {
			const refusal = new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_busy",
					"busy",
					{} as never,
				),
				revision,
			);
			mocks.atRest.mockRejectedValueOnce(refusal);
			await expect(
				requestAgentCredentialTransition({
					agentId: agent.id,
					targetCredentialId: "account-2",
					sourcePanelId: `agent:${agent.id}`,
				}),
			).rejects.toBe(refusal);
			expect(mocks.atRest).toHaveBeenCalledTimes(1);
			expect(mocks.switchRuntime).not.toHaveBeenCalled();
			expect(mocks.switchManaged).not.toHaveBeenCalled();
		},
	);

	it("says why a session Dure is still bringing back is unchanged (#2662)", async () => {
		const kept = (reasonCode: string) =>
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_retained",
					"kept",
					{ kind: "operation", disposition: "terminal" },
					{ reasonCode },
				),
				7,
			);
		const request = () =>
			requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			});

		mocks.atRest.mockRejectedValueOnce(
			kept("managed_provider_recovery_pending"),
		);
		const recovering = await request().catch((error: unknown) => error);
		// It names the account to choose again once the session runs, and
		// never says to try again now.
		expect(accountSwitchFailureSentence(recovering)).toBe(
			t("agents.accountSwitch.recovering", { account: "account-2" }),
		);
		expect(String(recovering)).toMatch(/account_switch_session_recovering: /);
		expect(mocks.switchManaged).not.toHaveBeenCalled();
	});

	it("says which of the agent's own logins kept it, and waits for nothing (#2662)", async () => {
		mocks.atRest.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_retained",
					"kept",
					{ kind: "operation", disposition: "terminal" },
					{ reasonCode: "codex_app_server_credential_unavailable" },
				),
				7,
			),
		);
		const failure = await requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
		}).catch((error: unknown) => error);
		// Codex's own login fails with the code a switch's check of the new
		// login names; a backend that says no more means the agent's own.
		expect(accountSwitchFailureSentence(failure)).toBe(
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
		);
		expect(missingLoginFailure(failure)).toBeUndefined();
		expect(targetSignedOutFailure(failure, "account-2")).toBeUndefined();
	});

	it.each([
		[
			"codex_app_server_credential_unavailable",
			"agents.accountSwitch.targetSignedOut",
			/account_switch_target_signed_out: /,
		],
		[
			"codex_app_server_credential_stale",
			"agents.accountSwitch.targetOtherFolder",
			/account_switch_target_other_folder: /,
		],
	] as const)(
		"names the account it switches to when the backend says Codex's check of that login (%s) kept it, and waits for nothing (#2662)",
		async (reasonCode, key, code) => {
			mocks.atRest.mockRejectedValueOnce(
				new DureAgentRuntimeSourceActiveError(
					new DureBackendRequestError(
						"agent_runtime_source_retained",
						"kept",
						{ kind: "operation", disposition: "terminal" },
						{ reasonCode, reasonLogin: "target" },
					),
					7,
				),
			);
			const failure = await requestAgentCredentialTransition({
				agentId: agent.id,
				targetCredentialId: "account-2",
				sourcePanelId: `agent:${agent.id}`,
			}).catch((error: unknown) => error);
			// The sentence says nothing changed before what to do.
			expect(accountSwitchFailureSentence(failure)).toBe(
				t(key, { account: "account-2" }),
			);
			expect(String(failure)).toMatch(code);
			expect(missingLoginFailure(failure)).toBeUndefined();
			// The switcher ends a signed-out login's sentence at its cause, beside
			// signing in to that account again.
			expect(targetSignedOutFailure(failure, "account-2")).toBe(
				reasonCode === "codex_app_server_credential_unavailable"
					? `account_switch_target_signed_out: ${t(
							"agents.accountSwitch.targetSignedOutCause",
							{ account: "account-2" },
						)}`
					: undefined,
			);
		},
	);

	it("words a login whose folder is missing for the shared surfaces, and for the switcher beside the accounts (#2662)", async () => {
		mocks.atRest.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_retained",
					"kept",
					{ kind: "operation", disposition: "terminal" },
					{ reasonCode: "managed_provider_credential_unavailable" },
				),
				7,
			),
		);
		const failure = await requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
		}).catch((error: unknown) => error);
		// The phone, a toast and the move dialog keep the sentence with its
		// step, as they offer no action beside it.
		expect(accountSwitchFailureSentence(failure)).toBe(
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.runtime.keptLogin.unavailable"),
			}),
		);
		const shown = missingLoginFailure(failure);
		expect(accountSwitchFailureSentence(shown)).toBe(
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.accountSwitch.loginMissing"),
			}),
		);
		expect(shown).not.toContain(t("agents.runtime.keptLogin.unavailable"));
		expect(missingLoginFailure(shown)).toBe(shown);
	});

	it("says that another session has the conversation open when that kept the session, and waits for nothing (#2880)", async () => {
		mocks.atRest.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_retained",
					"kept",
					{ kind: "operation", disposition: "terminal" },
					{ reasonCode: "hmux_managed_conversation_writer_conflict" },
				),
				7,
			),
		);
		const failure = await requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
		}).catch((error: unknown) => error);
		expect(accountSwitchFailureSentence(failure)).toBe(
			t("agents.runtime.sourceKeptWriter"),
		);
		// The sentence travels as text, as a waiting switch and the phone keep it.
		expect(
			accountSwitchFailureSentence(String((failure as Error).message)),
		).toBe(accountSwitchFailureSentence(failure));
	});

	it("says what helps when the agent has reported nothing since it started", async () => {
		mocks.atRest.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_busy",
					"The current session is not idle (agent_state_unavailable).",
					{ kind: "operation", disposition: "retry_same" },
					{ reasonCode: "agent_state_unavailable" },
				),
				7,
			),
		);
		const failure = await requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
		}).catch((error: unknown) => error);
		expect(accountSwitchFailureSentence(failure)).toBe(
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.accountSwitch.stateUnknown"),
			}),
		);
	});
});

describe("a switch whose new account's login the backend refused (#2662)", () => {
	const refusal = (code: string, message = code) =>
		new DureBackendRequestError(code, message, {
			kind: "operation",
			disposition: "retry_same",
		});
	const toAccount2 = () =>
		requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: "account-2",
			sourcePanelId: `agent:${agent.id}`,
		}).catch((error: unknown) => error);

	// A login added again is read anew and sent once more before this.
	it.each([
		"provider_credential_profile_unavailable",
		"provider_credential_profile_stale_generation",
	])(
		"says %s changed nothing, once the runtime read as it was",
		async (code) => {
			mocks.atRest.mockRejectedValueOnce(
				new DureAgentRuntimeChangeRefusal(refusal(code)),
			);
			const failure = await toAccount2();
			const said = t("agents.accountSwitch.unchanged", {
				reason: t("agents.chat.runtimeRepair.signInCause"),
			});
			expect(accountSwitchFailureSentence(failure)).toBe(said);
			// As text too, so a waiting switch and the phone say the same.
			expect(accountSwitchFailureSentence(String(failure))).toBe(said);
		},
	);

	it.each([
		// Under way, or not read: it may still finish.
		[
			"while it may still finish",
			refusal("provider_credential_profile_unavailable"),
		],
		[
			"for a login added again while it may still finish",
			refusal("provider_credential_profile_stale_generation"),
		],
		// The check it names has its own words or the new-account dialog.
		[
			"naming a check of its own",
			new DureAgentRuntimeChangeRefusal(
				refusal(
					"provider_credential_profile_unavailable",
					"credential_file_untrusted: the login file is a link",
				),
			),
		],
	])("keeps a refusal %s as it is", async (_, answer) => {
		mocks.atRest.mockRejectedValueOnce(answer);
		await expect(toAccount2()).resolves.toBe(answer);
	});
});
