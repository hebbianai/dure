// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import { t } from "@/lib/i18n";
import {
	DureAgentRuntimeChangeRefusal,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import { DureAgentRuntimeChangeInProgress } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Project } from "@/types";

const switchRuntime = vi.hoisted(() => vi.fn());
// The runtime action's own tests read the runtime after a refusal; here it
// answers as it does once that read found the agent as it was.
// A pick asks through the request that may wait for the agent's rest (#3902).
// This backend keeps no change, so the pick is the switch it always was.
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	switchAgentRuntimeCredential: switchRuntime,
	transitionAgentRuntimeAtRest: async (request: {
		agentId: string;
		backendProfileId?: string;
		shareConversations?: true;
		edit: { account: { id: string | null } };
	}) => ({
		kind: "applied",
		result: await switchRuntime(request.agentId, request.edit.account.id, {
			shareConversations: request.shareConversations,
			backendProfileId: request.backendProfileId,
		}),
	}),
}));
const get = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get }),
}));
// Whether the agent's backend keeps the current login has its own tests.
const keeps = vi.hoisted(() => vi.fn());
vi.mock("@/lib/agents/keepCurrentLogin", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/keepCurrentLogin")>()),
	backendKeepsCurrentLogin: keeps,
}));
// Signing in opens a pane, which the opener's own tests cover.
const openProviderSignIn = vi.hoisted(() => vi.fn(() => true));
vi.mock("@/lib/agents/providerSignIn", () => ({ openProviderSignIn }));
// Automatic recovery's switch in the same menu has its own tests.
vi.mock("@/components/agents/RecoveryPinMenuItem", () => ({
	RecoveryPinMenuItem: () => null,
}));

const accounts = ["home", "work"].map(
	(id): AccountProfile => ({
		id,
		provider: "codex",
		name: id === "home" ? "Home" : "Work",
		dir: `/accounts/codex-${id}`,
	}),
);
const binding = { ...managedBindingFixture(), credentialId: "home" };
const agent = agentFixture({
	id: "agent-codex",
	provider: "codex",
	projectId: "project-1",
	conversationId: "conversation-1",
	runtimeBinding: binding,
});
// The pane's switch, as the Agent's own pane runs it.
const port = {
	switch: (
		accountId: string | null,
		options?: { shareConversations?: true; keepCurrentLogin?: true },
	) =>
		requestAgentCredentialTransition({
			agentId: agent.id,
			targetCredentialId: accountId,
			sourcePanelId: `agent:${agent.id}`,
			...options,
		}),
	applyPending: vi.fn(),
	cancelPending: vi.fn(),
};

const chat = agentFixture({
	...agent,
	credentialId: "home",
	runtimeBinding: undefined,
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "chat-1",
	},
});

function Control({ work = false, signIn }: { work?: boolean; signIn?: (account: AccountProfile) => void }) {
	const { switcher, dialog, confirmation } = useAgentAccountSwitch({
		agent: work ? chat : agent,
		binding: work ? undefined : binding,
		port: { ...(work ? agentCredentialPort(chat.id, "local") : port), signIn },
		transitioning: false,
		setTransitioning: () => {},
	});
	return (
		<>
			{confirmation ?? (switcher && <AgentCredentialSwitcher {...switcher} />)}
			{dialog}
		</>
	);
}

const openMenu = () =>
	fireEvent.pointerDown(screen.getByRole("button"), {
		button: 0,
		ctrlKey: false,
		pointerType: "mouse",
	});

describe("a switch whose new account's login the backend refused (#2662)", () => {
	beforeEach(() => {
		get.mockReset().mockResolvedValue({
			ownConversations: [],
			profiles: [],
			policy: null,
		});
		switchRuntime.mockReset();
		keeps.mockReset().mockResolvedValue(false);
		useStore.setState({
			agents: [agent],
			accounts,
			projects: [
				{ id: "project-1", path: "/work/app", kind: "local" } as Project,
			],
			sessionAgentRuntimeState: {},
		});
	});
	afterEach(cleanup);

	it.each(["cancel", "confirm"])("lets the person %s a busy Chat switch", async (action) => {
		useStore.setState({ agents: [chat] });
		switchRuntime.mockRejectedValueOnce(new DureAgentRuntimeSourceActiveError(
			new DureBackendRequestError("agent_runtime_source_busy", "busy", {
				kind: "operation",
				disposition: "terminal",
			}),
			7,
		)).mockResolvedValue({ providerConversationRef: "conversation-1" });
		render(<Control work />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const prompt = await screen.findByRole("alertdialog");
		expect(prompt.textContent).toContain("Work");
		expect(switchRuntime).toHaveBeenCalledExactlyOnceWith(chat.id, "work", {
			backendProfileId: "local",
		});
		if (action === "cancel") {
			fireEvent.keyDown(prompt, { key: "Escape" });
			expect(screen.queryByRole("alertdialog")).toBeNull();
			expect(switchRuntime).toHaveBeenCalledOnce();
			return;
		}
		fireEvent.click(screen.getByRole("button", {
			name: t("agents.runtime.discardSourceAction"),
		}));
		await waitFor(() => expect(switchRuntime).toHaveBeenCalledTimes(2));
		expect(switchRuntime).toHaveBeenLastCalledWith(chat.id, "work", {
			backendProfileId: "local",
			sourceStopPolicy: "discard",
			expectedSourceRevision: 7,
		});
	});

	it("offers the accounts on the pane's own switcher when a login's folder is missing kept it (#2662)", async () => {
		switchRuntime.mockRejectedValueOnce(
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
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const shown = t("agents.accountSwitch.unchanged", {
			reason: t("agents.accountSwitch.loginMissing"),
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				`${t("agents.account.switchFailed")}: ${shown}`,
			),
		);
		openMenu();
		expect(await screen.findByText(shown)).toBeTruthy();
		fireEvent.click(
			screen.getByRole("menuitem", {
				name: t("agents.chat.recovery.manageAccounts"),
			}),
		);
		expect(await screen.findByRole("dialog")).toBeTruthy();
	});

	it("offers signing in to the account a switch found signed out, here on this computer (#2662)", async () => {
		switchRuntime.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_retained",
					"kept",
					{ kind: "operation", disposition: "terminal" },
					{
						reasonCode: "codex_app_server_credential_unavailable",
						reasonLogin: "target",
					},
				),
				7,
			),
		);
		const { rerender } = render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const shown = t("agents.accountSwitch.targetSignedOutCause", {
			account: "Work",
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				`${t("agents.account.switchFailed")}: ${shown}`,
			),
		);
		const signInTo = {
			name: t("agents.chat.recovery.signInTo", { account: "Work" }),
		};
		openMenu();
		expect(await screen.findByText(shown)).toBeTruthy();
		fireEvent.click(screen.getByRole("menuitem", signInTo));
		expect(openProviderSignIn).toHaveBeenCalledWith(
			"codex",
			"Work",
			accounts[1],
		);
		// A surface with its own place for it signs in there (#4173).
		const signIn = vi.fn();
		rerender(<Control signIn={signIn} />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", signInTo));
		expect(signIn).toHaveBeenCalledExactlyOnceWith(accounts[1]);
		expect(openProviderSignIn).toHaveBeenCalledOnce();
	});

	it("offers no stay after Stop and switch comes back under way (#3836)", async () => {
		useStore.setState({ agents: [chat] });
		const code = "provider_credential_profile_unavailable";
		switchRuntime
			.mockRejectedValueOnce(new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError("agent_runtime_source_busy", "busy", {
					kind: "operation",
					disposition: "terminal",
				}),
				7,
			))
			.mockRejectedValueOnce(new DureBackendRequestError(
				code,
				code,
				{ kind: "operation", disposition: "retry_same" },
				{ pendingCheck: "provider_account_login_exposed" },
			));
		keeps.mockResolvedValue(true);
		render(<Control work />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		await screen.findByRole("alertdialog");
		fireEvent.click(screen.getByRole("button", {
			name: t("agents.runtime.discardSourceAction"),
		}));
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(sentence),
		);
		openMenu();
		const menu = (await screen.findByRole("menu")).textContent;
		expect(menu).toContain(
			t("agents.accountSwitch.underWayOrChoose", { sentence }),
		);
		// Nothing to update either: that switch can't end by staying.
		expect(menu).not.toContain(
			t("agents.accountSwitch.underWayStayNeedsUpdate", {
				sentence,
				account: "Home",
			}),
		);
		expect(keeps).not.toHaveBeenCalled();
	});

	it("switches a Work Chat without a terminal on its own computer", async () => {
		const other = agentFixture({
			...chat,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "server",
				interactionSessionId: "chat-2",
			},
		});
		useStore.setState({ agents: [other, chat] });
		switchRuntime.mockResolvedValue({ providerConversationRef: "conversation-1" });
		render(<Control work />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		await waitFor(() => expect(switchRuntime).toHaveBeenCalledOnce());
		expect(switchRuntime).toHaveBeenCalledWith(chat.id, "work", {
			backendProfileId: "local",
		});
	});

	it("shows a switch the backend already admitted as waiting, with what it waits on (#2662)", async () => {
		const code = "provider_credential_profile_unavailable";
		switchRuntime.mockRejectedValue(
			new DureBackendRequestError(
				code,
				code,
				{ kind: "operation", disposition: "retry_same" },
				{ pendingCheck: "provider_account_login_exposed" },
			),
		);
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				sentence,
			),
		);
		expect(screen.getByRole("button").textContent).not.toContain(
			t("agents.account.switchFailed"),
		);
		openMenu();
		const work = (await screen.findAllByRole("menuitem")).find((item) =>
			item.textContent?.includes("Work"),
		);
		expect(work?.querySelector(".text-status-warn")).not.toBeNull();
		expect((await screen.findByRole("menu")).textContent).toContain(sentence);
		// This backend predates keeping the current login (#3836).
		expect((await screen.findByRole("menu")).textContent).toContain(
			t("agents.accountSwitch.underWayStayNeedsUpdate", {
				sentence,
				account: "Home",
			}),
		);
	});

	it("says a switch Dure couldn't learn of in time in its own words, never as failed (#2662)", async () => {
		const code = "backend_request_deadline_exceeded";
		switchRuntime.mockRejectedValue(
			new DureAgentRuntimeChangeInProgress(
				new DureBackendRequestError(code, code, {
					kind: "operation",
					disposition: "retry_same",
				}),
				"unconfirmed",
			),
		);
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const sentence = t("agents.accountSwitch.unconfirmed", { account: "Work" });
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				sentence,
			),
		);
		const trigger = screen.getByRole("button");
		expect(trigger.textContent).not.toContain(t("agents.account.switchFailed"));
		expect(trigger.getAttribute("data-credential-state")).toBe("unconfirmed");
		expect(trigger.textContent).not.toContain(code);
	});

	it("offers no other pick for a switch past its first stage (#2662)", async () => {
		const code = "agent_runtime_stop_failed";
		switchRuntime.mockRejectedValue(
			new DureAgentRuntimeChangeInProgress(
				new DureBackendRequestError(code, code, {
					kind: "operation",
					disposition: "retry_same",
				}),
				"under_way",
				"source_stopped",
			),
		);
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.changeUnderWay.keepsTrying"),
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				sentence,
			),
		);
		openMenu();
		const menu = await screen.findByRole("menu");
		expect(menu.textContent).toContain(sentence);
		for (const offer of [
			"agents.accountSwitch.underWayOrChoose",
			"agents.accountSwitch.underWayStayNeedsUpdate",
		])
			expect(menu.textContent).not.toContain(
				t(offer, { sentence, account: "Home" }),
			);
		for (const name of [/Work/, /Home/])
			expect(
				screen
					.getAllByRole("menuitem", { name })
					.every((item) => item.getAttribute("aria-disabled") === "true"),
			).toBe(true);
	});

	it("lets the account the agent still runs on end that switch, on a backend that keeps it (#3836)", async () => {
		const code = "provider_credential_profile_unavailable";
		switchRuntime.mockRejectedValueOnce(
			new DureBackendRequestError(
				code,
				code,
				{ kind: "operation", disposition: "retry_same" },
				{ pendingCheck: "provider_account_login_exposed" },
			),
		);
		keeps.mockResolvedValue(true);
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		await waitFor(() =>
			expect(screen.getByRole("button").getAttribute("aria-label")).toBe(
				sentence,
			),
		);
		openMenu();
		expect((await screen.findByRole("menu")).textContent).toContain(
			t("agents.accountSwitch.underWayOrStay", { sentence, account: "Home" }),
		);
		switchRuntime.mockResolvedValue({ providerConversationRef: "conversation-1" });
		const home = (await screen.findAllByRole("menuitem")).find((item) =>
			item.textContent?.includes("Home"),
		);
		if (!home) throw new Error("no Home row");
		fireEvent.click(home);
		await waitFor(() => expect(switchRuntime).toHaveBeenCalledTimes(2));
		expect(switchRuntime.mock.calls[1][1]).toBe("home");
		expect(switchRuntime.mock.calls[1][2]).toMatchObject({
			keepCurrentLogin: true,
		});
		// Read for the agent's own backend.
		expect(keeps).toHaveBeenCalledExactlyOnceWith("local");
	});

	it.each([
		"provider_credential_profile_unavailable",
		"provider_credential_profile_stale_generation",
	])("says why and that nothing changed in the menu (%s)", async (code) => {
		switchRuntime.mockRejectedValue(
			new DureAgentRuntimeChangeRefusal(
				new DureBackendRequestError(code, code, {
					kind: "operation",
					disposition: "retry_same",
				}),
			),
		);
		render(<Control />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		await waitFor(() =>
			expect(screen.getByRole("button").textContent).toContain(
				t("agents.account.switchFailed"),
			),
		);
		expect(switchRuntime).toHaveBeenCalledOnce();
		openMenu();
		const menu = await screen.findByRole("menu");
		expect(menu.textContent).toContain(
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.chat.runtimeRepair.signInCause"),
			}),
		);
		expect(menu.textContent).not.toContain(code);
	});
});
