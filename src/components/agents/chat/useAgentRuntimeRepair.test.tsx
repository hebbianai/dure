// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentRuntimeRepair } from "@/components/agents/chat/useAgentRuntimeRepair";
import type { AgentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ resume: vi.fn(), refresh: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	resumeAgentRuntimeRepair: mocks.resume,
	refreshAgentRuntimeRepair: mocks.refresh,
}));

const repair: AgentRuntimeRepair = {
	operationId: "switch-1",
	failureKind: "credential_unavailable",
	providerCode: "codex_app_server_credential_unavailable",
	routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
	change: "account",
};
const park = (patch: Partial<AgentRuntimeRepair> = {}) =>
	useStore.setState({
		agentRuntimeRepair: { "agent-1": { ...repair, ...patch } },
	});
const render = (backendProfileId = "local") =>
	renderHook(() =>
		useAgentRuntimeRepair("agent-1", {
			backendProfileId,
			canSignIn: true,
			canChooseAccount: true,
		}),
	);

beforeEach(() => {
	mocks.resume.mockReset();
	mocks.refresh.mockReset();
	park();
});
afterEach(() => useStore.setState({ agentRuntimeRepair: {}, accounts: [] }));

describe("an Agent's runtime change that did not start it", () => {
	it("shows a held wake only on its own backend when two Agents share an ID", () => {
		useStore.getState().setAgentRuntimeRepair("agent-1", {
			operationId: "wake-1",
			routeAuthority: testDureBackendRouteAuthority("backend-2", "generation-1", "remote"),
			conversationHolderSessionId: "holder-1",
		});
		expect(render("local").result.current).toBeUndefined();
		expect(render("remote").result.current?.presentation).toMatchObject({
			conversationHolderSessionId: "holder-1",
			steps: [],
		});
	});

	it("offers nothing while no change is parked, and reads the Agent's runtime when it opens", async () => {
		useStore.setState({ agentRuntimeRepair: {} });
		expect(render().result.current).toBeUndefined();
		await vi.waitFor(() =>
			expect(mocks.refresh).toHaveBeenCalledWith("agent-1"),
		);
	});

	it("resumes exactly the parked change and shows it running until it settles", async () => {
		let settle!: () => void;
		mocks.resume.mockImplementation(
			() => new Promise<void>((resolve) => (settle = resolve)),
		);
		const { result } = render();
		expect(result.current?.presentation).toMatchObject({
			change: "account",
			cause: "sign_in",
			steps: ["resume"],
			resuming: false,
			resumeFailed: false,
		});
		act(() => result.current!.resume());
		await vi.waitFor(() =>
			expect(mocks.resume).toHaveBeenCalledWith("agent-1", repair),
		);
		expect(result.current!.presentation.resuming).toBe(true);
		await act(async () => {
			settle();
			useStore.setState({ agentRuntimeRepair: {} });
		});
		expect(result.current).toBeUndefined();
	});

	it("says a Resume did not restart this change, with its code in the details", async () => {
		mocks.resume.mockRejectedValue(
			new DureBackendRequestError(
				"backend_transport_failed",
				"The backend did not answer.",
				{ kind: "transport" },
			),
		);
		const { result } = render();
		act(() => result.current!.resume());
		await vi.waitFor(() =>
			expect(result.current!.presentation).toMatchObject({
				resuming: false,
				resumeFailed: true,
			}),
		);
		expect(result.current!.presentation.details).toContain(
			"backend_transport_failed · The backend did not answer.",
		);
	});

	it("leaves a failed Resume with the change it was for", async () => {
		mocks.resume.mockImplementation(async () => {
			// The repair failed on its own account's sign-in and parked again.
			park({ operationId: "repair-2", change: "restart" });
			throw new DureBackendRequestError(
				"agent_runtime_repair_required",
				"the backend rejected the request",
				{ kind: "operation", disposition: "terminal" },
			);
		});
		const { result } = render();
		act(() => result.current!.resume());
		await vi.waitFor(() => expect(mocks.resume).toHaveBeenCalled());
		await vi.waitFor(() =>
			expect(result.current!.presentation).toMatchObject({
				change: "restart",
				resuming: false,
				resumeFailed: false,
				steps: ["sign_in", "choose_account"],
			}),
		);
	});

	it("keeps Resume first when the folder check its login failed fails a Resume too (#2662)", async () => {
		park({ change: "restart", check: "credential_overlay_unwritable" });
		mocks.resume.mockRejectedValue(
			new DureBackendRequestError(
				"provider_credential_profile_unavailable",
				"The account's sign-in can't be prepared.",
				{ kind: "operation", disposition: "terminal" },
				{ reasonCheck: "credential_overlay_unwritable" },
			),
		);
		const { result } = render();
		expect(result.current!.presentation).toMatchObject({
			check: "credential_overlay_unwritable",
			steps: ["resume", "choose_account"],
		});
		act(() => result.current!.resume());
		await vi.waitFor(() =>
			expect(result.current!.presentation).toMatchObject({
				cause: "sign_in",
				check: "credential_overlay_unwritable",
				resumeFailed: true,
				steps: ["resume", "choose_account"],
			}),
		);
	});

	it("names the accounts by the names this app lists them under (#2662)", () => {
		useStore.setState({
			accounts: [
				{ id: "account-b", provider: "codex", name: "Work", dir: "/a/work" },
			],
		});
		park({
			check: "credential_overlay_wrong_type",
			account: "account-b",
			from: null,
		});
		expect(render().result.current!.presentation).toMatchObject({
			account: "Work",
			previousAccount: t("agents.account.defaultCli"),
		});
		// An account this app does not list goes by its ID.
		park({ account: "account-z", from: "account-b" });
		expect(render().result.current!.presentation).toMatchObject({
			account: "account-z",
			previousAccount: "Work",
		});
	});

	it("turns to signing in again when a Resume could not prepare the account's sign-in", async () => {
		mocks.resume.mockRejectedValue(
			new Error("provider_credential_profile_unavailable"),
		);
		const { result } = render();
		act(() => result.current!.resume());
		await vi.waitFor(() =>
			expect(result.current!.presentation).toMatchObject({
				cause: "sign_in",
				resumeFailed: true,
				steps: ["sign_in", "choose_account"],
			}),
		);
		// A sign-in brings Resume back; one that fails on it again does not.
		act(() => result.current!.noteSignIn());
		expect(result.current!.presentation.steps).toEqual([
			"resume",
			"choose_account",
		]);
		act(() => result.current!.resume());
		await vi.waitFor(() =>
			expect(result.current!.presentation.steps).toEqual([
				"sign_in",
				"choose_account",
			]),
		);
	});

	it("offers Resume again once a new sign-in to that account started", () => {
		park({ change: "restart" });
		const { result } = render();
		expect(result.current!.presentation.steps).toEqual([
			"sign_in",
			"choose_account",
		]);
		act(() => result.current!.noteSignIn());
		expect(result.current!.presentation.steps).toEqual([
			"resume",
			"choose_account",
		]);
		// A later parked change starts without that sign-in.
		act(() => park({ operationId: "repair-3", change: "restart" }));
		expect(result.current!.presentation.steps).toEqual([
			"sign_in",
			"choose_account",
		]);
	});
});
