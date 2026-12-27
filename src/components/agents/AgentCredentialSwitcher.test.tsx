// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { t } from "@/lib/i18n";
import { beginManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";

vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	codexSignInWarning: vi.fn(async () => "keyring"),
}));

afterEach(cleanup);

describe("AgentCredentialSwitcher", () => {
	it("runs a launch suggestion through the menu switch only while it still applies", () => {
		const work = { id: "work", name: "Work" };
		const home = { id: "home", name: "Home" };
		const props = {
			provider: "codex" as const, accounts: [work, home], currentAccount: work,
			suggestion: { from: work.id, ...home },
			followsGlobal: false, accountBusy: false, disabled: false,
			disabledTitle: "Pane account", onSwitch: vi.fn(), onApplyNow: vi.fn(), onCancel: vi.fn(),
		};
		const view = render(<AgentCredentialSwitcher {...props} disabled />);
		const button = () => screen.getByRole("button", {
			name: t("work.new.switchAccount", { account: home.name }),
		});
		fireEvent.click(button());
		expect(props.onSwitch).not.toHaveBeenCalled();
		view.rerender(<AgentCredentialSwitcher {...props} />);
		fireEvent.click(button());
		expect(props.onSwitch).toHaveBeenCalledExactlyOnceWith(home.id);
		view.rerender(<AgentCredentialSwitcher {...props} currentAccount={home} />);
		expect(screen.queryByRole("button")).toBeNull();
		view.rerender(<AgentCredentialSwitcher {...props} accounts={[work]} />);
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("marks the account a switch the backend admitted waits for, only while it is under way (#2662)", () => {
		const work = { id: "work", name: "Work" };
		const home = { id: "home", name: "Home" };
		const sentence = t("agents.accountSwitch.underWay", {
			account: work.name,
			pending: t("agents.accountPending.loginExposed"),
		});
		const props = {
			provider: "codex" as const,
			accounts: [home, work],
			currentAccount: home,
			followsGlobal: false,
			accountBusy: false,
			disabled: false,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			open: true,
			onOpenChange: vi.fn(),
			waitingAccountId: work.id,
		};
		const marked = (name: string) =>
			screen
				.getAllByRole("menuitem")
				.find((item) => item.textContent?.includes(name))
				?.querySelector(".text-status-warn") ?? null;
		const view = render(
			<AgentCredentialSwitcher
				{...props}
				failure={`account_switch_under_way: ${sentence}`}
			/>,
		);
		expect(marked("Work")).not.toBeNull();
		expect(marked("Home")).toBeNull();
		const header = t("agents.accountSwitch.underWayOrChoose", { sentence });
		expect(screen.getByText(header)).toBeTruthy();
		// Once the agent runs on Work, the switch has finished: nothing waits.
		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				currentAccount={work}
				failure={`account_switch_under_way: ${sentence}`}
			/>,
		);
		expect(marked("Work")).toBeNull();
		expect(screen.queryByText(header)).toBeNull();
		// Any other failure marks nothing.
		view.rerender(
			<AgentCredentialSwitcher {...props} failure="provider unavailable" />,
		);
		expect(marked("Work")).toBeNull();
	});

	it("offers the accounts under a switch kept for a login whose folder is missing, in place of trying again (#2662)", () => {
		const work = { id: "work", name: "Work" };
		const props = {
			provider: "claude" as const,
			accounts: [work],
			currentAccount: work,
			followsGlobal: false,
			accountBusy: false,
			disabled: false,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			open: true,
			onOpenChange: vi.fn(),
		};
		const kept = (reason: string) =>
			t("agents.accountSwitch.unchanged", { reason });
		const missing = `account_switch_current_login_missing: ${kept(t("agents.runtime.keptLogin.unavailable"))}`;
		const manage = () =>
			screen
				.queryAllByRole("menuitem")
				.find(
					(item) =>
						item.textContent === t("agents.chat.recovery.manageAccounts"),
				);
		const onManageAccounts = vi.fn();
		const view = render(
			<AgentCredentialSwitcher
				{...props}
				failure={missing}
				onManageAccounts={onManageAccounts}
			/>,
		);
		expect(
			screen.getByText(kept(t("agents.accountSwitch.loginMissing"))),
		).toBeTruthy();
		expect(
			screen.queryByText(kept(t("agents.runtime.keptLogin.unavailable"))),
		).toBeNull();
		fireEvent.click(manage()!);
		expect(onManageAccounts).toHaveBeenCalledOnce();
		// Where no accounts are offered, as for a remote backend, the sentence
		// keeps its step.
		view.rerender(<AgentCredentialSwitcher {...props} failure={missing} />);
		expect(manage()).toBeUndefined();
		expect(
			screen.getByText(kept(t("agents.runtime.keptLogin.unavailable"))),
		).toBeTruthy();
		// Another login failure keeps its sentence, with no action for it.
		const signedOut = kept(t("agents.runtime.keptLogin.signedOut"));
		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				failure={`account_switch_current_login_failed: ${signedOut}`}
				onManageAccounts={onManageAccounts}
			/>,
		);
		expect(screen.getByText(signedOut)).toBeTruthy();
		expect(manage()).toBeUndefined();
	});

	it("describes the sign-in menu item with its visible Codex warning", async () => {
		const work = { id: "work", name: "Work" };
		const home = { id: "home", name: "Home" };
		const failure = t("agents.accountSwitch.targetSignedOut", { account: work.name });
		render(
			<AgentCredentialSwitcher
				provider="codex" accounts={[home, work]} currentAccount={home}
				followsGlobal={false} accountBusy={false} disabled={false} disabledTitle="Pane account"
				onSwitch={vi.fn()} onApplyNow={vi.fn()} onCancel={vi.fn()} open onOpenChange={vi.fn()}
				failure={`account_switch_target_signed_out: ${failure}`}
				signInTarget={{ name: work.name, codexHome: "/accounts/codex-work", signIn: vi.fn() }}
			/>,
		);
		const item = screen.getByRole("menuitem", { name: t("agents.chat.recovery.signInTo", { account: work.name }) });
		const warning = t("agents.signIn.codexKeyring", { store: t("agents.signIn.systemKeyring") });
		const line = await screen.findByText(warning);
		expect(document.getElementById(item.getAttribute("aria-describedby") ?? "")).toBe(line);
		expect(screen.getByRole("menuitem", { description: warning })).toBe(item);
	});

	it("offers signing in to the account a switch found signed out, under its cause (#2662)", () => {
		const home = { id: "home", name: "Home" };
		const work = { id: "work", name: "Work" };
		const props = {
			provider: "codex" as const,
			accounts: [home, work],
			currentAccount: home,
			followsGlobal: false,
			accountBusy: false,
			disabled: false,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			open: true,
			onOpenChange: vi.fn(),
		};
		const whole = t("agents.accountSwitch.targetSignedOut", {
			account: "Work",
		});
		const signedOut = `account_switch_target_signed_out: ${whole}`;
		const signInLabel = t("agents.chat.recovery.signInTo", { account: "Work" });
		const signInItem = () =>
			screen
				.queryAllByRole("menuitem")
				.find((item) => item.textContent === signInLabel);
		const signIn = vi.fn();
		const view = render(
			<AgentCredentialSwitcher
				{...props}
				failure={signedOut}
				signInTarget={{ name: "Work", signIn }}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.accountSwitch.targetSignedOutCause", { account: "Work" }),
			),
		).toBeTruthy();
		expect(screen.queryByText(whole)).toBeNull();
		fireEvent.click(signInItem()!);
		expect(signIn).toHaveBeenCalledOnce();
		// Where the account doesn't sign in here, as on a remote backend, the
		// sentence keeps its step.
		view.rerender(<AgentCredentialSwitcher {...props} failure={signedOut} />);
		expect(signInItem()).toBeUndefined();
		expect(screen.getByText(whole)).toBeTruthy();
		// Codex on another folder has no sign-in to offer.
		const otherFolder = t("agents.accountSwitch.targetOtherFolder", {
			account: "Work",
		});
		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				failure={`account_switch_target_other_folder: ${otherFolder}`}
				signInTarget={{ name: "Work", signIn }}
			/>,
		);
		expect(screen.getByText(otherFolder)).toBeTruthy();
		expect(signInItem()).toBeUndefined();
	});

	it("lets the account the agent still runs on end a switch under way, only on a backend that keeps it (#3836)", () => {
		const work = { id: "work", name: "Work" };
		const home = { id: "home", name: "Home" };
		const sentence = t("agents.accountSwitch.underWay", {
			account: work.name,
			pending: t("agents.accountPending.loginExposed"),
		});
		const props = {
			provider: "codex" as const,
			accounts: [home, work],
			currentAccount: home,
			followsGlobal: false,
			accountBusy: false,
			disabled: false,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			open: true,
			onOpenChange: vi.fn(),
			waitingAccountId: work.id,
			failure: `account_switch_under_way: ${sentence}`,
		};
		const pick = (name: string) => {
			const item = screen
				.getAllByRole("menuitem")
				.find((one) => one.textContent?.includes(name));
			if (!item) throw new Error(`no ${name} row`);
			fireEvent.click(item);
		};
		// A backend that predates it: it says so, and Home stays as it is.
		const view = render(
			<AgentCredentialSwitcher {...props} waitingKeepsCurrent={false} />,
		);
		expect(
			screen.getByText(
				t("agents.accountSwitch.underWayStayNeedsUpdate", {
					sentence,
					account: home.name,
				}),
			),
		).toBeTruthy();
		pick("Home");
		expect(props.onSwitch).not.toHaveBeenCalled();
		view.rerender(<AgentCredentialSwitcher {...props} waitingKeepsCurrent />);
		expect(
			screen.getByText(
				t("agents.accountSwitch.underWayOrStay", {
					sentence,
					account: home.name,
				}),
			),
		).toBeTruthy();
		pick("Home");
		expect(props.onSwitch).toHaveBeenCalledExactlyOnceWith(home.id);
		// Nothing is under way: Home is only the account it runs on.
		props.onSwitch.mockClear();
		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				waitingKeepsCurrent
				failure="provider unavailable"
			/>,
		);
		pick("Home");
		expect(props.onSwitch).not.toHaveBeenCalled();
	});

	it("offers no stay on a login the menu doesn't list: it has no row to pick (#3901)", () => {
		const work = { id: "work", name: "Work" };
		const sentence = t("agents.accountSwitch.underWay", {
			account: work.name,
			pending: t("agents.accountPending.loginExposed"),
		});
		const unlisted = { id: "codex-team", name: "team" };
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[work]}
				currentAccount={unlisted}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle="Pane account"
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				open
				onOpenChange={vi.fn()}
				waitingAccountId={work.id}
				waitingKeepsCurrent
				failure={`account_switch_under_way: ${sentence}`}
			/>,
		);
		expect(
			screen.queryByText(
				t("agents.accountSwitch.underWayOrStay", {
					sentence,
					account: unlisted.name,
				}),
			),
		).toBeNull();
		// The menu says another account can be chosen, and no more.
		expect(
			screen.getByText(
				t("agents.accountSwitch.underWayOrChoose", { sentence }),
			),
		).toBeTruthy();
	});

	it("announces both an immediate request and an automatic replacement without waiting for a hover", () => {
		const props = {
			agentId: "agent-feedback",
			provider: "codex" as const,
			accounts: [],
			followsGlobal: false,
			accountBusy: true,
			disabled: true,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			onManageAccounts: vi.fn(),
		};
		const view = render(<AgentCredentialSwitcher {...props} />);
		expect(screen.getByRole("button").getAttribute("aria-busy")).toBe("true");
		expect(screen.getByRole("status").textContent).not.toBe("");
		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				accountBusy={false}
				disabled={false}
			/>,
		);
		expect(screen.queryByRole("status")).toBeNull();
		let finish: () => void = () => {};
		act(() => {
			finish = beginManagedCredentialSwitchTransition(props.agentId);
		});
		try {
			expect(screen.getByRole("button").getAttribute("aria-busy")).toBe("true");
			expect(screen.getByRole("status").textContent).not.toBe("");
		} finally {
			act(finish);
		}
		expect(screen.getByRole("button").getAttribute("aria-busy")).toBe("false");
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("shows the account at rest and only the target of a waiting switch", () => {
		const work = {
			id: "account-work",
			provider: "claude" as const,
			name: "Work",
			dir: "/credentials/work",
		};
		const personal = {
			id: "account-personal",
			provider: "claude" as const,
			name: "Personal research account for long experiments",
			dir: "/credentials/personal",
		};
		const props = {
			provider: "claude" as const,
			accounts: [work, personal],
			currentAccount: work,
			followsGlobal: false,
			accountBusy: false,
			disabled: false,
			disabledTitle: "Pane account",
			onSwitch: vi.fn(),
			onApplyNow: vi.fn(),
			onCancel: vi.fn(),
			onManageAccounts: vi.fn(),
		};
		const view = render(<AgentCredentialSwitcher {...props} />);
		const resting = screen.getByRole("button", { name: "Pane account" });
		expect(resting.textContent).toBe("Work");
		expect(resting.getAttribute("data-credential-state")).toBe("ready");

		view.rerender(
			<AgentCredentialSwitcher
				{...props}
				pending={{
					requestId: "switch-after-turn",
					targetCredentialId: personal.id,
				}}
			/>,
		);
		const waiting = screen.getByRole("button", {
			name: t("agents.account.switchAfterTurn", { name: personal.name }),
		});
		// The arrow and the target are the whole visible label: no status words
		// compete with the account name for the capped width.
		expect(waiting.textContent).toBe(
			t("agents.account.switchTarget", { name: personal.name }),
		);
		expect(waiting.getAttribute("data-credential-state")).toBe("pending");
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("keeps remote login usable before a runtime can accept account switches", async () => {
		const account = {
			id: "account-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/credentials/codex-work",
		};
		const onSwitch = vi.fn();
		const onRemoteLogin = vi.fn();
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[account]}
				currentAccount={account}
				followsGlobal={false}
				hostName="Build host"
				accountBusy={false}
				disabled
				disabledTitle="Runtime has not started"
				onSwitch={onSwitch}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				hostActions={{ account, login: onRemoteLogin, copy: vi.fn() }}
				onManageAccounts={vi.fn()}
			/>,
		);
		fireEvent.pointerDown(screen.getByRole("button"), {
			button: 0,
			ctrlKey: false,
			pointerType: "mouse",
		});
		const login = await screen.findByRole("menuitem", {
			name: t("agents.account.loginOnHost"),
		});
		const switchDefault = screen.getByRole("menuitem", {
			name: t("agents.account.defaultCli"),
		});
		expect(switchDefault.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(switchDefault);
		expect(onSwitch).not.toHaveBeenCalled();
		fireEvent.click(login);
		expect(onRemoteLogin).toHaveBeenCalledWith(account);
	});

	it("says why its accounts can't be chosen at the top of the open menu", async () => {
		const reason = t("agents.account.conversationStaysOnAccount", {
			label: "Antigravity",
		});
		render(
			<AgentCredentialSwitcher
				agentId="agent-agy"
				provider="antigravity"
				accounts={[
					{
						id: "acc-home",
						name: "home",
						dir: "/Users/a/.dure/accounts/antigravity-home",
					},
				]}
				followsGlobal={false}
				accountBusy={false}
				disabled
				disabledTitle={reason}
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);
		fireEvent.pointerDown(screen.getByRole("button"), {
			button: 0,
			ctrlKey: false,
			pointerType: "mouse",
		});
		expect(await screen.findByText(reason)).toBeTruthy();
		expect(
			screen
				.getByRole("menuitem", { name: /home/ })
				.getAttribute("aria-disabled"),
		).toBe("true");
	});

	it("does not request a switch when the effective account is selected again", async () => {
		const onSwitch = vi.fn();
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[
					{
						id: "account-current",
						name: "develop.clink",
						dir: "/credentials/develop",
					},
					{
						id: "account-other",
						name: "crispy0417",
						dir: "/credentials/crispy",
					},
				]}
				currentAccount={{
					id: "account-current",
					name: "develop.clink",
					dir: "/credentials/develop",
				}}
				followsGlobal
				accountBusy={false}
				disabled={false}
				disabledTitle="Pane account"
				onSwitch={onSwitch}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Pane account" }),
			{ button: 0, ctrlKey: false, pointerType: "mouse" },
		);
		fireEvent.click(
			await screen.findByRole("menuitem", { name: /develop\.clink/ }),
		);

		expect(onSwitch).not.toHaveBeenCalled();

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Pane account" }),
			{ button: 0, ctrlKey: false, pointerType: "mouse" },
		);
		fireEvent.click(
			await screen.findByRole("menuitem", { name: "crispy0417" }),
		);
		expect(onSwitch).toHaveBeenCalledOnce();
		expect(onSwitch).toHaveBeenCalledWith("account-other");
	});

	it("requests the current account again when credential recovery is enabled", async () => {
		const currentAccount = {
			id: "hebbian98",
			provider: "claude" as const,
			name: "hebbian98",
			dir: "/credentials/hebbian98",
		};
		const onSwitch = vi.fn();
		render(
			<AgentCredentialSwitcher
				provider="claude"
				accounts={[currentAccount]}
				currentAccount={currentAccount}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle="Pane account"
				allowCurrentAccountReselect
				onSwitch={onSwitch}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Pane account" }),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.click(await screen.findByRole("menuitem", { name: /hebbian98/ }));

		expect(onSwitch).toHaveBeenCalledOnce();
		expect(onSwitch).toHaveBeenCalledWith("hebbian98");
	});

	it("collapses the ordinary account label before pane status summaries", () => {
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[
					{
						id: "account-1",
						name: "crispy",
						dir: "/credentials/crispy",
					},
				]}
				currentAccount={{
					id: "account-1",
					name: "crispy",
					dir: "/credentials/crispy",
				}}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle="이 pane에서 쓸 계정"
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);

		const trigger = screen.getByRole("button", { name: "이 pane에서 쓸 계정" });
		expect(trigger.getAttribute("data-credential-state")).toBe("ready");
		// The label lives inside the ToolbarControl detail span. The account
		// name is reveal step 3 — it unfolds after model/effort/permissions as
		// the pane widens (2026-09-01 staggered reveal).
		expect(
			screen.getByText("crispy").closest("span[class*='@max-xl']")?.className,
		).toContain("@max-xl/agent-panel-toolbar:hidden");
	});

	it("keeps an account-switch failure inside the pane instead of opening a window", () => {
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[]}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle="이 pane에서 쓸 계정"
				failure="provider unavailable"
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);

		const trigger = screen.getByRole("button", {
			name: "계정 전환 실패: provider unavailable",
		});
		expect(trigger.getAttribute("data-credential-state")).toBe("error");
	});

	it("opens its menu on the failure's own sentence, which the trigger above names a failed switch (#2662)", async () => {
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[]}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle=""
				failure="provider unavailable"
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				onManageAccounts={vi.fn()}
			/>,
		);
		const failed = t("agents.account.switchFailed");
		const trigger = screen.getByRole("button", {
			name: `${failed}: provider unavailable`,
		});
		expect(trigger.textContent).toContain(failed);
		fireEvent.pointerDown(trigger, {
			button: 0,
			ctrlKey: false,
			pointerType: "mouse",
		});
		const menu = await screen.findByRole("menu");
		expect(menu.textContent).toContain("provider unavailable");
		expect(menu.textContent).not.toContain(failed);
	});

	it.each([false, true])(
		"shows actionable conversation recovery in the menu (deferred: %s)",
		async (deferred) => {
			const failure = "Error: agent_runtime_provider_conversation_unavailable";
			const current = {
				id: "quota-exhausted",
				provider: "claude" as const,
				name: "Current",
				dir: "/credentials/current",
			};
			const available = {
				id: "quota-available",
				provider: "claude" as const,
				name: "Available",
				dir: "/credentials/available",
			};
			const onSwitch = vi.fn();
			render(
				<AgentCredentialSwitcher
					provider="claude"
					accounts={[current, available]}
					currentAccount={current}
					followsGlobal={false}
					accountBusy={false}
					disabled={false}
					disabledTitle="Pane account"
					failure={deferred ? undefined : failure}
					pending={
						deferred
							? {
									requestId: "retry-account",
									targetCredentialId: available.id,
									lastError: failure,
								}
							: undefined
					}
					onSwitch={onSwitch}
					onApplyNow={vi.fn()}
					onCancel={vi.fn()}
					onManageAccounts={vi.fn()}
				/>,
			);
			const guidance = t("agents.account.conversationUnavailable");
			fireEvent.pointerDown(screen.getByRole("button"), {
				button: 0,
				ctrlKey: false,
				pointerType: "mouse",
			});
			const menu = await screen.findByRole("menu");
			expect(menu.textContent).toContain(guidance);
			expect(menu.textContent).not.toContain(
				"agent_runtime_provider_conversation_unavailable",
			);
			if (deferred)
				expect(menu.textContent).toContain(
					t("agents.account.switchFailedReselect"),
				);
			fireEvent.click(screen.getByRole("menuitem", { name: /Available/ }));
			expect(onSwitch).toHaveBeenCalledExactlyOnceWith(available.id);
		},
	);

	it("offers SSH recovery actions for the account they act on", async () => {
		const current = {
			id: "account-a",
			provider: "codex" as const,
			name: "account A",
			dir: "/credentials/a",
		};
		const recovery = {
			id: "account-b",
			provider: "codex" as const,
			name: "account B",
			dir: "/credentials/b",
		};
		const onRemoteLogin = vi.fn();
		render(
			<AgentCredentialSwitcher
				provider="codex"
				accounts={[current, recovery]}
				currentAccount={current}
				followsGlobal={false}
				failure="credential unavailable"
				hostName="build-host"
				accountBusy={false}
				disabled={false}
				disabledTitle="Pane account"
				onSwitch={vi.fn()}
				onApplyNow={vi.fn()}
				onCancel={vi.fn()}
				hostActions={{ account: recovery, login: onRemoteLogin, copy: vi.fn() }}
				onManageAccounts={vi.fn()}
			/>,
		);

		fireEvent.pointerDown(
			screen.getByRole("button", {
				name: "계정 전환 실패: credential unavailable",
			}),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.account.loginOnHost"),
			}),
		);

		expect(onRemoteLogin).toHaveBeenCalledWith(recovery);
	});
});
