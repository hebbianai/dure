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
import { setDesktopPlatform } from "@/test/desktopPlatform";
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

const accounts = ["home", "work", "spare"].map(
	(id): AccountProfile => ({
		id,
		provider: "codex",
		name: id === "home" ? "Home" : id === "work" ? "Work" : "Spare",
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

function Control({ target = agent }: { target?: typeof agent }) {
	const { switcher, dialog, confirmation } = useAgentAccountSwitch({
		agent: target,
		binding: target.runtimeBinding,
		port,
		transitioning: false,
		setTransitioning: () => {},
	});
	return (
		<>
			{switcher && <AgentCredentialSwitcher {...switcher} />}
			{confirmation}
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
	"credential_overlay_wrong_type: the account folder has its own skills where Dure links the shared ones from the provider's home; leave them intact; use another account or add a new one";

describe("a switch to an account whose folder has entries of its own (#2733, #3530)", () => {
	beforeEach(() => {
		get.mockReset().mockResolvedValue({
			ownConversations: [],
			blockedProfiles: [],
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

	it.each([
		["windows", "kimi", false],
		["windows", "claude", true],
		["windows", "codex", true],
		["macos", "claude", true],
	] as const)("on %s, a local %s agent is offered Add account: %s", async (platform, provider, offered) => {
		setDesktopPlatform(platform);
		const target = agentFixture({ ...agent, provider });
		useStore.setState({
			agents: [target],
			accounts: accounts.map((account) => ({ ...account, provider })),
		});
		render(<Control target={target} />);
		openMenu();
		expect(await screen.findByRole("menuitem", { name: /Work/ })).toBeTruthy();
		const add = screen.queryByRole("menuitem", { name: t("agents.account.add") });
		expect(!!add).toBe(offered);
	});

	it("adds an account on a remote backend from Windows", async () => {
		setDesktopPlatform("windows");
		const remote = agentFixture({
			...agent,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				interactionSessionId: "chat-1",
				backendProfileId: "build-box",
			},
		});
		useStore.setState({
			agents: [remote],
			projects: [{ id: "project-1", kind: "ssh", sshHostId: "build" } as Project],
		});
		render(<Control target={remote} />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: t("agents.account.add") }));
		expect((await screen.findByRole("dialog")).textContent).toContain("build-box");
	});

	for (const [from, refusal, expectsAlternative] of [
		// The backend keeps the registry's code and names the check and
		// authoritative alternative from provider_recovery_api::suggested.
		[
			"the backend",
			new DureBackendRequestError(
				"provider_credential_profile_unavailable",
				check,
				{ kind: "operation", disposition: "retry_same" },
				{ reasonCheck: "credential_overlay_wrong_type", alternative: "spare" },
			),
			true,
		],
		// Older backend or local preparation without details.alternative: still
		// offers separate sign-in without inventing an unverified alternative.
		["this computer", new Error(check), false],
	] as const) {
		it(`names the folder and offers safe recovery in the menu, refused by ${from}`, async () => {
			port.switch.mockRejectedValue(refusal);
			render(<Control />);
			openMenu();
			fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
			await waitFor(() => expect(port.switch).toHaveBeenCalledWith("work"));
			const said = t("agents.accountSwitch.accountFolderNamed", {
				account: "Work",
				entries: "skills",
			});
			await waitFor(() =>
				expect(screen.getByRole("button").textContent).toContain(
					t("agents.account.switchFailed"),
				),
			);
			// No dialog that suggests replacing the account automatically.
			expect(screen.queryByRole("dialog")).toBeNull();
			openMenu();
			const menu = await screen.findByRole("menu");
			expect(menu.textContent).toContain(said);
			if (expectsAlternative) {
				expect(menu.textContent).toContain(
					t("work.new.switchAccount", { account: "Spare" }),
				);
				expect(menu.textContent).not.toContain(
					t("agents.accountSwitch.chooseOrAdd"),
				);
			} else {
				expect(menu.textContent).not.toContain(
					t("work.new.switchAccount", { account: "Spare" }),
				);
				expect(menu.textContent).toContain(
					t("agents.accountSwitch.chooseOrAdd"),
				);
			}
			// "Add account…" at the bottom stays the one place to add.
			expect(menu.textContent).toContain(t("agents.account.add"));
		});
	}

	it("marks a blocked target from provider_recovery.get as Has its own files, lets the backend decide live, and offers Spare on refusal (#3530)", async () => {
		const workProfile = {
			schemaVersion: 1,
			providerId: "codex",
			referenceId: "work",
			credentialGeneration: "gen-work",
		};
		const spareProfile = {
			schemaVersion: 1,
			providerId: "codex",
			referenceId: "spare",
			credentialGeneration: "gen-spare",
		};
		get.mockResolvedValue({
			ownConversations: [],
			blockedProfiles: [
				{
					profile: workProfile,
					check: "credential_overlay_wrong_type",
					entries: ["sessions"],
					more: 0,
				},
			],
			profiles: [workProfile, spareProfile],
			policy: null,
			logins: null,
			names: null,
		});
		const occupiedSessions =
			"credential_overlay_wrong_type: the account folder has its own sessions where Dure links the shared ones from the provider's home; leave them intact; use another account or add a new one";
		port.switch
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					"provider_credential_profile_unavailable",
					occupiedSessions,
					{ kind: "operation", disposition: "retry_same" },
					{ reasonCheck: "credential_overlay_wrong_type", alternative: "spare" },
				),
			)
			.mockResolvedValueOnce({ kind: "completed" });
		render(<Control />);
		openMenu();
		const menu = await screen.findByRole("menu");
		await waitFor(() =>
			expect(menu.textContent).toContain(t("agents.status.hasOwnFiles")),
		);
		// Clicking still asks the backend live so a freshly cleared folder is
		// never falsely blocked by a stale cache; a still-occupied folder
		// refuses before busy with the backend's authoritative alternative.
		fireEvent.click(screen.getByRole("menuitem", { name: /Work/ }));
		await waitFor(() => expect(port.switch).toHaveBeenCalledWith("work"));
		expect(screen.queryByRole("dialog")).toBeNull();
		await waitFor(() =>
			expect(screen.getByRole("button").textContent).toContain(
				t("agents.account.switchFailed"),
			),
		);
		openMenu();
		const afterMenu = await screen.findByRole("menu");
		expect(afterMenu.textContent).toContain(
			t("agents.accountSwitch.accountFolderNamed", {
				account: "Work",
				entries: "sessions",
			}),
		);
		// Clicking the suggested alternative switches cleanly with no extra prompt.
		fireEvent.click(
			screen.getByRole("menuitem", {
				name: t("work.new.switchAccount", { account: "Spare" }),
			}),
		);
		await waitFor(() => expect(port.switch).toHaveBeenCalledWith("spare"));
	});
});
