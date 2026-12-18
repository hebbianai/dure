// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { AccountSharingNotAgreedError } from "@/lib/agents/accountConversationSharing";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent, Project } from "@/types";

const get = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get }),
}));

const accounts = ["home", "work"].map(
	(id): AccountProfile => ({
		id,
		provider: "antigravity",
		name: id === "home" ? "Home" : "Work",
		dir: `/accounts/antigravity-${id}`,
	}),
);
const binding = { ...managedBindingFixture(), credentialId: "home" };
const agent = agentFixture({
	id: "agent-agy",
	provider: "antigravity",
	projectId: "project-1",
	conversationId: "conversation-1",
	runtimeBinding: binding,
});
const own = (referenceId: string, staysBehind: number) => ({
	profile: {
		schemaVersion: 1,
		providerId: "antigravity",
		referenceId,
		credentialGeneration: `generation-${referenceId}`,
	},
	keptFolder: `~/.dure/accounts/antigravity-${referenceId}/before-sharing`,
	staysBehind,
});
const port = {
	switch: vi.fn(),
	applyPending: vi.fn(),
	cancelPending: vi.fn(),
};

/** What the switch reads from the backend before it asks for the change. */
let observeRuntime: (patch: Partial<Agent>) => void = () => {};

function Control() {
	const [observed, setObserved] = useState<Partial<Agent>>({});
	observeRuntime = setObserved;
	const { switcher, dialog } = useAgentAccountSwitch({
		agent: { ...agent, ...observed },
		binding,
		port,
		transitioning: false,
		setTransitioning: () => {},
	});
	return (
		<>
			{switcher && <AgentCredentialSwitcher {...switcher} />}
			{dialog}
		</>
	);
}

async function chooseWork() {
	render(<Control />);
	fireEvent.pointerDown(screen.getByRole("button"), {
		button: 0,
		ctrlKey: false,
		pointerType: "mouse",
	});
	fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
}

const confirm = () =>
	screen.getByRole("button", { name: t("agents.accountSharing.confirm") });

describe("an account switch that makes accounts share (#2046)", () => {
	beforeEach(() => {
		get.mockReset().mockResolvedValue({
			ownConversations: [own("home", 2), own("work", 0)],
		});
		port.switch.mockReset().mockImplementation(async (_account, options) => {
			if (!options?.shareConversations) throw new AccountSharingNotAgreedError();
		});
		useStore.setState({
			agents: [agent],
			accounts,
			projects: [{ id: "project-1", path: "/work/app", kind: "local" } as Project],
			sessionAgentRuntimeState: {},
		});
	});
	afterEach(cleanup);

	it("says what changes, and takes the agreement as its own choice", async () => {
		await chooseWork();
		const dialog = await screen.findByRole("dialog");
		expect(dialog.textContent).toContain(
			t("agents.accountSharing.title", { account: "Work" }),
		);
		for (const id of ["home", "work"]) {
			expect(dialog.textContent).toContain(
				`~/.dure/accounts/antigravity-${id}/before-sharing`,
			);
		}
		expect(dialog.textContent).toContain(
			t("agents.accountSharing.staysBehindMany", { count: 2 }),
		);
		// The button that restarts the agent does nothing until then.
		expect(confirm()).toHaveProperty("disabled", true);
		fireEvent.click(confirm());
		expect(port.switch).toHaveBeenCalledTimes(1);

		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(confirm());
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(port.switch).toHaveBeenLastCalledWith("work", {
			shareConversations: true,
		});
	});

	it("switches nothing when the person cancels", async () => {
		await chooseWork();
		await screen.findByRole("dialog");
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(port.switch).toHaveBeenCalledTimes(1);
	});

	it("offers no account to keep it on, as recovery never moves it", async () => {
		render(<Control />);
		fireEvent.pointerDown(screen.getByRole("button"), {
			button: 0,
			ctrlKey: false,
			pointerType: "mouse",
		});
		await screen.findByRole("menuitem", { name: /Work/ });
		expect(document.querySelector("[data-recovery-pin]")).toBeNull();
	});

	it("asks nothing where nothing changes", async () => {
		port.switch.mockResolvedValue(undefined);
		await chooseWork();
		await waitFor(() =>
			expect(port.switch).toHaveBeenCalledWith("work", undefined),
		);
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("keeps the dialog open with the reason when sharing is refused", async () => {
		const sentence = "sharing copies 3.0 GB, and this disk has 3.2 GB free";
		await chooseWork();
		await screen.findByRole("dialog");
		port.switch.mockImplementation(async () => {
			// The switch completes the agent's record before the backend refuses.
			act(() =>
				observeRuntime({
					executionProfile: {
						kind: "credential_reference",
						reference_id: "home",
						credential_generation: "generation-home",
					},
				}),
			);
			throw new DureBackendRequestError(
				"account_conversations_no_space",
				sentence,
				{ kind: "operation", disposition: "terminal" },
			);
		});
		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(confirm());
		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(
			t("agents.accountSharing.failed.noSpace"),
		);
		expect(alert.textContent).toContain(sentence);
		expect(confirm()).toHaveProperty("disabled", false);
	});

	it("leaves an agent that waits for repair to its own pane", async () => {
		await chooseWork();
		await screen.findByRole("dialog");
		port.switch.mockRejectedValue(new Error("agent_runtime_repair_required"));
		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(confirm());
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(
			screen.getByRole("button", {
				name: new RegExp(t("agents.account.switchFailed")),
			}),
		).toBeTruthy();
	});

	it("says any other failure in the dialog too, where the person is looking", async () => {
		await chooseWork();
		await screen.findByRole("dialog");
		port.switch.mockRejectedValue(
			new Error("agent_runtime_provider_conversation_unavailable"),
		);
		fireEvent.click(screen.getByRole("switch"));
		fireEvent.click(confirm());
		expect((await screen.findByRole("alert")).textContent).toContain(
			t("agents.account.conversationUnavailable"),
		);
	});
});
