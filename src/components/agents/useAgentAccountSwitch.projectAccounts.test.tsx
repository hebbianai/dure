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
import {
	PROJECT_ACCOUNTS_NO_KEY_CODE,
	PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
	PROJECT_ACCOUNTS_OTHER_APP_CODE,
} from "@/lib/ipc/dureProjectAccounts";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	switchPort: vi.fn(),
	authorize: vi.fn(),
	mainWindow: true,
}));

vi.mock("@/lib/ipc/dureProjectAccounts", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureProjectAccounts")>()),
	authorizeManualMoveOutsideProjectAccounts: mocks.authorize,
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	isMainWindow: () => mocks.mainWindow,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({
		get: vi.fn().mockResolvedValue({
			providerId: "claude",
			profiles: [],
			policy: null,
			routeAuthority: { profileId: "local" },
			agentRan: null,
		}),
	}),
}));
vi.mock("@/components/agents/RecoveryPinMenuItem", () => ({
	RecoveryPinMenuItem: () => null,
}));

const accounts: AccountProfile[] = [
	{ id: "work", provider: "claude", name: "Work", dir: "/accounts/work" },
	{ id: "personal", provider: "claude", name: "Personal", dir: "/accounts/personal" },
];
const project: Project = {
	id: "proj-client",
	name: "Client App",
	path: "/repo/client",
	kind: "local",
	isRepo: true,
};
const binding = { ...managedBindingFixture(), credentialId: "work" };
const baseAgent = agentFixture({
	id: "agent-claude",
	name: "Planner",
	provider: "claude",
	projectId: project.id,
	conversationId: "conv-1",
	runtimeBinding: binding,
});

function Harness({ agent = baseAgent }: { agent?: Agent }) {
	const { switcher, confirmation, dialog } = useAgentAccountSwitch({
		agent,
		binding,
		port: {
			switch: mocks.switchPort,
			applyPending: vi.fn(),
			cancelPending: vi.fn(),
		},
		transitioning: false,
		setTransitioning: vi.fn(),
	});
	return (
		<div>
			{confirmation}
			{switcher && <AgentCredentialSwitcher {...switcher} />}
			{dialog}
			{switcher && (
				<button type="button" onClick={() => switcher.onSwitch("personal")}>
					pick-personal
				</button>
			)}
		</div>
	);
}

beforeEach(() => {
	mocks.switchPort.mockReset();
	mocks.authorize.mockReset();
	mocks.mainWindow = true;
	useStore.setState({
		accounts,
		projects: [project],
		agents: [baseAgent],
	});
});

afterEach(cleanup);

describe("useAgentAccountSwitch project accounts confirmation (#4643)", () => {
	it("shows InlineConfirmRow in main window, mints local permit, and retries switch", async () => {
		mocks.switchPort
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
					"blocked",
					{ kind: "operation", disposition: "terminal" },
				),
			)
			.mockResolvedValueOnce({ kind: "completed", conversationId: "conv-1" });
		mocks.authorize.mockResolvedValueOnce({
			kind: "local_permit",
			token: "tok-1",
		});

		render(<Harness />);
		fireEvent.click(screen.getByRole("button", { name: "pick-personal" }));

		expect(
			await screen.findByText(
				t("agents.projectAccounts.switchConfirm", {
					account: "Personal",
					project: "Client App",
					agent: "Planner",
				}),
			),
		).toBeTruthy();

		fireEvent.click(
			screen.getByRole("button", {
				name: t("work.new.switchAccount", {
					account: "Personal",
				}),
			}),
		);

		await waitFor(() => expect(mocks.switchPort).toHaveBeenCalledTimes(2));
		expect(mocks.authorize).toHaveBeenCalledWith(
			"local",
			"agent-claude",
			{
				kind: "account",
				providerId: "claude",
				accountId: "personal",
			},
			{ installKey: undefined, replace: false },
		);
		expect(mocks.switchPort).toHaveBeenLastCalledWith("personal", {
			projectAccountsOverride: { kind: "local_permit", token: "tok-1" },
		});
	});

	it("refuses override confirmation outside the main window", async () => {
		mocks.mainWindow = false;
		mocks.switchPort.mockRejectedValueOnce(
			new DureBackendRequestError(
				PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
				"blocked",
				{ kind: "operation", disposition: "terminal" },
			),
		);

		render(<Harness />);
		fireEvent.click(screen.getByRole("button", { name: "pick-personal" }));

		await waitFor(() =>
			expect(
				screen.queryByRole("button", {
					name: t("work.new.switchAccount", {
						account: "Personal",
					}),
				}),
			).toBeNull(),
		);
		expect(mocks.authorize).not.toHaveBeenCalled();
	});

	it("auto-installs app key on remote no_key and prompts Replace and save on other_app", async () => {
		const remoteAgent = agentFixture({
			...baseAgent,
			id: "agent-remote",
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "build-box",
				interactionSessionId: "int-remote",
			},
		});
		useStore.setState({ agents: [remoteAgent] });

		mocks.switchPort
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
					"blocked",
					{ kind: "operation", disposition: "terminal" },
				),
			)
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					PROJECT_ACCOUNTS_NO_KEY_CODE,
					"no key",
					{ kind: "operation", disposition: "terminal" },
				),
			)
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					PROJECT_ACCOUNTS_OTHER_APP_CODE,
					"other app",
					{ kind: "operation", disposition: "terminal" },
				),
			)
			.mockResolvedValueOnce({ kind: "completed", conversationId: "conv-1" });
		mocks.authorize
			.mockResolvedValueOnce({ kind: "signed", atMs: 1, key: "k", signature: "s1" })
			.mockResolvedValueOnce({ kind: "signed", atMs: 2, key: "k", signature: "s2" })
			.mockResolvedValueOnce({ kind: "signed", atMs: 3, key: "k", signature: "s3" });

		render(<Harness agent={remoteAgent} />);
		fireEvent.click(screen.getByRole("button", { name: "pick-personal" }));
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("work.new.switchAccount", { account: "Personal" }),
			}),
		);

		const alert = await screen.findByRole("alertdialog");
		expect(alert.textContent).toContain(
			t("settings.projectAccounts.otherApp", { server: "build-box" }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.projectAccounts.replaceAndSwitch"),
			}),
		);
		await waitFor(() => expect(mocks.switchPort).toHaveBeenCalledTimes(4));
		expect(mocks.authorize).toHaveBeenLastCalledWith(
			"build-box",
			"agent-remote",
			{ kind: "account", providerId: "claude", accountId: "personal" },
			{ installKey: undefined, replace: true },
		);
	});
});

it("asks once about the keep when both boundaries refuse a move", async () => {
	const { setLang } = await import("@/lib/i18n");
	setLang("en");
	mocks.switchPort.mockRejectedValueOnce(
		new DureBackendRequestError(
			PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
			"personal is kept for notes.",
			{ kind: "operation", disposition: "terminal" },
			{ keptFor: ["notes"] },
		),
	);
	render(<Harness />);
	fireEvent.click(screen.getByRole("button", { name: "pick-personal" }));
	expect(
		await screen.findByText(
			"Personal is kept for notes. Planner stays on it until you move it.",
		),
	).toBeTruthy();
});
