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
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Project } from "@/types";

const get = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get }),
}));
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
const port = {
	switch: vi.fn(),
	applyPending: vi.fn(),
	cancelPending: vi.fn(),
};

function Control() {
	const { switcher, dialog } = useAgentAccountSwitch({
		agent,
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

const openMenu = () =>
	fireEvent.pointerDown(screen.getByRole("button"), {
		button: 0,
		ctrlKey: false,
		pointerType: "mouse",
	});

/** The backend's words for the new account's folder (provider-profile). */
const check =
	"credential_overlay_wrong_type: the account folder has its own skills where Dure links the shared ones from the provider's home; move them out of the folder and try again";

describe("a switch to an account whose folder has entries of its own (#2733)", () => {
	beforeEach(() => {
		get.mockReset().mockResolvedValue({
			ownConversations: [],
			profiles: [],
			policy: null,
		});
		port.switch.mockReset();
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

	for (const [from, refusal] of [
		// The backend keeps the registry's code and names the check.
		[
			"the backend",
			new DureBackendRequestError(
				"provider_credential_profile_unavailable",
				check,
				{ kind: "operation", disposition: "retry_same" },
			),
		],
		// This computer prepared the folder itself.
		["this computer", new Error(check)],
	] as const) {
		it(`names the folder and what to do in the menu, refused by ${from}`, async () => {
			port.switch.mockRejectedValue(refusal);
			render(<Control />);
			openMenu();
			fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
			await waitFor(() => expect(port.switch).toHaveBeenCalledWith("work"));
			const said = t("agents.accountSwitch.accountFolder", {
				entries: "skills",
			});
			await waitFor(() =>
				expect(screen.getByRole("button").textContent).toContain(
					t("agents.account.switchFailed"),
				),
			);
			// No dialog that suggests another account instead.
			expect(screen.queryByRole("dialog")).toBeNull();
			openMenu();
			const menu = await screen.findByRole("menu");
			expect(menu.textContent).toContain(said);
		});
	}
});
